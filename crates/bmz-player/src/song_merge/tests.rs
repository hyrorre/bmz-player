use super::*;
use crate::config::app_config::{AppConfig, PathEntry};
use crate::paths::{AppPaths, normalize_library_path};
use crate::storage::{migration::migrate_library_db, scan::scan_song_roots};
use std::sync::atomic::AtomicBool;

const BASE: &[u8] = b"#TITLE Base\n#BPM 120\n#WAV01 kit.wav\n#00111:01\n";
const HARD: &[u8] = b"#TITLE Base HARD\n#BPM 120\n#WAV01 kit.wav\n#00213:01\n";

struct Folders {
    _temp: tempfile::TempDir,
    paths: AppPaths,
    roots: Vec<PathEntry>,
    db: LibraryDatabase,
    src: PathBuf,
    dst: PathBuf,
}

#[test]
fn identical_folders_can_retire_a_chart_with_the_same_missing_sound_and_preview() {
    let f = Folders::new();
    let chart = b"#TITLE Base\n#WAV01 absent.wav\n#PREVIEW absent-preview.ogg\n#00111:01\n";
    for dir in [&f.src, &f.dst] {
        fs::write(dir.join("alias.bms"), BASE).unwrap();
        fs::write(dir.join("normal.bms"), HARD).unwrap();
        fs::write(dir.join("gap.bms"), chart).unwrap();
        fs::write(dir.join("readme.txt"), b"credits").unwrap();
        fs::write(dir.join("preview.ogg"), b"fallback").unwrap();
    }
    let path = Path::new("gap.bms");
    let plan = f.preview();
    assert_eq!(
        plan.preexisting_missing_resources[path],
        [PathBuf::from("absent.wav"), PathBuf::from("absent-preview.ogg")].into()
    );
    assert!(plan.routes.iter().all(|r| r.additions.is_empty()));
    fs::write(f.dst.join("readme.txt"), b"edition").unwrap();
    assert!(operations::apply(&f.paths, &f.roots, &plan).is_err());
    assert!(f.preview().left_in_source.contains_key(path));
    fs::write(f.dst.join("readme.txt"), b"credits").unwrap();
    fs::write(f.dst.join("preview.ogg"), b"not the same").unwrap();
    assert!(f.preview().left_in_source.contains_key(path));
    fs::write(f.dst.join("preview.ogg"), b"fallback").unwrap();
    let backup = operations::apply(&f.paths, &f.roots, &plan).unwrap();
    assert!(!f.src.join(path).exists());
    assert!(f.src.join("readme.txt").is_file() && f.src.join("preview.ogg").is_file());
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(fs::read(f.src.join(path)).unwrap(), chart);
}

#[test]
fn matching_lossless_previews_keep_both_originals_and_require_every_sample() {
    // Mono PCM16 at 8 kHz: one impulse followed by 1023 silent samples.
    let flac = crate::storage::common::hex_to_hash::<148>(concat!(
        "664c6143800000220200020000000b00005f01f400f0000004001d4c8af0b148381cf0e5f4a5ea0b2b75f",
        "ff8940800204f00110000000e7900020004000800100020004000800001",
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffecd7cfff8940801270000009123"
    ))
    .unwrap();
    let mut wav = Vec::from(*b"RIFF");
    wav.extend(2084u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(8000u32.to_le_bytes());
    wav.extend(16000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(2048u32.to_le_bytes());
    wav.extend(4096i16.to_le_bytes());
    wav.resize(2092, 0);
    let f = Folders::new();
    let chart = b"#TITLE Base\n#PREVIEW preview.wav\n#WAV01 kit.wav\n#00111:01\n";
    for dir in [&f.src, &f.dst] {
        fs::write(dir.join("same.bms"), chart).unwrap();
    }
    let source_preview = f.src.join("preview.flac");
    let target_preview = f.dst.join("preview.wav");
    fs::write(&source_preview, flac).unwrap();
    fs::write(&target_preview, &wav).unwrap();
    let plan = f.preview();
    let path = Path::new("same.bms");
    assert!(plan.routes.iter().any(|r| r.retained.contains_key(path)));
    assert_eq!(plan.left_in_source[Path::new("preview.flac")], "original preview encoding");
    let backup = operations::apply(&f.paths, &f.roots, &plan).unwrap();
    assert_eq!(fs::read(&source_preview).unwrap(), flac);
    assert_eq!(fs::read(&target_preview).unwrap(), wav);
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    wav[46] = 1;
    fs::write(&target_preview, wav).unwrap();
    assert!(f.preview().left_in_source.contains_key(path));
    fs::write(target_preview, b"broken wav").unwrap();
    assert!(f.preview().left_in_source.contains_key(path));
}

#[test]
fn an_unresolved_explicit_preview_keeps_the_implicit_fallback_in_source() {
    let f = Folders::new();
    let kept = b"#TITLE Foreign\n#PREVIEW not-installed.wav\n#WAV01 foreign.wav\n#00111:01\n";
    let shared = b"#TITLE Base\n#PREVIEW preview.ogg\n#WAV01 kit.wav\n#00111:01\n";
    for dir in [&f.src, &f.dst] {
        fs::write(dir.join("normal.bms"), shared).unwrap();
        fs::write(dir.join("preview.ogg"), b"same").unwrap();
    }
    fs::write(f.src.join("alias.bms"), shared).unwrap();
    fs::write(f.src.join("foreign.bms"), kept).unwrap();
    fs::write(f.src.join("foreign.wav"), b"foreign").unwrap();
    let p = f.preview();
    p.ready().unwrap();
    assert!(p.left_in_source.contains_key(Path::new("foreign.bms")));
    assert!(p.left_in_source.contains_key(Path::new("preview.ogg")));
    assert!(p.routes.iter().all(|r| r.additions.is_empty()));
}

#[test]
fn a_duplicate_held_for_its_fallback_preview_is_grouped_by_the_preview() {
    let f = Folders::new();
    // A second song makes the destination fail the routing check for new charts first.
    fs::write(f.dst.join("other.bms"), b"#TITLE Other song\n#WAV01 kit.wav\n#00111:01\n").unwrap();
    fs::write(f.src.join("preview.ogg"), b"source preview").unwrap();
    fs::write(f.dst.join("preview.ogg"), b"destination preview").unwrap();
    let path = Path::new("alias.bms");
    let held = f.preview().left_in_source[path].clone();
    assert!(held.starts_with("destination contains unverified song families"), "{held}");
    assert!(held.contains("different effective preview"), "{held}");
    assert_eq!(reason::classify(&held), reason::HoldKind::Preview);
    fs::write(f.dst.join("preview.ogg"), b"source preview").unwrap();
    let plan = f.preview();
    assert!(!plan.left_in_source.contains_key(path));
    assert!(plan.routes.iter().any(|r| r.retained.contains_key(path)));
}

#[test]
fn both_directions_preview_each_source_independently() {
    let f = Folders::new();
    fs::write(f.dst.join("other.bms"), b"#TITLE Other song\n#WAV01 kit.wav\n#00111:01\n").unwrap();
    fs::write(f.dst.join("preview.ogg"), b"unattributed").unwrap();
    let [forward, reverse] = plan_both_directions(&f.src, &f.dst, &f.db, &f.roots, &[]);
    assert!(forward.unwrap().ready().is_err());
    let reverse = reverse.unwrap();
    reverse.ready().unwrap();
    assert_eq!(reverse.source, f.dst);
    assert_eq!(reverse.destination, f.src);
    assert!(reverse.left_in_source.contains_key(Path::new("other.bms")));
    assert!(reverse.left_in_source.contains_key(Path::new("preview.ogg")));
    assert!(reverse.routes.iter().all(|r| r.additions.is_empty()));
    let nested = f.dst.join("missing");
    let [a, b] = plan_both_directions(&nested, &f.dst, &f.db, &f.roots, &[]);
    assert!(a.is_err() && b.is_err());
}

#[test]
fn nested_destination_can_only_keep_a_top_level_existing_copy() {
    let f = Folders::new();
    let child = f.dst.join("other song");
    fs::create_dir(&child).unwrap();
    fs::write(child.join("only-in-child.bms"), HARD).unwrap();
    let mut db = LibraryDatabase::open(&f.paths.library_db).unwrap();
    // A prior direct scan of the child can leave it registered independently of its parent.
    operations::scan_folder(&mut db, &child).unwrap();
    let child_path = child.join("only-in-child.bms");
    let child_id = db.chart_id_by_chart_file_path(&child_path).unwrap().unwrap();
    let before = Inventory::read_song(&f.dst, true).unwrap();
    let [forward, reverse] = plan_both_directions(&f.src, &f.dst, &f.db, &f.roots, &[]);
    assert!(reverse.is_err());
    let plan = forward.unwrap();
    plan.ready().unwrap();
    assert_eq!(plan.routes[0].charts.len(), 1);
    assert!(plan.routes[0].additions.is_empty());
    assert!(plan.left_in_source.contains_key(Path::new("normal.bms")));
    let backup = operations::apply(&f.paths, &f.roots, &plan).unwrap();
    assert_eq!(Inventory::read_song(&f.dst, true).unwrap(), before);
    assert_eq!(db.chart_id_by_chart_file_path(&child_path).unwrap(), Some(child_id));
    assert!(f.src.join("normal.bms").is_file());
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(fs::read(f.src.join("alias.bms")).unwrap(), BASE);
}

#[test]
fn configured_merge_preferences_are_ordered_absolute_paths() {
    use crate::config::app_config::ChartDownloadsConfig;
    let f = Folders::new();
    let config = ChartDownloadsConfig {
        merge_prefer_roots: vec![f.dst.clone(), f.src.clone()],
        ..Default::default()
    };
    let value = toml::to_string(&config).unwrap();
    assert_eq!(toml::from_str::<ChartDownloadsConfig>(&value).unwrap(), config);
    let table = value.parse::<toml::Table>().unwrap();
    assert_eq!(table["merge_prefer_roots"].as_array().unwrap().len(), 2);
    assert!(!table.contains_key("merge_prefer_root"));
    assert!(plan_existing(&f.src, &f.dst, &f.db, &f.roots, &[PathBuf::from("relative")]).is_err());
    let plan = plan_existing(&f.src, &f.dst, &f.db, &f.roots, &config.merge_prefer_roots).unwrap();
    let json = serde_json::to_value(&plan).unwrap();
    assert!(json.get("prefer_root").is_none());
    assert_eq!(json["source"], display_path(&f.src));
    assert_eq!(json["prefer_roots"][0], display_path(&f.dst));
    assert_eq!(json["routes"][0]["destination"], display_path(&f.dst));
    #[cfg(windows)]
    {
        assert!(!json.to_string().contains(r"\\\\?"));
        assert_eq!(display_path(Path::new(r"\\?\UNC\server\share\song")), "//server/share/song");
    }
}

impl Folders {
    fn new() -> Self {
        let temp = crate::test_dir::canonical_tempdir("bmz-merge-");
        let path = temp.path().canonicalize().unwrap();
        let paths = AppPaths::from_dirs(
            path.join("resources"),
            path.join("data"),
            path.join("cache"),
            path.join("logs"),
        );
        paths.ensure_dirs().unwrap();
        migrate_library_db(&paths.library_db).unwrap();
        let mut db = LibraryDatabase::open(&paths.library_db).unwrap();
        let songs = path.join("songs");
        let src = songs.join("copy");
        let dst = songs.join("original");
        for folder in [&src, &dst] {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("kit.wav"), b"identical").unwrap();
        }
        fs::write(src.join("alias.bms"), BASE).unwrap();
        fs::write(dst.join("normal.bms"), BASE).unwrap();
        fs::write(src.join("normal.bms"), HARD).unwrap();
        fs::write(src.join("readme.txt"), b"append credits").unwrap();
        fs::write(dst.join("readme.txt"), b"original credits").unwrap();
        let roots = vec![PathEntry {
            path: normalize_library_path(&songs.to_string_lossy()),
            enabled: true,
            recursive: true,
            disable_ir: false,
        }];
        db.set_configured_song_roots(&roots).unwrap();
        let mut scan = AppConfig::default().scan;
        scan.use_everything = false;
        scan_song_roots(&mut db, &roots, &scan, 17, true).unwrap();
        Self { _temp: temp, paths, roots, db, src, dst }
    }
    fn preview(&self) -> MergePlan {
        plan_existing(&self.src, &self.dst, &self.db, &self.roots, &[]).unwrap()
    }
}

#[test]
fn batch_merge_limits_routes_to_the_destination_and_handles_a_shared_target() {
    use batch::Status;
    let f = Folders::new();
    let songs = f.src.parent().unwrap();
    let http = songs.join("http");
    let insane = songs.join("INSANE");
    let target = insane.join("base");
    let first = http.join("a");
    let second = http.join("b");
    for dir in [&first, &second, &target] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("base.bms"), BASE).unwrap();
        fs::write(dir.join("kit.wav"), b"identical").unwrap();
    }
    for dir in [&first, &second] {
        fs::write(dir.join("extra.bms"), HARD).unwrap();
        fs::write(dir.join("other.bms"), b"#TITLE Mars\n#WAV01 mars.wav\n#00111:01\n").unwrap();
        fs::write(dir.join("mars.wav"), b"other song").unwrap();
        fs::write(dir.join("preview.ogg"), b"unknown preview").unwrap();
    }
    let mut db = LibraryDatabase::open(&f.paths.library_db).unwrap();
    operations::scan_folder(&mut db, songs).unwrap();
    let original = Inventory::read(&first).unwrap();
    let outside = Inventory::read(&f.dst).unwrap();
    let stop = AtomicBool::new(false);
    let preview = |only, prefer: &[PathBuf]| {
        batch::preview(&f.paths, &f.roots, &http, &insane, only, prefer, |_, _| {}, &stop).unwrap()
    };
    let plan = |only| preview(only, &[]);
    let exact = plan(true);
    assert_eq!(exact.summary().routed_charts, 2);
    // Duplicates only leaves unique charts behind for that reason, not as unmatched songs.
    for entry in &exact.entries {
        for name in ["extra.bms", "other.bms"] {
            let held = &entry.held_charts[Path::new(name)];
            assert_eq!(reason::classify(held), reason::HoldKind::NotDuplicate, "{name}: {held}");
        }
    }
    let result = plan(false);
    assert_eq!(result.summary().ready, 2);
    assert_eq!(result.summary().routed_charts, 4);
    assert_eq!(result.summary().held_charts, 2);
    assert!(
        result.entries.iter().all(|e| e.routes.len() == 1
            && e.routes[0].destination == target
            && e.backup.is_none())
    );
    assert_eq!(Inventory::read(&first).unwrap(), original);
    let mut result = result;
    batch::apply(&f.paths, &f.roots, &mut result, |_, _| {}, &stop).unwrap();
    assert_eq!(result.summary().applied, 2);
    assert_eq!(fs::read(target.join("extra.bms")).unwrap(), HARD);
    assert_eq!(Inventory::read(&f.dst).unwrap(), outside);
    assert_eq!(plan(false).summary().sources, 0);
    for entry in &result.entries {
        assert!(!entry.source.join("extra.bms").exists());
        assert!(entry.source.join("other.bms").exists() && entry.source.join("mars.wav").exists());
        assert_eq!(fs::read(entry.source.join("preview.ogg")).unwrap(), b"unknown preview");
    }
    // The batch record lists both backups and restores them together.
    let record = result.manifest.clone().unwrap();
    assert_eq!(batch::load_manifest(&record).unwrap().pending(), 2);
    assert_eq!(batch::history(&f.paths).unwrap().len(), 1);
    let restore = |only: Option<&str>| {
        batch::restore(&f.paths, &f.roots, &record, only, true, |_, _| {}, &stop).unwrap()
    };
    let report = restore(None);
    assert_eq!((report.restored.len(), report.failed.len(), report.remaining), (2, 0, 0));
    for entry in &result.entries {
        assert_eq!(Inventory::read(&entry.source).unwrap(), original);
    }
    assert!(restore(None).restored.is_empty());
    assert!(batch::history(&f.paths).unwrap().is_empty());
    for (src, dst) in [(&http, &http), (&http, &first), (&first, &http)] {
        assert!(
            batch::preview(&f.paths, &f.roots, src, dst, false, &[], |_, _| {}, &stop).is_err()
        );
    }
    let another = insane.join("another");
    let mut stale = plan(false);
    fs::write(first.join("new.txt"), b"not reviewed").unwrap();
    batch::apply(&f.paths, &f.roots, &mut stale, |_, _| {}, &stop).unwrap();
    assert!(matches!(stale.entries[0].status, Status::Failed));
    assert!(stale.entries[0].backup.is_none());
    assert!(first.join("base.bms").exists());
    assert_eq!(stale.summary().applied, 1);
    // A backup restored on its own still counts as restored in the batch record.
    let backup = stale.entries[1].backup.clone().unwrap();
    operations::restore(&f.paths, &f.roots, Path::new(&backup), true).unwrap();
    let record = stale.manifest.clone().unwrap();
    let report =
        batch::restore(&f.paths, &f.roots, &record, Some(&backup), true, |_, _| {}, &stop).unwrap();
    assert_eq!((report.restored, report.remaining), (vec![backup], 0));
    fs::remove_file(first.join("new.txt")).unwrap();
    let mut stale_target = plan(false);
    fs::write(target.join("new.txt"), b"outside edit").unwrap();
    batch::apply(&f.paths, &f.roots, &mut stale_target, |_, _| {}, &stop).unwrap();
    assert_eq!(stale_target.summary().failed, 2);
    assert!(stale_target.manifest.is_none(), "a batch without backups keeps no record");
    assert_eq!(Inventory::read(&first).unwrap(), original);
    fs::create_dir(&another).unwrap();
    for name in ["base.bms", "extra.bms", "kit.wav"] {
        fs::copy(target.join(name), another.join(name)).unwrap();
    }
    operations::scan_folder(&mut db, &another).unwrap();
    let tied = plan(false);
    assert_eq!(tied.summary().blocked, 2);
    assert!(
        tied.entries
            .iter()
            .all(|r| r.held_charts[Path::new("extra.bms")].contains("matching base folders"))
    );
    // A preferred folder breaks the tie, and applying re-plans with the same preference.
    // A preferred folder holding both candidates still leaves the tie held.
    assert_eq!(preview(false, std::slice::from_ref(&insane)).summary().blocked, 2);
    let mut preferred = preview(false, &[f.dst.clone(), another.clone(), target.clone()]);
    assert_eq!(preferred.summary().ready, 2);
    assert!(preferred.entries.iter().all(|e| e.routes.iter().all(|r| r.destination == another)));
    assert!(
        batch::preview(
            &f.paths,
            &f.roots,
            &http,
            &insane,
            false,
            &["relative".into()],
            |_, _| {},
            &stop
        )
        .is_err()
    );
    batch::apply(&f.paths, &f.roots, &mut preferred, |_, _| {}, &stop).unwrap();
    assert_eq!(preferred.summary().applied, 2);
    assert!(preferred.entries.iter().all(|e| !e.source.join("extra.bms").exists()));
    assert_eq!(
        serde_json::to_value(&preferred).unwrap()["prefer_roots"][1],
        display_path(&another)
    );
}

#[test]
fn merge_backups_are_counted_then_deleted_and_records_stop_offering_them() {
    let f = Folders::new();
    let songs = f.src.parent().unwrap();
    let (http, insane) = (songs.join("http"), songs.join("INSANE"));
    for dir in [http.join("a"), http.join("b"), insane.join("base")] {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("base.bms"), BASE).unwrap();
        fs::write(dir.join("kit.wav"), b"identical").unwrap();
        fs::write(dir.join("extra.bms"), HARD).unwrap();
    }
    let mut db = LibraryDatabase::open(&f.paths.library_db).unwrap();
    operations::scan_folder(&mut db, songs).unwrap();
    let stop = AtomicBool::new(false);
    let mut result =
        batch::preview(&f.paths, &f.roots, &http, &insane, false, &[], |_, _| {}, &stop).unwrap();
    batch::apply(&f.paths, &f.roots, &mut result, |_, _| {}, &stop).unwrap();
    assert_eq!(result.summary().applied, 2);
    let record = result.manifest.clone().unwrap();
    // Neither a stray folder in the backup directory nor a look-alike name elsewhere counts.
    fs::create_dir_all(http.join(BACKUPS).join("keep-me")).unwrap();
    fs::create_dir_all(songs.join("merge-not-a-backup")).unwrap();

    let found =
        backups::find(&f.roots, &backups::Scope::Library, false, &Default::default(), &stop)
            .unwrap();
    let per_folder = (BASE.len() + HARD.len() + b"identical".len()) as u64;
    assert_eq!(found.slots.len(), 2);
    assert!(found.slots.iter().all(|slot| slot.files == 3 && slot.bytes == per_folder));
    let mut names = found
        .slots
        .iter()
        .map(|slot| slot.source.file_name().unwrap().to_str().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["a", "b"]);
    let locations = found.locations();
    assert_eq!(locations.len(), 1);
    assert_eq!(display_path(&locations[0].0), display_path(&http.join(BACKUPS)));
    assert_eq!((locations[0].1, locations[0].2), (2, 2 * per_folder));

    let batch_only = backups::find(
        &f.roots,
        &backups::Scope::Batch(record.clone()),
        false,
        &Default::default(),
        &stop,
    )
    .unwrap();
    let mut disabled = f.roots.clone();
    disabled[0].enabled = false;
    let denied = backups::delete(&f.paths, &disabled, &batch_only, |_, _| {}, &stop).unwrap();
    assert_eq!((denied.deleted.len(), denied.failed.len()), (0, 2));
    assert_eq!(batch::load_manifest(&record).unwrap().pending(), 2);

    let report = backups::delete(&f.paths, &disabled, &found, |_, _| {}, &stop).unwrap();
    assert_eq!((report.deleted.len(), report.bytes, report.failed.len()), (2, 2 * per_folder, 0));
    assert!(report.record_error.is_none());
    assert!(found.slots.iter().all(|slot| !slot.path.exists()));
    assert!(http.join(BACKUPS).join("keep-me").exists());
    assert_eq!(fs::read(insane.join("base/extra.bms")).unwrap(), HARD);
    assert!(batch::load_manifest(&record).unwrap().entries.iter().all(|e| e.deleted));
    assert!(batch::history(&f.paths).unwrap().is_empty());
    let restore = batch::restore(&f.paths, &f.roots, &record, None, true, |_, _| {}, &stop);
    assert!(restore.unwrap().restored.is_empty());
    assert!(
        backups::find(&f.roots, &backups::Scope::Library, false, &Default::default(), &stop)
            .unwrap()
            .slots
            .is_empty()
    );

    // Only `merge-*` folders inside a backup directory under a registered root are deleted.
    let fake = backups::Slot {
        path: songs.join("merge-not-a-backup"),
        source: songs.join("unrelated"),
        files: 0,
        bytes: 0,
    };
    let invalid = backups::Found { slots: vec![fake], ..found };
    let report = backups::delete(&f.paths, &f.roots, &invalid, |_, _| {}, &stop).unwrap();
    assert_eq!((report.deleted.len(), report.failed.len()), (0, 1));
    assert!(invalid.slots[0].path.exists());
}

fn apply_partial_batch(f: &Folders, names: &[&str]) -> PathBuf {
    let songs = f.src.parent().unwrap();
    let http = songs.join("http");
    let installed = songs.join("installed");
    for dir in names.iter().map(|name| http.join(name)).chain([installed.join("base")]) {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("base.bms"), BASE).unwrap();
        fs::write(dir.join("kit.wav"), b"identical").unwrap();
        if dir.starts_with(&http) {
            fs::write(dir.join("credits.txt"), b"keep").unwrap();
        }
    }
    let mut db = LibraryDatabase::open(&f.paths.library_db).unwrap();
    operations::scan_folder(&mut db, songs).unwrap();
    let stop = AtomicBool::default();
    let mut plan =
        batch::preview(&f.paths, &f.roots, &http, &installed, false, &[], |_, _| {}, &stop)
            .unwrap();
    batch::apply(&f.paths, &f.roots, &mut plan, |_, _| {}, &stop).unwrap();
    plan.manifest.unwrap()
}

#[test]
fn corrupt_history_does_not_block_restore_or_library_backup_deletion() {
    let f = Folders::new();
    let record = apply_partial_batch(&f, &["a", "b"]);
    let dir = record.parent().unwrap();
    fs::write(dir.join("batch-empty.json"), b"").unwrap();
    fs::write(dir.join("batch-broken.json"), b"{").unwrap();
    let stop = AtomicBool::default();
    let all = backups::find(&f.roots, &backups::Scope::Library, false, &Default::default(), &stop)
        .unwrap();
    assert_eq!(all.slots.len(), 2);
    let keep = &all.slots[0];
    let backup = keep.path.join(keep.source.file_name().unwrap());
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(fs::read(keep.source.join("base.bms")).unwrap(), BASE);
    let deleted = backups::delete(&f.paths, &f.roots, &all, |_, _| {}, &stop).unwrap();
    assert_eq!(
        (deleted.deleted.len(), deleted.failed.len(), deleted.marker_errors.len()),
        (2, 0, 0)
    );
    assert!(deleted.record_error.is_none());
    assert!(
        all.slots
            .iter()
            .all(|slot| !backups::is_deleting(&slot.path).unwrap() && !slot.path.exists())
    );
    assert_eq!(fs::read(keep.source.join("base.bms")).unwrap(), BASE);
    let manifest = batch::load_manifest(&record).unwrap();
    assert_eq!(manifest.pending(), 0);
    assert_eq!(manifest.entries.iter().filter(|e| e.restored).count(), 1);
    assert_eq!(manifest.entries.iter().filter(|e| e.deleted).count(), 2);
    assert!(batch::history(&f.paths).unwrap().is_empty());
    assert_eq!(fs::read(dir.join("batch-broken.json")).unwrap(), b"{");
}

#[test]
fn dismissing_missing_history_rechecks_the_backup_and_its_root_without_deleting_files() {
    let f = Folders::new();
    let record = apply_partial_batch(&f, &["a", "b"]);
    let scope = backups::Scope::Batch(record.clone());
    let stop = AtomicBool::default();
    let find = || backups::find(&f.roots, &scope, false, &Default::default(), &stop).unwrap();
    let slots = find().slots;
    let slot = &slots[0];
    let saved = f.paths.cache_dir.join("offline");
    fs::rename(&slot.path, &saved).unwrap();
    let missing = find().missing;
    assert_eq!(missing.len(), 1);
    assert_eq!(batch::load_manifest(&record).unwrap().pending(), 2);
    let dismiss = || backups::dismiss_missing(&f.paths, &f.roots, &record, &missing);
    fs::rename(&saved, &slot.path).unwrap();
    assert!(dismiss().is_err());
    fs::rename(&slot.path, &saved).unwrap();
    let http = slot.source.parent().unwrap();
    let offline = http.with_file_name("offline-http");
    fs::rename(http, &offline).unwrap();
    assert!(find().missing.is_empty());
    assert!(dismiss().is_err());
    fs::rename(&offline, http).unwrap();
    assert_eq!(dismiss().unwrap(), [display_path(&slot.path)]);
    assert!(find().missing.is_empty());
    let manifest = batch::load_manifest(&record).unwrap();
    assert_eq!(manifest.pending(), 1);
    assert!(manifest.entries.iter().any(|e| e.dismissed && !e.restored && !e.deleted));
    assert_eq!(fs::read(slot.source.join("credits.txt")).unwrap(), b"keep");
    assert!(slots[1].path.is_dir());
}

#[cfg(windows)]
#[test]
fn deleting_a_backup_counts_it_once_when_its_marker_is_locked() {
    use std::cell::RefCell;
    use std::os::windows::fs::OpenOptionsExt;
    let f = Folders::new();
    let record = apply_partial_batch(&f, &["a"]);
    let scope = backups::Scope::Batch(record.clone());
    let stop = AtomicBool::default();
    let find = || backups::find(&f.roots, &scope, false, &Default::default(), &stop).unwrap();
    let found = find();
    let marker = found.slots[0].path.with_extension("bmz-deleting");
    let handle = RefCell::new(None);
    let report = backups::delete(
        &f.paths,
        &f.roots,
        &found,
        |done, _| {
            if done == 1 {
                handle.replace(Some(
                    fs::OpenOptions::new().read(true).share_mode(1).open(&marker).unwrap(),
                ));
            }
        },
        &stop,
    )
    .unwrap();
    assert_eq!((report.deleted.len(), report.failed.len(), report.marker_errors.len()), (1, 0, 1));
    assert!(report.record_error.is_none() && marker.exists());
    assert_eq!(report.bytes, found.slots[0].bytes);
    assert!(batch::load_manifest(&record).unwrap().entries[0].deleted);
    drop(handle);
    let retry = backups::delete(&f.paths, &f.roots, &find(), |_, _| {}, &stop).unwrap();
    assert!(retry.marker_errors.is_empty() && !marker.exists());
    assert_eq!(retry.bytes, 0);
}

#[test]
fn stopping_backup_cleanup_after_one_slot_preserves_the_other_for_restore() {
    let f = Folders::new();
    let record = apply_partial_batch(&f, &["a", "b"]);
    let scope = backups::Scope::Batch(record.clone());
    let stop = AtomicBool::default();
    let found = backups::find(&f.roots, &scope, false, &Default::default(), &stop).unwrap();
    assert_eq!(found.slots.len(), 2);
    let deleted = backups::delete(
        &f.paths,
        &f.roots,
        &found,
        |done, _| {
            if done == 1 {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        },
        &stop,
    )
    .unwrap();
    assert_eq!((deleted.deleted.len(), deleted.failed.len()), (1, 0));
    assert!(deleted.record_error.is_none());
    let manifest = batch::load_manifest(&record).unwrap();
    assert_eq!(manifest.entries.iter().filter(|e| e.deleted).count(), 1);
    let resume = AtomicBool::default();
    let restored =
        batch::restore(&f.paths, &f.roots, &record, None, true, |_, _| {}, &resume).unwrap();
    assert_eq!((restored.restored.len(), restored.failed.len(), restored.remaining), (1, 0, 0));
    assert!(!found.slots[0].source.join("base.bms").exists());
    assert_eq!(fs::read(found.slots[0].source.join("credits.txt")).unwrap(), b"keep");
    assert_eq!(fs::read(found.slots[1].source.join("base.bms")).unwrap(), BASE);
}

#[test]
fn interrupted_cleanup_never_restores_a_missing_chart_and_can_be_retried() {
    let f = Folders::new();
    let record = apply_partial_batch(&f, &["a", "b", "c"]);
    let stop = AtomicBool::default();
    let scope = backups::Scope::Batch(record.clone());
    let found = backups::find(&f.roots, &scope, false, &Default::default(), &stop).unwrap();
    assert_eq!(found.slots.len(), 3);
    let slot = &found.slots[0];
    let backup = slot.path.join(slot.source.file_name().unwrap());
    // Simulate process exit after persisting intent and removing just one file.
    backups::begin_delete(slot, &f.roots).unwrap();
    fs::remove_file(backup.join("base.bms")).unwrap();
    assert!(operations::restore(&f.paths, &f.roots, &backup, true).is_err());
    let legacy = &found.slots[1];
    let aside = f.paths.cache_dir.join("intact-backup");
    fs::rename(&legacy.path, &aside).unwrap(); // An older interrupted delete had no marker.
    let observer = fs::File::open(f.paths.library_db.with_extension("merge.lock")).unwrap();
    let check_locked =
        |_, _| assert!(matches!(observer.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
    let restore =
        batch::restore(&f.paths, &f.roots, &record, None, true, check_locked, &stop).unwrap();
    assert_eq!((restore.restored.len(), restore.failed.len(), restore.remaining), (1, 2, 2));
    for missing in [slot, legacy] {
        assert!(!missing.source.join("base.bms").exists());
        assert_eq!(fs::read(missing.source.join("credits.txt")).unwrap(), b"keep");
    }
    assert_eq!(fs::read(found.slots[2].source.join("base.bms")).unwrap(), BASE);
    assert_eq!(
        batch::load_manifest(&record).unwrap().entries.iter().filter(|e| e.restored).count(),
        1
    );
    // Also cover process exit after unlinking the slot but before updating the manifest.
    fs::remove_dir_all(&slot.path).unwrap();
    let mut retry = backups::find(&f.roots, &scope, false, &Default::default(), &stop).unwrap();
    retry.slots.retain(|s| s.path == slot.path);
    let report = backups::delete(&f.paths, &f.roots, &retry, check_locked, &stop).unwrap();
    assert_eq!((report.deleted.len(), report.failed.len()), (1, 0));
    assert!(report.record_error.is_none() && !backups::is_deleting(&slot.path).unwrap());
    fs::rename(&aside, &legacy.path).unwrap();
    let restored =
        batch::restore(&f.paths, &f.roots, &record, None, true, check_locked, &stop).unwrap();
    assert_eq!((restored.restored.len(), restored.failed.len(), restored.remaining), (1, 0, 0));
    assert_eq!(fs::read(legacy.source.join("base.bms")).unwrap(), BASE);
    let manifest = batch::load_manifest(&record).unwrap();
    assert!(manifest.entries.iter().any(|entry| entry.deleted && !entry.restored));
}

#[cfg(windows)]
#[test]
fn a_windows_sharing_violation_keeps_the_interrupted_slot_out_of_restore() {
    use std::os::windows::fs::OpenOptionsExt;

    let f = Folders::new();
    let record = apply_partial_batch(&f, &["a"]);
    let scope = backups::Scope::Batch(record.clone());
    let stop = AtomicBool::default();
    let found = backups::find(&f.roots, &scope, false, &Default::default(), &stop).unwrap();
    let [slot] = found.slots.as_slice() else { panic!("expected one backup") };
    let backup = slot.path.join("a");
    let handle =
        fs::OpenOptions::new().read(true).share_mode(0).open(backup.join("kit.wav")).unwrap();
    let interrupted = backups::delete(&f.paths, &f.roots, &found, |_, _| {}, &stop).unwrap();
    assert_eq!((interrupted.deleted.len(), interrupted.failed.len()), (0, 1));
    assert!(backups::is_deleting(&slot.path).unwrap());
    drop(handle);
    assert!(operations::restore(&f.paths, &f.roots, &backup, true).is_err());
    let restore =
        batch::restore(&f.paths, &f.roots, &record, None, true, |_, _| {}, &stop).unwrap();
    assert_eq!((restore.restored.len(), restore.failed.len(), restore.remaining), (0, 1, 1));
    let remaining = backups::find(&f.roots, &scope, false, &Default::default(), &stop).unwrap();
    let retry = backups::delete(&f.paths, &f.roots, &remaining, |_, _| {}, &stop).unwrap();
    assert_eq!((retry.deleted.len(), retry.failed.len()), (1, 0));
    assert!(retry.record_error.is_none());
    assert_eq!(batch::load_manifest(&record).unwrap().pending(), 0);
    assert_eq!(fs::read(slot.source.join("credits.txt")).unwrap(), b"keep");
}

#[test]
fn library_cleanup_respects_nonrecursive_and_removed_roots_at_delete_time() {
    let f = Folders::new();
    let songs = f.src.parent().unwrap();
    let http = songs.join("http");
    let other = songs.join("other");
    for parent in [&http, &other] {
        let copy = parent.join(BACKUPS).join("merge-test").join("song");
        fs::create_dir_all(&copy).unwrap();
        fs::write(copy.join("base.bms"), BASE).unwrap();
    }
    let stop = AtomicBool::default();
    let all = backups::Scope::Library;
    let mut roots = f.roots.clone();
    roots.push(PathEntry {
        path: display_path(&http),
        enabled: false,
        recursive: true,
        disable_ir: false,
    });
    let found = backups::find(&roots, &all, false, &Default::default(), &stop).unwrap();
    assert_eq!(found.slots.len(), 2, "overlapping roots count each backup once");
    roots[0].recursive = false;
    let nested = backups::find(&roots, &all, false, &Default::default(), &stop).unwrap();
    assert_eq!(
        nested.slots.len(),
        1,
        "the explicitly registered disabled subtree remains in scope"
    );
    let denied = backups::delete(&f.paths, &roots[..1], &nested, |_, _| {}, &stop).unwrap();
    assert_eq!((denied.deleted.len(), denied.failed.len()), (0, 1), "nested registration removed");
    let done = backups::delete(&f.paths, &roots, &found, |_, _| {}, &stop).unwrap();
    assert_eq!((done.deleted.len(), done.failed.len()), (1, 1));
    assert_eq!(fs::read(other.join(BACKUPS).join("merge-test/song/base.bms")).unwrap(), BASE);
}

#[cfg(any(unix, windows))]
#[test]
fn cleanup_rechecks_ancestor_links_after_preview() {
    let f = Folders::new();
    let dir = f.src.join("archives");
    fs::create_dir_all(dir.join(BACKUPS).join("merge-old/song")).unwrap();
    let stop = AtomicBool::default();
    let scope = backups::Scope::Library;
    let found = backups::find(&f.roots, &scope, false, &Default::default(), &stop).unwrap();
    assert_eq!(found.slots.len(), 1);
    let moved = f.paths.cache_dir.join("original");
    fs::rename(&dir, &moved).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&moved, &dir).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&dir)
            .arg(&moved)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        backups::find(&f.roots, &scope, false, &Default::default(), &stop)
            .unwrap()
            .slots
            .is_empty()
    );
    let result = backups::delete(&f.paths, &f.roots, &found, |_, _| {}, &stop).unwrap();
    assert_eq!((result.deleted.len(), result.failed.len()), (0, 1));
    assert!(moved.join(BACKUPS).join("merge-old/song").is_dir());
}

#[test]
fn a_batch_merge_that_stops_while_moving_files_keeps_its_backup_restorable() {
    let f = Folders::new();
    let songs = f.src.parent().unwrap();
    let (http, insane) = (songs.join("http"), songs.join("INSANE"));
    let (source, target) = (http.join("a"), insane.join("base"));
    for dir in [&source, &target] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("base.bms"), BASE).unwrap();
        fs::write(dir.join("kit.wav"), b"identical").unwrap();
    }
    fs::write(source.join("extra.bms"), HARD).unwrap();
    fs::write(source.join("other.bms"), b"#TITLE Mars\n#WAV01 mars.wav\n#00111:01\n").unwrap();
    fs::write(source.join("mars.wav"), b"other song").unwrap();
    let mut db = LibraryDatabase::open(&f.paths.library_db).unwrap();
    operations::scan_folder(&mut db, songs).unwrap();
    let original = Inventory::read(&source).unwrap();
    let stop = AtomicBool::new(false);
    let mut result =
        batch::preview(&f.paths, &f.roots, &http, &insane, false, &[], |_, _| {}, &stop).unwrap();
    assert_eq!(result.summary().ready, 1);
    // Keep `kit.wav`, the last file to move, from leaving the source folder.
    #[cfg(windows)]
    let lock = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        fs::File::options().read(true).share_mode(FILE_SHARE_READ).open(source.join("kit.wav"))
    }
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o555)).unwrap();
        if fs::write(source.join(".probe"), b"").is_ok() {
            fs::remove_file(source.join(".probe")).unwrap();
            fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).unwrap();
            eprintln!("skipped: folder permissions do not apply to this user");
            return;
        }
    }
    batch::apply(&f.paths, &f.roots, &mut result, |_, _| {}, &stop).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    drop(lock);
    let entry = &result.entries[0];
    assert!(matches!(entry.status, batch::Status::Failed));
    assert!(entry.error.as_deref().unwrap().contains("partial backup"), "{:?}", entry.error);
    let backup = entry.backup.clone().expect("the kept backup is listed on the failed row");
    let record = result.manifest.clone().unwrap();
    let manifest = batch::load_manifest(&record).unwrap();
    assert_eq!(manifest.entries.len(), 1);
    assert!(manifest.entries[0].failed && manifest.entries[0].backup == backup);
    assert_eq!(fs::read(target.join("extra.bms")).unwrap(), HARD);
    let report = batch::restore(&f.paths, &f.roots, &record, None, true, |_, _| {}, &stop).unwrap();
    assert_eq!((report.restored.len(), report.failed.len()), (1, 0));
    assert_eq!(Inventory::read(&source).unwrap(), original);
}

#[test]
fn apply_registers_all_charts_preserves_credits_and_restores_original_bytes() {
    let f = Folders::new();
    let original = Inventory::read(&f.src).unwrap();
    let candidates = candidates::list(&f.db, &f.roots, None).unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].shared, 1);
    assert_eq!(candidates[0].first_only + candidates[0].second_only, 1);
    let plan = f.preview();
    plan.ready().unwrap();
    assert_eq!(plan.duplicates, 2);
    assert_eq!(plan.routes[0].retained[Path::new("alias.bms")], Path::new("normal.bms"));
    assert_eq!(plan.routes[0].additions.len(), 1);
    assert!(plan.left_in_source.contains_key(Path::new("readme.txt")));
    assert!(!f.paths.library_db.with_extension("merge.lock").exists());
    let backup = operations::apply(&f.paths, &f.roots, &plan).unwrap();
    assert!(f.src.is_dir());
    assert!(backup.join("normal.bms").is_file());
    assert_eq!(fs::read(f.dst.join("normal.bms")).unwrap(), BASE);
    assert_eq!(
        fs::read(f.dst.join(&plan.routes[0].additions[Path::new("normal.bms")])).unwrap(),
        HARD
    );
    assert_eq!(fs::read(f.src.join("readme.txt")).unwrap(), b"append credits");
    assert!(candidates::list(&f.db, &f.roots, None).unwrap().is_empty());
    let ages: Vec<i64> =
        f.db.conn()
            .prepare("SELECT first_seen_at FROM chart_files ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
    assert_eq!(ages, [17, 17]);
    assert_eq!(operations::restore(&f.paths, &f.roots, &backup, false).unwrap(), f.src);
    fs::write(f.src.join("alias.bms"), b"occupied").unwrap();
    assert!(operations::restore(&f.paths, &f.roots, &backup, true).is_err());
    fs::remove_file(f.src.join("alias.bms")).unwrap();
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(Inventory::read(&f.src).unwrap(), original);
    assert_eq!(candidates::list(&f.db, &f.roots, None).unwrap().len(), 1);
}

#[test]
fn partial_restore_recreates_the_source_and_preserves_edited_residuals() {
    let f = Folders::new();
    fs::create_dir(f.src.join("empty")).unwrap();
    fs::write(f.src.join("preview.ogg"), b"unassigned").unwrap();
    let original = Inventory::read(&f.src).unwrap();
    let backup = operations::apply(&f.paths, &f.roots, &f.preview()).unwrap();
    assert_eq!(Inventory::read(&backup).unwrap(), original);
    fs::write(f.src.join("readme.txt"), b"edited after merge").unwrap();
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(fs::read(f.src.join("readme.txt")).unwrap(), b"edited after merge");
    fs::remove_dir_all(&f.src).unwrap();
    assert!(operations::restore(&f.paths, &[], &backup, true).is_err());
    operations::restore(&f.paths, &f.roots, &backup, false).unwrap();
    assert!(!f.src.exists());
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(Inventory::read(&f.src).unwrap(), original);
}

#[test]
fn partial_restore_recovers_a_legacy_backup_without_its_original_folder() {
    let f = Folders::new();
    let plan = f.preview();
    let backup = operations::apply(&f.paths, &f.roots, &plan).unwrap();
    let marker = backup.parent().unwrap().join("copy.partial-merge");
    fs::write(marker, b"partial song merge\n").unwrap();
    for p in plan.left_in_source.keys() {
        fs::remove_file(backup.join(p)).unwrap();
    }
    let retired = Inventory::read(&backup).unwrap();
    fs::remove_dir_all(&f.src).unwrap();
    operations::restore(&f.paths, &f.roots, &backup, false).unwrap();
    assert!(!f.src.exists());
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(Inventory::read(&f.src).unwrap(), retired);
}

#[test]
fn failed_retained_package_registration_rolls_back_only_a_new_publication() {
    let mut f = Folders::new();
    let dir = f._temp.path().join("downloads");
    fs::create_dir(&dir).unwrap();
    let plan = f.preview();
    let prepare = || operations::prepare_residual(&plan, &dir).unwrap().unwrap();
    let fail = |_: &mut LibraryDatabase, _: &Path| -> Result<()> {
        bail!("injected retained registration failure")
    };
    assert!(prepare().publish(&mut f.db, &f.roots, fail).is_err());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    let existing = prepare().publish(&mut f.db, &f.roots, |_, _| Ok(())).unwrap();
    assert!(prepare().publish(&mut f.db, &f.roots, fail).is_err());
    assert_eq!(fs::read(existing.join("readme.txt")).unwrap(), b"append credits");
}

#[test]
fn registration_failure_keeps_source_and_retry_reuses_copied_files() {
    let f = Folders::new();
    fs::write(f.src.join("README"), b"append").unwrap();
    fs::write(f.dst.join("README"), b"base").unwrap();
    let preview = f.preview();
    let original = Inventory::read(&f.src).unwrap();
    f.db.conn()
        .execute_batch(
            "CREATE TRIGGER merge_fixture_failure BEFORE INSERT ON chart_files
         BEGIN SELECT RAISE(ABORT, 'injected registration failure'); END;",
        )
        .unwrap();
    assert!(operations::apply(&f.paths, &f.roots, &preview).is_err());
    assert_eq!(Inventory::read(&f.src).unwrap(), original);
    f.db.conn().execute_batch("DROP TRIGGER merge_fixture_failure").unwrap();
    let retry = f.preview();
    retry.ready().unwrap();
    assert!(retry.routes[0].additions.is_empty());
    let before = Inventory::read(&f.dst).unwrap();
    let backup = operations::apply(&f.paths, &f.roots, &retry).unwrap();
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(Inventory::read(&f.src).unwrap(), original);
    assert_eq!(Inventory::read(&f.dst).unwrap(), before);
}

#[test]
fn merged_chart_still_resolves_profile_score_favorites_and_replay() {
    use crate::storage::collection_db::{CollectionDatabase, FavoriteHints};
    use crate::storage::migration::{migrate_collection_db, migrate_score_db};
    use crate::storage::score_db::{
        ScoreDatabase, ScoreKey, fixture_replay_slot, fixture_score_record,
    };
    let f = Folders::new();
    let profile = crate::paths::resolve_profile_paths(&f.paths, "default").unwrap();
    fs::create_dir_all(&profile.replay_dir).unwrap();
    migrate_score_db(&profile.score_db).unwrap();
    migrate_collection_db(&profile.collection_db).unwrap();
    let mut scores = ScoreDatabase::open(&profile.score_db).unwrap();
    let mut favorites = CollectionDatabase::open(&profile.collection_db).unwrap();
    let sha = bmz_chart::hash::compute_chart_identity(HARD).file_sha256;
    let hints = FavoriteHints::new("Hard", "", normalize_library_path(&f.src.to_string_lossy()));
    favorites.upsert_favorite_chart(sha, &hints, 1).unwrap();
    favorites.upsert_favorite_song(sha, &hints, 1).unwrap();
    let mut record = fixture_score_record(2, bmz_core::clear::ClearType::Normal);
    record.chart_sha256 = sha;
    scores.insert_score(&record).unwrap();
    let mut slot = fixture_replay_slot(1, 2);
    slot.chart_sha256 = sha;
    fs::write(profile.root_dir.join(&slot.replay_path), b"stored replay").unwrap();
    scores.upsert_replay_slot(&slot).unwrap();
    let preview = f.preview();
    operations::apply(&f.paths, &f.roots, &preview).unwrap();
    let chart_id =
        f.db.chart_id_by_chart_file_path(
            &f.dst.join(&preview.routes[0].additions[Path::new("normal.bms")]),
        )
        .unwrap()
        .unwrap();
    let moved = f.db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
    let key = ScoreKey::new(moved, record.ln_policy);
    assert_eq!(scores.best_scores_for_charts(&[key]).unwrap().len(), 1);
    let replay = scores.replay_slot(key, 1).unwrap().unwrap();
    assert_eq!(fs::read(profile.root_dir.join(replay.replay_path)).unwrap(), b"stored replay");
    assert!(favorites.is_favorite_chart(moved).unwrap());
    assert_eq!(
        crate::screens::select_model::favorite_song_representatives_for_folder(
            &f.db,
            &favorites,
            &normalize_library_path(&f.dst.to_string_lossy())
        )
        .unwrap(),
        [sha]
    );
}

#[test]
fn matching_placeholder_charts_cannot_anchor_manual_or_download_merges() {
    let mut f = Folders::new();
    fs::remove_file(f.src.join("alias.bms")).unwrap();
    let placeholder = b"#TITLE unused\n#BPM 120\n";
    for dir in [&f.src, &f.dst] {
        fs::write(dir.join("empty.bms"), b"").unwrap();
        fs::write(dir.join("template.bms"), placeholder).unwrap();
    }
    let mut config = AppConfig::default().scan;
    config.use_everything = false;
    scan_song_roots(&mut f.db, &f.roots, &config, 20, true).unwrap();
    assert!(candidates::list(&f.db, &f.roots, None).unwrap().is_empty());
    let plan = f.preview();
    assert_eq!(plan.shared_playable_charts, 0);
    assert!(operations::apply(&f.paths, &f.roots, &plan).is_err());
    for bytes in [b"".as_slice(), placeholder.as_slice()] {
        let id = bmz_chart::hash::compute_chart_identity(bytes);
        let md5 = crate::storage::common::hash_to_hex(&id.file_md5);
        assert!(
            candidates::destinations(&f.db, &f.roots, &[md5], &[id.file_sha256])
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn archive_root_and_entry_paths_are_excluded_but_literal_exclamation_is_allowed() {
    let f = Folders::new();
    let common = normalize_library_path(&f.src.to_string_lossy());
    let mut old = common.clone();
    for (suffix, expected) in [(".zip!", 0), (".zip!/song", 0), ("!", 1)] {
        let new = format!("{common}{suffix}");
        f.db.conn()
            .execute("UPDATE charts SET folder_path=?1 WHERE folder_path=?2", [&new, &old])
            .unwrap();
        assert_eq!(candidates::list(&f.db, &f.roots, None).unwrap().len(), expected);
        old = new;
    }
}

#[test]
fn stale_previews_and_different_resources_never_retire_a_folder() {
    let f = Folders::new();
    let original = f.preview();
    fs::write(f.src.join("kit.wav"), b"replacement").unwrap();
    let error = operations::apply(&f.paths, &f.roots, &original).unwrap_err();
    assert!(error.to_string().contains("stale"), "{error}");
    let conflict = f.preview();
    assert!(conflict.conflicts.iter().any(|v| v.contains("different contents")));
    assert!(operations::apply(&f.paths, &f.roots, &conflict).is_err());
    assert!(f.src.exists());
    assert_eq!(fs::read(f.dst.join("kit.wav")).unwrap(), b"identical");
    fs::rename(f.src.join("kit.wav"), f.src.join("kit.ogg")).unwrap();
    assert!(f.preview().left_in_source.values().any(|v| v.contains("alternate resource")));
}

#[test]
fn missing_resources_conditional_charts_nested_and_unregistered_folders_are_blocked() {
    let f = Folders::new();
    fs::write(f.src.join("append.bms"), b"#TITLE diff\n#WAV01 missing.wav\n#00111:01\n").unwrap();
    assert!(f.preview().left_in_source.values().any(|v| v.contains("missing resource")));
    fs::write(
        f.src.join("append.bms"),
        b"#TITLE diff\n#RANDOM 2\n#IF 1\n#BPM 140\n#ENDIF\n#ENDRANDOM\n",
    )
    .unwrap();
    assert!(f.preview().left_in_source.values().any(|v| v.contains("conditional")));
    assert!(
        plan_existing(&f.src, &f.dst, &f.db, &[], &[])
            .unwrap()
            .conflicts
            .iter()
            .any(|v| v.contains("outside"))
    );
    fs::create_dir(f.src.join("nested")).unwrap();
    fs::write(f.src.join("nested/chart.bmc"), BASE).unwrap();
    assert!(
        plan_existing(&f.src, &f.dst, &f.db, &f.roots, &[])
            .unwrap_err()
            .to_string()
            .contains("nested song")
    );
    assert!(plan_existing(&f.src, &f.src, &f.db, &f.roots, &[]).is_err());
}

#[test]
fn package_requires_verified_identity_and_one_physical_base() {
    use crate::song_download::{ChartDownloadIdentity, plan_package};
    let f = Folders::new();
    let append = f.paths.cache_dir.join("package");
    fs::create_dir_all(append.join("wrapper")).unwrap();
    fs::write(append.join("wrapper/new.bms"), HARD).unwrap();
    let identity = bmz_chart::hash::compute_chart_identity(HARD);
    let requested =
        ChartDownloadIdentity { sha256: Some(identity.file_sha256), md5: Some(identity.file_md5) };
    let base = crate::storage::common::hash_to_hex(
        &bmz_chart::hash::compute_chart_identity(BASE).file_md5,
    );
    assert!(
        plan_package(&f.db, &f.roots, &requested, std::slice::from_ref(&base), &append, &[])
            .unwrap()
            .ready()
            .unwrap_err()
            .to_string()
            .contains("2 matching")
    );
    // The registration still points to the copy, but the bytes on disk no longer match.
    fs::write(f.src.join("alias.bms"), b"#TITLE changed").unwrap();
    fs::write(f.src.join("normal.bms"), b"#TITLE changed too").unwrap();
    let plan = plan_package(&f.db, &f.roots, &requested, std::slice::from_ref(&base), &append, &[])
        .unwrap();
    plan.ready().unwrap();
    assert_eq!(plan.destination, f.dst);
    assert!(!f.dst.join("new.bms").exists());
    fs::write(append.join("wrapper/empty.bms"), b"").unwrap();
    let empty = ChartDownloadIdentity { sha256: Some(Sha256::digest(b"").into()), md5: None };
    assert!(
        plan_package(&f.db, &f.roots, &empty, &[base], &append, &[])
            .unwrap()
            .conflicts
            .iter()
            .any(|reason| reason.contains("no playable notes"))
    );
    assert!(
        plan_package(&f.db, &f.roots, &ChartDownloadIdentity::default(), &[], &append, &[])
            .is_err()
    );
}

#[test]
fn routes_two_songs_independently_and_restores_only_retired_files() {
    let mut f = Folders::new();
    let moon = f.dst.with_file_name("moon");
    fs::create_dir(&moon).unwrap();
    let base = b"#TITLE Moon\n#BPM 130\n#WAV01 bell.wav\n#00111:01\n";
    for folder in [&f.src, &moon] {
        fs::write(folder.join("moon.bms"), base).unwrap();
        fs::write(folder.join("bell.wav"), b"other song").unwrap();
    }
    fs::write(
        f.src.join("moon-hard.bms"),
        b"#TITLE Moon [HARD]\n#BPM 130\n#WAV01 bell.wav\n#00213:0102\n",
    )
    .unwrap();
    fs::write(f.src.join("lost.bms"), b"#TITLE Different recording\n#WAV01 kit.wav\n#00111:01\n")
        .unwrap();
    fs::write(f.src.join("preview.ogg"), b"unknown song").unwrap();
    fs::write(f.src.join("unclaimed.ogg"), b"unused").unwrap();
    let scan = AppConfig::default().scan;
    scan_song_roots(&mut f.db, &f.roots, &scan, 19, true).unwrap();
    let plan = f.preview();
    plan.ready().unwrap();
    assert_eq!(plan.routes.len(), 2);
    let moon_route = plan.routes.iter().find(|r| r.destination == moon).unwrap();
    assert_eq!(moon_route.charts.len(), 2);
    assert!(plan.undefined_references[Path::new("moon-hard.bms")] > 0);
    for name in ["lost.bms", "kit.wav", "preview.ogg", "unclaimed.ogg", "readme.txt"] {
        assert!(plan.left_in_source.contains_key(Path::new(name)), "{name}");
    }
    let before = Inventory::read(&f.src).unwrap();
    let backup = operations::apply(&f.paths, &f.roots, &plan).unwrap();
    assert!(moon.join("moon-hard.bms").is_file());
    assert!(!f.dst.join("moon-hard.bms").exists());
    for path in plan.left_in_source.keys() {
        assert!(f.src.join(path).is_file());
    }
    assert!(!f.src.join("moon.bms").exists());
    for dst in [&f.dst, &moon] {
        assert!(!dst.join("preview.ogg").exists() && !dst.join("unclaimed.ogg").exists());
    }
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(Inventory::read(&f.src).unwrap(), before);
}

#[test]
fn remix_needs_its_own_recording_even_when_all_samples_match() {
    let f = Folders::new();
    for title in ["Base -Dream remix- (7H)", "Base [31mix]", "Base (P.S.Edit)"] {
        let chart = format!("#TITLE {title}\n#WAV01 kit.wav\n#00213:01\n");
        fs::write(f.src.join("normal.bms"), chart).unwrap();
        let plan = f.preview();
        plan.ready().unwrap();
        assert!(plan.left_in_source[Path::new("normal.bms")].contains("unverified recording"));
        assert!(plan.left_in_source.contains_key(Path::new("kit.wav")));
    }
}

#[test]
fn mixed_destination_with_common_chart_and_identical_keys_is_not_a_song_anchor() {
    let f = Folders::new();
    fs::write(f.dst.join("other.bms"), b"#TITLE Other tune\n#WAV01 kit.wav\n#00111:01\n").unwrap();
    let plan = f.preview();
    plan.ready().unwrap();
    assert!(plan.routes[0].charts.contains_key(Path::new("alias.bms")));
    assert!(plan.routes[0].additions.is_empty());
    assert!(plan.left_in_source[Path::new("normal.bms")].contains("unverified song families"));
    fs::write(f.src.join("preview.ogg"), b"source preview").unwrap();
    assert!(f.preview().ready().is_err());
    fs::write(f.dst.join("preview.ogg"), b"other preview").unwrap();
    assert!(f.preview().ready().is_err());
    fs::write(f.dst.join("preview.ogg"), b"source preview").unwrap();
    fs::write(f.dst.join("unrelated.bmson"), b"invalid JSON").unwrap();
    let plan = f.preview();
    plan.ready().unwrap();
    let backup = operations::apply(&f.paths, &f.roots, &plan).unwrap();
    assert!(f.src.join("preview.ogg").is_file());
    assert!(f.src.join("normal.bms").is_file() && !f.src.join("alias.bms").exists());
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(fs::read(f.src.join("alias.bms")).unwrap(), BASE);
}

#[test]
fn matching_chart_can_keep_existing_visual_gaps_but_not_missing_audio_or_new_gaps() {
    let f = Folders::new();
    let chart = b"#TITLE Base\n#STAGEFILE absent.png\n#BMP01 clip.mpg\n#WAV01 kit.wav\n#00111:01\n#00104:01\n";
    for dir in [&f.src, &f.dst] {
        fs::write(dir.join("shared.bms"), chart).unwrap();
    }
    let path = Path::new("shared.bms");
    let plan = f.preview();
    assert_eq!(
        plan.preexisting_missing_visuals[path],
        [PathBuf::from("absent.png"), PathBuf::from("clip.mpg")].into()
    );
    assert!(plan.routes[0].retained.contains_key(path));
    fs::write(f.src.join("preview.ogg"), b"another song").unwrap();
    assert!(f.preview().left_in_source.contains_key(path));
    fs::remove_file(f.src.join("preview.ogg")).unwrap();
    fs::write(f.src.join("unique.bms"), [chart.as_slice(), b"\n#COMMENT unique"].concat()).unwrap();
    assert!(f.preview().left_in_source.contains_key(Path::new("unique.bms")));
    for dir in [&f.src, &f.dst] {
        fs::remove_file(dir.join("kit.wav")).unwrap();
    }
    assert!(f.preview().left_in_source.contains_key(path));
}

#[test]
fn preferred_directory_breaks_only_an_equivalent_tie_and_lists_the_selected_previews() {
    use crate::song_download::{ChartDownloadIdentity, plan_package};
    let f = Folders::new();
    for (dir, preview) in [(&f.src, "preview-a.ogg"), (&f.dst, "preview-b.ogg")] {
        fs::write(dir.join(preview), b"preview").unwrap();
    }
    let package = f.paths.cache_dir.join("package");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("base.bms"), BASE).unwrap();
    fs::write(package.join("kit.wav"), b"identical").unwrap();
    let identity = ChartDownloadIdentity {
        sha256: Some(bmz_chart::hash::compute_chart_identity(BASE).file_sha256),
        md5: None,
    };
    let run =
        |roots: &[PathBuf]| plan_package(&f.db, &f.roots, &identity, &[], &package, roots).unwrap();
    let ambiguous = run(&[]);
    let options = &ambiguous.tied_candidates[Path::new("base.bms")];
    assert_eq!(options.len(), 2);
    assert!(options.iter().any(|o| o.destination == f.dst
        && o.reason == "chart SHA-256"
        && o.preview.as_deref() == Some(Path::new("preview-b.ogg"))));
    assert!(ambiguous.ready().is_err());
    assert!(run(&[f.dst.parent().unwrap().to_owned(), f.dst.clone()]).ready().is_err());
    assert!(run(std::slice::from_ref(&package)).ready().is_err());
    assert_eq!(run(&[f.src.clone(), f.dst.clone()]).destination, f.src);
    let selected = run(&[package.clone(), f.dst.clone(), f.src.clone()]);
    selected.ready().unwrap();
    assert_eq!(selected.destination, f.dst);
    assert_eq!(selected.tied_candidates, ambiguous.tied_candidates);
    fs::remove_file(package.join("kit.wav")).unwrap();
    fs::write(f.dst.join("kit.wav"), b"different recording").unwrap();
    let conflicting = run(&[package.clone(), f.dst.clone(), f.src.clone()]);
    assert!(conflicting.ready().is_err());
    assert_eq!(conflicting.tied_candidates[Path::new("base.bms")].len(), 2);
}

#[test]
fn explicitly_referenced_preview_accompanies_its_chart() {
    let f = Folders::new();
    fs::write(
        f.src.join("normal.bms"),
        b"#TITLE Base [Hard]\n#PREVIEW trailer.ogg\n#WAV01 kit.wav\n#00213:01\n",
    )
    .unwrap();
    fs::write(f.src.join("trailer.ogg"), b"declared preview").unwrap();
    fs::write(f.src.join("preview.ogg"), b"unattributed preview").unwrap();
    let plan = f.preview();
    plan.ready().unwrap();
    assert!(plan.routes[0].additions.contains_key(Path::new("trailer.ogg")));
    assert!(plan.left_in_source.contains_key(Path::new("preview.ogg")));
    operations::apply(&f.paths, &f.roots, &plan).unwrap();
    assert!(f.dst.join("trailer.ogg").is_file() && !f.dst.join("preview.ogg").exists());
    assert!(f.src.join("preview.ogg").is_file() && !f.src.join("trailer.ogg").exists());
}

#[test]
fn absent_wav_and_bmp_definitions_do_not_change_an_identical_chart() {
    let f = Folders::new();
    fs::remove_file(f.src.join("readme.txt")).unwrap();
    let same = b"#TITLE Base\n#WAV01 kit.wav\n#00111:0102\n#00204:07\n";
    for d in [&f.src, &f.dst] {
        fs::write(d.join("shared.bms"), same).unwrap();
    }
    let plan = f.preview();
    plan.ready().unwrap();
    assert!(plan.undefined_references[Path::new("shared.bms")] >= 2);
    assert!(plan.left_in_source.is_empty());
    let backup = operations::apply(&f.paths, &f.roots, &plan).unwrap();
    assert!(!f.src.exists());
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(fs::read(f.src.join("shared.bms")).unwrap(), same);
}
