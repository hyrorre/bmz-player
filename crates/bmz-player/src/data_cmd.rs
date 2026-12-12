//! `bmz-player data ...`: 保存先のデータを扱うコマンド。
//!
//! `data rebase-paths` は、データを別の場所へ移したりコピーしたりした後に、設定とDBに記録された
//! 古い絶対パスを新しい場所へ付け替える。Linux tar.gz のポータブル配置を移した場合や、XDG・
//! Flatpak の保存先からコピーした場合に使う。自動では動かさず、利用者が実行したときだけ書き換える。
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OpenFlags};

use crate::cli::DataCommand;
use crate::paths::AppPaths;
use crate::paths::rebase::{
    PathRebaser, RebaseReport, SkinRefs, rebase_collection_db, rebase_config_toml,
    rebase_library_db, rebase_profile_toml, verify_sqlite_integrity,
};

pub fn run_data_command(cmd: &DataCommand) -> Result<()> {
    match cmd {
        DataCommand::RebasePaths { from, to, apply } => {
            // 通常起動時の AppData 移行は行わず、現在の保存先だけを扱う。
            let app_paths = crate::paths::resolve_app_paths()?;
            if !app_paths.data_dir.is_dir() {
                bail!("data folder not found: {}", app_paths.data_dir.display());
            }
            let _lock = crate::paths::lock_data_dir_exclusively(&app_paths.data_dir)?;
            if crate::paths::resolve_app_paths()?.data_dir != app_paths.data_dir {
                bail!("data folder changed while acquiring the lock; please try again");
            }
            let cwd = std::env::current_dir().context("failed to resolve current directory")?;
            let outcome = rebase_paths(&app_paths, &cwd, from, to.as_deref(), *apply)?;
            print_outcome(&outcome);
            Ok(())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    Config,
    Library,
    Profile,
    Collection,
}

#[derive(Debug, Clone)]
struct Target {
    path: PathBuf,
    /// 保存先からの相対パス。表示とバックアップの置き場所に使う。
    label: String,
    kind: TargetKind,
}

#[derive(Debug)]
struct RebaseOutcome {
    from: PathBuf,
    to: PathBuf,
    to_is_data_dir: bool,
    reports: Vec<(String, RebaseReport)>,
    /// 書き換えた場合の、元のファイルの置き場所。
    backup: Option<PathBuf>,
    applied: bool,
}

impl RebaseOutcome {
    fn changed(&self) -> usize {
        self.reports.iter().map(|(_, report)| report.changed).sum()
    }
}

fn rebase_paths(
    app_paths: &AppPaths,
    cwd: &Path,
    from: &str,
    to: Option<&str>,
    apply: bool,
) -> Result<RebaseOutcome> {
    let data_dir = absolute(cwd, &app_paths.data_dir);
    let from = absolute(cwd, Path::new(from));
    let to = to.map_or_else(|| data_dir.clone(), |to| absolute(cwd, Path::new(to)));
    if same_location(&from, &to) {
        bail!("FROM and TO are the same folder: {}", from.display());
    }
    let to_is_data_dir = same_location(&to, &data_dir);
    let skin_refs = if to_is_data_dir { SkinRefs::DataRelative } else { SkinRefs::Absolute };
    let rebaser = PathRebaser::new(&from, &to, skin_refs);
    let targets = rebase_targets(app_paths, &data_dir)?;

    // 先に全部を数える。書き換えるのは、確認の後（`--apply`）に書き換えるものがある場合だけ。
    let mut reports = Vec::new();
    for target in &targets {
        reports.push((target.label.clone(), rebase_target(target, &rebaser, false)?));
    }
    let mut outcome =
        RebaseOutcome { from, to, to_is_data_dir, reports, backup: None, applied: false };
    if !apply || outcome.changed() == 0 {
        return Ok(outcome);
    }

    let changed: Vec<&Target> = targets
        .iter()
        .zip(&outcome.reports)
        .filter(|(_, (_, report))| report.changed > 0)
        .map(|(target, _)| target)
        .collect();
    let backup = create_backup_dir(&data_dir)?;
    for target in &changed {
        back_up(target, &backup)?;
    }
    outcome.backup = Some(backup);
    for target in changed {
        rebase_target(target, &rebaser, true)?;
    }
    outcome.applied = true;
    Ok(outcome)
}

/// 書き換えるファイル。保存先の `config.toml`・`library.db` と、各プロファイルの
/// `profile.toml`・`collection.db`。リンクは書き換えず、エラーにする。
fn rebase_targets(app_paths: &AppPaths, data_dir: &Path) -> Result<Vec<Target>> {
    let mut targets = Vec::new();
    let mut push = |path: PathBuf, kind: TargetKind| -> Result<()> {
        bmz_updater::manifest::reject_link(&path)?;
        if path.is_file() {
            let label = path
                .strip_prefix(data_dir)
                .or_else(|_| path.strip_prefix(&app_paths.data_dir))
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            targets.push(Target { path, label, kind });
        }
        Ok(())
    };
    push(app_paths.config_toml.clone(), TargetKind::Config)?;
    push(app_paths.library_db.clone(), TargetKind::Library)?;
    if app_paths.profiles_dir.is_dir() {
        let mut profiles: Vec<PathBuf> = std::fs::read_dir(&app_paths.profiles_dir)
            .with_context(|| format!("failed to read {}", app_paths.profiles_dir.display()))?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<std::io::Result<_>>()?;
        profiles.sort();
        for profile in profiles {
            bmz_updater::manifest::reject_link(&profile)?;
            if !profile.is_dir() {
                continue;
            }
            push(profile.join("profile.toml"), TargetKind::Profile)?;
            push(profile.join("collection.db"), TargetKind::Collection)?;
        }
    }
    Ok(targets)
}

fn rebase_target(target: &Target, rebaser: &PathRebaser, apply: bool) -> Result<RebaseReport> {
    let mut report = RebaseReport::default();
    match target.kind {
        TargetKind::Config => rebase_config_toml(&target.path, rebaser, &mut report, apply)?,
        TargetKind::Library => rebase_library_db(&target.path, rebaser, &mut report, apply)?,
        TargetKind::Profile => rebase_profile_toml(&target.path, rebaser, &mut report, apply)?,
        TargetKind::Collection => rebase_collection_db(&target.path, rebaser, &mut report, apply)?,
    }
    Ok(report)
}

/// `<保存先>/backups/rebase-paths-YYYYMMDD-HHMMSS`。同じ秒に作られていれば番号を付ける。
fn create_backup_dir(data_dir: &Path) -> Result<PathBuf> {
    let parent = data_dir.join("backups");
    std::fs::create_dir_all(&parent)
        .with_context(|| format!("failed to create {}", parent.display()))?;
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default();
    let date = crate::datetime::local_datetime(seconds);
    let stamp = format!(
        "rebase-paths-{:04}{:02}{:02}-{:02}{:02}{:02}",
        date.year, date.month, date.day, date.hour, date.minute, date.second
    );
    for attempt in 1..100 {
        let name = if attempt == 1 { stamp.clone() } else { format!("{stamp}-{attempt}") };
        let path = parent.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("failed to create {}", path.display()));
            }
        }
    }
    bail!("could not choose a backup folder under {}", parent.display())
}

fn back_up(target: &Target, backup: &Path) -> Result<()> {
    let destination = backup.join(&target.label);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    match target.kind {
        TargetKind::Config | TargetKind::Profile => {
            std::fs::copy(&target.path, &destination).with_context(|| {
                format!("failed to back up {} to {}", target.path.display(), destination.display())
            })?;
        }
        TargetKind::Library | TargetKind::Collection => {
            // WAL の内容も含めて 1 つのファイルに写す。
            let conn = Connection::open_with_flags(
                &target.path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .with_context(|| format!("failed to open {}", target.path.display()))?;
            let destination_text = destination
                .to_str()
                .with_context(|| format!("non-UTF-8 backup path: {}", destination.display()))?;
            conn.execute("VACUUM INTO ?1", [destination_text]).with_context(|| {
                format!("failed to back up {} to {}", target.path.display(), destination.display())
            })?;
            drop(conn);
            verify_sqlite_integrity(&destination)?;
        }
    }
    Ok(())
}

fn print_outcome(outcome: &RebaseOutcome) {
    println!("From: {}", outcome.from.display());
    if outcome.to_is_data_dir {
        println!("To:   {} (the current data folder)", outcome.to.display());
    } else {
        println!("To:   {}", outcome.to.display());
    }
    println!();
    for (label, report) in &outcome.reports {
        if report.changed == 0 && report.skipped == 0 {
            println!("{label}: nothing to change");
            continue;
        }
        let mut line = format!("{label}: {} path(s)", report.changed);
        if report.skipped > 0 {
            line.push_str(&format!(
                ", {} kept because the new path is already recorded",
                report.skipped
            ));
        }
        println!("{line}");
        for (old, new) in &report.examples {
            // 付け替え先が無ければ、FROM・TO の指定違いに気づけるよう印を付ける。
            let missing = if Path::new(new).exists() { "" } else { "  (not found)" };
            println!("  {old}\n    -> {new}{missing}");
        }
        if report.changed > report.examples.len() {
            println!("  ... and {} more", report.changed - report.examples.len());
        }
    }
    println!();
    let changed = outcome.changed();
    if changed == 0 {
        println!(
            "No saved path is under {}. If the paths were already rewritten, there is nothing left to do. Otherwise, check that FROM is the folder the data was in (the one that had config.toml).",
            outcome.from.display()
        );
    } else if outcome.applied {
        if let Some(backup) = &outcome.backup {
            println!("Saved the original files in {}", backup.display());
        }
        println!("Rewrote {changed} path(s).");
    } else {
        println!("Nothing was changed. Run again with --apply to rewrite these paths.");
    }
}

/// 相対パスは作業ディレクトリを基準にする。元の場所はもう無いこともあるので、実在を問わない。
fn absolute(cwd: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() { path.to_path_buf() } else { cwd.join(path) };
    crate::paths::normalize_path_lexically(&joined)
}

fn same_location(left: &Path, right: &Path) -> bool {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    left == right || canonical(left) == canonical(right)
}

#[cfg(test)]
#[path = "data_cmd_tests.rs"]
mod tests;
