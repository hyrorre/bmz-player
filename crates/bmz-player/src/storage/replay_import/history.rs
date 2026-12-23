//! beatoraja 0.9 logs one single-chart BRD per play, independently of its four slots.
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use super::{ChartListItem, ImportOneOutcome, ProfilePaths, has_brd_extension};
use crate::paths::{is_link_or_reparse_point, sanitize_filename_component};
use crate::storage::replay::{ReplayFile, save_imported_history_if_changed};

pub(crate) fn history_directory(replay_dir: &Path) -> PathBuf {
    replay_dir.join("beatoraja")
}

fn named(path: &Path, name: &str) -> bool {
    path.file_name().is_some_and(|value| value.eq_ignore_ascii_case(name))
}

fn log_root(path: &Path) -> Option<&Path> {
    path.ancestors().find(|parent| named(parent, "replaylog"))
}

fn digits(s: &str, width: usize) -> bool {
    s.len() == width && s.bytes().all(|byte| byte.is_ascii_digit())
}

fn log_directory(name: &str, depth: usize) -> bool {
    match depth {
        2 => name.split_once('-').is_some_and(|(year, month)| {
            digits(year, 4) && digits(month, 2) && ("01"..="12").contains(&month)
        }),
        1 => digits(name, 2) && ("01"..="31").contains(&name),
        _ => false,
    }
}

fn valid_date(date: &str) -> bool {
    if !digits(date, 8) {
        return false;
    }
    let last_day = match &date[4..6] {
        "02" => {
            let year = date[..4].parse::<u32>().unwrap_or_default();
            if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) {
                "29"
            } else {
                "28"
            }
        }
        "04" | "06" | "09" | "11" => "30",
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => "31",
        _ => return false,
    };
    let day = &date[6..];
    ("01"..=last_day).contains(&day)
}

fn collect(
    directory: &Path,
    depth: usize,
    paths: &mut Vec<PathBuf>,
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    let entries = fs::read_dir(directory)
        .with_context(|| format!("failed to read replay directory: {}", directory.display()))?;
    for entry in entries {
        if cancelled() {
            break;
        }
        let path = entry?.path();
        if depth == 0 {
            if !has_brd_extension(&path) {
                continue;
            }
        } else if !path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| log_directory(s, depth))
        {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)?;
        if is_link_or_reparse_point(&metadata) {
            continue;
        }
        if depth == 0 && metadata.is_file() {
            paths.push(path);
        } else if depth > 0 && metadata.is_dir() {
            collect(&path, depth - 1, paths, cancelled)?;
        }
    }
    Ok(())
}

fn checked_metadata(path: &Path) -> Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("failed to inspect replay path: {}", path.display()))?;
    ensure!(!is_link_or_reparse_point(&metadata), "refusing replay link: {}", path.display());
    Ok(metadata)
}

pub(super) fn discover_replay_paths(
    source: &Path,
    cancelled: &impl Fn() -> bool,
) -> Result<(Vec<PathBuf>, Option<PathBuf>)> {
    let metadata = checked_metadata(source)?;
    let file = metadata.is_file();
    ensure!(file || metadata.is_dir(), "expected a replay file or directory");
    ensure!(!file || has_brd_extension(source), "beatoraja replay file must have a .brd extension");
    let directory =
        if file { source.parent().context("missing replay directory")? } else { source };
    let mut paths = Vec::new();
    let player_root = if let Some(log) = log_root(directory) {
        // Also support directly selecting a month, a day, or an individual BRD.
        let mut depth = 2;
        let mut parent = log.to_owned();
        checked_metadata(log)?;
        for part in directory.strip_prefix(log)? {
            ensure!(
                part.to_str().is_some_and(|s| log_directory(s, depth)),
                "invalid replaylog directory"
            );
            parent.push(part);
            checked_metadata(&parent)?;
            depth -= 1;
        }
        if file {
            paths.push(source.to_owned());
        } else {
            collect(directory, depth, &mut paths, cancelled)?;
        }
        log.parent()
    } else if !file && (source.join("replay").is_dir() || source.join("replaylog").is_dir()) {
        for (child, depth) in [("replay", 0), ("replaylog", 2)] {
            let dir = source.join(child);
            if dir.is_dir() && !is_link_or_reparse_point(&fs::symlink_metadata(&dir)?) {
                collect(&dir, depth, &mut paths, cancelled)?;
            }
        }
        Some(source)
    } else {
        if file {
            paths.push(source.to_owned());
        } else {
            collect(source, 0, &mut paths, cancelled)?;
        }
        directory.parent().filter(|_| named(directory, "replay"))
    };
    if !cancelled() {
        paths.sort_unstable();
    }
    Ok((paths, player_root.map(Path::to_owned)))
}

pub(super) struct HistoryName<'a> {
    stamp: &'a str,
    month: String,
    day: &'a str,
}

/// A rescan with another text encoding can change the displayed title while
/// the recording stays the same. Index just the current day on the import worker.
#[derive(Default)]
pub(super) struct HistoryFiles {
    day: PathBuf,
    names: HashMap<String, OsString>,
}

impl HistoryFiles {
    fn target(
        &mut self,
        day: &Path,
        stamp: &str,
        digest: &str,
        chart: &ChartListItem,
    ) -> Result<(PathBuf, Option<u64>)> {
        // MoveFileExW needs an extended-length path for long replay names.
        #[cfg(windows)]
        let day = &day.canonicalize()?;
        let path = self.destination(day, stamp, digest, chart)?;
        let previous_len = match fs::symlink_metadata(&path) {
            Ok(info) if info.is_file() && !is_link_or_reparse_point(&info) => Some(info.len()),
            Ok(_) => bail!("refusing non-file replaylog destination"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok((path, previous_len))
    }

    fn destination(
        &mut self,
        day: &Path,
        stamp: &str,
        digest: &str,
        chart: &ChartListItem,
    ) -> Result<PathBuf> {
        if self.day != day {
            let mut names = HashMap::new();
            for entry in fs::read_dir(day)? {
                let name = entry?.file_name();
                if let Some((stamp, label)) = name.to_str().and_then(|name| name.split_once(' '))
                    && let Some((_, digest)) =
                        label.strip_suffix("].bmzreplay").and_then(|s| s.rsplit_once(" ["))
                    && digest.len() == 64
                {
                    names.insert(format!("{stamp}/{digest}"), name);
                }
            }
            self.day = day.to_owned();
            self.names = names;
        }
        let name = self.names.entry(format!("{stamp}/{digest}")).or_insert_with(|| {
            let label = sanitize_filename_component(&format!("{} {}", chart.title, chart.subtitle));
            let title: String = label.chars().take(30).collect();
            format!("{stamp} {title} [{digest}].bmzreplay").into()
        });
        Ok(day.join(name.as_os_str()))
    }
}

impl<'a> HistoryName<'a> {
    pub(super) fn from_path(path: &'a Path) -> Result<Option<Self>> {
        let stamp = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
        let mut parts = stamp.split('_');
        let date = parts.next().unwrap_or_default();
        let clock = parts.next();
        let log = log_root(path);
        // Never interpret a log collision suffix (_1, _2, ...) as a slot,
        // even for a timestamped BRD copied out of the original directory.
        if log.is_none() && (!digits(date, 8) || clock.is_none()) {
            return Ok(None);
        }
        let clock = clock.unwrap_or_default();
        ensure!(
            valid_date(date)
                && digits(clock, 6)
                && &clock[..2] < "24"
                && &clock[2..4] < "60"
                && &clock[4..] < "60"
                && parts.next().is_none_or(|s| !s.starts_with('0')
                    && s.bytes().all(|b| b.is_ascii_digit())
                    && s.parse::<u32>().is_ok())
                && parts.next().is_none(),
            "invalid beatoraja replaylog timestamp"
        );
        let month = format!("{}-{}", &date[..4], &date[4..6]);
        let day = &date[6..];
        if let Some(root) = log {
            ensure!(
                path.parent().is_some_and(|p| p == root.join(&month).join(day)),
                "replaylog date does not match its directory"
            );
        }
        Ok(Some(Self { stamp, month, day }))
    }

    pub(super) fn save(
        self,
        paths: &ProfilePaths,
        files: &mut HistoryFiles,
        chart: &ChartListItem,
        digest: &str,
        convert: impl FnOnce(Option<&Path>) -> Result<ReplayFile>,
    ) -> Result<ImportOneOutcome> {
        let root = history_directory(&paths.replay_dir);
        let month = root.join(&self.month);
        let day = month.join(self.day);
        checked_metadata(&paths.replay_dir)?;
        let directories = [&root, &month, &day];
        let mut existing_day = true;
        for directory in directories {
            match fs::symlink_metadata(directory) {
                Ok(info) if info.is_dir() && !is_link_or_reparse_point(&info) => {}
                Ok(_) => bail!("invalid replaylog destination"),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    existing_day = false;
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        let (path, previous_len, replay) = if existing_day {
            let (path, len) = files.target(&day, self.stamp, digest, chart)?;
            let replay = convert(len.map(|_| path.as_path()))?;
            (path, len, replay)
        } else {
            // With no prior recording to inherit devices from, validate before
            // creating any directories for this date.
            let replay = convert(None)?;
            for directory in directories {
                if let Err(error) = fs::create_dir(directory)
                    && error.kind() != std::io::ErrorKind::AlreadyExists
                {
                    return Err(error.into());
                }
                ensure!(checked_metadata(directory)?.is_dir(), "invalid replaylog destination");
            }
            let (path, len) = files.target(&day, self.stamp, digest, chart)?;
            ensure!(len.is_none(), "replaylog destination appeared during conversion");
            (path, len, replay)
        };
        if !save_imported_history_if_changed(&path, &replay, previous_len)
            .with_context(|| format!("failed to save imported history: {}", path.display()))?
        {
            return Ok(ImportOneOutcome::Unchanged);
        }
        Ok(ImportOneOutcome::ImportedHistory { replaced: previous_len.is_some() })
    }
}
