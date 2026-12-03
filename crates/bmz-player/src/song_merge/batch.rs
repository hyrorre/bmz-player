use super::*;
use crate::config::app_config::PathEntry;
use crate::paths::AppPaths;
use crate::storage::migration::migrate_library_db;
use rayon::prelude::*;
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Returned when the caller stops a preview between source folders.
#[derive(Debug)]
pub(crate) struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

fn serialize_optional_path<S: serde::Serializer>(
    path: &Option<PathBuf>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match path {
        Some(path) => serializer.serialize_some(&display_path(path)),
        None => serializer.serialize_none(),
    }
}

#[derive(Serialize)]
pub(crate) struct Batch {
    #[serde(serialize_with = "serialize_path")]
    pub source_root: PathBuf,
    #[serde(serialize_with = "serialize_path")]
    pub destination_root: PathBuf,
    pub duplicates_only: bool,
    /// Tie-break folders, in order. Applying re-plans with the same list that was previewed.
    #[serde(serialize_with = "serialize_paths")]
    pub prefer_roots: Vec<PathBuf>,
    /// The record of every backup `apply` made, for restoring the whole batch later.
    #[serde(serialize_with = "serialize_optional_path")]
    pub manifest: Option<PathBuf>,
    /// Applying stopped because the record could not be updated.
    pub manifest_error: Option<String>,
    pub entries: Vec<Entry>,
    /// Destination inventories changed by this batch: (previewed, current).
    #[serde(skip)]
    targets: BTreeMap<PathBuf, (Fingerprint, Fingerprint)>,
}

#[derive(Serialize)]
pub(crate) struct Entry {
    #[serde(serialize_with = "serialize_path")]
    pub source: PathBuf,
    pub routes: Vec<Route>,
    pub held_charts: BTreeMap<PathBuf, String>,
    pub files_left: usize,
    pub duplicate_bytes: u64,
    pub status: Status,
    pub error: Option<String>,
    pub backup: Option<String>,
    #[serde(skip)]
    approval: Option<Approval>,
}

#[derive(Serialize)]
pub(crate) struct Route {
    #[serde(serialize_with = "serialize_path")]
    pub destination: PathBuf,
    pub charts: BTreeMap<PathBuf, PathBuf>,
    /// Source charts copied as new files. The others already exist with the same bytes.
    pub added: BTreeSet<PathBuf>,
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Ready,
    Blocked,
    Applied,
    Failed,
    Restored,
}

#[derive(Default, Serialize)]
pub(crate) struct Summary {
    pub sources: usize,
    pub ready: usize,
    pub blocked: usize,
    pub applied: usize,
    pub failed: usize,
    pub restored: usize,
    pub routed_charts: usize,
    pub held_charts: usize,
    pub duplicate_bytes: u64,
}

impl Batch {
    pub fn summary(&self) -> Summary {
        let mut result = Summary { sources: self.entries.len(), ..Default::default() };
        for row in &self.entries {
            match row.status {
                Status::Ready => result.ready += 1,
                Status::Blocked => result.blocked += 1,
                Status::Applied => result.applied += 1,
                Status::Failed => result.failed += 1,
                Status::Restored => result.restored += 1,
            }
            result.held_charts += row.held_charts.len();
            if matches!(row.status, Status::Ready | Status::Applied) {
                result.routed_charts += row.routes.iter().map(|r| r.charts.len()).sum::<usize>();
                result.duplicate_bytes += row.duplicate_bytes;
            }
        }
        result
    }
}

type Fingerprint = [u8; 32];

struct Approval {
    actions: Fingerprint,
    destinations: BTreeMap<PathBuf, Fingerprint>,
}

fn digest(value: &impl Serialize) -> Result<Fingerprint> {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, value)?;
    Ok(hash.finalize().into())
}

impl Approval {
    fn from_plan(plan: &MergePlan) -> Result<Self> {
        // A previous source can have added the very same bytes. In both cases the
        // approved file must end up at the same path with the same hash.
        let mut mappings = BTreeMap::new();
        let mut destinations = BTreeMap::new();
        for route in &plan.routes {
            let files: BTreeMap<_, _> = route.additions.iter().chain(&route.retained).collect();
            mappings.insert(&route.destination, files);
            destinations.insert(route.destination.clone(), digest(&route.before)?);
        }
        Ok(Self {
            actions: digest(&(
                &plan.source_files,
                mappings,
                plan.left_in_source.keys().collect::<Vec<_>>(),
            ))?,
            destinations,
        })
    }
}

fn scope(source: &Path, destination: &Path, roots: &[PathEntry]) -> Result<(PathBuf, PathBuf)> {
    let source = directory(source)?;
    let destination = directory(destination)?;
    for dir in [&source, &destination] {
        ensure!(
            candidates::within(dir, roots),
            "outside enabled song roots: {}",
            display_path(dir)
        );
        ensure!(!dir.components().any(|c| c.as_os_str() == BACKUPS), "backup directory");
    }
    let src = candidates::key(&source);
    let dst = candidates::key(&destination);
    ensure!(
        !src.starts_with(&dst) && !dst.starts_with(&src),
        "source and destination scopes overlap"
    );
    Ok((source, destination))
}

// Enumerate physical chart files. A normalized chart may be registered at multiple paths.
// Group by hash so a source with several possible destinations is planned exactly once.
fn sources(db: &LibraryDatabase, source: &Path, destination: &Path) -> Result<Vec<PathBuf>> {
    let src = candidates::key(source);
    let dst = candidates::key(destination);
    let mut query = db.conn().prepare(
        "SELECT f.sha256, f.path FROM chart_files f
         WHERE EXISTS (SELECT 1 FROM chart_file_links l JOIN charts c ON c.id = l.chart_id
                       WHERE l.chart_file_id = f.id AND c.total_notes > 0)
         ORDER BY f.sha256",
    )?;
    let mut rows = query.query([])?;
    let mut result = BTreeMap::new();
    let mut group = BTreeMap::new();
    let mut previous = String::new();
    let mut has_destination = false;
    while let Some(row) = rows.next()? {
        let hash: String = row.get(0)?;
        if hash != previous {
            if has_destination {
                result.append(&mut group);
            } else {
                group.clear();
            }
            previous = hash;
            has_destination = false;
        }
        let path = PathBuf::from(row.get::<_, String>(1)?);
        if !matches!(
            crate::chart_source::ChartLocator::parse(&path),
            Ok(crate::chart_source::ChartLocator::File(_))
        ) {
            continue;
        }
        let Some(parent) = path.parent() else { continue };
        let key = candidates::key(parent);
        if key.starts_with(&dst) {
            has_destination = true;
        }
        if key.starts_with(&src) {
            #[cfg(not(windows))]
            let key = parent.to_owned();
            group.insert(key, parent.to_owned());
        }
    }
    if has_destination {
        result.append(&mut group);
    }
    Ok(result.into_values().collect())
}

fn plan_source(
    path: &Path,
    batch: &Batch,
    db: &LibraryDatabase,
    roots: &[PathEntry],
) -> Result<MergePlan> {
    let source = directory(path)?;
    ensure!(source.starts_with(&batch.source_root), "source outside selected folder");
    candidates::eligible(&source, roots)?;
    plan_routes(
        &source,
        Routing::Batch {
            destination: &batch.destination_root,
            duplicates_only: batch.duplicates_only,
        },
        db,
        roots,
        &batch.prefer_roots,
    )
}

impl Entry {
    fn preview(source: PathBuf, result: Result<MergePlan>) -> Self {
        let mut row = Self {
            source,
            routes: vec![],
            held_charts: BTreeMap::new(),
            files_left: 0,
            duplicate_bytes: 0,
            status: Status::Blocked,
            error: None,
            backup: None,
            approval: None,
        };
        let result = result.and_then(|plan| {
            row.files_left = plan.left_in_source.len();
            row.held_charts = plan
                .left_in_source
                .iter()
                .filter(|(p, _)| is_chart(p))
                .map(|(p, r)| (p.clone(), r.clone()))
                .collect();
            if let Err(error) = plan.ready() {
                for route in &plan.routes {
                    for chart in route.charts.keys() {
                        row.held_charts.insert(chart.clone(), error.to_string());
                    }
                }
                row.files_left = plan.source_files.files.len();
                return Err(error);
            }
            let approval = Approval::from_plan(&plan)?;
            row.duplicate_bytes = plan.duplicate_bytes;
            for route in plan.routes {
                let added = route
                    .charts
                    .keys()
                    .filter(|p| !route.retained.contains_key(*p))
                    .cloned()
                    .collect();
                let charts = route
                    .charts
                    .into_keys()
                    .map(|p| {
                        let to = route
                            .retained
                            .get(&p)
                            .or_else(|| route.additions.get(&p))
                            .context("missing chart mapping")?;
                        Ok((p, to.clone()))
                    })
                    .collect::<Result<_>>()?;
                row.routes.push(Route { destination: route.destination, charts, added });
            }
            row.approval = Some(approval);
            Ok(())
        });
        match result {
            Ok(()) => row.status = Status::Ready,
            Err(e) => row.error = Some(format!("{e:#}")),
        }
        row
    }
}

pub(crate) fn preview(
    paths: &AppPaths,
    roots: &[PathEntry],
    src: &Path,
    dst: &Path,
    duplicates_only: bool,
    prefer_roots: &[PathBuf],
    progress: impl Fn(usize, usize) + Sync,
    cancel: &AtomicBool,
) -> Result<Batch> {
    for path in prefer_roots {
        crate::config::app_config::validate_preferred_root(path)?;
    }
    let (source_root, destination_root) = scope(src, dst, roots)?;
    let db = LibraryDatabase::open_read_only(&paths.library_db)?;
    let sources = sources(&db, &source_root, &destination_root)?;
    let mut batch = Batch {
        source_root,
        destination_root,
        duplicates_only,
        prefer_roots: prefer_roots.to_owned(),
        manifest: None,
        manifest_error: None,
        entries: vec![],
        targets: BTreeMap::new(),
    };
    let count = sources.len();
    progress(0, count);
    if count == 0 {
        return Ok(batch);
    }
    let done = AtomicUsize::new(0);
    let workers = rayon::ThreadPoolBuilder::new().num_threads(count.min(4)).build()?;
    batch.entries = workers.install(|| {
        sources
            .into_par_iter()
            .map_init(
                || LibraryDatabase::open_read_only(&paths.library_db),
                |db, source| {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Cancelled.into());
                    }
                    let db = db.as_ref().map_err(|e| anyhow::anyhow!("{e:#}"))?;
                    let plan = plan_source(&source, &batch, db, roots);
                    let entry = Entry::preview(source, plan);
                    progress(done.fetch_add(1, Ordering::Relaxed) + 1, count);
                    Ok(entry)
                },
            )
            .collect::<Result<_>>()
    })?;
    Ok(batch)
}

// Revalidate one approved source against the current files. Only accept target inventory
// changes made and verified earlier by this batch; outside edits need a new preview.
fn verify(
    db: &LibraryDatabase,
    roots: &[PathEntry],
    batch: &Batch,
    source: &Path,
    approved: &Approval,
) -> Result<(MergePlan, Vec<(PathBuf, Fingerprint)>)> {
    let plan = plan_source(source, batch, db, roots)?;
    plan.ready()?;
    let fresh = Approval::from_plan(&plan)?;
    ensure!(fresh.actions == approved.actions, "source or routing changed since preview");
    for (target, baseline) in &approved.destinations {
        let expected = batch
            .targets
            .get(target)
            .filter(|(original, _)| original == baseline)
            .map_or(baseline, |(_, current)| current);
        ensure!(
            fresh.destinations.get(target) == Some(expected),
            "destination changed since preview: {}",
            display_path(target)
        );
    }
    let mut changes = Vec::new();
    for route in &plan.routes {
        if route.additions.is_empty() {
            continue;
        }
        let mut after =
            Inventory { files: route.before.files.clone(), dirs: route.before.dirs.clone() };
        for (from, to) in &route.additions {
            after.files.insert(to.clone(), plan.source_files.files[from].clone());
            after.dirs.extend(
                to.ancestors().skip(1).filter(|p| !p.as_os_str().is_empty()).map(Path::to_owned),
            );
        }
        changes.push((route.destination.clone(), digest(&after)?));
    }
    Ok((plan, changes))
}

// Each source has its own recoverable backup, listed in the batch record as soon as it
// exists. Stopping leaves the remaining approvals, so applying again resumes the batch.
pub(crate) fn apply(
    paths: &AppPaths,
    roots: &[PathEntry],
    batch: &mut Batch,
    progress: impl Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<()> {
    scope(&batch.source_root, &batch.destination_root, roots)?;
    if batch.entries.iter().all(|entry| entry.approval.is_none()) {
        return Ok(());
    }
    let _lock = operations::lock(&paths.library_db)?;
    migrate_library_db(&paths.library_db)?;
    let mut db = LibraryDatabase::open(&paths.library_db)?;
    let (record, mut manifest) = match &batch.manifest {
        Some(path) => (path.clone(), load_manifest(path)?),
        None => create_manifest(paths, batch)?,
    };
    batch.manifest = Some(record.clone());
    batch.manifest_error = None;
    let count = batch.entries.len();
    for i in 0..count {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some(approved) = batch.entries[i].approval.take() else {
            progress(i + 1, count);
            continue;
        };
        let source = batch.entries[i].source.clone();
        let result = match verify(&db, roots, batch, &source, &approved) {
            Err(error) => Err((None, error)),
            Ok((plan, changes)) => {
                let outcome = operations::apply_verified(&mut db, roots, &plan);
                if outcome.as_ref().map_or_else(|failure| failure.published, |_| true) {
                    for (dir, after) in changes {
                        batch.targets.insert(dir.clone(), (approved.destinations[&dir], after));
                    }
                }
                outcome
                    .map(|backup| (backup, plan.duplicate_bytes))
                    .map_err(|failure| (failure.backup, failure.error))
            }
        };
        let entry = &mut batch.entries[i];
        let kept = match result {
            Ok((backup, bytes)) => {
                entry.status = Status::Applied;
                entry.duplicate_bytes = bytes;
                Some((backup, false))
            }
            Err((backup, error)) => {
                entry.status = Status::Failed;
                entry.error = Some(format!("{error:#}"));
                backup.map(|backup| (backup, true))
            }
        };
        if let Some((backup, failed)) = kept {
            entry.backup = Some(display_path(&backup));
            manifest.entries.push(ManifestEntry {
                source: display_path(&entry.source),
                backup: display_path(&backup),
                failed,
                restored: false,
                deleted: false,
                dismissed: false,
            });
            if let Err(error) = write_manifest(&record, &manifest) {
                batch.manifest_error = Some(format!("{error:#}"));
                progress(i + 1, count);
                break;
            }
        }
        progress(i + 1, count);
    }
    if manifest.entries.is_empty() {
        let _ = fs::remove_file(&record);
        batch.manifest = None;
    }
    Ok(())
}

/// The backups of one applied batch, kept under the app data folder.
#[derive(Serialize, Deserialize)]
pub(crate) struct Manifest {
    /// Unix seconds when applying started.
    pub created: i64,
    pub source_root: String,
    pub destination_root: String,
    pub entries: Vec<ManifestEntry>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ManifestEntry {
    pub source: String,
    pub backup: String,
    /// The merge stopped after the source was partly or fully retired.
    #[serde(default)]
    pub failed: bool,
    #[serde(default)]
    pub restored: bool,
    /// The backup was deleted on purpose, so it can no longer be restored.
    #[serde(default)]
    pub deleted: bool,
    /// The user dismissed a missing backup whose restore status could not be established.
    #[serde(default)]
    pub dismissed: bool,
}

impl ManifestEntry {
    pub(super) fn pending(&self) -> bool {
        !self.restored && !self.deleted && !self.dismissed
    }
}

impl Manifest {
    pub fn pending(&self) -> usize {
        self.entries.iter().filter(|entry| entry.pending()).count()
    }
}

fn manifest_dir(paths: &AppPaths) -> PathBuf {
    paths.data_dir.join("merge-batches")
}

fn create_manifest(paths: &AppPaths, batch: &Batch) -> Result<(PathBuf, Manifest)> {
    let dir = manifest_dir(paths);
    fs::create_dir_all(&dir)?;
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let manifest = Manifest {
        created,
        source_root: display_path(&batch.source_root),
        destination_root: display_path(&batch.destination_root),
        entries: vec![],
    };
    loop {
        let file = stage_manifest(&dir, &manifest)?;
        let path = file.path().with_extension("json");
        match file.persist_noclobber(&path) {
            Ok(_) => return Ok((path, manifest)),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
}

fn stage_manifest(dir: &Path, manifest: &Manifest) -> Result<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new()
        .prefix(&format!("batch-{}-", manifest.created))
        .suffix(".tmp")
        .tempfile_in(dir)?;
    serde_json::to_writer_pretty(&mut file, manifest)?;
    file.as_file().sync_all()?;
    Ok(file)
}

pub(super) fn write_manifest(path: &Path, manifest: &Manifest) -> Result<()> {
    let dir = path.parent().context("missing merge record folder")?;
    stage_manifest(dir, manifest)?.persist(path)?;
    Ok(())
}

pub(crate) fn load_manifest(path: &Path) -> Result<Manifest> {
    serde_json::from_slice(&fs::read(path)?)
        .with_context(|| format!("invalid merge record: {}", display_path(path)))
}

fn readable_manifest(path: &Path) -> Option<Manifest> {
    load_manifest(path)
        .inspect_err(|error| tracing::warn!(path = %display_path(path), %error, "ignoring unreadable song merge record"))
        .ok()
}

#[derive(Clone, Copy)]
pub(super) enum BackupOutcome {
    Restored,
    Deleted,
}

/// Update batch history under the same library lock as the filesystem operation.
pub(super) fn record_backup_outcome(
    paths: &AppPaths,
    slots: &[PathBuf],
    outcome: BackupOutcome,
) -> Result<()> {
    let slots: BTreeSet<PathBuf> = slots.iter().map(|slot| candidates::key(slot)).collect();
    let entries = match fs::read_dir(manifest_dir(paths)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let Some(mut manifest) = readable_manifest(&path) else { continue };
        let mut changed = false;
        for entry in &mut manifest.entries {
            let needs_update = match outcome {
                BackupOutcome::Deleted => !entry.deleted,
                BackupOutcome::Restored => entry.pending(),
            };
            if needs_update
                && Path::new(&entry.backup)
                    .parent()
                    .is_some_and(|slot| slots.contains(&candidates::key(slot)))
            {
                match outcome {
                    BackupOutcome::Deleted => entry.deleted = true,
                    BackupOutcome::Restored => entry.restored = true,
                }
                changed = true;
            }
        }
        if changed {
            write_manifest(&path, &manifest)?;
        }
    }
    Ok(())
}

/// Batch records that still have backups to restore, newest first.
pub(crate) fn history(paths: &AppPaths) -> Result<Vec<(PathBuf, Manifest)>> {
    let entries = match fs::read_dir(manifest_dir(paths)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut result = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        if let Some(manifest) = readable_manifest(&path)
            && manifest.pending() > 0
        {
            result.push((path, manifest));
        }
    }
    result.sort_by(|a, b| b.1.created.cmp(&a.1.created).then_with(|| b.0.cmp(&a.0)));
    Ok(result)
}

#[derive(Serialize)]
pub(crate) struct RestoreReport {
    #[serde(serialize_with = "serialize_path")]
    pub manifest: PathBuf,
    /// Backups restored (or, without `apply`, ready to restore).
    pub restored: Vec<String>,
    pub failed: Vec<RestoreFailure>,
    /// Backups still listed as not restored.
    pub remaining: usize,
}

#[derive(Serialize)]
pub(crate) struct RestoreFailure {
    pub source: String,
    pub backup: String,
    pub error: String,
}

/// Restore the batch's backups in reverse order, or only `only`. Restored entries are
/// marked in the record one by one, so stopping or a failure keeps the rest restorable.
pub(crate) fn restore(
    paths: &AppPaths,
    roots: &[PathEntry],
    record: &Path,
    only: Option<&str>,
    apply: bool,
    progress: impl Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<RestoreReport> {
    let _lock = apply.then(|| operations::lock(&paths.library_db)).transpose()?;
    let mut manifest = load_manifest(record)?;
    let order: Vec<usize> = (0..manifest.entries.len())
        .rev()
        .filter(|&i| {
            let entry = &manifest.entries[i];
            entry.pending() && only.is_none_or(|backup| entry.backup == backup)
        })
        .collect();
    // A completed single restore is recorded under the same lock.
    let already_restored = only.filter(|backup| {
        manifest.entries.iter().any(|entry| entry.backup == *backup && entry.restored)
    });
    ensure!(
        only.is_none() || !order.is_empty() || already_restored.is_some(),
        "backup is not pending in this merge record"
    );
    let mut report = RestoreReport {
        manifest: record.to_owned(),
        restored: already_restored.map(str::to_owned).into_iter().collect(),
        failed: vec![],
        remaining: 0,
    };
    progress(0, order.len());
    for (done, &i) in order.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let (source, backup) =
            (manifest.entries[i].source.clone(), manifest.entries[i].backup.clone());
        let result = operations::restore_locked(paths, roots, Path::new(&backup), apply);
        match result.map(drop) {
            Ok(()) => {
                if apply {
                    manifest.entries[i].restored = true;
                    write_manifest(record, &manifest)?;
                }
                report.restored.push(backup);
            }
            Err(error) => {
                report.failed.push(RestoreFailure { source, backup, error: format!("{error:#}") })
            }
        }
        progress(done + 1, order.len());
    }
    report.remaining = manifest.pending();
    Ok(report)
}
