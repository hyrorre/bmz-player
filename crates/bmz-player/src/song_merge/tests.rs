use super::*;
use crate::config::app_config::{AppConfig, PathEntry};
use crate::paths::{AppPaths, normalize_library_path};
use crate::storage::{migration::migrate_library_db, scan::scan_song_roots};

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

impl Folders {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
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
        }];
        db.set_configured_song_roots(&roots).unwrap();
        let mut scan = AppConfig::default().scan;
        scan.use_everything = false;
        scan_song_roots(&mut db, &roots, &scan, 17, true).unwrap();
        Self { _temp: temp, paths, roots, db, src, dst }
    }
    fn preview(&self) -> MergePlan {
        plan_existing(&self.src, &self.dst, &self.db, &self.roots).unwrap()
    }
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
    assert_eq!(plan.retained[Path::new("alias.bms")], Path::new("normal.bms"));
    assert_eq!(plan.additions.len(), 2);
    assert!(!f.paths.library_db.with_extension("merge.lock").exists());
    let backup = operations::apply(&f.paths, &f.roots, &plan).unwrap();
    assert!(!f.src.exists());
    assert_eq!(Inventory::read(&backup).unwrap(), original);
    assert_eq!(fs::read(f.dst.join("normal.bms")).unwrap(), BASE);
    assert_eq!(fs::read(f.dst.join(&plan.additions[Path::new("normal.bms")])).unwrap(), HARD);
    assert_eq!(
        fs::read(f.dst.join(&plan.additions[Path::new("readme.txt")])).unwrap(),
        b"append credits"
    );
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
    assert!(!f.src.exists());
    fs::create_dir(&f.src).unwrap();
    assert!(operations::restore(&f.paths, &f.roots, &backup, true).is_err());
    fs::remove_dir(&f.src).unwrap();
    operations::restore(&f.paths, &f.roots, &backup, true).unwrap();
    assert_eq!(Inventory::read(&f.src).unwrap(), original);
    assert_eq!(candidates::list(&f.db, &f.roots, None).unwrap().len(), 1);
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
    assert!(retry.additions.is_empty());
    let before = Inventory::read(&f.dst).unwrap();
    let backup = operations::apply(&f.paths, &f.roots, &retry).unwrap();
    assert_eq!(Inventory::read(&backup).unwrap(), original);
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
        f.db.chart_id_by_chart_file_path(&f.dst.join(&preview.additions[Path::new("normal.bms")]))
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
    assert!(f.preview().conflicts.iter().any(|v| v.contains("alternate resource")));
}

#[test]
fn missing_resources_conditional_charts_nested_and_unregistered_folders_are_blocked() {
    let f = Folders::new();
    fs::write(f.src.join("append.bms"), b"#TITLE diff\n#WAV01 missing.wav\n#00111:01\n").unwrap();
    assert!(f.preview().conflicts.iter().any(|v| v.contains("missing resource")));
    fs::write(
        f.src.join("append.bms"),
        b"#TITLE diff\n#RANDOM 2\n#IF 1\n#BPM 140\n#ENDIF\n#ENDRANDOM\n",
    )
    .unwrap();
    assert!(f.preview().conflicts.iter().any(|v| v.contains("conditional")));
    assert!(
        plan_existing(&f.src, &f.dst, &f.db, &[])
            .unwrap()
            .conflicts
            .iter()
            .any(|v| v.contains("outside"))
    );
    fs::create_dir(f.src.join("nested")).unwrap();
    fs::write(f.src.join("nested/chart.bmc"), BASE).unwrap();
    assert!(plan(&f.src, &f.dst, &f.db, None).unwrap_err().to_string().contains("nested song"));
    assert!(plan(&f.src, &f.src, &f.db, None).is_err());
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
        plan_package(&f.db, &f.roots, &requested, std::slice::from_ref(&base), &append)
            .unwrap_err()
            .to_string()
            .contains("2 matching")
    );
    // The registration still points to the copy, but the bytes on disk no longer match.
    fs::write(f.src.join("alias.bms"), b"#TITLE changed").unwrap();
    fs::write(f.src.join("normal.bms"), b"#TITLE changed too").unwrap();
    let plan =
        plan_package(&f.db, &f.roots, &requested, std::slice::from_ref(&base), &append).unwrap();
    plan.ready().unwrap();
    assert_eq!(plan.destination, f.dst);
    assert!(!f.dst.join("new.bms").exists());
    fs::write(append.join("wrapper/empty.bms"), b"").unwrap();
    let empty = ChartDownloadIdentity { sha256: Some(Sha256::digest(b"").into()), md5: None };
    assert!(
        plan_package(&f.db, &f.roots, &empty, &[base], &append)
            .unwrap()
            .conflicts
            .iter()
            .any(|reason| reason.contains("no playable notes"))
    );
    assert!(
        plan_package(&f.db, &f.roots, &ChartDownloadIdentity::default(), &[], &append).is_err()
    );
}
