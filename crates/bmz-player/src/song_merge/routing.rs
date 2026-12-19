use super::*;
use crate::config::app_config::PathEntry;

fn key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").nfc().collect::<String>().to_lowercase()
}

fn family(title: &str) -> String {
    let normalized = title.nfkc().collect::<String>().to_lowercase();
    let head = normalized.split(['[', '【']).next().unwrap_or("").trim();
    let head = head.trim_matches(|c: char| !c.is_alphanumeric()).trim();
    if head.is_empty() { normalized.trim().to_owned() } else { head.to_owned() }
}

// A remix or edit can reuse the original samples without being the same recording.
// Keep the version wording, including when it is inside a difficulty-style bracket.
fn recording(title: &str) -> Option<String> {
    fn marked(s: &str) -> bool {
        s.split(|c: char| !c.is_alphanumeric()).any(|word| {
            matches!(word, "remix" | "mix" | "edit" | "rework" | "remake" | "arrange" | "rearrange")
                || word
                    .strip_suffix("mix")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        }) || s.contains("リミックス")
            || s.contains("アレンジ")
    }
    let title = title.nfkc().collect::<String>().to_lowercase();
    if !marked(&title) {
        return None;
    }
    let end = title
        .char_indices()
        .find(|(i, ch)| matches!(ch, '[' | '【' | '(') && marked(&title[..*i]))
        .map_or(title.len(), |(i, _)| i);
    Some(title[..end].trim().to_owned())
}

fn variant(base: &str, title: &str) -> bool {
    if title == base {
        return true;
    }
    let Some(suffix) = title.strip_prefix(base) else { return false };
    if suffix.starts_with(['(', '†', '◆']) {
        return true;
    }
    if !suffix.starts_with(' ') {
        return false;
    }
    let suffix = suffix.trim_start();
    suffix.starts_with(['-', '(', '~', '◆'])
        || [
            "dp", "sp", "ln", "sc", "mx", "shd", "for", "hyper", "normal", "another", "hard",
            "easy", "beginner", "insane", "ex", "5k", "7k", "9k", "10k", "14k", "24k", "48k",
        ]
        .iter()
        .any(|label| {
            suffix
                .strip_prefix(label)
                .is_some_and(|s| s.is_empty() || s.starts_with([' ', '_', '+', '-']))
        })
}

fn related(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (variant(a, b) || variant(b, a))
}
struct Folder {
    resolver: bmz_song_resource::FileResolver,
    root: PathBuf,
    files: Inventory,
    charts: BTreeMap<PathBuf, Result<ChartUse, String>>,
    names: HashMap<String, PathBuf>,
    resolved: BTreeMap<Reference, Option<PathBuf>>,
    sounds: BTreeMap<String, HashSet<PathBuf>>,
    referenced_stems: HashSet<String>,
    unknown: bool,
    implicit: bool,
    fallback_preview: Option<PathBuf>,
    song_family: Option<String>,
    recordings: BTreeSet<Option<String>>,
}

impl Folder {
    fn read(root: PathBuf, db: &LibraryDatabase, allow_nested: bool) -> Result<Self> {
        let files = Inventory::read_song(&root, allow_nested)?;
        let nested = allow_nested && files.has_nested_charts();
        let mut names = HashMap::new();
        for path in files.files.keys().chain(&files.dirs) {
            ensure!(
                names.insert(key(path), path.clone()).is_none(),
                "case collision: {}",
                path.display()
            );
        }
        let fallback_preview = crate::chart_asset::find_preview_prefix_audio_file(&root, "preview")
            .and_then(|p| p.strip_prefix(&root).ok().map(Path::to_owned));
        let mut this = Self {
            resolver: Default::default(),
            root,
            files,
            names,
            charts: BTreeMap::new(),
            resolved: BTreeMap::new(),
            sounds: BTreeMap::new(),
            referenced_stems: HashSet::new(),
            unknown: nested,
            implicit: false,
            fallback_preview,
            song_family: None,
            recordings: BTreeSet::new(),
        };
        let paths: Vec<_> = this
            .files
            .files
            .keys()
            .filter(|p| is_chart(p) && p.components().count() == 1)
            .cloned()
            .collect();
        for path in paths {
            let mut chart = chart_use(&this.root, &path, &this.files.files[&path], db)
                .map_err(|e| format!("{e:#}"));
            if let Ok(c) = &mut chart {
                // A missing declared preview also activates the player's prefix fallback.
                if let Some(r) = c.assets.iter().find(|r| r.0 == Resource::Preview) {
                    c.implicit_preview = this.resolve(r).is_none();
                }
                this.implicit |= c.implicit_preview;
                this.unknown |= c.conditional;
                let family = family(&c.title);
                if c.notes > 0 {
                    this.recordings.insert(recording(&c.title));
                }
                for r in &c.assets {
                    this.referenced_stems.insert(key(&r.1.with_extension("")));
                    if let Some(found) = this.resolve(r)
                        && r.0 == Resource::Sound
                        && c.notes > 0
                        && !c.conditional
                    {
                        this.sounds.entry(family.clone()).or_default().insert(found);
                    }
                }
            } else {
                this.unknown = true;
            }
            this.charts.insert(path, chart);
        }
        let titles = this
            .charts
            .values()
            .flatten()
            .filter(|c| c.notes > 0)
            .map(|c| family(&c.title))
            .collect::<BTreeSet<_>>();
        this.song_family = titles
            .iter()
            .min_by_key(|s| s.len())
            .filter(|base| !base.is_empty() && titles.iter().all(|t| variant(base, t)))
            .cloned();
        Ok(this)
    }

    fn resolve(&mut self, r: &Reference) -> Option<PathBuf> {
        self.resolved
            .entry(r.clone())
            .or_insert_with(|| {
                let path = r.resolve(&self.root, &self.resolver)?;
                if self.files.files.contains_key(&path) {
                    return Some(path);
                }
                // A case-insensitive volume may have accepted the declared
                // spelling directly. Use the inventory's actual spelling.
                if let Some(real) = self.names.get(&key(&path))
                    && self.files.files.contains_key(real)
                {
                    return Some(real.clone());
                }
                None
            })
            .clone()
    }
}

struct Target {
    folder: Folder,
    route: FolderRoute,
    // Names include unpublished additions so two charts cannot reserve the same name.
    pending: BTreeMap<PathBuf, FileInfo>,
    hashes: HashMap<([u8; 32], bmz_chart::model::ChartSourceFormat), PathBuf>,
}

impl Target {
    fn new(folder: Folder) -> Self {
        let hashes = folder
            .charts
            .keys()
            .map(|p| {
                (
                    (folder.files.files[p].sha256, bmz_chart::import::chart_source_format(p)),
                    p.clone(),
                )
            })
            .collect();
        let route = FolderRoute { destination: folder.root.clone(), ..Default::default() };
        Self { folder, route, pending: BTreeMap::new(), hashes }
    }

    fn reserve(&mut self, path: &Path, to: PathBuf, info: &FileInfo) {
        let exists = self.folder.files.files.contains_key(&to) || self.pending.contains_key(&to);
        if exists {
            self.route.retained.insert(path.to_owned(), to);
        } else {
            self.folder.names.insert(key(&to), to.clone());
            self.pending.insert(to.clone(), info.clone());
            self.route.additions.insert(path.to_owned(), to);
        }
    }

    fn available(&self, path: &Path) -> Result<()> {
        if let Some(other) = self.folder.names.get(&key(path)) {
            ensure!(
                other == path && !self.folder.files.dirs.contains(path),
                "case or directory collision: {}",
                path.display()
            );
        }
        for parent in path.ancestors().skip(1) {
            if let Some(other) = self.folder.names.get(&key(parent)) {
                ensure!(
                    other == parent && self.folder.files.dirs.contains(other),
                    "directory collision: {}",
                    parent.display()
                );
            }
        }
        Ok(())
    }

    fn assign(
        &mut self,
        path: &Path,
        info: &FileInfo,
        src: &Inventory,
        files: &BTreeSet<PathBuf>,
        reason: &str,
    ) -> Result<()> {
        let chart_key = (info.sha256, bmz_chart::import::chart_source_format(path));
        let mut to = path.to_owned();
        if let Some(existing) = self.hashes.get(&chart_key) {
            to = existing.clone();
        } else if self
            .folder
            .files
            .files
            .get(path)
            .or(self.pending.get(path))
            .is_some_and(|f| f != info)
        {
            let stem = path.file_stem().context("missing chart name")?.to_string_lossy();
            let ext = path.extension().context("missing chart extension")?.to_string_lossy();
            let hash = crate::storage::common::hash_to_hex(&info.sha256);
            to = path.with_file_name(format!("{stem}-{}.{ext}", &hash[..12]));
        }
        self.available(&to)?;
        ensure!(
            self.folder.files.files.get(&to).or(self.pending.get(&to)).is_none_or(|x| x == info),
            "rename collision: {}",
            to.display()
        );
        for asset in files {
            self.available(asset)?;
            ensure!(
                self.folder
                    .files
                    .files
                    .get(asset)
                    .or(self.pending.get(asset))
                    .is_none_or(|f| f == &src.files[asset]),
                "different contents: {}",
                asset.display()
            );
        }
        for asset in files {
            if !self.route.retained.contains_key(asset) && !self.route.additions.contains_key(asset)
            {
                self.reserve(asset, asset.clone(), &src.files[asset]);
            }
        }
        self.hashes.insert(chart_key, to.clone());
        self.reserve(path, to, info);
        self.route.charts.insert(path.to_owned(), reason.to_owned());
        Ok(())
    }
}

// Select decodes the explicit preview to interleaved f32 before playback. Use exactly that
// representation and keep the original file on each side when only the encoding differs.
fn preview_pcm(path: &Path) -> Option<[u8; 32]> {
    use bmz_audio::{ffmpeg_loader::FfmpegSampleLoader, loader::SampleLoader};
    use std::io::Read;
    let mut header = [0; 12];
    fs::File::open(path).ok()?.read_exact(&mut header).ok()?;
    let ext = path.extension()?.to_str()?;
    if !(ext.eq_ignore_ascii_case("flac") && &header[..4] == b"fLaC"
        || ext.eq_ignore_ascii_case("wav") && &header[..4] == b"RIFF" && &header[8..] == b"WAVE")
    {
        return None;
    }
    let sample = FfmpegSampleLoader::default().load(path).ok()?;
    if sample.frames.is_empty() || !sample.frames.iter().any(|v| *v != 0.0) {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(sample.channels.to_le_bytes());
    hash.update(sample.sample_rate.to_le_bytes());
    let mut bytes = [[0; 4]; 1024];
    for chunk in sample.frames.chunks(bytes.len()) {
        for (dest, frame) in bytes.iter_mut().zip(chunk) {
            *dest = frame.to_le_bytes();
        }
        hash.update(bytes[..chunk.len()].as_flattened());
    }
    Some(hash.finalize().into())
}

struct Match {
    rank: u8,
    files: BTreeSet<PathBuf>,
    reason: &'static str,
    missing_visuals: BTreeSet<PathBuf>,
    missing_resources: BTreeSet<PathBuf>,
    keep_preview: Option<PathBuf>,
}

// Only retire an existing copy. This path must never publish a chart or asset in a mixed folder.
fn existing_copy(
    c: &ChartUse,
    src: &Folder,
    dst: &mut Folder,
    identical_tree: bool,
    preview_cache: &mut HashMap<PathBuf, Option<[u8; 32]>>,
) -> Result<Match> {
    ensure!(!c.conditional, "conditional chart");
    ensure!(c.notes > 0, "no playable notes");
    if c.implicit_preview
        && src.fallback_preview.as_ref().and_then(|p| src.files.files.get(p))
            != dst.fallback_preview.as_ref().and_then(|p| dst.files.files.get(p))
    {
        bail!("different effective preview");
    }
    let mut preview_pair = None;
    let mut missing_resources = BTreeSet::new();
    let mut files = BTreeSet::new();
    let mut missing_visuals = BTreeSet::new();
    for r in &c.assets {
        let a = src.resolved.get(r).context("unresolved source inventory")?.as_ref();
        match (a, dst.resolve(r)) {
            (Some(a), Some(b))
                if a == &b && !is_chart(a) && src.files.files[a] == dst.files.files[&b] =>
            {
                files.insert(a.clone());
            }
            (Some(a), Some(b))
                if r.0 == Resource::Preview
                    && a.with_extension("") == b.with_extension("")
                    && matches!(
                        (key(a).rsplit('.').next(), key(&b).rsplit('.').next()),
                        (Some("wav"), Some("flac")) | (Some("flac"), Some("wav"))
                    ) =>
            {
                preview_pair = Some((a.clone(), b));
            }
            (None, None) if matches!(r.0, Resource::Image | Resource::Bga) => {
                missing_visuals.insert(r.1.clone());
            }
            (None, None) if identical_tree => {
                missing_resources.insert(r.1.clone());
            }
            (None, None) => bail!("missing resource: {}", r.1.display()),
            (Some(_), None) | (None, Some(_)) => {
                bail!("resource available on one side only: {}", r.1.display())
            }
            _ => bail!("different resolved resource: {}", r.1.display()),
        }
    }
    let mut keep_preview = None;
    if let Some((a, b)) = preview_pair {
        let mut digest = |path: PathBuf| {
            *preview_cache.entry(path.clone()).or_insert_with(|| preview_pcm(&path))
        };
        let pcm = digest(src.root.join(&a));
        ensure!(
            pcm.is_some() && pcm == digest(dst.root.join(b)),
            "different resolved preview: {}",
            a.display()
        );
        keep_preview = Some(a);
    }
    // An already mixed target is a last resort, behind any verified single-song base.
    let coherent = !dst.unknown && dst.song_family.is_some() && dst.recordings.len() == 1;
    Ok(Match {
        rank: if coherent { 2 } else { 0 },
        files,
        reason: reason::ROUTE_EXISTING_COPY,
        missing_visuals,
        missing_resources,
        keep_preview,
    })
}

fn planned_preview(c: &ChartUse, src: &Folder, dst: &Folder) -> Option<PathBuf> {
    c.assets
        .iter()
        .find(|r| r.0 == Resource::Preview)
        .and_then(|r| {
            dst.resolved
                .get(r)
                .and_then(Clone::clone)
                .or_else(|| src.resolved.get(r).and_then(Clone::clone))
        })
        .or_else(|| dst.fallback_preview.clone())
}

fn compare(
    c: &ChartUse,
    src: &Folder,
    dst: &mut Target,
    exact: bool,
    parent: bool,
) -> Result<Match> {
    ensure!(!c.conditional, "conditional chart");
    ensure!(c.notes > 0, "no playable notes");
    ensure!(
        !dst.folder.unknown && dst.folder.song_family.is_some(),
        "destination contains unverified song families"
    );
    let title = family(&c.title);
    ensure!(
        dst.folder.recordings.len() == 1 && dst.folder.recordings.contains(&recording(&c.title)),
        "unverified recording or remix"
    );
    let mut matching_sounds = 0;
    let mut resources = BTreeSet::new();
    for r in &c.assets {
        let a = src.resolved.get(r).and_then(Option::as_ref);
        let b = dst.folder.resolve(r);
        match (a, b.as_ref()) {
            (None, None) => bail!("missing resource: {}", r.1.display()),
            (Some(a), Some(b)) => {
                ensure!(a == b, "alternate resource would compete: {}", r.1.display());
                ensure!(
                    src.files.files[a] == dst.folder.files.files[b],
                    "different contents: {}",
                    a.display()
                );
                if r.0 == Resource::Sound
                    && !title.is_empty()
                    && dst
                        .folder
                        .sounds
                        .iter()
                        .any(|(t, set)| !t.is_empty() && related(t, &title) && set.contains(b))
                {
                    matching_sounds += 1;
                }
            }
            (Some(a), None) => {
                ensure!(
                    !dst.folder.unknown
                        && !dst.folder.referenced_stems.contains(&key(&a.with_extension(""))),
                    "addition would change destination resource: {}",
                    a.display()
                );
                if preview_name(a) {
                    ensure!(
                        !dst.folder.implicit && !src.implicit,
                        "addition would change destination preview: {}",
                        a.display()
                    );
                }
            }
            (None, Some(_)) => {}
        }
        if let Some(a) = a {
            ensure!(!is_chart(a), "chart used as a resource: {}", a.display());
            resources.insert(a.clone());
        }
    }
    let sound_count = c.assets.iter().filter(|r| r.0 == Resource::Sound).count();
    ensure!(
        exact || parent || (sound_count > 0 && matching_sounds == sound_count),
        "no matching chart, parent or corroborating song title and sound"
    );
    // An unrelated implicit preview from an already mixed target must not be adopted.
    if c.implicit_preview && dst.folder.files.files.keys().any(|p| preview_name(p)) {
        ensure!(
            !dst.folder.unknown
                && dst.folder.song_family.as_ref().is_some_and(|base| variant(base, &title)),
            "unattributed destination preview"
        );
    }
    Ok(Match {
        rank: if parent {
            3
        } else if exact {
            2
        } else {
            1
        },
        files: resources,
        missing_visuals: BTreeSet::new(),
        missing_resources: BTreeSet::new(),
        keep_preview: None,
        reason: if parent {
            "org_md5"
        } else if exact {
            reason::ROUTE_SAME_CHART
        } else {
            reason::ROUTE_SAME_SONG
        },
    })
}

fn preview_name(p: &Path) -> bool {
    p.parent() == Some(Path::new(""))
        && p.file_stem()
            .is_some_and(|s| s.to_string_lossy().to_ascii_lowercase().starts_with("preview"))
        && p.extension().is_some_and(|s| {
            ["wav", "ogg", "mp3", "flac"].iter().any(|e| s.eq_ignore_ascii_case(e))
        })
}

pub(crate) enum Routing<'a> {
    Existing(&'a Path),
    Download { requested: &'a Path, parents: &'a [String] },
    Batch { destination: &'a Path, duplicates_only: bool },
}

pub(crate) fn plan_routes(
    source: &Path,
    routing: Routing<'_>,
    db: &LibraryDatabase,
    roots: &[PathEntry],
    prefer_roots: &[PathBuf],
) -> Result<MergePlan> {
    for path in prefer_roots {
        crate::config::app_config::validate_preferred_root(path)?;
    }
    let source = directory(source)?;
    let (preferred, requested, parents, scope, duplicates_only) = match routing {
        Routing::Existing(p) => (Some(p), None, &[][..], None, false),
        Routing::Download { requested, parents } => (None, Some(requested), parents, None, false),
        Routing::Batch { destination, duplicates_only } => {
            (None, None, &[][..], Some(destination), duplicates_only)
        }
    };
    if let Some(p) = preferred {
        ensure!(
            !p.starts_with(&source) && !source.starts_with(p),
            "same or nested song directories"
        );
    }
    let src = Folder::read(source.clone(), db, false)?;
    let hashes = src.charts.keys().map(|p| src.files.files[p].sha256).collect::<Vec<_>>();
    let parent_dirs = candidates::destinations(db, roots, parents, &[])?;
    let mut dirs = candidates::scoped_destinations(db, roots, &[], &hashes, scope)?;
    dirs.extend(parent_dirs.iter().cloned());
    if let Some(p) = preferred {
        dirs.insert(p.to_owned());
    }
    dirs.retain(|p| !p.starts_with(&source) && !source.starts_with(p));
    let mut plan = MergePlan {
        source: source.clone(),
        destination: preferred.or(scope).unwrap_or(&source).to_owned(),
        routes: vec![],
        prefer_roots: prefer_roots.to_owned(),
        preexisting_missing_resources: BTreeMap::new(),
        tied_candidates: BTreeMap::new(),
        preexisting_missing_visuals: BTreeMap::new(),
        left_in_source: BTreeMap::new(),
        undefined_references: BTreeMap::new(),
        duplicate_bytes: 0,
        duplicates: 0,
        shared_playable_charts: 0,
        conflicts: vec![],
        source_files: Inventory::default(),
    };
    if requested.is_none()
        && let Err(e) = candidates::eligible(&source, roots)
    {
        plan.conflicts.push(e.to_string());
    }
    let mut targets = Vec::new();
    for dir in dirs {
        match candidates::eligible(&dir, roots).and_then(|_| Folder::read(dir.clone(), db, true)) {
            Ok(f) => targets.push(Target::new(f)),
            Err(e) => {
                plan.conflicts.push(format!("{}: {e:#}", display_path(&dir)));
            }
        }
    }
    let identical_trees: Vec<_> = targets.iter().map(|t| t.folder.files == src.files).collect();
    let mut owned = BTreeSet::new();
    let mut protected = BTreeSet::new();
    let mut preview_cache = HashMap::new();
    let mut protect_all = false;
    let mut requested_dst = None;
    let mut shared = BTreeSet::new();
    for (path, chart) in &src.charts {
        let info = &src.files.files[path];
        if let Ok(c) = chart
            && c.undefined > 0
        {
            plan.undefined_references.insert(path.clone(), c.undefined);
        }
        let outcome = (|| -> Result<()> {
            let c = chart.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
            let mut choices = vec![];
            let mut failures = Vec::new();
            for (index, dst) in targets.iter_mut().enumerate() {
                let hash_key = (info.sha256, bmz_chart::import::chart_source_format(path));
                let exact = dst.hashes.get(&hash_key).is_some_and(|p| {
                    dst.folder.charts.get(p).is_some_and(|v| v.as_ref().is_ok_and(|c| c.notes > 0))
                });
                if exact && preferred.is_none_or(|p| p == dst.folder.root) {
                    shared.insert(info.sha256);
                }
                if duplicates_only && !exact {
                    continue;
                }
                let parent =
                    requested == Some(path.as_path()) && parent_dirs.contains(&dst.folder.root);
                let matched = compare(c, &src, dst, exact, parent).or_else(|error| {
                    if !exact {
                        return Err(error);
                    }
                    existing_copy(
                        c,
                        &src,
                        &mut dst.folder,
                        identical_trees[index],
                        &mut preview_cache,
                    )
                    .map_err(|detail| {
                        anyhow::anyhow!(
                            "{error} (existing copy in {}: {detail})",
                            display_path(&dst.folder.root)
                        )
                    })
                });
                match matched {
                    Ok(m) => choices.push((index, m)),
                    Err(e) => {
                        let reason = e.to_string();
                        if !failures.contains(&reason) {
                            failures.push(reason);
                        }
                    }
                }
            }
            let top = choices.iter().map(|(_, m)| m.rank).max().unwrap_or(0);
            choices.retain(|(_, m)| m.rank == top);
            // With duplicates only, no failure means no target held an identical copy.
            ensure!(
                !choices.is_empty(),
                "{}",
                if !failures.is_empty() {
                    failures.join(" / ")
                } else if duplicates_only {
                    "not a duplicate chart (duplicates only)".into()
                } else {
                    "no matching base folder".into()
                }
            );
            if choices.len() > 1 {
                let candidates = choices
                    .iter()
                    .map(|(i, m)| {
                        let dst = &targets[*i].folder;
                        RouteCandidate {
                            destination: dst.root.clone(),
                            reason: m.reason,
                            preview: planned_preview(c, &src, dst),
                        }
                    })
                    .collect();
                plan.tied_candidates.insert(path.clone(), candidates);
                if let Some(p) = preferred
                    && choices.iter().any(|(i, _)| targets[*i].folder.root == p)
                {
                    choices.retain(|(i, _)| targets[*i].folder.root == p);
                } else if !plan.prefer_roots.is_empty() {
                    let title = family(&c.title);
                    // A parent hash can identify several different songs. A preference only
                    // breaks a tie between copies of this chart or independently matched songs.
                    let same_song = choices.iter().all(|(i, m)| {
                        m.rank == 2
                            || m.rank == 0
                            || targets[*i]
                                .folder
                                .song_family
                                .as_ref()
                                .is_some_and(|base| related(base, &title))
                    });
                    // An append-only package can omit assets supplied by its parent. Check
                    // those bytes across the tied copies before applying an automatic preference.
                    let same_assets = c.assets.iter().all(|r| {
                        if src.resolved.get(r).is_some_and(Option::is_some) {
                            return true;
                        }
                        let mut values = choices.iter().map(|(i, _)| {
                            let folder = &targets[*i].folder;
                            folder.resolved.get(r)?.as_ref().and_then(|p| folder.files.files.get(p))
                        });
                        let first = values.next().flatten();
                        values.all(|v| v == first)
                    });
                    if same_song && same_assets {
                        for root in &plan.prefer_roots {
                            let root = candidates::key(root);
                            let mut inside = choices.iter().filter(|(i, _)| {
                                candidates::key(&targets[*i].folder.root).starts_with(&root)
                            });
                            if let Some(&(index, _)) = inside.next() {
                                if inside.next().is_none() {
                                    choices.retain(|(i, _)| *i == index);
                                }
                                break;
                            }
                        }
                    }
                }
            }
            ensure!(choices.len() == 1, "{} matching base folders", choices.len());
            let (index, m) = choices.pop().unwrap();
            let dst = &mut targets[index];
            dst.assign(path, info, &src.files, &m.files, m.reason)?;
            if !m.missing_visuals.is_empty() {
                plan.preexisting_missing_visuals.insert(path.clone(), m.missing_visuals);
            }
            if !m.missing_resources.is_empty() {
                plan.preexisting_missing_resources.insert(path.clone(), m.missing_resources);
            }
            if let Some(preview) = m.keep_preview {
                plan.left_in_source.insert(preview.clone(), "original preview encoding".into());
                protected.insert(preview);
            }
            owned.extend(m.files);
            owned.insert(path.clone());
            if requested == Some(path.as_path()) {
                requested_dst = Some(dst.folder.root.clone());
            }
            Ok(())
        })();
        if let Err(e) = outcome {
            plan.left_in_source.insert(path.clone(), e.to_string());
            match chart {
                Ok(c) if !c.conditional => {
                    protected.extend(c.assets.iter().filter_map(|r| src.resolved.get(r)?.clone()));
                    if c.implicit_preview {
                        protected
                            .extend(src.files.files.keys().filter(|p| preview_name(p)).cloned());
                    }
                }
                _ => protect_all = true,
            }
        }
    }
    plan.shared_playable_charts = shared.len();
    if requested.is_none() && shared.is_empty() {
        plan.conflicts.push("no verified shared chart with playable notes".into());
    }
    if let Some(name) = requested {
        if let Some(dir) = requested_dst {
            plan.destination = dir;
        } else if !targets.iter().any(|t| !t.route.charts.is_empty())
            || !check_standalone(&source, name, db).is_ok_and(|n| n > 0)
        {
            plan.conflicts.push(format!(
                "{}: {}",
                name.display(),
                plan.left_in_source
                    .get(name)
                    .map(String::as_str)
                    .unwrap_or("requested chart not routed")
            ));
        }
    }
    let mut retained = BTreeSet::new();
    let mut added = BTreeSet::new();
    for mut t in targets {
        if t.route.charts.is_empty() {
            continue;
        }
        retained.extend(t.route.retained.keys().cloned());
        added.extend(t.route.additions.keys().cloned());
        t.route.before = t.folder.files;
        plan.routes.push(t.route);
    }
    if plan.routes.is_empty() {
        plan.conflicts.extend(plan.left_in_source.values().cloned().collect::<BTreeSet<_>>());
        if plan.conflicts.is_empty() {
            plan.conflicts.push("no routable charts".into());
        }
    }
    for (path, info) in &src.files.files {
        if !owned.contains(path)
            || (src.implicit && preview_name(path))
            || protected.contains(path)
            || (protect_all && !is_chart(path))
        {
            plan.left_in_source.entry(path.clone()).or_insert_with(|| {
                if owned.contains(path) { "needed by a held chart" } else { "unattributed file" }
                    .into()
            });
        } else if retained.contains(path) && !added.contains(path) {
            plan.duplicates += 1;
            plan.duplicate_bytes += info.size;
        }
    }
    plan.source_files = src.files;
    Ok(plan)
}
