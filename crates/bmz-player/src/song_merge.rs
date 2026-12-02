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
        Self::read_song(root, false)
    }
    fn read_song(root: &Path, allow_nested: bool) -> Result<Self> {
        let result = Self::read_tree(root, allow_nested)?;
        ensure!(
            result.files.keys().any(|p| is_chart(p) && p.components().count() == 1),
            "no loose charts in {}",
            root.display()
        );
        Ok(result)
    }
    fn has_nested_charts(&self) -> bool {
        self.files.keys().any(|p| is_chart(p) && p.components().count() > 1)
    }
    fn read_tree(root: &Path, allow_nested: bool) -> Result<Self> {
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
                        allow_nested || !is_chart(&rel) || parent.as_os_str().is_empty(),
                        "nested song: {}",
                        rel.display()
                    );
                    result.files.insert(rel, fingerprint(&entry.path())?);
                }
            }
        }
        Ok(result)
    }
}

mod routing;
pub(crate) use routing::plan_routes;

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct FolderRoute {
    pub destination: PathBuf,
    pub charts: BTreeMap<PathBuf, String>,
    pub additions: BTreeMap<PathBuf, PathBuf>,
    pub retained: BTreeMap<PathBuf, PathBuf>,
    #[serde(skip)]
    before: Inventory,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct RouteCandidate {
    pub destination: PathBuf,
    pub reason: &'static str,
    pub preview: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct MergePlan {
    pub source: PathBuf,
    /// Selected folder, or the folder receiving the requested download.
    pub destination: PathBuf,
    pub routes: Vec<FolderRoute>,
    // Keep the first preference in the original CLI JSON field.
    pub prefer_root: Option<PathBuf>,
    pub prefer_roots: Vec<PathBuf>,
    pub tied_candidates: BTreeMap<PathBuf, Vec<RouteCandidate>>,
    pub preexisting_missing_resources: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    pub preexisting_missing_visuals: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    pub left_in_source: BTreeMap<PathBuf, String>,
    pub undefined_references: BTreeMap<PathBuf, usize>,
    pub duplicate_bytes: u64,
    pub duplicates: usize,
    pub shared_playable_charts: usize,
    pub conflicts: Vec<String>,
    #[serde(skip)]
    source_files: Inventory,
}

impl MergePlan {
    pub fn ready(&self) -> Result<()> {
        ensure!(self.conflicts.is_empty(), "{}", self.conflicts.join("\n"));
        Ok(())
    }
}

pub(crate) fn plan_existing(
    source: &Path,
    destination: &Path,
    db: &LibraryDatabase,
    roots: &[crate::config::app_config::PathEntry],
    prefer_roots: &[PathBuf],
) -> Result<MergePlan> {
    let preferred = directory(destination)?;
    plan_routes(source, Some(&preferred), None, &[], db, roots, prefer_roots)
}

pub(crate) fn plan_both_directions(
    first: &Path,
    second: &Path,
    db: &LibraryDatabase,
    roots: &[crate::config::app_config::PathEntry],
    prefer_roots: &[PathBuf],
) -> [Result<MergePlan>; 2] {
    [(first, second), (second, first)]
        .map(|(src, dst)| plan_existing(src, dst, db, roots, prefer_roots))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Resource {
    Sound,
    Bga,
    Image,
    Preview,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Reference(Resource, PathBuf);

struct ChartUse {
    title: String,
    assets: BTreeSet<Reference>,
    implicit_preview: bool,
    undefined: usize,
    notes: u32,
    conditional: bool,
}

fn chart_use(root: &Path, name: &Path, info: &FileInfo, db: &LibraryDatabase) -> Result<ChartUse> {
    use bmz_chart::import::{
        AssetLookup, BmsRandomSource, error::ImportWarning, import_chart_bytes_with_encoding,
    };
    let bytes = fs::read(root.join(name))?;
    ensure!(<[u8; 32]>::from(Sha256::digest(&bytes)) == info.sha256, "chart changed while reading");
    let imported = import_chart_bytes_with_encoding(
        name,
        &bytes,
        BmsRandomSource::Seed(Some(0)),
        AssetLookup::Declared,
        db.chart_encoding(&info.sha256)?.1,
    )?;
    let undefined = imported
        .warnings
        .iter()
        .filter(|w| {
            matches!(
                w,
                ImportWarning::MissingWavDefinition { .. }
                    | ImportWarning::MissingBmpDefinition { .. }
            )
        })
        .count();
    let c = imported.chart;
    let mut assets = BTreeSet::new();
    let mut add = |kind, path: &Path| -> Result<()> {
        let portable = path.to_str().context("non-Unicode resource")?.replace('\\', "/");
        let path = Path::new(&portable);
        ensure!(
            !portable.contains(':')
                && !portable.is_empty()
                && path.components().all(|v| matches!(v, Component::Normal(_) | Component::CurDir)),
            "external resource: {portable}"
        );
        assets.insert(Reference(
            kind,
            path.components().filter(|v| *v != Component::CurDir).collect(),
        ));
        Ok(())
    };
    let used: HashSet<_> = c
        .lane_notes
        .iter()
        .flatten()
        .flat_map(|n| n.sounds())
        .chain(c.long_notes.iter().filter_map(|n| n.sound))
        .chain(c.bgm_events.iter().map(|e| e.sound))
        .collect();
    for sound in c.sounds.iter().filter(|s| used.contains(&s.id)) {
        add(Resource::Sound, &sound.path)?;
    }
    let used_bga: HashSet<_> = c
        .bga_events
        .iter()
        .filter_map(|e| e.asset)
        .chain(
            c.bga_keybound_events
                .iter()
                .filter_map(|e| c.swbga_definitions.iter().find(|d| d.id == e.swbga_id))
                .flat_map(|d| &d.pattern_bmp_keys)
                .filter_map(|key| c.bga_asset_by_bmp_key.get(key).copied()),
        )
        .collect();
    for asset in c.bga_assets.iter().filter(|a| used_bga.contains(&a.id)) {
        add(Resource::Bga, &asset.path)?;
    }
    for file in [&c.metadata.stage_file, &c.metadata.banner_file, &c.metadata.backbmp_file] {
        if !file.trim().is_empty() {
            add(Resource::Image, Path::new(file.trim()))?;
        }
    }
    let implicit_preview = c.metadata.preview_file.trim().is_empty();
    if !implicit_preview {
        add(Resource::Preview, Path::new(c.metadata.preview_file.trim()))?;
    }
    Ok(ChartUse {
        title: c.metadata.title,
        notes: c.total_notes,
        assets,
        implicit_preview,
        undefined,
        conditional: c.metadata.has_bms_random || c.metadata.conditional.is_some(),
    })
}

impl Reference {
    fn resolve(&self, root: &Path) -> Option<PathBuf> {
        let Self(kind, rel) = self;
        let path = match kind {
            Resource::Sound => bmz_chart::sound_asset::first_sound_asset_candidate(&root.join(rel)),
            Resource::Bga => bmz_chart::bga_asset::resolve_bga_asset_path(root, rel),
            Resource::Image => crate::chart_asset::resolve_chart_asset_path(
                &root.to_string_lossy(),
                &rel.to_string_lossy(),
            ),
            Resource::Preview => {
                crate::chart_asset::resolve_declared_preview_file(root, &rel.to_string_lossy())
            }
        }?;
        Some(path.strip_prefix(root).ok()?.to_owned())
    }
}

pub(crate) fn check_standalone(root: &Path, name: &Path, db: &LibraryDatabase) -> Result<u32> {
    let c = chart_use(root, name, &fingerprint(&root.join(name))?, db)?;
    if !c.conditional {
        for r in c.assets {
            ensure!(r.resolve(root).is_some(), "missing resource: {}", r.1.display());
        }
    }
    Ok(c.notes)
}
