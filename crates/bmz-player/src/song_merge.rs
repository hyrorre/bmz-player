//! Compare physical song directories before publishing any changes to either copy.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

use crate::storage::library_db::LibraryDatabase;
pub(crate) mod candidates;
pub(crate) mod operations;
#[cfg(test)]
mod tests;
pub(crate) use crate::storage::scan::is_chart_file as is_chart;

pub(crate) const BACKUPS: &str = ".bmz-merge-backups";

fn can_rename(path: &Path) -> bool {
    is_chart(path)
        || path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("readme"))
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("md"))
}

pub(crate) fn plain(path: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path).with_context(|| path.display().to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(m.file_attributes() & 0x400 == 0, "reparse point: {}", path.display());
    }
    ensure!(
        !m.is_symlink() && (m.is_file() || m.is_dir()),
        "link or special file: {}",
        path.display()
    );
    Ok(m)
}

pub(crate) fn directory(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path)?;
    ensure!(
        !path.components().any(|c| c == Component::ParentDir),
        "parent traversal: {}",
        path.display()
    );
    for p in path.ancestors().filter(|p| p.parent().is_some()) {
        plain(p)?;
    }
    ensure!(path.is_dir(), "expected directory: {}", path.display());
    Ok(fs::canonicalize(path)?)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct FileInfo {
    size: u64,
    sha256: [u8; 32],
}

fn fingerprint(path: &Path) -> Result<FileInfo> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let size = std::io::copy(&mut file, &mut hash)?;
    Ok(FileInfo { size, sha256: hash.finalize().into() })
}

#[derive(Debug, PartialEq, Eq, Default)]
struct Inventory {
    files: BTreeMap<PathBuf, FileInfo>,
    dirs: BTreeSet<PathBuf>,
}

impl Inventory {
    fn read(root: &Path) -> Result<Self> {
        let mut result = Self::default();
        let mut pending = vec![PathBuf::new()];
        while let Some(parent) = pending.pop() {
            for entry in fs::read_dir(root.join(&parent))? {
                let entry = entry?;
                let rel = parent.join(entry.file_name());
                ensure!(entry.file_name() != BACKUPS, "nested backup: {}", rel.display());
                let m = plain(&entry.path())?;
                if m.is_dir() {
                    result.dirs.insert(rel.clone());
                    pending.push(rel);
                } else {
                    ensure!(
                        !(is_chart(&rel) && !parent.as_os_str().is_empty()),
                        "nested song: {}",
                        rel.display()
                    );
                    result.files.insert(rel, fingerprint(&entry.path())?);
                }
            }
        }
        ensure!(result.files.keys().any(|p| is_chart(p)), "no loose charts in {}", root.display());
        Ok(result)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct MergePlan {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub additions: BTreeMap<PathBuf, PathBuf>,
    pub retained: BTreeMap<PathBuf, PathBuf>,
    pub duplicate_bytes: u64,
    pub duplicates: usize,
    pub shared_playable_charts: usize,
    pub conflicts: Vec<String>,
    #[serde(skip)]
    source_files: Inventory,
    #[serde(skip)]
    destination_files: Inventory,
}

impl MergePlan {
    pub fn ready(&self) -> Result<()> {
        ensure!(self.conflicts.is_empty(), "{}", self.conflicts.join("\n"));
        Ok(())
    }
    pub fn chart_hashes(&self) -> BTreeSet<[u8; 32]> {
        self.source_files
            .files
            .iter()
            .chain(&self.destination_files.files)
            .filter(|(p, _)| is_chart(p))
            .map(|(_, f)| f.sha256)
            .collect()
    }
}

pub(crate) fn plan_existing(
    source: &Path,
    destination: &Path,
    db: &LibraryDatabase,
    roots: &[crate::config::app_config::PathEntry],
) -> Result<MergePlan> {
    let mut p = plan(source, destination, db, None)?;
    for folder in [&p.source, &p.destination] {
        if let Err(e) = candidates::eligible(folder, roots) {
            p.conflicts.push(e.to_string());
        }
    }
    if p.shared_playable_charts == 0 {
        p.conflicts.push("no verified shared chart with playable notes".to_owned());
    }
    Ok(p)
}

pub(crate) fn plan(
    source: &Path,
    destination: &Path,
    db: &LibraryDatabase,
    requested_chart: Option<&Path>,
) -> Result<MergePlan> {
    let source = directory(source)?;
    let destination = directory(destination)?;
    let src_key = candidates::key(&source);
    let dst_key = candidates::key(&destination);
    ensure!(
        !src_key.starts_with(&dst_key) && !dst_key.starts_with(&src_key),
        "same or nested song directories"
    );
    let src = Inventory::read(&source)?;
    let dst = Inventory::read(&destination)?;
    let mut plan = MergePlan {
        source,
        destination,
        additions: BTreeMap::new(),
        retained: BTreeMap::new(),
        duplicate_bytes: 0,
        duplicates: 0,
        shared_playable_charts: 0,
        conflicts: vec![],
        source_files: src,
        destination_files: dst,
    };
    let mut names = BTreeMap::new();
    let mut chart_copies = HashMap::new();
    for (p, f) in &plan.destination_files.files {
        if is_chart(p) {
            chart_copies
                .entry((f.sha256, bmz_chart::import::chart_source_format(p)))
                .or_insert_with(|| p.clone());
        }
    }
    for path in plan
        .destination_files
        .files
        .keys()
        .chain(&plan.destination_files.dirs)
        .chain(plan.source_files.files.keys())
        .chain(&plan.source_files.dirs)
    {
        let name =
            path.to_str().context("non-Unicode path")?.nfc().collect::<String>().to_lowercase();
        if let Some(previous) = names.insert(name, path.clone())
            && previous != *path
        {
            plan.conflicts.push(format!("case collision: {}", path.display()));
        }
    }
    for dir in &plan.source_files.dirs {
        if plan.destination_files.files.contains_key(dir) {
            plan.conflicts.push(format!("file/directory: {}", dir.display()));
        }
    }
    for (relative, file) in &plan.source_files.files {
        let mut target = relative.clone();
        if plan.destination_files.dirs.contains(relative) {
            plan.conflicts.push(format!("directory/file: {}", relative.display()));
            continue;
        }
        let chart_key = is_chart(relative)
            .then(|| (file.sha256, bmz_chart::import::chart_source_format(relative)));
        if let Some(retained) = chart_key.and_then(|key| chart_copies.get(&key)) {
            plan.retained.insert(relative.clone(), retained.clone());
            continue;
        }
        if let Some(existing) = plan.destination_files.files.get(relative) {
            if existing == file {
                plan.retained.insert(relative.clone(), relative.clone());
                continue;
            }
            if can_rename(relative) {
                let stem = relative.file_stem().context("missing file stem")?.to_string_lossy();
                let hash = crate::storage::common::hash_to_hex(&file.sha256);
                let mut name = format!("{stem}-{}", &hash[..12]);
                if let Some(ext) = relative.extension() {
                    name.push('.');
                    name.push_str(&ext.to_string_lossy());
                }
                target.set_file_name(name);
                // Deterministic names allow retrying an interrupted copy.
                if plan.destination_files.files.get(&target) == Some(file)
                    && !plan.source_files.files.contains_key(&target)
                {
                    plan.retained.insert(relative.clone(), target);
                    continue;
                }
                let key = target.to_string_lossy().nfc().collect::<String>().to_lowercase();
                if names.insert(key, target.clone()).is_some() {
                    plan.conflicts.push(format!("rename collision: {}", target.display()));
                    continue;
                }
            } else {
                plan.conflicts.push(format!("different contents: {}", relative.display()));
                continue;
            }
        }
        if let Some(key) = chart_key {
            chart_copies.insert(key, target.clone());
        }
        plan.additions.insert(relative.clone(), target);
    }
    plan.duplicates = plan.retained.len();
    plan.duplicate_bytes =
        plan.retained.keys().map(|path| plan.source_files.files[path].size).sum();
    let mut playable = HashSet::new();
    for (base, other, files) in [
        (&plan.source, &plan.destination, &plan.source_files),
        (&plan.destination, &plan.source, &plan.destination_files),
    ] {
        for (path, info) in &files.files {
            if !is_chart(path) {
                continue;
            }
            match check_chart(base, other, path, &info.sha256, db) {
                Ok(notes) if notes > 0 => {
                    let key = (info.sha256, bmz_chart::import::chart_source_format(path));
                    if base == &plan.source {
                        playable.insert(key);
                    } else if playable.remove(&key) {
                        plan.shared_playable_charts += 1;
                    }
                }
                Ok(_) if base == &plan.source && requested_chart == Some(path.as_path()) => {
                    plan.conflicts
                        .push(format!("requested chart has no playable notes: {}", path.display()));
                }
                Ok(_) => {}
                Err(e) => plan.conflicts.push(format!("{}: {e:#}", base.join(path).display())),
            }
        }
    }
    Ok(plan)
}

pub(crate) fn check_chart(
    base: &Path,
    other: &Path,
    name: &Path,
    hash: &[u8; 32],
    db: &LibraryDatabase,
) -> Result<u32> {
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_encoding};
    let path = base.join(name);
    let bytes = fs::read(&path)?;
    let imported = import_chart_bytes_with_encoding(
        name,
        &bytes,
        BmsRandomSource::Seed(Some(0)),
        AssetLookup::Declared,
        db.chart_encoding(hash)?.1,
    )?;
    let chart = imported.chart;
    if chart.metadata.has_bms_random || chart.metadata.conditional.is_some() {
        // A complete distribution can retain its original conditional layout.
        ensure!(base == other, "conditional chart");
        return Ok(chart.total_notes);
    }
    ensure!(
        imported.warnings.iter().all(|w| !matches!(
            w,
            bmz_chart::import::error::ImportWarning::MissingWavDefinition { .. }
                | bmz_chart::import::error::ImportWarning::MissingBmpDefinition { .. }
        )),
        "undefined asset reference"
    );
    let used_sounds: HashSet<_> = chart
        .lane_notes
        .iter()
        .flatten()
        .flat_map(|n| n.sounds())
        .chain(chart.long_notes.iter().filter_map(|n| n.sound))
        .chain(chart.bgm_events.iter().map(|e| e.sound))
        .collect();
    for sound in chart.sounds.iter().filter(|a| used_sounds.contains(&a.id)) {
        check_reference(base, other, &sound.path, Resource::Sound)?;
    }
    for asset in &chart.bga_assets {
        check_reference(base, other, &asset.path, Resource::Bga)?;
    }
    for value in
        [&chart.metadata.stage_file, &chart.metadata.banner_file, &chart.metadata.backbmp_file]
    {
        if !value.trim().is_empty() {
            check_reference(base, other, Path::new(value), Resource::Image)?;
        }
    }
    let preview = &chart.metadata.preview_file;
    if !preview.is_empty() {
        check_reference(base, other, Path::new(preview), Resource::Preview)?;
    } else if let (Some(a), Some(b)) = (
        crate::chart_asset::resolve_preview_file(base, ""),
        crate::chart_asset::resolve_preview_file(other, ""),
    ) && a.file_name() != b.file_name()
    {
        bail!("competing implicit preview files");
    }
    Ok(chart.total_notes)
}

enum Resource {
    Sound,
    Bga,
    Image,
    Preview,
}

fn check_reference(base: &Path, other: &Path, rel: &Path, kind: Resource) -> Result<()> {
    let portable = rel.to_string_lossy().replace('\\', "/");
    let rel = Path::new(&portable);
    ensure!(
        !portable.contains(':')
            && rel.components().all(|c| matches!(c, Component::CurDir | Component::Normal(_))),
        "external resource: {}",
        rel.display()
    );
    let resolve = |root: &Path| {
        let p = root.join(rel);
        match kind {
            Resource::Sound => bmz_chart::sound_asset::first_sound_asset_candidate(&p),
            Resource::Bga => bmz_chart::bga_asset::resolve_bga_asset_path(root, rel),
            Resource::Image => crate::chart_asset::resolve_chart_asset_path(
                &root.to_string_lossy(),
                &rel.to_string_lossy(),
            ),
            Resource::Preview => {
                crate::chart_asset::resolve_preview_file(root, &rel.to_string_lossy())
            }
        }
    };
    let a = resolve(base);
    let b = resolve(other);
    for path in a.iter().chain(&b) {
        ensure!(!can_rename(path), "chart or document used as a resource: {}", rel.display());
    }
    match (a, b) {
        (None, None) => bail!("missing resource: {}", rel.display()),
        (Some(a), Some(b)) if a.strip_prefix(base)? != b.strip_prefix(other)? => {
            bail!("alternate resource would compete: {}", rel.display())
        }
        _ => Ok(()),
    }
}
