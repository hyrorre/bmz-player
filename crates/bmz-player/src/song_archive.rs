//! Read-only song archives. Callers retain the archive locator; extracted paths are disposable.

mod cache;
mod formats;
mod safety;

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use cache::materialize_entry;
/// Where `materialize_entry` keeps entries under the cache directory. Everything in it can be
/// extracted again.
pub(crate) const ASSET_CACHE_DIR: &str = "song-archive-assets";
use formats::Backend;
use safety::{MeteredWriter, validate_entries};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveLimits {
    pub compressed_bytes: u64,
    pub extracted_bytes: u64,
    pub file_bytes: u64,
    pub chart_bytes: u64,
    pub header_bytes: u64,
    pub entries: usize,
    pub dictionary_bytes: u64,
    pub reader_workspace_bytes: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            compressed_bytes: 8 << 30,
            extracted_bytes: 16 << 30,
            file_bytes: 4 << 30,
            chart_bytes: 64 << 20,
            header_bytes: 64 << 20,
            entries: 100_000,
            dictionary_bytes: 256 << 20,
            reader_workspace_bytes: 512 << 20,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ArchiveControl {
    pub limits: ArchiveLimits,
    pub cancelled: Option<Arc<AtomicBool>>,
}

impl ArchiveControl {
    pub fn check(&self) -> Result<()> {
        ensure!(
            !self.cancelled.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)),
            "archive operation cancelled"
        );
        Ok(())
    }
}

/// A cheap invalidation token, used with the caller's container path, never as content identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchiveStamp {
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    /// Unix inode and status-change time; unlike mtime, ctime cannot be set back by tools.
    pub changed: Option<(u64, i64)>,
}

impl ArchiveStamp {
    /// Stable text form for persisting a stamp alongside the generation it was hashed at.
    pub fn token(&self) -> String {
        fn time(value: Option<SystemTime>) -> String {
            match value.map(|time| time.duration_since(SystemTime::UNIX_EPOCH)) {
                Some(Ok(after)) => after.as_nanos().to_string(),
                Some(Err(before)) => format!("-{}", before.duration().as_nanos()),
                None => "_".to_string(),
            }
        }
        let changed =
            self.changed.map_or("_".to_string(), |(inode, ctime)| format!("{inode}.{ctime}"));
        format!("v1:{}:{}:{}:{changed}", self.size, time(self.modified), time(self.created))
    }
}

pub fn metadata_stamp(path: &Path) -> Result<ArchiveStamp> {
    stamp(&std::fs::metadata(path)?)
}

fn stamp(metadata: &std::fs::Metadata) -> Result<ArchiveStamp> {
    ensure!(metadata.is_file(), "archive is not a regular file");
    Ok(ArchiveStamp {
        size: metadata.len(),
        modified: metadata.modified().ok(),
        created: metadata.created().ok(),
        changed: changed(metadata),
    })
}

#[cfg(unix)]
fn changed(metadata: &std::fs::Metadata) -> Option<(u64, i64)> {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.ino(), metadata.ctime().saturating_mul(1_000_000_000) + metadata.ctime_nsec()))
}

#[cfg(not(unix))]
fn changed(_: &std::fs::Metadata) -> Option<(u64, i64)> {
    None
}

/// A whole-archive hash remembered for the stamp it was computed at, so unchanged
/// archives are not re-read on every play, preview or process start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationRecord {
    pub path: PathBuf,
    pub stamp: String,
    pub generation: ArchiveGeneration,
}

/// The remembered generation for `path`, if its stamp still matches the file.
pub fn generation_record(path: &Path) -> Option<GenerationRecord> {
    let path = std::fs::canonicalize(path).ok()?;
    let stamp = metadata_stamp(&path).ok()?.token();
    let generation = cache::known_generation(&path, &stamp)?;
    Some(GenerationRecord { path, stamp, generation })
}

/// Seed a persisted record. A stale record is harmless: lookups require an equal stamp.
pub fn remember_generation(record: GenerationRecord) {
    cache::remember_generation(record.path, record.stamp, record.generation);
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArchiveGeneration {
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    pub name: String,
    pub size: u64,
    pub is_directory: bool,
}

impl ArchiveEntry {
    pub fn is_chart(&self) -> bool {
        !self.is_directory
            && !self
                .name
                .split('/')
                .any(|component| component == "__MACOSX" || component.starts_with("._"))
            && Path::new(&self.name).extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
                ["bms", "bme", "bml", "bmc", "pms", "bmson"]
                    .iter()
                    .any(|candidate| ext.eq_ignore_ascii_case(candidate))
            })
    }

    /// A `.txt` file, which marks its folder as having a song document.
    pub fn is_document(&self) -> bool {
        !self.is_directory
            && Path::new(&self.name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
    }
}

#[derive(Debug, Clone)]
pub struct ArchiveIndex {
    pub generation: ArchiveGeneration,
    pub entries: Vec<ArchiveEntry>,
    /// Reading one entry decodes the entries before it (tar.gz and solid RAR / 7z).
    /// ZIP, LZH and non-solid RAR read any entry directly.
    pub solid: bool,
}

/// What a library scan needs from an archive: its generation and its charts, without
/// the sounds, images and other members that the full [`ArchiveIndex`] lists.
#[derive(Debug)]
pub struct ChartListing {
    pub generation: ArchiveGeneration,
    /// The archive's modification time when its index was read.
    pub modified: Option<SystemTime>,
    pub charts: Vec<ListedChart>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ListedChart {
    pub name: String,
    pub size: u64,
    /// The chart's folder in the archive holds a `.txt` document.
    pub has_document: bool,
}

impl ChartListing {
    fn new(index: &ArchiveIndex, stamp: &ArchiveStamp) -> Self {
        let documents: std::collections::HashSet<_> = index
            .entries
            .iter()
            .filter(|entry| entry.is_document())
            .map(|entry| Path::new(&entry.name).parent())
            .collect();
        let charts = index
            .entries
            .iter()
            .filter(|entry| entry.is_chart())
            .map(|entry| ListedChart {
                name: entry.name.clone(),
                size: entry.size,
                has_document: documents.contains(&Path::new(&entry.name).parent()),
            })
            .collect();
        Self { generation: index.generation.clone(), modified: stamp.modified, charts }
    }
}

#[derive(Debug)]
pub struct ArchiveChart {
    pub bytes: Vec<u8>,
    pub generation: ArchiveGeneration,
}

/// The archive uses a format or feature this player never reads: encryption, split
/// volumes, self-extracting stubs, or unimplemented methods. Unlike a damaged or
/// changing archive, reading it again cannot succeed until the file itself changes.
#[derive(Debug)]
pub struct UnsupportedArchive(pub String);

impl std::fmt::Display for UnsupportedArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UnsupportedArchive {}

#[derive(Debug)]
pub(crate) struct EncryptedZip;

impl std::fmt::Display for EncryptedZip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("password-protected ZIP archives are unsupported")
    }
}

impl std::error::Error for EncryptedZip {}

pub(crate) fn unsupported(reason: impl Into<String>) -> anyhow::Error {
    UnsupportedArchive(reason.into()).into()
}

/// Whether `error` comes from [`UnsupportedArchive`] rather than an I/O, damage, or
/// resource-limit failure that may not repeat.
pub fn is_unsupported(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<UnsupportedArchive>() || cause.is::<EncryptedZip>())
}

pub fn is_archive(path: &Path) -> bool {
    bmz_song_resource::ArchiveFormat::from_path(path).is_some()
}

pub fn inspect(path: &Path, control: &ArchiveControl) -> Result<ArchiveIndex> {
    control.check()?;
    let path = std::fs::canonicalize(path)?;
    let current = metadata_stamp(&path)?;
    Ok(inspect_canonical(path, current, control, false)?.1)
}

/// Many visible rows may refer to one pack. Reuse its bounded index cache
/// without copying every entry name for each periodic source refresh.
pub(crate) fn inspect_shared(path: &Path, control: &ArchiveControl) -> Result<Arc<ArchiveIndex>> {
    control.check()?;
    let path = std::fs::canonicalize(path)?;
    let current = metadata_stamp(&path)?;
    if let Some(index) = cache::cached_shared_index(&path, &current, &control.limits) {
        return Ok(index);
    }
    let (stamp, index) = inspect_canonical(path.clone(), current, control, false)?;
    // inspect_canonical populated the cache unless this index alone exceeds it.
    Ok(cache::cached_shared_index(&path, &stamp, &control.limits)
        .unwrap_or_else(|| Arc::new(index)))
}

/// The index of a canonical `path` whose stamp is `current`, with the stamp it was read at.
fn inspect_canonical(
    path: PathBuf,
    current: ArchiveStamp,
    control: &ArchiveControl,
    chart_listing_only: bool,
) -> Result<(ArchiveStamp, ArchiveIndex)> {
    if let Some(index) = cache::cached_index(&path, &current, &control.limits) {
        return Ok((current, index));
    }
    let opened = Opened::open(&path, control, chart_listing_only)?;
    // An empty scan listing can represent a password-protected ZIP. Never reuse
    // that listing as the full index for playback or extraction.
    if !chart_listing_only || !opened.index.entries.is_empty() {
        cache::remember_index(
            path,
            opened.stamp.clone(),
            control.limits.clone(),
            opened.index.clone(),
        );
    }
    Ok((opened.stamp, opened.index))
}

/// The charts of an archive, for library scans. [`inspect`] keeps only a few full
/// indexes, but a listing is kept for every archive of a large library, by the same
/// path and metadata stamp, so a repeated scan opens only archives whose stamp changed.
pub fn chart_listing(path: &Path, control: &ArchiveControl) -> Result<Arc<ChartListing>> {
    control.check()?;
    let path = std::fs::canonicalize(path)?;
    let current = metadata_stamp(&path)?;
    if let Some(listing) = cache::cached_listing(&path, &current, &control.limits) {
        return Ok(listing);
    }
    let (stamp, index) = inspect_canonical(path.clone(), current, control, true)?;
    let listing = Arc::new(ChartListing::new(&index, &stamp));
    cache::remember_listing(path, stamp, control.limits.clone(), listing.clone());
    Ok(listing)
}

pub fn detect_format(path: &Path) -> Result<bmz_song_resource::ArchiveFormat> {
    let mut magic = [0; 8];
    let len = std::fs::File::open(path)?.read(&mut magic)?;
    bmz_song_resource::ArchiveFormat::from_signature(&magic[..len])
        .context("unsupported song archive signature")
}

/// Extract a private download staging directory using the same readers and checks as playback.
pub fn extract_to(path: &Path, destination: &Path, control: &ArchiveControl) -> Result<()> {
    let mut opened = Opened::new(path, control)?;
    ensure_directory(destination)?;
    for entry in &opened.index.entries {
        if entry.is_directory {
            ensure_directory(&destination.join(&entry.name))?;
        }
    }
    opened.extract(control, Selection::Pick(&|_| true), &mut |entry| {
        let path = destination.join(&entry.name);
        ensure_directory(path.parent().context("archive entry has no parent")?)?;
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
        Ok(Box::new(file))
    })?;
    opened.verify_unchanged(path, control)
}

fn ensure_directory(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "archive destination is not a regular directory"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            ensure_directory(path.parent().context("archive destination has no parent")?)?;
            std::fs::create_dir(path)?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub fn scan_charts(
    path: &Path,
    control: &ArchiveControl,
    mut on_chart: impl FnMut(&ArchiveEntry, &[u8]) -> Result<()>,
) -> Result<ArchiveIndex> {
    let mut opened = Opened::new(path, control)?;
    let pending = Arc::new(Mutex::new(None::<(ArchiveEntry, Vec<u8>)>));
    let flush = |pending: &Arc<Mutex<Option<(ArchiveEntry, Vec<u8>)>>>,
                 visitor: &mut dyn FnMut(&ArchiveEntry, &[u8]) -> Result<()>|
     -> Result<()> {
        if let Some((entry, bytes)) = pending.lock().unwrap().take() {
            visitor(&entry, &bytes)?;
        }
        Ok(())
    };
    opened.extract(control, Selection::Charts, &mut |entry| {
        flush(&pending, &mut on_chart)?;
        *pending.lock().unwrap() = Some((entry.clone(), Vec::new()));
        Ok(Box::new(ChartWriter(pending.clone())))
    })?;
    opened.verify_unchanged(path, control)?;
    flush(&pending, &mut on_chart)?;
    let path = std::fs::canonicalize(path)?;
    cache::remember_index(path, opened.stamp, control.limits.clone(), opened.index.clone());
    Ok(opened.index)
}

/// Reads the picked file entries into memory, decoding no more of the archive than needed:
/// unpicked members are skipped where the format allows and reading stops after the last pick.
pub fn read_entries(
    path: &Path,
    expected: Option<&ArchiveGeneration>,
    control: &ArchiveControl,
    pick: &dyn Fn(&ArchiveEntry) -> bool,
) -> Result<(ArchiveIndex, Vec<(String, Vec<u8>)>)> {
    read_entries_limited(path, expected, control, pick, None)
}

/// Bound both allocation and actual bytes emitted by the selected entry reader.
pub(crate) fn read_entries_limited(
    path: &Path,
    expected: Option<&ArchiveGeneration>,
    control: &ArchiveControl,
    pick: &dyn Fn(&ArchiveEntry) -> bool,
    max_entry_bytes: Option<usize>,
) -> Result<(ArchiveIndex, Vec<(String, Vec<u8>)>)> {
    let mut opened = Opened::new(path, control)?;
    if let Some(expected) = expected {
        ensure!(opened.index.generation == *expected, "song archive generation changed");
    }
    let collected = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
    opened.extract(control, Selection::Pick(pick), &mut |entry| {
        if let Some(limit) = max_entry_bytes {
            ensure!(entry.size <= limit as u64, "selected archive entry exceeds byte limit");
        }
        let capacity = entry.size.min(control.limits.chart_bytes) as usize;
        collected.lock().unwrap().push((entry.name.clone(), Vec::with_capacity(capacity)));
        Ok(Box::new(EntryWriter(collected.clone(), max_entry_bytes)))
    })?;
    opened.verify_unchanged(path, control)?;
    let canonical = std::fs::canonicalize(path)?;
    cache::remember_index(canonical, opened.stamp, control.limits.clone(), opened.index.clone());
    let entries = std::mem::take(&mut *collected.lock().unwrap());
    Ok((opened.index, entries))
}

/// Appends to the entry most recently opened by [`read_entries`].
struct EntryWriter(Arc<Mutex<Vec<(String, Vec<u8>)>>>, Option<usize>);
impl Write for EntryWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut entries = self.0.lock().unwrap();
        let (_, current) = entries.last_mut().expect("entry opened before writing");
        if self.1.is_some_and(|limit| current.len().saturating_add(bytes.len()) > limit) {
            return Err(std::io::Error::other("selected archive entry exceeds byte limit"));
        }
        current.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn read_chart(path: &Path, entry: &str, control: &ArchiveControl) -> Result<ArchiveChart> {
    let mut opened = Opened::new(path, control)?;
    let selected = opened
        .index
        .entries
        .iter()
        .find(|candidate| candidate.name == entry)
        .context("archive chart entry not found")?;
    ensure!(selected.is_chart(), "archive entry is not a chart");
    let pending = Arc::new(Mutex::new(Some((selected.clone(), Vec::new()))));
    opened.extract(control, Selection::One(entry), &mut |_| {
        Ok(Box::new(ChartWriter(pending.clone())))
    })?;
    opened.verify_unchanged(path, control)?;
    let (_, bytes) = pending.lock().unwrap().take().context("archive chart was not read")?;
    Ok(ArchiveChart { bytes, generation: opened.index.generation })
}

type PendingChart = Arc<Mutex<Option<(ArchiveEntry, Vec<u8>)>>>;
struct ChartWriter(PendingChart);
impl Write for ChartWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().as_mut().unwrap().1.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Selection<'a> {
    Charts,
    One(&'a str),
    Pick(&'a dyn Fn(&ArchiveEntry) -> bool),
}
impl Selection<'_> {
    fn includes(self, entry: &ArchiveEntry) -> bool {
        !entry.is_directory
            && match self {
                Self::Charts => entry.is_chart(),
                Self::One(name) => entry.name == name,
                Self::Pick(pick) => pick(entry),
            }
    }
}

pub(super) struct Opened {
    backend: Backend,
    index: ArchiveIndex,
    stamp: ArchiveStamp,
}

#[cfg(test)]
thread_local! {
    /// Archives opened on this thread, so a test can tell a cache hit from a re-read.
    static OPENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Entry data reads on this thread, excluding opens that only rebuild the index.
    static ENTRY_READ_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Opened {
    fn new(path: &Path, control: &ArchiveControl) -> Result<Self> {
        Self::open(path, control, false)
    }

    fn open(path: &Path, control: &ArchiveControl, chart_listing_only: bool) -> Result<Self> {
        control.check()?;
        #[cfg(test)]
        OPENED.set(OPENED.get() + 1);
        let canonical = std::fs::canonicalize(path)?;
        let mut file = CheckedFile { file: std::fs::File::open(path)?, control: control.clone() };
        let before = stamp(&file.file.metadata()?)?;
        ensure!(
            before.size <= control.limits.compressed_bytes,
            "archive compressed bytes exceed limit"
        );
        let token = before.token();
        let generation = match cache::known_generation(&canonical, &token) {
            Some(generation) => generation,
            None => {
                let generation = fingerprint(&mut file)?;
                file.seek(SeekFrom::Start(0))?;
                generation
            }
        };
        let (backend, entries) = Backend::open(file, control, chart_listing_only)?;
        validate_entries(&entries, &control.limits)?;
        ensure!(metadata_stamp(path)? == before, "archive changed while reading index");
        cache::remember_generation(canonical, token, generation.clone());
        let solid = backend.solid();
        Ok(Self { backend, index: ArchiveIndex { generation, entries, solid }, stamp: before })
    }

    fn extract(
        &mut self,
        control: &ArchiveControl,
        selected: Selection<'_>,
        open: &mut dyn FnMut(&ArchiveEntry) -> Result<Box<dyn Write>>,
    ) -> Result<()> {
        #[cfg(test)]
        ENTRY_READ_PASSES.set(ENTRY_READ_PASSES.get() + 1);
        let meters = Arc::new(Mutex::new(safety::Meters::default()));
        self.backend.extract(&self.index.entries, control, selected, &mut |entry| {
            let writer =
                if selected.includes(entry) { open(entry)? } else { Box::new(std::io::sink()) };
            Ok(Box::new(MeteredWriter::new(writer, entry, control.clone(), meters.clone())))
        })?;
        control.check()?;
        ensure!(meters.lock().unwrap().complete, "archive entry ended before declared size");
        Ok(())
    }

    fn verify_unchanged(&self, path: &Path, control: &ArchiveControl) -> Result<()> {
        control.check()?;
        ensure!(metadata_stamp(path)? == self.stamp, "archive changed during reading");
        Ok(())
    }
}

fn fingerprint(reader: &mut impl Read) -> Result<ArchiveGeneration> {
    let mut digest = Sha256::new();
    let mut bytes = [0; 64 * 1024];
    loop {
        let len = reader.read(&mut bytes)?;
        if len == 0 {
            break;
        }
        digest.update(&bytes[..len]);
    }
    Ok(ArchiveGeneration { fingerprint: format!("v1-{:x}", digest.finalize()) })
}

struct CheckedFile {
    file: std::fs::File,
    control: ArchiveControl,
}
impl Read for CheckedFile {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.control.check().map_err(std::io::Error::other)?;
        self.file.read(bytes)
    }
}
impl Seek for CheckedFile {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        self.control.check().map_err(std::io::Error::other)?;
        self.file.seek(from)
    }
}

#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;
