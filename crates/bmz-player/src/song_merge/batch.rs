use super::*;
use crate::config::app_config::PathEntry;
use crate::paths::AppPaths;
use crate::storage::migration::migrate_library_db;
use rayon::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Serialize)]
pub(crate) struct Batch {
    #[serde(serialize_with = "serialize_path")]
    pub source_root: PathBuf,
    #[serde(serialize_with = "serialize_path")]
    pub destination_root: PathBuf,
    pub duplicates_only: bool,
    pub entries: Vec<Entry>,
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
                Status::Restored => {}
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
        &[],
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
                row.routes.push(Route { destination: route.destination, charts });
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
    progress: impl Fn(usize, usize) + Sync,
) -> Result<Batch> {
    let (source_root, destination_root) = scope(src, dst, roots)?;
    let db = LibraryDatabase::open_read_only(&paths.library_db)?;
    let sources = sources(&db, &source_root, &destination_root)?;
    let mut batch = Batch { source_root, destination_root, duplicates_only, entries: vec![] };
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

// Each source has its own recoverable backup. Only accept target inventory changes
// made and verified earlier in this run; outside edits need a new preview.
pub(crate) fn apply(
    paths: &AppPaths,
    roots: &[PathEntry],
    mut batch: Batch,
    progress: impl Fn(usize, usize),
) -> Result<Batch> {
    scope(&batch.source_root, &batch.destination_root, roots)?;
    if batch.entries.iter().all(|entry| entry.approval.is_none()) {
        return Ok(batch);
    }
    let _lock = operations::lock(&paths.library_db)?;
    migrate_library_db(&paths.library_db)?;
    let mut db = LibraryDatabase::open(&paths.library_db)?;
    let mut updated = BTreeMap::<PathBuf, (Fingerprint, Fingerprint)>::new();
    let count = batch.entries.len();
    for i in 0..count {
        if let Some(approved) = batch.entries[i].approval.take() {
            let result = (|| -> Result<(PathBuf, u64)> {
                let plan = plan_source(&batch.entries[i].source, &batch, &db, roots)?;
                plan.ready()?;
                let fresh = Approval::from_plan(&plan)?;
                ensure!(
                    fresh.actions == approved.actions,
                    "source or routing changed since preview"
                );
                for (target, baseline) in &approved.destinations {
                    let expected = updated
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
                    let mut after = Inventory {
                        files: route.before.files.clone(),
                        dirs: route.before.dirs.clone(),
                    };
                    for (from, to) in &route.additions {
                        after.files.insert(to.clone(), plan.source_files.files[from].clone());
                        after.dirs.extend(
                            to.ancestors()
                                .skip(1)
                                .filter(|p| !p.as_os_str().is_empty())
                                .map(Path::to_owned),
                        );
                    }
                    changes.push((route.destination.clone(), digest(&after)?));
                }
                let backup = operations::apply_verified(&mut db, roots, &plan)?;
                for (dir, after) in changes {
                    let baseline = approved.destinations[&dir];
                    updated.insert(dir, (baseline, after));
                }
                Ok((backup, plan.duplicate_bytes))
            })();
            let entry = &mut batch.entries[i];
            match result {
                Ok((backup, bytes)) => {
                    entry.status = Status::Applied;
                    entry.backup = Some(display_path(&backup));
                    entry.duplicate_bytes = bytes;
                }
                Err(error) => {
                    entry.status = Status::Failed;
                    entry.error = Some(format!("{error:#}"));
                }
            }
        }
        progress(i + 1, count);
    }
    Ok(batch)
}
