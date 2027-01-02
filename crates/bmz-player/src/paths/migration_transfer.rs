//! 旧AppDataからexe横の`data`へのファイル移行。
//!
//! 同じドライブでも元のファイルを残し、`<install>/.bmz-data-migration/data`へコピーする。
//! 再開時はコピー済みのファイルを元と照合する。旧版が移動したファイルを戻せるよう、
//! 巻き戻しでは作業用ディレクトリから移動元への`rename`も使う。

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use bmz_updater::manifest::reject_link;
use serde::{Deserialize, Serialize};

use crate::paths::SQLITE_COMPANION_SUFFIXES;

pub(super) const STAGING_DIR_NAME: &str = bmz_updater::installer::DATA_MIGRATION_STAGING_DIR;
const STAGING_DATA_DIR: &str = "data";
const STATE_FILE: &str = "state.toml";
// Version 1 may have moved the only copy of a file into staging.
const STATE_VERSION: u32 = 2;
/// コピー途中の一時ファイル名の先頭。後ろに移行IDを付け、この移行が作った物だけを見分ける。
///
/// 一時ファイルはコピー先と同じディレクトリに、元の名前を含まない固定長の名前で作る。元の名前に
/// 付け足すと、長い名前でファイル名の上限（NTFSでは255文字）を超えるため。同じディレクトリなら
/// 巻き戻しで別のドライブへ戻すときも、一時ファイルからの`rename`が同じドライブの中で済む。
const PARTIAL_NAME_PREFIX: &str = ".bmz-partial-";
/// 切り替え前のステージングに置き、`data`が今回の移行で切り替えた物かを確かめる。
pub(super) const MIGRATION_ID_FILE: &str = ".bmz-data-migration-id";
const COPY_CHUNK_BYTES: usize = 1 << 20;
const RENAME_RETRIES: u32 = 3;
const RENAME_RETRY_DELAY: Duration = Duration::from_millis(100);
const SQLITE_EXTENSIONS: [&str; 4] = ["db", "sqlite", "sqlite3", "db3"];

/// 移行の段階。`state.toml`に保存し、次回起動時の再開に使う。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    /// コピー中。旧形式では移動済みの物がステージング側だけにある場合がある。
    Moving,
    /// ステージングを`data`へ切り替える途中、または切り替え後の後片付け中。
    Committing,
    /// 失敗したため移動元へ戻している途中。
    RollingBack,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct MigrationState {
    pub version: u32,
    /// この移行を識別するID。旧AppDataの印、`data`の確認、一時ファイル名に使う。
    pub id: String,
    pub phase: Phase,
    pub appdata: PathBuf,
    /// `%LOCALAPPDATA%\BMZ Player\cache`など、AppDataの外から`data/cache`へ移す元。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_source: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logs_source: Option<PathBuf>,
}

impl MigrationState {
    pub(super) fn copy_only(&self) -> bool {
        self.version == 2
    }

    pub(super) fn partial_name(&self) -> String {
        format!("{PARTIAL_NAME_PREFIX}{}", self.id)
    }

    pub(super) fn new(
        appdata: &Path,
        cache_source: Option<PathBuf>,
        logs_source: Option<PathBuf>,
    ) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        Self {
            version: STATE_VERSION,
            id: format!("{}-{stamp}", std::process::id()),
            phase: Phase::Moving,
            appdata: appdata.to_path_buf(),
            cache_source,
            logs_source,
        }
    }
}

/// インストール先に置く作業用ディレクトリの配置。
pub(super) struct Layout {
    pub install_root: PathBuf,
    pub staging: PathBuf,
    pub staging_data: PathBuf,
    pub adjacent: PathBuf,
    state_path: PathBuf,
}

impl Layout {
    pub(super) fn new(install_root: &Path) -> Self {
        let staging = install_root.join(STAGING_DIR_NAME);
        Self {
            staging_data: staging.join(STAGING_DATA_DIR),
            state_path: staging.join(STATE_FILE),
            adjacent: install_root.join("data"),
            install_root: install_root.to_path_buf(),
            staging,
        }
    }

    pub(super) fn read_state(&self) -> Result<MigrationState> {
        reject_link(&self.state_path)?;
        let text = fs::read_to_string(&self.state_path)
            .with_context(|| format!("failed to read {}", self.state_path.display()))?;
        let state: MigrationState = toml::from_str(&text)
            .with_context(|| format!("failed to parse {}", self.state_path.display()))?;
        ensure!(
            matches!(state.version, 1 | STATE_VERSION),
            "unsupported data migration state version {} in {}",
            state.version,
            self.state_path.display()
        );
        Ok(state)
    }

    /// 一時ファイルへ書いてから置き換え、途中で止まっても壊れた状態を残さない。
    pub(super) fn write_state(&self, state: &MigrationState) -> Result<()> {
        let text = toml::to_string(state).context("failed to serialize data migration state")?;
        let tmp = self.staging.join(format!("{STATE_FILE}.tmp"));
        {
            let mut file = File::create(&tmp)
                .with_context(|| format!("failed to create {}", tmp.display()))?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &self.state_path)
            .with_context(|| format!("failed to write {}", self.state_path.display()))?;
        Ok(())
    }

    /// 移動元と移動先の組。AppDataを最初に置く。
    pub(super) fn roots(&self, state: &MigrationState) -> Vec<TransferRoot> {
        let partial_name = state.partial_name();
        let mut roots = vec![TransferRoot {
            src: state.appdata.clone(),
            dst: self.staging_data.clone(),
            kind: RootKind::AppData {
                separate_cache: state.cache_source.is_some(),
                separate_logs: state.logs_source.is_some(),
            },
            partial_name: partial_name.clone(),
        }];
        if let Some(cache) = &state.cache_source {
            roots.push(TransferRoot {
                src: cache.clone(),
                dst: self.staging_data.join("cache"),
                kind: RootKind::Auxiliary,
                partial_name: partial_name.clone(),
            });
        }
        if let Some(logs) = &state.logs_source {
            roots.push(TransferRoot {
                src: logs.clone(),
                dst: self.staging_data.join("logs"),
                kind: RootKind::Auxiliary,
                partial_name,
            });
        }
        roots
    }

    /// 巻き戻し用に、移動元と移動先を入れ替えた組。補助ディレクトリを先に戻す。
    pub(super) fn rollback_roots(&self, state: &MigrationState) -> Vec<TransferRoot> {
        let mut roots: Vec<TransferRoot> = self
            .roots(state)
            .into_iter()
            .map(|root| TransferRoot {
                src: root.dst,
                dst: root.src,
                kind: root.kind,
                partial_name: root.partial_name,
            })
            .collect();
        roots.reverse();
        roots
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RootKind {
    /// AppData本体。設定・DBなど、パスを付け替えるファイルを含む。
    AppData { separate_cache: bool, separate_logs: bool },
    /// AppDataの外にあるcache・logs。中身をそのまま移す。
    Auxiliary,
}

pub(super) struct TransferRoot {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub kind: RootKind,
    /// この移行が各ディレクトリに作るコピー途中のファイルの名前（`.bmz-partial-<移行ID>`）。
    pub partial_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Forward,
    Rollback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryRole {
    /// 移動する。
    Transfer,
    /// 移行の管理ファイル（ロック・失敗記録・移行中の印・移行ID）。触らない。
    Bookkeeping,
    /// パスを付け替えた複製をステージングに作るファイル。元は切り替え後に消す。
    Snapshot,
    /// 別の移動元として扱うcache・logs。
    Separate,
    /// この移行が作ったコピー途中のファイル。消す。
    Partial,
}

fn name_eq(name: &OsStr, expected: &str) -> bool {
    name.as_encoded_bytes().eq_ignore_ascii_case(expected.as_bytes())
}

/// `name`が`base`の後ろに`suffix`を付けた物か。ASCIIの大文字小文字は区別しない。
/// バイト列で比べるので、日本語などの文字の途中で区切ってもpanicしない。
fn is_base_with_suffix(name: &[u8], base: &[u8], suffix: &[u8]) -> bool {
    name.len() == base.len() + suffix.len()
        && name[..base.len()].eq_ignore_ascii_case(base)
        && name[base.len()..].eq_ignore_ascii_case(suffix)
}

fn ends_with_ignore_ascii_case(name: &[u8], suffix: &[u8]) -> bool {
    name.len() > suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

fn is_db_or_companion(name: &OsStr, db: &str) -> bool {
    let name = name.as_encoded_bytes();
    if name.eq_ignore_ascii_case(db.as_bytes()) {
        return true;
    }
    SQLITE_COMPANION_SUFFIXES
        .iter()
        .any(|suffix| is_base_with_suffix(name, db.as_bytes(), suffix.as_bytes()))
}

/// この移行が作ったコピー途中のファイルか。移行IDまで一致する名前だけを対象にし、
/// `.bmz-partial`を含むだけのユーザーのファイルは普通に移す。
fn is_own_partial_name(name: &OsStr, partial_name: &str) -> bool {
    name_eq(name, partial_name)
}

fn classify(root: &TransferRoot, rel: &[OsString], is_dir: bool) -> EntryRole {
    let name = rel.last().expect("classified entry has a name");
    if !is_dir && is_own_partial_name(name, &root.partial_name) {
        return EntryRole::Partial;
    }
    let RootKind::AppData { separate_cache, separate_logs } = root.kind else {
        return EntryRole::Transfer;
    };
    match rel.len() {
        1 if is_dir => {
            if (separate_cache && name_eq(name, "cache"))
                || (separate_logs && name_eq(name, "logs"))
            {
                EntryRole::Separate
            } else {
                EntryRole::Transfer
            }
        }
        1 => {
            if name_eq(name, super::MIGRATION_LOCK_FILE)
                || name_eq(name, super::FAILURE_RECORD_FILE)
                || name_eq(name, super::MARKER_FILE)
                || name_eq(name, MIGRATION_ID_FILE)
            {
                EntryRole::Bookkeeping
            } else if name_eq(name, "config.toml") || is_db_or_companion(name, "library.db") {
                EntryRole::Snapshot
            } else {
                EntryRole::Transfer
            }
        }
        3 if !is_dir
            && name_eq(&rel[0], "profiles")
            && (name_eq(name, "profile.toml") || is_db_or_companion(name, "collection.db")) =>
        {
            EntryRole::Snapshot
        }
        _ => EntryRole::Transfer,
    }
}

/// ディレクトリごと`rename`してよいか。付け替え対象のファイルを含み得る階層は1件ずつ移す。
fn whole_dir_rename_allowed(kind: RootKind, rel: &[OsString]) -> bool {
    match kind {
        RootKind::Auxiliary => true,
        RootKind::AppData { .. } => match rel.len() {
            0 => false,
            1 => !name_eq(&rel[0], "profiles"),
            2 => !name_eq(&rel[0], "profiles"),
            _ => true,
        },
    }
}

fn metadata_is_link(meta: &Metadata) -> bool {
    meta.file_type().is_symlink() || is_reparse_point(meta)
}

/// Junctions and other reparse points are links for the move, like symlinks.
#[cfg(windows)]
fn is_reparse_point(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_meta: &Metadata) -> bool {
    false
}

fn sorted_entries(dir: &Path) -> Result<Vec<(OsString, Metadata)>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("failed to read {}", dir.display()))? {
        let entry = entry?;
        // DirEntry::metadata はリンクをたどらない。
        let meta = entry.metadata()?;
        entries.push((entry.file_name(), meta));
    }
    // `x.db`の直後に`x.db-journal`・`x.db-shm`・`x.db-wal`が並び、DBと付随ファイルを続けて扱う。
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(entries)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Totals {
    pub bytes: u64,
    pub files: u64,
}

impl std::ops::AddAssign for Totals {
    fn add_assign(&mut self, rhs: Self) {
        self.bytes += rhs.bytes;
        self.files += rhs.files;
    }
}

/// 移動前の走査結果。進捗の総量と、ディレクトリごと移したときに進める量を持つ。
#[derive(Default)]
pub(super) struct Scan {
    pub total: Totals,
    dir_totals: HashMap<PathBuf, Totals>,
    /// SQLiteのヘッダーを持つと確かめたDB。拡張子だけでは判断しない。
    pub sqlite_databases: Vec<PathBuf>,
}

pub(super) fn scan_roots(roots: &[TransferRoot], detect_sqlite: bool) -> Result<Scan> {
    let mut scan = Scan::default();
    for root in roots {
        reject_link(&root.src)?;
        match fs::symlink_metadata(&root.src) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => bail!("migration source is not a directory: {}", root.src.display()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to inspect {}", root.src.display()));
            }
        }
        let totals = scan_dir(&root.src, root, &mut Vec::new(), detect_sqlite, &mut scan)?;
        scan.dir_totals.insert(root.src.clone(), totals);
        scan.total += totals;
    }
    Ok(scan)
}

fn scan_dir(
    dir: &Path,
    root: &TransferRoot,
    rel: &mut Vec<OsString>,
    detect_sqlite: bool,
    scan: &mut Scan,
) -> Result<Totals> {
    let entries = sorted_entries(dir)?;
    let mut totals = Totals::default();
    let mut sqlite_candidates = Vec::new();
    for (name, meta) in &entries {
        let path = dir.join(name);
        if metadata_is_link(meta) {
            bail!("symlink/reparse point not allowed in migration source: {}", path.display());
        }
        rel.push(name.clone());
        let role = classify(root, rel, meta.is_dir());
        if role == EntryRole::Transfer {
            if meta.is_dir() {
                let sub = scan_dir(&path, root, rel, detect_sqlite, scan)?;
                scan.dir_totals.insert(path, sub);
                totals += sub;
            } else if meta.is_file() {
                totals += Totals { bytes: meta.len(), files: 1 };
                if detect_sqlite && is_sqlite_candidate_name(name, &entries) {
                    sqlite_candidates.push(path);
                }
            } else {
                bail!(
                    "unsupported special filesystem entry in migration source: {}",
                    path.display()
                );
            }
        }
        rel.pop();
    }
    for candidate in sqlite_candidates {
        if is_sqlite_database_file(&candidate)? {
            scan.sqlite_databases.push(candidate);
        }
    }
    Ok(totals)
}

/// ヘッダーを読む候補。SQLiteらしい拡張子か、同じ場所に`-wal`などの付随ファイルがある物。
///
/// 名前はバイト列で比べ、日本語などの文字の途中で区切ってもpanicしないようにする。
fn is_sqlite_candidate_name(name: &OsStr, siblings: &[(OsString, Metadata)]) -> bool {
    let name_bytes = name.as_encoded_bytes();
    if SQLITE_COMPANION_SUFFIXES
        .iter()
        .any(|suffix| ends_with_ignore_ascii_case(name_bytes, suffix.as_bytes()))
    {
        return false;
    }
    let has_sqlite_extension = Path::new(name).extension().is_some_and(|ext| {
        SQLITE_EXTENSIONS
            .iter()
            .any(|known| ext.as_encoded_bytes().eq_ignore_ascii_case(known.as_bytes()))
    });
    has_sqlite_extension
        || siblings.iter().any(|(sibling, _)| {
            SQLITE_COMPANION_SUFFIXES.iter().any(|suffix| {
                is_base_with_suffix(sibling.as_encoded_bytes(), name_bytes, suffix.as_bytes())
            })
        })
}

/// 先頭16バイトがSQLiteのヘッダーかどうか。`Thumbs.db`など拡張子が同じだけの物を除く。
pub(super) fn is_sqlite_database_file(path: &Path) -> Result<bool> {
    const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";
    let mut file =
        File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut header = [0u8; 16];
    let mut read = 0usize;
    while read < header.len() {
        let n = file.read(&mut header[read..])?;
        if n == 0 {
            return Ok(false);
        }
        read += n;
    }
    Ok(&header == SQLITE_HEADER)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressStage {
    /// パスを付け替える設定・DBの複製を作っている。
    Preparing,
    Moving,
    RollingBack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProgressUpdate {
    pub stage: ProgressStage,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub done_files: u64,
    pub total_files: u64,
}

pub trait ProgressSink {
    fn update(&mut self, update: ProgressUpdate);
}

impl ProgressSink for () {
    fn update(&mut self, _update: ProgressUpdate) {}
}

/// テストから移動を途中で止めるための設定。
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct TransferOptions {
    /// 同じドライブでも`rename`を使わず、コピーしてから削除する。
    #[cfg(test)]
    pub force_copy: bool,
    /// 指定した件数のファイルを移した後で失敗させる。
    #[cfg(test)]
    pub fail_after_files: Option<u64>,
    /// `fail_after_files`で失敗させたとき、巻き戻さずに止まった状態を残す。
    #[cfg(test)]
    pub simulate_interruption: bool,
    /// 切り替えを記録した後、`data`への`rename`の前で止まった状態を残す。
    #[cfg(test)]
    pub interrupt_before_switch: bool,
    /// 切り替え後の後片付けで、作業用ディレクトリを消す前に失敗させる。
    #[cfg(test)]
    pub fail_cleanup: bool,
}

pub(super) struct Mover<'a> {
    sink: &'a mut dyn ProgressSink,
    stage: ProgressStage,
    total: Totals,
    done: Totals,
    dir_totals: HashMap<PathBuf, Totals>,
    direction: Direction,
    #[cfg(test)]
    options: TransferOptions,
    cross_device: bool,
}

impl<'a> Mover<'a> {
    pub(super) fn new(
        sink: &'a mut dyn ProgressSink,
        scan: Scan,
        direction: Direction,
        _options: TransferOptions,
    ) -> Self {
        let stage = match direction {
            Direction::Forward => ProgressStage::Moving,
            Direction::Rollback => ProgressStage::RollingBack,
        };
        let mut mover = Self {
            sink,
            stage,
            total: scan.total,
            done: Totals::default(),
            dir_totals: scan.dir_totals,
            direction,
            #[cfg(test)]
            options: _options,
            cross_device: false,
        };
        mover.report();
        mover
    }

    fn report(&mut self) {
        self.sink.update(ProgressUpdate {
            stage: self.stage,
            done_bytes: self.done.bytes.min(self.total.bytes),
            total_bytes: self.total.bytes,
            done_files: self.done.files.min(self.total.files),
            total_files: self.total.files,
        });
    }

    fn advance(&mut self, totals: Totals) {
        self.done += totals;
        self.report();
    }

    pub(super) fn move_root(&mut self, root: &TransferRoot) -> Result<()> {
        reject_link(&root.src)?;
        match fs::symlink_metadata(&root.src) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => bail!("migration source is not a directory: {}", root.src.display()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to inspect {}", root.src.display()));
            }
        }
        reject_link(&root.dst)?;
        if root.kind == RootKind::Auxiliary && !path_exists(&root.dst)? {
            if let Some(parent) = root.dst.parent() {
                fs::create_dir_all(parent)?;
            }
            if self.try_rename(&root.src, &root.dst, true)? {
                let totals = self.dir_totals.get(&root.src).copied().unwrap_or_default();
                self.advance(totals);
                return Ok(());
            }
        }
        fs::create_dir_all(&root.dst)
            .with_context(|| format!("failed to create {}", root.dst.display()))?;
        self.move_dir_contents(&root.src, &root.dst, root, &mut Vec::new())?;
        if self.direction == Direction::Rollback && root.kind == RootKind::Auxiliary {
            // 空になった移動元だけを消す。中身が残っていれば消えない。
            let _ = fs::remove_dir(&root.src);
        }
        Ok(())
    }

    fn move_dir_contents(
        &mut self,
        src_dir: &Path,
        dst_dir: &Path,
        root: &TransferRoot,
        rel: &mut Vec<OsString>,
    ) -> Result<()> {
        // この移行が前回の中断でコピー先に残したコピー途中のファイルは使わずに消す。
        let partial = dst_dir.join(&root.partial_name);
        remove_partial(&partial)?;
        for (name, meta) in sorted_entries(src_dir)? {
            let src = src_dir.join(&name);
            let dst = dst_dir.join(&name);
            if metadata_is_link(&meta) {
                bail!("symlink/reparse point not allowed in migration source: {}", src.display());
            }
            rel.push(name);
            match classify(root, rel, meta.is_dir()) {
                EntryRole::Bookkeeping | EntryRole::Separate => {}
                EntryRole::Snapshot => {
                    // 巻き戻しでは、ステージング側の複製を捨てる。元は移動元に残っている。
                    if self.direction == Direction::Rollback {
                        fs::remove_file(&src)
                            .with_context(|| format!("failed to remove {}", src.display()))?;
                    }
                }
                EntryRole::Partial => {
                    fs::remove_file(&src)
                        .with_context(|| format!("failed to remove {}", src.display()))?;
                }
                EntryRole::Transfer if meta.is_dir() => {
                    #[cfg(test)]
                    self.check_injected_failure()?;
                    reject_link(&dst)?;
                    let renamed = whole_dir_rename_allowed(root.kind, rel)
                        && !path_exists(&dst)?
                        && self.try_rename(&src, &dst, true)?;
                    if renamed {
                        let totals = self.dir_totals.get(&src).copied().unwrap_or_default();
                        self.advance(totals);
                    } else {
                        fs::create_dir_all(&dst)
                            .with_context(|| format!("failed to create {}", dst.display()))?;
                        self.move_dir_contents(&src, &dst, root, rel)?;
                        // 空になった物だけが消える。`profiles`のように付け替え対象の元が残る物は残る。
                        if self.direction == Direction::Rollback {
                            let _ = fs::remove_dir(&src);
                        }
                    }
                }
                EntryRole::Transfer if meta.is_file() => {
                    #[cfg(test)]
                    self.check_injected_failure()?;
                    self.move_file(&src, &dst, meta.len(), &partial)?;
                }
                EntryRole::Transfer => {
                    bail!(
                        "unsupported special filesystem entry in migration source: {}",
                        src.display()
                    );
                }
            }
            rel.pop();
        }
        Ok(())
    }

    /// `rename`を試す。別ドライブなどで`rename`できなければ`false`を返し、以後はコピーする。
    fn try_rename(&mut self, src: &Path, dst: &Path, is_dir: bool) -> Result<bool> {
        #[cfg(test)]
        if self.options.force_copy {
            return Ok(false);
        }
        if self.direction == Direction::Forward || self.cross_device {
            return Ok(false);
        }
        let mut attempt = 0;
        loop {
            match fs::rename(src, dst) {
                Ok(()) => return Ok(true),
                Err(error) if is_cross_device_error(&error) => {
                    self.cross_device = true;
                    return Ok(false);
                }
                // ディレクトリは1件ずつ移し直すと、失敗したファイルを特定できる。
                Err(_) if is_dir => return Ok(false),
                Err(error) => {
                    attempt += 1;
                    if attempt >= RENAME_RETRIES {
                        return Err(error).with_context(|| {
                            format!("failed to move {} to {}", src.display(), dst.display())
                        });
                    }
                    std::thread::sleep(RENAME_RETRY_DELAY);
                }
            }
        }
    }

    #[cfg(test)]
    fn check_injected_failure(&self) -> Result<()> {
        if let Some(limit) = self.options.fail_after_files
            && self.direction == Direction::Forward
            && self.done.files >= limit
        {
            bail!("injected migration failure after {limit} files");
        }
        Ok(())
    }

    fn move_file(&mut self, src: &Path, dst: &Path, len: u64, partial: &Path) -> Result<()> {
        reject_link(dst)?;
        match fs::symlink_metadata(dst) {
            Ok(meta) => {
                // 中断前にコピーしたファイルと照合する。大きさが同じでも内容が
                // 違う別のファイルを消さないよう、中身まで比べる。違えば両方を残して止める。
                ensure!(
                    meta.is_file() && meta.len() == len && files_identical(src, dst)?,
                    "destination {} already exists and differs from {}; keeping both",
                    dst.display(),
                    src.display()
                );
                if self.direction == Direction::Rollback {
                    fs::remove_file(src).with_context(|| {
                        format!("failed to remove moved source {}", src.display())
                    })?;
                }
                self.advance(Totals { bytes: len, files: 1 });
                return Ok(());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("failed to inspect {}", dst.display()));
            }
        }
        if self.try_rename(src, dst, false)? {
            self.advance(Totals { bytes: len, files: 1 });
            return Ok(());
        }
        self.copy_file(src, dst, len, partial)
    }

    /// `partial`（コピー先と同じディレクトリの一時ファイル）へコピーして確かめてから、
    /// `dst`へ名前を変える。旧版が移動したファイルを戻すときだけ、作業用ファイルを消す。
    fn copy_file(&mut self, src: &Path, dst: &Path, len: u64, partial: &Path) -> Result<()> {
        let copied = (|| -> Result<u64> {
            let mut input =
                File::open(src).with_context(|| format!("failed to open {}", src.display()))?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(partial)
                .with_context(|| format!("failed to create {}", partial.display()))?;
            let mut buffer = vec![0u8; COPY_CHUNK_BYTES];
            let mut copied = 0u64;
            loop {
                let n = match input.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("failed to read {}", src.display()));
                    }
                };
                output
                    .write_all(&buffer[..n])
                    .with_context(|| format!("failed to write {}", partial.display()))?;
                copied += n as u64;
                self.done.bytes += n as u64;
                self.report();
            }
            output.sync_all().with_context(|| format!("failed to flush {}", partial.display()))?;
            Ok(copied)
        })();
        let copied = match copied {
            Ok(copied) => copied,
            Err(error) => {
                let _ = fs::remove_file(partial);
                return Err(error);
            }
        };
        // 元を消す前に、書けた量と元の大きさが一致することを確かめる。
        let written = fs::metadata(partial)?.len();
        let source_len = fs::metadata(src)?.len();
        if copied != len || written != len || source_len != len {
            let _ = fs::remove_file(partial);
            bail!(
                "copied size mismatch for {} (expected {len}, read {copied}, written {written}, source now {source_len})",
                src.display()
            );
        }
        fs::rename(partial, dst).with_context(|| {
            format!("failed to rename {} to {}", partial.display(), dst.display())
        })?;
        if self.direction == Direction::Rollback {
            fs::remove_file(src)
                .with_context(|| format!("failed to remove copied source {}", src.display()))?;
        }
        self.done.files += 1;
        self.report();
        Ok(())
    }
}

fn remove_partial(partial: &Path) -> Result<()> {
    reject_link(partial)?;
    match fs::remove_file(partial) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("failed to remove {}", partial.display())),
    }
}

/// 2つのファイルの中身が同じか。再開・巻き戻しで両方にあるときだけ使う。
fn files_identical(left: &Path, right: &Path) -> Result<bool> {
    let mut left_file =
        File::open(left).with_context(|| format!("failed to open {}", left.display()))?;
    let mut right_file =
        File::open(right).with_context(|| format!("failed to open {}", right.display()))?;
    let mut left_buf = vec![0u8; COPY_CHUNK_BYTES];
    let mut right_buf = vec![0u8; COPY_CHUNK_BYTES];
    loop {
        let n = read_full(&mut left_file, &mut left_buf)
            .with_context(|| format!("failed to read {}", left.display()))?;
        let m = read_full(&mut right_file, &mut right_buf)
            .with_context(|| format!("failed to read {}", right.display()))?;
        if n != m || left_buf[..n] != right_buf[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

fn read_full(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

pub(super) fn path_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("failed to inspect {}", path.display())),
    }
}

fn is_cross_device_error(error: &io::Error) -> bool {
    #[cfg(windows)]
    {
        // ERROR_NOT_SAME_DEVICE
        error.raw_os_error() == Some(17)
    }
    #[cfg(unix)]
    {
        // EXDEV
        error.raw_os_error() == Some(18)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = error;
        false
    }
}

/// ステージングに通常ファイルが残っていないことを確かめる。巻き戻しの後に使う。
pub(super) fn count_files(dir: &Path) -> Result<u64> {
    let mut count = 0;
    for entry in fs::read_dir(dir).with_context(|| format!("failed to read {}", dir.display()))? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() && !metadata_is_link(&meta) {
            count += count_files(&entry.path())?;
        } else {
            count += 1;
        }
    }
    Ok(count)
}
