//! 保存済みの絶対パスを、移したデータの場所に合わせて付け替える。
//!
//! Windows の旧 AppData からの移行（`migration.rs`）と、利用者が実行する
//! `bmz-player data rebase-paths`（`data_cmd.rs`）が使う。対象は、設定（`config.toml`）、
//! ライブラリ DB（`library.db`）、各プロファイルの `profile.toml` と `collection.db` に記録された
//! 絶対パスのうち、元の場所の下にあるものだけ。ほかの場所を指すパスと相対パスは変えない。
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};

use super::{
    DATA_PATH_PREFIX, normalize_library_path, normalize_path_lexically, sqlite_companion_path,
};

const SKIN_SLOT_KEYS: [&str; 17] = [
    "select",
    "decide",
    "play4",
    "play5",
    "play6",
    "play7",
    "play8",
    "play9",
    "play10",
    "play14",
    "play24",
    "play48",
    "battle5",
    "battle7",
    "battle24",
    "result",
    "course_result",
];

/// 書き換えの例として残す数。
const REPORT_EXAMPLES: usize = 5;

/// 付け替えたスキンの場所の書き方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkinRefs {
    /// 新しい場所がデータの保存先なので、`data:` からの相対で記録する。
    DataRelative,
    /// 新しい場所はデータの保存先ではないので、絶対パスのまま付け替える。
    Absolute,
}

/// 1 つのファイルで書き換えた（書き換える）値。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct RebaseReport {
    /// 書き換えた値の数。
    pub(crate) changed: usize,
    /// 付け替え先が同じ表に既に記録されていたため、元のまま残した値の数。
    pub(crate) skipped: usize,
    /// 書き換えの例（元、先）。最初の数件だけ。
    pub(crate) examples: Vec<(String, String)>,
}

impl RebaseReport {
    fn record(&mut self, old: &str, new: &str) {
        self.changed += 1;
        if self.examples.len() < REPORT_EXAMPLES {
            self.examples.push((old.to_string(), new.to_string()));
        }
    }
}

pub(crate) struct PathRebaser {
    old_prefixes: Vec<Vec<String>>,
    new_root: String,
    /// 新しい場所が元の場所の中にあるとき（`/old` → `/old/data` など）の新しい場所。
    /// その中のパスは付け替え済みとみなし、二重に付け替えない。
    nested_new_root: Option<Vec<String>>,
    skin_refs: SkinRefs,
    skin_key_root: Option<String>,
    skin_paths: Option<super::AppPaths>,
}

impl PathRebaser {
    /// 元の場所は、指定されたパスと、実在すればその正準パスの両方で照合する。
    pub(crate) fn new(old_root: &Path, new_root: &Path, skin_refs: SkinRefs) -> Self {
        let mut old_prefixes = Vec::new();
        for candidate in
            [Some(old_root.to_path_buf()), old_root.canonicalize().ok()].into_iter().flatten()
        {
            let segments = normalized_abs_segments(&candidate.to_string_lossy());
            if !segments.is_empty() && !old_prefixes.contains(&segments) {
                old_prefixes.push(segments);
            }
        }
        // components() は末尾の区切りを除き、ルート自身の / や C:/ は残す。
        let new_root =
            normalize_library_path(&normalize_path_lexically(new_root).to_string_lossy());
        let new_segments = normalized_abs_segments(&new_root);
        let nested_new_root = (!new_segments.is_empty()
            && old_prefixes.iter().any(|prefix| starts_with_segments(&new_segments, prefix)))
        .then_some(new_segments);
        Self {
            old_prefixes,
            new_root,
            nested_new_root,
            skin_refs,
            skin_key_root: None,
            skin_paths: None,
        }
    }

    /// data: は通常起動時の保存先の表記で解決される。許可キーだけはリンク名を残し、
    /// 許可先を固定する entry や roots は移動先の実体を使う。
    pub(crate) fn with_skin_paths(mut self, paths: &super::AppPaths) -> Result<Self> {
        if self.skin_refs == SkinRefs::DataRelative {
            self.skin_key_root = Some(paths.skin_access_key(&paths.data_dir)?);
        }
        self.skin_paths = Some(paths.clone());
        Ok(self)
    }

    fn relative_under_old(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let segments = normalized_abs_segments(trimmed);
        if segments.is_empty() {
            return None;
        }
        if let Some(nested) = &self.nested_new_root
            && starts_with_segments(&segments, nested)
        {
            return None;
        }
        for prefix in &self.old_prefixes {
            if starts_with_segments(&segments, prefix) {
                let rest = &segments[prefix.len()..];
                if rest.iter().any(|part| part == "..") {
                    return None;
                }
                return Some(rest.join("/"));
            }
        }
        None
    }

    pub(crate) fn rebase_absolute(&self, raw: &str) -> Option<String> {
        self.rebase_under(raw, &self.new_root)
    }

    fn rebase_under(&self, raw: &str, root: &str) -> Option<String> {
        let relative = self.relative_under_old(raw)?;
        if relative.is_empty() {
            Some(root.to_owned())
        } else {
            Some(format!("{}/{relative}", root.trim_end_matches('/')))
        }
    }

    pub(crate) fn rebase_skin_ref(&self, raw: &str) -> Option<String> {
        match self.skin_refs {
            SkinRefs::DataRelative => {
                let relative = self.relative_under_old(raw)?;
                if relative.is_empty() {
                    return None;
                }
                Some(format!("{DATA_PATH_PREFIX}{relative}"))
            }
            SkinRefs::Absolute => self.rebase_absolute(raw),
        }
    }
}

fn starts_with_segments(segments: &[String], prefix: &[String]) -> bool {
    segments.len() >= prefix.len()
        && segments.iter().zip(prefix).all(|(left, right)| segment_matches(left, right))
}

/// 引数と保存値で同じ規則を使う。通常の親へ戻るときは祖先のリンク名を残し、
/// リンク自体に続く .. のときだけ、実体の親へ移る。リンク切れを移動済みと誤認しない。
pub(crate) fn absolute(cwd: &Path, path: &Path) -> Result<PathBuf> {
    #[cfg(windows)]
    ensure!(
        path.has_root() || !matches!(path.components().next(), Some(Component::Prefix(_))),
        "drive-relative path is ambiguous, specify an absolute path: {}",
        path.display()
    );
    // Windows の正準パスにまとめて join すると、リンクの解決より先に .. が消える。
    let mut resolved = if path.is_absolute() { PathBuf::new() } else { cwd.to_path_buf() };
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                match std::fs::symlink_metadata(&resolved) {
                    Ok(meta) if super::is_link_or_reparse_point(&meta) => {
                        resolved = resolved.canonicalize().with_context(|| {
                            format!("failed to resolve link {}", resolved.display())
                        })?;
                        ensure!(resolved.is_dir(), "not a directory: {}", resolved.display());
                    }
                    Ok(meta) => ensure!(meta.is_dir(), "not a directory: {}", resolved.display()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("failed to resolve {}", resolved.display()));
                    }
                }
                ensure!(resolved.pop(), "path goes above the root: {}", path.display());
            }
            _ => resolved.push(part.as_os_str()),
        }
    }
    Ok(resolved)
}

fn normalized_abs_segments(raw: &str) -> Vec<String> {
    let mut normalized = normalize_library_path(raw);
    // 他OS由来の絶対パスは従来どおり字面で照合する。実体を判断できない保存値は残す。
    if normalized.contains("/..")
        && !(cfg!(unix) && normalized.starts_with("//"))
        && Path::new(&normalized).is_absolute()
        && normalized.split('/').any(|component| component == "..")
    {
        let Ok(resolved) = absolute(Path::new(""), Path::new(&normalized)) else {
            return Vec::new();
        };
        normalized = normalize_library_path(&resolved.to_string_lossy());
    }
    let unc = normalized.starts_with("//");
    let drive_abs = normalized.as_bytes().get(1) == Some(&b':')
        && normalized.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && normalized.as_bytes().get(2) == Some(&b'/');
    let posix_abs = normalized.starts_with('/') && !unc;
    if !unc && !drive_abs && !posix_abs {
        return Vec::new();
    }

    let mut stack: Vec<String> = Vec::new();
    let (prefix_len, body) = if unc {
        stack.push("//".to_string());
        (1, &normalized[2..])
    } else if posix_abs {
        stack.push("/".to_string());
        (1, &normalized[1..])
    } else {
        stack.push(normalized[..2].to_string());
        (1, normalized.get(2..).unwrap_or(""))
    };

    for part in body.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if stack.len() > prefix_len {
                stack.pop();
            } else {
                return Vec::new();
            }
        } else {
            stack.push(part.to_string());
        }
    }
    stack
}

fn segment_matches(left: &str, right: &str) -> bool {
    #[cfg(windows)]
    {
        left.to_lowercase() == right.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn rebase_toml_string_field(
    table: &mut toml::map::Map<String, toml::Value>,
    key: &str,
    report: &mut RebaseReport,
    convert: impl Fn(&str) -> Option<String>,
) {
    let Some(toml::Value::String(value)) = table.get_mut(key) else {
        return;
    };
    let Some(updated) = convert(value) else {
        return;
    };
    if *value == updated {
        return;
    }
    report.record(value, &updated);
    *value = updated;
}

/// 曲フォルダの一覧のように、同じパスを 2 回記録しない一覧を付け替える。付け替え先が既に
/// 一覧にあれば、その値は元のまま残す。
fn rebase_unique_paths<'a>(
    values: impl Iterator<Item = &'a mut String>,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
) {
    let mut values: Vec<&mut String> = values.collect();
    let mut existing: HashSet<String> = values.iter().map(|value| path_key(value)).collect();
    for value in &mut values {
        let Some(updated) = rebaser.rebase_absolute(value) else {
            continue;
        };
        if **value == updated {
            continue;
        }
        if !existing.insert(path_key(&updated)) {
            report.skipped += 1;
            continue;
        }
        report.record(value, &updated);
        **value = updated;
    }
}

fn path_key(value: &str) -> String {
    let key = normalize_library_path(value.trim());
    let key = key.trim_end_matches('/');
    #[cfg(windows)]
    {
        key.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        key.to_string()
    }
}

/// `config.toml` の本文を付け替える。変わらなければ `None`。
pub(crate) fn rebase_config_text(
    text: &str,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
) -> Result<Option<String>> {
    let mut doc: toml::Table = toml::from_str(text)?;
    let before = report.changed;

    if let Some(toml::Value::Table(songs)) = doc.get_mut("songs")
        && let Some(toml::Value::Array(roots)) = songs.get_mut("roots")
    {
        let paths = roots.iter_mut().filter_map(|entry| match entry {
            toml::Value::Table(table) => match table.get_mut("path") {
                Some(toml::Value::String(path)) => Some(path),
                _ => None,
            },
            _ => None,
        });
        rebase_unique_paths(paths, rebaser, report);
    }

    if let Some(toml::Value::Table(screenshot)) = doc.get_mut("screenshot") {
        rebase_toml_string_field(screenshot, "dir", report, |v| rebaser.rebase_absolute(v));
    }

    if let Some(toml::Value::Table(downloads)) = doc.get_mut("downloads") {
        for key in ["ipfs_save_dir", "http_save_dir", "save_dir"] {
            rebase_toml_string_field(downloads, key, report, |v| rebaser.rebase_absolute(v));
        }
        if let Some(toml::Value::Array(prefer_roots)) = downloads.get_mut("merge_prefer_roots") {
            let paths = prefer_roots.iter_mut().filter_map(|entry| match entry {
                toml::Value::String(path) => Some(path),
                _ => None,
            });
            rebase_unique_paths(paths, rebaser, report);
        }
    }

    if report.changed == before {
        return Ok(None);
    }
    Ok(Some(toml::to_string_pretty(&doc)?))
}

/// プロファイルの `profile.toml` の本文を付け替える。変わらなければ `None`。
pub(crate) fn rebase_profile_text(
    text: &str,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
) -> Result<Option<String>> {
    let mut doc: toml::Table = toml::from_str(text)?;
    let before = report.changed;

    if let Some(toml::Value::Table(system_sound)) = doc.get_mut("system_sound") {
        for key in ["bgm_dir", "se_dir", "default_sound_dir"] {
            rebase_toml_string_field(system_sound, key, report, |v| rebaser.rebase_absolute(v));
        }
    }

    if let Some(toml::Value::Table(rival)) = doc.get_mut("rival")
        && let Some(toml::Value::Array(entries)) = rival.get_mut("entries")
    {
        for entry in entries {
            if let toml::Value::Table(table) = entry {
                rebase_toml_string_field(table, "path", report, |v| rebaser.rebase_absolute(v));
            }
        }
    }

    if let Some(toml::Value::Table(skin)) = doc.get_mut("skin") {
        let mut grants = skin.remove("external_access");
        if let Some(toml::Value::Table(access)) = grants.as_mut() {
            let protected = rebaser
                .skin_paths
                .as_ref()
                .map(super::AppPaths::protected_skin_dirs)
                .unwrap_or_default();
            // 承認済みの実体を移動したルートだけ解決する。個別の entry が別のリンク先に
            // 変わっていても、新しい実体を自動承認しない。
            let destination = Path::new(&rebaser.new_root);
            let real_root = destination
                .is_absolute()
                .then(|| super::skin_access::planned_skin_dir(destination))
                .transpose()?
                .map(|path| normalize_library_path(&path.to_string_lossy()));
            let grant_root = real_root.as_deref().unwrap_or(&rebaser.new_root);
            rebase_skin_keys(
                access,
                report,
                |key| {
                    rebaser.rebase_under(
                        key,
                        rebaser.skin_key_root.as_deref().unwrap_or(&rebaser.new_root),
                    )
                },
                |value, report| {
                    let Some(grant) = value.as_table_mut() else { return Ok(()) };
                    rebase_toml_string_field(grant, "entry", report, |v| {
                        rebaser.rebase_under(v, grant_root)
                    });
                    if let Some(toml::Value::Array(roots)) = grant.get_mut("roots") {
                        for root in roots {
                            if let toml::Value::String(path) = root
                                && let Some(updated) = rebaser.rebase_under(path, grant_root)
                                && *path != updated
                            {
                                super::skin_access::check_skin_access_root(
                                    Path::new(&updated),
                                    &protected,
                                )?;
                                report.record(path, &updated);
                                *path = updated;
                            }
                        }
                    }
                    Ok(())
                },
            )?;
        }
        let history_path = |path: &str| {
            let Some(paths) = &rebaser.skin_paths else { return path.to_owned() };
            paths.skin_history_path(path, |resolved| {
                let access = grants.as_ref()?.as_table()?;
                let key = paths.skin_access_key(resolved).ok()?;
                access.get(&key)?.get("entry")?.as_str()
            })
        };
        for key in SKIN_SLOT_KEYS {
            let Some(path) = skin.get(key).and_then(toml::Value::as_str) else { continue };
            let Some(next) = rebaser.rebase_skin_ref(path) else { continue };
            if next == path {
                continue;
            }
            report.record(path, &next);
            let previous = path.to_owned();
            switch_rebased_skin_history(skin, key, &previous, &next, &history_path(&next));
            skin.insert(key.to_owned(), toml::Value::String(next));
        }

        if let Some(toml::Value::Table(history)) = skin.get_mut("history") {
            rebase_skin_keys(
                history,
                report,
                |key| rebase_skin_history_key(key, rebaser, &history_path),
                |_, _| Ok(()),
            )?;
        }
        if let Some(grants) = grants {
            skin.insert("external_access".to_owned(), grants);
        }
    }

    if report.changed == before {
        return Ok(None);
    }
    Ok(Some(toml::to_string_pretty(&doc)?))
}

/// 移動先に履歴がある場合は通常のスキン切り替えと同様に、元の設定を退避して
/// 移動先の設定を読み込む。次の切り替えで移動先の履歴を上書きしないため。
fn switch_rebased_skin_history(
    skin: &mut toml::Table,
    slot: &str,
    old: &str,
    next: &str,
    identity: &str,
) {
    let Some(history) = skin.get("history").and_then(toml::Value::as_table) else { return };
    let new_key = format!("{slot}::{identity}");
    let Some(saved) = history
        .get(&new_key)
        .or_else(|| history.get(&format!("{slot}::{next}")))
        .or_else(|| history.get(next))
        .or_else(|| history.get(identity))
        .and_then(toml::Value::as_table)
        .cloned()
    else {
        return;
    };
    let mut current = toml::Table::new();
    for field in ["options", "files", "offsets"] {
        let name = format!("{slot}_{field}");
        if let Some(value) = skin.remove(&name) {
            current.insert(field.to_owned(), value);
        }
        if let Some(value) = saved.get(field) {
            skin.insert(name, value.clone());
        }
    }
    if let Some(toml::Value::Table(history)) = skin.get_mut("history") {
        // 旧形式のパスだけの履歴もスロット別のキーに復元する。
        history.entry(new_key).or_insert(toml::Value::Table(saved));
        if !current.is_empty() {
            history.insert(format!("{slot}::{old}"), toml::Value::Table(current));
        }
    }
}

/// キーが衝突した場合は元の情報を丸ごと残す。許可の entry と roots だけを変更しない。
fn rebase_skin_keys(
    table: &mut toml::Table,
    report: &mut RebaseReport,
    rewrite_key: impl Fn(&str) -> Option<String>,
    rewrite_value: impl Fn(&mut toml::Value, &mut RebaseReport) -> Result<()>,
) -> Result<()> {
    let keys: Vec<_> = table.keys().cloned().collect();
    for key in keys {
        if let Some(next) = rewrite_key(&key).filter(|next| *next != key) {
            if table.contains_key(&next) {
                report.skipped += 1;
                continue;
            }
            if let Some(mut value) = table.remove(&key) {
                report.record(&key, &next);
                rewrite_value(&mut value, report)?;
                table.insert(next, value);
            }
        } else if let Some(value) = table.get_mut(&key) {
            rewrite_value(value, report)?;
        }
    }
    Ok(())
}

fn rebase_skin_history_key(
    key: &str,
    rebaser: &PathRebaser,
    history_path: &impl Fn(&str) -> String,
) -> Option<String> {
    if let Some((slot, path)) = key.split_once("::") {
        let rewritten = history_path(&rebaser.rebase_skin_ref(path)?);
        Some(format!("{slot}::{rewritten}"))
    } else {
        Some(history_path(&rebaser.rebase_skin_ref(key)?))
    }
}

/// `config.toml` を付け替える。`apply` が false なら数えるだけで書き込まない。
pub(crate) fn rebase_config_toml(
    path: &Path,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
    apply: bool,
) -> Result<()> {
    rebase_toml_file(path, rebaser, report, apply, rebase_config_text)
}

/// `profile.toml` を付け替える。`apply` が false なら数えるだけで書き込まない。
pub(crate) fn rebase_profile_toml(
    path: &Path,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
    apply: bool,
) -> Result<()> {
    rebase_toml_file(path, rebaser, report, apply, rebase_profile_text)
}

fn rebase_toml_file(
    path: &Path,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
    apply: bool,
    rebase: fn(&str, &PathRebaser, &mut RebaseReport) -> Result<Option<String>>,
) -> Result<()> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let updated = rebase(&text, rebaser, report)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    if let Some(updated) = updated
        && apply
    {
        write_replacing(path, updated.as_bytes())?;
    }
    Ok(())
}

/// 書き終えた一時ファイルで置き換える。途中で止まっても元のファイルは壊れない。
fn write_replacing(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path.parent().context("missing rebase target directory")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("failed to create a temporary file in {}", parent.display()))?;
    temp.write_all(bytes)?;
    #[cfg(unix)]
    temp.as_file().set_permissions(std::fs::metadata(path)?.permissions())?;
    temp.persist(path).with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(false);
    }
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for col in cols {
        if col?.eq_ignore_ascii_case(column) {
            return Ok(true);
        }
    }
    Ok(false)
}

enum PathRule<'a> {
    Plain,
    Unique,
    ChartFiles(&'a mut Vec<i64>),
    ChartFolders(&'a HashSet<i64>),
}

fn rebase_sqlite_id_column(
    conn: &Connection,
    table: &str,
    id_col: &str,
    path_col: &str,
    mut rule: PathRule<'_>,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
) -> Result<bool> {
    if !table_has_column(conn, table, id_col)? || !table_has_column(conn, table, path_col)? {
        return Ok(false);
    }
    let mut stmt = conn.prepare(&format!("SELECT {id_col}, {path_col} FROM {table}"))?;
    let rows: Vec<(rusqlite::types::Value, Option<String>)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    drop(stmt);

    let mut existing = matches!(rule, PathRule::Unique | PathRule::ChartFiles(_))
        .then(|| rows.iter().filter_map(|(_, path)| path.clone()).collect::<HashSet<_>>());
    let mut updates: Vec<(rusqlite::types::Value, String)> = Vec::new();
    for (id, path) in rows {
        let Some(path) = path else {
            continue;
        };
        let Some(updated) = rebaser.rebase_absolute(&path) else {
            continue;
        };
        if updated == path {
            continue;
        }
        if let (PathRule::ChartFolders(preserve), rusqlite::types::Value::Integer(id)) =
            (&rule, &id)
            && preserve.contains(id)
        {
            report.skipped += 1;
            continue;
        }
        if let Some(existing) = &mut existing
            && !existing.insert(updated.clone())
        {
            if let (PathRule::ChartFiles(skipped), rusqlite::types::Value::Integer(id)) =
                (&mut rule, &id)
            {
                skipped.push(*id);
            }
            report.skipped += 1;
            continue;
        }
        report.record(&path, &updated);
        updates.push((id, updated));
    }
    if updates.is_empty() || conn.is_readonly(rusqlite::MAIN_DB)? {
        return Ok(false);
    }
    let mut update_stmt =
        conn.prepare(&format!("UPDATE {table} SET {path_col} = ?1 WHERE {id_col} = ?2"))?;
    for (id, updated) in updates {
        update_stmt.execute(rusqlite::params![updated, id])?;
    }
    Ok(true)
}

// Folder paths are not unique. Another chart in the same directory may move
// even when this one collides. Use the file links in both preview and apply.
fn linked_chart_ids(conn: &Connection, file_ids: &[i64]) -> Result<HashSet<i64>> {
    if file_ids.is_empty()
        || !table_has_column(conn, "chart_file_links", "chart_file_id")?
        || !table_has_column(conn, "chart_file_links", "chart_id")?
    {
        return Ok(HashSet::new());
    }
    let mut stmt = conn.prepare(
        "SELECT chart_id FROM chart_file_links
         WHERE chart_file_id IN (SELECT value FROM json_each(?1))",
    )?;
    Ok(stmt
        .query_map([serde_json::to_string(file_ids)?], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn rebase_sqlite_pk_path_table(
    conn: &Connection,
    table: &str,
    path_col: &str,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
) -> Result<bool> {
    if !table_has_column(conn, table, path_col)? {
        return Ok(false);
    }
    let mut stmt = conn.prepare(&format!("SELECT {path_col} FROM {table}"))?;
    let paths: Vec<String> =
        stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    drop(stmt);

    let mut existing: HashSet<String> = paths.iter().cloned().collect();
    let mut updates: Vec<(String, String)> = Vec::new();
    for path in paths {
        let Some(updated) = rebaser.rebase_absolute(&path) else {
            continue;
        };
        if updated == path {
            continue;
        }
        if !existing.insert(updated.clone()) {
            report.skipped += 1;
            continue;
        }
        report.record(&path, &updated);
        updates.push((path, updated));
    }
    if updates.is_empty() || conn.is_readonly(rusqlite::MAIN_DB)? {
        return Ok(false);
    }
    let mut update_stmt =
        conn.prepare(&format!("UPDATE {table} SET {path_col} = ?1 WHERE {path_col} = ?2"))?;
    for (old, updated) in updates {
        update_stmt.execute(rusqlite::params![updated, old])?;
    }
    Ok(true)
}

/// 部分スキャンの対象は設定から復元できない。パス以外の情報はそのまま残す。
fn rebase_song_scope(
    conn: &Connection,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
) -> Result<bool> {
    if !table_has_column(conn, "library_song_scope", "roots_json")? {
        return Ok(false);
    }
    let Some(json) = conn
        .query_row("SELECT roots_json FROM library_song_scope WHERE id = 1", [], |row| {
            row.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(false);
    };
    let mut roots: Vec<serde_json::Value> = serde_json::from_str(&json)?;
    let mut existing: HashSet<_> =
        roots.iter().filter_map(|root| root.get("path")?.as_str().map(path_key)).collect();
    let before = report.changed;
    for root in &mut roots {
        // Preserve the complete scope entry (including its canonical path)
        // when the configured path would duplicate another song root.
        let mut preserve = false;
        for key in ["path", "canonical_path"] {
            if let Some(serde_json::Value::String(path)) = root.get_mut(key)
                && let Some(updated) = rebaser.rebase_absolute(path)
                && updated != *path
            {
                if key == "path" && !existing.insert(path_key(&updated)) {
                    preserve = true;
                }
                if preserve {
                    report.skipped += 1;
                    continue;
                }
                report.record(path, &updated);
                *path = updated;
            }
        }
    }
    if report.changed == before || conn.is_readonly(rusqlite::MAIN_DB)? {
        return Ok(false);
    }
    conn.execute(
        "UPDATE library_song_scope SET roots_json = ?1 WHERE id = 1",
        [serde_json::to_string(&roots)?],
    )?;
    Ok(true)
}

/// 読み取り専用接続でも SQLite は WAL / SHM を作る。保存先を排他ロックしている間、
/// 未反映の変更がなければ immutable で直接読み、WAL があるときは一時コピーで読む。
fn open_preview_db(path: &Path) -> Result<(Option<tempfile::TempDir>, Connection)> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut companions = Vec::new();
    for suffix in ["-wal", "-journal"] {
        let file = sqlite_companion_path(path, suffix);
        bmz_updater::manifest::reject_link(&file)?;
        if file.try_exists()? && file.metadata()?.len() > 0 {
            companions.push((suffix, file));
        }
    }
    // immutable は WAL を読まない。UNC パスなど SQLite のローカル URI にできない場合もコピーする。
    if companions.is_empty()
        && let Ok(mut uri) = reqwest::Url::from_file_path(path)
        && uri.host().is_none()
    {
        uri.set_query(Some("immutable=1"));
        let conn = Connection::open_with_flags(uri.as_str(), flags | OpenFlags::SQLITE_OPEN_URI)?;
        return Ok((None, conn));
    }

    let temp = tempfile::tempdir()?;
    let copy = temp.path().join("preview.db");
    std::fs::copy(path, &copy)?;
    for (suffix, file) in companions {
        std::fs::copy(file, sqlite_companion_path(&copy, suffix))?;
    }
    // SHM はコピーせず、一時フォルダ内で WAL から再構築させる。
    let conn = Connection::open_with_flags(&copy, flags)?;
    Ok((Some(temp), conn))
}

/// SQLite は READ_WRITE の要求でも、権限がなければ読み取り専用で開くことがある。
/// 適用時にプレビューの分岐へ入らないよう、事前確認と実際の更新で同じ検査をする。
pub(crate) fn open_writable_db(path: &Path) -> Result<Connection> {
    ensure!(!path.metadata()?.permissions().readonly(), "read-only database: {}", path.display());
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("failed to open {} for writing", path.display()))?;
    ensure!(!conn.is_readonly(rusqlite::MAIN_DB)?, "read-only database: {}", path.display());
    Ok(conn)
}

fn rebase_sqlite_db(
    path: &Path,
    apply: bool,
    rebase: impl FnOnce(&Connection) -> Result<bool>,
) -> Result<()> {
    // 接続が閉じるまでプレビューの一時フォルダを保持する。
    let (_temp, mut conn) = if apply {
        (None, open_writable_db(path)?)
    } else {
        open_preview_db(path)
            .with_context(|| format!("failed to open SQLite database {}", path.display()))?
    };
    let behavior =
        if apply { TransactionBehavior::Immediate } else { TransactionBehavior::Deferred };
    conn.busy_timeout(Duration::from_secs(5))?;
    let tx = conn
        .transaction_with_behavior(behavior)
        .with_context(|| format!("failed to lock SQLite database {}", path.display()))?;
    let changed =
        rebase(&tx).with_context(|| format!("failed to rebase paths in {}", path.display()))?;
    if apply && changed {
        tx.commit().with_context(|| format!("failed to save {}", path.display()))?;
        drop(conn);
        verify_sqlite_integrity(path)?;
    }
    Ok(())
}

/// `library.db` の曲フォルダ・譜面ファイル・書庫の記録を付け替える。
pub(crate) fn rebase_library_db(
    path: &Path,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
    apply: bool,
) -> Result<()> {
    rebase_sqlite_db(path, apply, |conn| {
        let mut changed = false;
        changed |= rebase_sqlite_id_column(
            conn,
            "roots",
            "id",
            "path",
            PathRule::Unique,
            rebaser,
            report,
        )?;
        changed |= rebase_song_scope(conn, rebaser, report)?;
        let mut skipped_files = Vec::new();
        changed |= rebase_sqlite_id_column(
            conn,
            "chart_files",
            "id",
            "path",
            PathRule::ChartFiles(&mut skipped_files),
            rebaser,
            report,
        )?;
        let skipped_charts = linked_chart_ids(conn, &skipped_files)?;
        changed |= rebase_sqlite_id_column(
            conn,
            "charts",
            "id",
            "folder_path",
            PathRule::ChartFolders(&skipped_charts),
            rebaser,
            report,
        )?;
        changed |=
            rebase_sqlite_pk_path_table(conn, "song_archive_scans", "path", rebaser, report)?;
        changed |= rebase_sqlite_pk_path_table(
            conn,
            "song_archive_fingerprints",
            "path",
            rebaser,
            report,
        )?;
        Ok(changed)
    })
}

/// プロファイルの `collection.db`（お気に入り）の場所の手がかりを付け替える。
pub(crate) fn rebase_collection_db(
    path: &Path,
    rebaser: &PathRebaser,
    report: &mut RebaseReport,
    apply: bool,
) -> Result<()> {
    rebase_sqlite_db(path, apply, |conn| {
        let mut changed = false;
        for (table, id_col, path_col) in [
            ("favorite_charts", "chart_sha256", "folder_hint"),
            ("favorite_charts", "chart_sha256", "chart_path_hint"),
            ("favorite_songs", "representative_sha256", "origin_folder_hint"),
            ("favorite_songs", "representative_sha256", "origin_chart_path_hint"),
        ] {
            changed |= rebase_sqlite_id_column(
                conn,
                table,
                id_col,
                path_col,
                PathRule::Plain,
                rebaser,
                report,
            )?;
        }
        Ok(changed)
    })
}

pub(crate) fn verify_sqlite_integrity(path: &Path) -> Result<()> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("failed to reopen SQLite database {}", path.display()))?;
    let status: String = conn
        .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))
        .with_context(|| format!("SQLite integrity check failed for {}", path.display()))?;
    ensure!(
        status.eq_ignore_ascii_case("ok"),
        "SQLite database {} failed integrity check: {status}",
        path.display()
    );
    Ok(())
}

#[cfg(test)]
#[path = "rebase_tests.rs"]
mod tests;
