//! Stable song locations. Archive charts keep virtual `archive!/entry` paths and read their
//! assets from memory, so no extracted path ever identifies a song.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use bmz_chart::model::PlayableChart;

use crate::song_archive::{self, ArchiveControl};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChartLocator {
    File(PathBuf),
    Archive { container: PathBuf, entry: String },
}

impl ChartLocator {
    /// Accept archive!/entry and archive! directory roots. Entries may also name assets.
    pub fn parse(path: &Path) -> Result<Self> {
        let text = crate::paths::normalize_library_path(&path.to_string_lossy());
        for (index, _) in text.match_indices('!') {
            if !text[index + 1..].is_empty() && !text[index + 1..].starts_with('/') {
                continue;
            }
            if bmz_song_resource::archive_extension(&text[..index]).is_none() {
                continue;
            }
            let entry = text[index + 1..].strip_prefix('/').unwrap_or("");
            return Ok(Self::Archive {
                container: PathBuf::from(&text[..index]),
                entry: normalize_entry(entry)?,
            });
        }
        Ok(Self::File(PathBuf::from(text)))
    }

    pub fn canonicalize(&self) -> Result<Self> {
        let path = self
            .container_path()
            .canonicalize()
            .with_context(|| format!("resolve song source: {}", self.container_path().display()))?;
        let path = PathBuf::from(crate::paths::normalize_library_path(&path.to_string_lossy()));
        Ok(match self {
            Self::File(_) => Self::File(path),
            Self::Archive { entry, .. } => Self::Archive { container: path, entry: entry.clone() },
        })
    }

    pub fn to_path_buf(&self) -> PathBuf {
        match self {
            Self::File(path) => path.clone(),
            Self::Archive { container, entry } => {
                let container = crate::paths::normalize_library_path(&container.to_string_lossy());
                PathBuf::from(if entry.is_empty() {
                    format!("{container}!")
                } else {
                    format!("{container}!/{entry}")
                })
            }
        }
    }

    pub fn container_path(&self) -> &Path {
        match self {
            Self::File(path) => path,
            Self::Archive { container, .. } => container,
        }
    }

    pub fn is_archive(&self) -> bool {
        matches!(self, Self::Archive { .. })
    }

    pub fn readable(&self) -> bool {
        match self {
            Self::File(path) => path.is_file() && std::fs::File::open(path).is_ok(),
            Self::Archive { container, entry } => {
                song_archive::inspect(container, &ArchiveControl::default()).is_ok_and(|index| {
                    index
                        .entries
                        .iter()
                        .any(|candidate| !candidate.is_directory && candidate.name == *entry)
                })
            }
        }
    }

    pub fn read_bytes(&self) -> Result<Vec<u8>> {
        match self {
            Self::File(path) => {
                std::fs::read(path).with_context(|| format!("read chart: {}", path.display()))
            }
            Self::Archive { container, entry } => {
                Ok(song_archive::read_chart(container, entry, &ArchiveControl::default())?.bytes)
            }
        }
    }

    /// Opens the chart with a runtime virtual path bound to its resource set.
    /// The stable locator stays unchanged; nothing is extracted to disk.
    pub fn resolve(&self) -> Result<ResolvedChartSource> {
        self.resolve_with_archive_prefetch(true)
    }

    pub(crate) fn resolve_with_archive_prefetch(
        &self,
        prefetch_solid_assets: bool,
    ) -> Result<ResolvedChartSource> {
        match self {
            Self::File(path) => {
                Ok(ResolvedChartSource { locator: self.clone(), path: path.clone(), archive: None })
            }
            Self::Archive { container, entry } => {
                let opened = crate::archive_resources::open_chart_with_prefetch(
                    container,
                    entry,
                    &ArchiveControl::default(),
                    prefetch_solid_assets,
                )?;
                Ok(ResolvedChartSource {
                    locator: self.clone(),
                    path: opened.resources.path(entry),
                    archive: Some(opened),
                })
            }
        }
    }
}

pub struct ResolvedChartSource {
    pub locator: ChartLocator,
    /// The chart file, or a runtime virtual path pinned to its archive resource set.
    /// Persist `locator`, never this runtime path.
    pub path: PathBuf,
    archive: Option<crate::archive_resources::OpenedChart>,
}

impl std::fmt::Debug for ResolvedChartSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedChartSource")
            .field("locator", &self.locator)
            .field("path", &self.path)
            .field("resources", &self.resources())
            .finish()
    }
}

impl ResolvedChartSource {
    /// The in-memory archive entries behind the virtual paths. The play keeps this alive.
    pub fn resources(&self) -> Option<&std::sync::Arc<bmz_song_resource::SongResourceSet>> {
        self.archive.as_ref().map(|opened| &opened.resources)
    }

    /// Resolve relative to the chart's folder (or a folder locator itself), inside its
    /// archive for archive charts.
    pub fn resolve_asset(&self, relative: &str) -> Result<PathBuf> {
        if self.archive.is_some() {
            ensure!(
                !relative.contains(':')
                    && !relative.contains('\0')
                    && !relative.starts_with(['/', '\\']),
                "unsafe archive asset: {relative}"
            );
        }
        let folder = match (&self.locator, &self.archive) {
            (ChartLocator::Archive { entry, .. }, Some(opened)) => {
                !opened.resources.contains(entry)
            }
            _ => self.path.is_dir(),
        };
        let base =
            if folder { self.path.as_path() } else { self.path.parent().unwrap_or(Path::new("")) };
        let path = base.join(relative.replace('\\', "/"));
        self.validate_asset_path(&path)?;
        Ok(path)
    }

    /// Archive chart assets must stay inside their own archive.
    pub fn validate_asset_path(&self, path: &Path) -> Result<()> {
        let ChartLocator::Archive { container, .. } = &self.locator else {
            return Ok(());
        };
        match bmz_song_resource::SongPath::parse(path) {
            bmz_song_resource::SongPath::Archive { container: parsed, .. }
                if parsed == crate::paths::normalize_library_path(&container.to_string_lossy()) =>
            {
                Ok(())
            }
            _ => bail!("song asset escapes archive root: {}", path.display()),
        }
    }

    pub fn validate_chart_assets(&self, chart: &PlayableChart) -> Result<()> {
        if self.archive.is_none() {
            return Ok(());
        }
        for path in chart
            .sounds
            .iter()
            .map(|sound| &sound.path)
            .chain(chart.bga_assets.iter().map(|asset| &asset.path))
        {
            self.validate_asset_path(path)?;
        }
        for relative in [
            &chart.metadata.stage_file,
            &chart.metadata.backbmp_file,
            &chart.metadata.banner_file,
            &chart.metadata.preview_file,
        ] {
            if !relative.is_empty() {
                self.resolve_asset(relative)?;
            }
        }
        Ok(())
    }

    /// Reads the archive entries `chart` uses into memory. Files need nothing.
    pub fn load_chart_assets(&self, chart: &PlayableChart) -> Result<()> {
        match &self.archive {
            Some(opened) => crate::archive_resources::load_chart_assets(
                opened,
                &self.path,
                chart,
                &ArchiveControl::default(),
            ),
            None => Ok(()),
        }
    }
}

pub(crate) fn is_archive_file(path: &Path) -> bool {
    bmz_song_resource::ArchiveFormat::from_path(path).is_some()
}

pub(crate) fn archive_folder_has_document(index: &song_archive::ArchiveIndex, entry: &str) -> bool {
    let folder = Path::new(entry).parent();
    index
        .entries
        .iter()
        .any(|candidate| candidate.is_document() && Path::new(&candidate.name).parent() == folder)
}

pub(crate) struct ArchivePreviewFiles<'a> {
    files: std::collections::HashMap<String, &'a str>,
    first_in_folder: std::collections::HashMap<&'a Path, &'a std::ffi::OsStr>,
}

impl<'a> ArchivePreviewFiles<'a> {
    pub(crate) fn new(index: &'a song_archive::ArchiveIndex) -> Self {
        let mut files = std::collections::HashMap::new();
        let mut first_in_folder = std::collections::HashMap::new();
        for entry in index.entries.iter().filter(|entry| !entry.is_directory) {
            // Archive validation rejects case collisions before this index is built.
            files.insert(entry.name.to_lowercase(), entry.name.as_str());
            let path = Path::new(&entry.name);
            if let (Some(folder), Some(name)) = (path.parent(), path.file_name())
                && name
                    .as_encoded_bytes()
                    .get(..7)
                    .is_some_and(|s| s.eq_ignore_ascii_case(b"preview"))
                && path.extension().is_some_and(|ext| {
                    ["wav", "ogg", "mp3", "flac"]
                        .iter()
                        .any(|suffix| ext.eq_ignore_ascii_case(suffix))
                })
            {
                let first = first_in_folder.entry(folder).or_insert(name);
                *first = name.min(*first);
            }
        }
        Self { files, first_in_folder }
    }

    pub(crate) fn resolve(&self, entry: &str, preview: &str) -> String {
        let folder = Path::new(entry).parent().unwrap_or(Path::new(""));
        let find = |relative: &str| -> Option<String> {
            let relative = relative.replace('\\', "/");
            if relative.starts_with('/') || relative.contains(':') {
                return None;
            }
            let joined = folder.join(&relative);
            let name = normalize_entry(&joined.to_string_lossy()).ok()?;
            let actual = self.files.get(&name.to_lowercase())?;
            // Keep shared ../ paths relative to the chart.
            Some(
                Path::new(actual)
                    .strip_prefix(folder)
                    .ok()
                    .and_then(Path::to_str)
                    .unwrap_or(&relative)
                    .to_owned(),
            )
        };
        let preview = preview.trim();
        if !preview.is_empty() {
            if let Some(found) = find(preview) {
                return found;
            }
            for ext in crate::chart_asset::PREVIEW_AUDIO_EXTENSIONS {
                if let Some(found) = find(&Path::new(preview).with_extension(ext).to_string_lossy())
                {
                    return found;
                }
            }
        }
        self.first_in_folder
            .get(folder)
            .map_or_else(|| preview.to_owned(), |name| name.to_string_lossy().into_owned())
    }
}

pub(crate) fn normalize_entry(entry: &str) -> Result<String> {
    let entry = entry.replace('\\', "/");
    ensure!(
        !entry.starts_with('/') && !entry.contains(':') && !entry.contains('\0'),
        "unsafe archive entry: {entry}"
    );
    let mut components = Vec::new();
    for component in entry.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                ensure!(components.pop().is_some(), "archive entry escapes root: {entry}");
            }
            component => components.push(component),
        }
    }
    Ok(components.join("/"))
}

#[cfg(test)]
mod tests;
