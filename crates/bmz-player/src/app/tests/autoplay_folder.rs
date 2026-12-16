use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use bmz_chart::import::{BmsRandomSource, import_bms_chart_with_random_source};

const SOURCE_URL: &str = "https://example.com/insane/";

fn register(boot: &mut bootstrap::BootstrappedApp, name: &str) -> (i64, String) {
    let bms = format!("#TITLE {name}\n#BPM 120\n#00111:01\n");
    let path = boot.app_paths.data_dir.join(format!("{name}.bms"));
    std::fs::write(&path, &bms).unwrap();
    let imported = import_bms_chart_with_random_source(
        &path,
        BmsRandomSource::Choices { random: vec![], switches: vec![] },
        true,
    )
    .unwrap();
    let md5 = crate::storage::common::hash_to_hex(&imported.chart.identity.file_md5);
    let chart_id = boot
        .library_db
        .upsert_chart_import(&crate::storage::library_db::ChartImportRecord {
            root_id: None,
            file_path: &path,
            file_size: bms.len() as u64,
            modified_at: 1,
            scanned_at: 1,
            chart: &imported.chart,
        })
        .unwrap();
    (chart_id, md5)
}

fn table_entry(level: &str, md5: &str) -> crate::difficulty_table::FetchedTableEntry {
    crate::difficulty_table::FetchedTableEntry {
        level: level.to_string(),
        md5: md5.to_string(),
        ..Default::default()
    }
}

fn table_boot() -> (ProfileTestDir, bootstrap::BootstrappedApp, [i64; 3]) {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let (first, first_md5) = register(&mut boot, "first");
    let (second, second_md5) = register(&mut boot, "second");
    let (third, third_md5) = register(&mut boot, "third");
    boot.library_db
        .upsert_difficulty_table(&crate::difficulty_table::FetchedDifficultyTable {
            source_url: SOURCE_URL.to_string(),
            head_url: format!("{SOURCE_URL}header.json"),
            name: "Insane".to_string(),
            symbol: "★".to_string(),
            level_order: vec!["1".to_string(), "2".to_string()],
            entries: vec![
                table_entry("1", &first_md5),
                table_entry("1", &second_md5),
                // 同じ譜面が複数の段に載っていても1回だけ流す。
                table_entry("2", &first_md5),
                table_entry("2", &third_md5),
                // ライブラリに無い譜面は流せない。
                table_entry("2", &"0".repeat(32)),
            ],
            courses: Vec::new(),
            fetched_at: 0,
        })
        .unwrap();
    boot.app_config.tables.sources = vec![crate::config::app_config::DifficultyTableSource {
        url: SOURCE_URL.to_string(),
        enabled: true,
    }];
    (data, boot, [first, second, third])
}

fn virtual_folders(
    boot: &bootstrap::BootstrappedApp,
) -> Result<crate::screens::select_model::VirtualFolderCatalog, String> {
    crate::screens::select_model::VirtualFolderCatalog::load(&boot.profile_paths.root_dir)
        .map_err(|error| error.to_string())
}

#[test]
fn archive_folder_autoplay_follows_groups_and_stops_below_song_folders() {
    use std::io::Write;

    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let archive = boot.app_paths.data_dir.join("pack.zip");
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    for (entry, title) in [
        ("group_a/song/chart.bms", "Group"),
        ("group_a/song/sabun/chart.bms", "Hidden"),
        ("group_b/subgroup/song/chart.bms", "Deep"),
        ("group_c/song/chart.bms", "Shallow"),
    ] {
        writer.start_file(entry, zip::write::SimpleFileOptions::default()).unwrap();
        writer.write_all(format!("#TITLE {title}\n#BPM 120\n#00111:01\n").as_bytes()).unwrap();
    }
    writer.finish().unwrap();
    boot.app_config.songs.roots = vec![PathEntry {
        path: boot.app_paths.data_dir.to_string_lossy().into_owned(),
        enabled: true,
        recursive: true,
        disable_ir: false,
    }];
    let report = crate::storage::scan::scan_song_roots(
        &mut boot.library_db,
        &boot.app_config.songs.roots,
        &boot.app_config.scan,
        1,
        false,
    )
    .unwrap();
    assert_eq!(report.summary.imported, 4);
    let source = SelectListSource::from(&boot);
    let catalog = virtual_folders(&boot);
    let archive_path = format!("{}!", crate::storage::library_db::library_path_key(&archive));
    let item = SelectItem::Folder {
        path: archive_path.clone(),
        name: "pack".into(),
        kind: SelectRowKind::Folder,
        summary: None,
    };
    let ids = autoplay_folder_chart_ids(&source, &catalog, [&item]).unwrap();
    assert_eq!(ids.len(), 3);
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 3);
    let visible_folders = ["group_a/song", "group_b/subgroup/song", "group_c/song"]
        .map(|entry| format!("{archive_path}/{entry}"));
    let expected_ids = boot
        .library_db
        .list_charts_in_folders(&visible_folders.iter().map(String::as_str).collect::<Vec<_>>())
        .unwrap()
        .into_iter()
        .map(|chart| chart.chart_id)
        .collect::<HashSet<_>>();
    assert_eq!(ids.iter().copied().collect::<HashSet<_>>(), expected_ids);
    let listed = build_select_items_for_stack(&source, &catalog, &[archive_path], &[]).unwrap();
    let mut from_items = autoplay_folder_chart_ids(&source, &catalog, &listed).unwrap();
    let mut expected = ids;
    from_items.sort_unstable();
    expected.sort_unstable();
    assert_eq!(from_items, expected);

    for (folder, title) in [("/group_a/song", "Group"), ("/group_c/song", "Shallow")] {
        let same_folder = same_folder_path(&format!(
            "{}!{folder}",
            crate::storage::library_db::library_path_key(&archive)
        ));
        let items = build_select_items_for_stack(&source, &catalog, &[same_folder], &[]).unwrap();
        assert_eq!(items.len(), 1);
        assert!(matches!(&items[0], SelectItem::Chart(row) if row.display_title() == title));
    }
}

#[test]
fn table_folder_autoplay_walks_every_level_once_per_chart() {
    let (_data, boot, [first, second, third]) = table_boot();
    let source = SelectListSource::from(&boot);
    let catalog = virtual_folders(&boot);
    let root = build_select_items_for_stack(&source, &catalog, &[], &[]).unwrap();
    let table = root
        .iter()
        .find(|item| {
            matches!(item, SelectItem::Folder { kind: SelectRowKind::TableFolder, path, .. }
                if path.contains(SOURCE_URL))
        })
        .expect("table folder row");
    assert!(autoplay_folder_row_supported(table));

    let chart_ids = autoplay_folder_chart_ids(&source, &catalog, [table]).unwrap();

    let mut sorted = chart_ids.clone();
    sorted.sort_unstable();
    let mut expected = vec![first, second, third];
    expected.sort_unstable();
    assert_eq!(sorted, expected);
    // 段の順にたどる。
    assert_eq!(chart_ids.last(), Some(&third));
}

#[cfg(windows)]
pub(super) fn folder_autoplay_app(
    event_loop: &EventLoop<AppUserEvent>,
) -> (ProfileTestDir, Box<WinitApp>, [i64; 3]) {
    let (data, mut boot, chart_ids) = table_boot();
    boot.app_config.input.gamepad_enabled = false;
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        maintenance_tx,
        None,
    )
    .unwrap();
    app.viewer_mode = false;
    app.viewer_waiting = false;
    (data, app, chart_ids)
}

/// 選曲画面から難易度表フォルダのAutoplayを始め、最初の曲のPlayへ入る。
#[cfg(windows)]
pub(super) fn enter_first_folder_autoplay_chart(app: &mut WinitApp, first: i64) {
    app.select.select_items = build_select_items_for_stack(
        &SelectListSource::from(&app.boot),
        &app.select.virtual_folders,
        &[],
        &[],
    )
    .unwrap();
    app.select.selected_index = app
        .select
        .select_items
        .iter()
        .position(|item| {
            matches!(item, SelectItem::Folder { kind: SelectRowKind::TableFolder, path, .. }
                if path.contains(SOURCE_URL))
        })
        .unwrap();
    assert_eq!(app.view_state(), AppViewState::Select);
    app.start_autoplay_folder_selected();
    assert_eq!(app.view_state(), AppViewState::Decide);
    let decide = app.play.pending_decide.take().unwrap();
    assert_eq!(decide.chart_id, first);
    assert!(decide.options.autoplay);
    app.enter_play_scene(decide.chart_id, decide.options, decide.snapshot);
    assert_eq!(app.view_state(), AppViewState::Play);
    assert_eq!(app.play.last_started_chart_id, Some(first));
}

/// 音声や実時間を待たずに、Playの終了演出から遷移させる。
#[cfg(windows)]
pub(super) fn folder_autoplay_ending() -> PlayEndingTransition {
    result_play_ending(Instant::now(), false, false, PlayEndingCompletion::AdvanceAutoplayFolder)
}

#[cfg(windows)]
#[test]
#[ignore = "requires an isolated Winit event loop; run alone"]
fn folder_autoplay_enters_decide_once_and_returns_to_select() {
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let (_data, mut app, [first, second, third]) = folder_autoplay_app(&event_loop);
    for cancel in [false, true] {
        enter_first_folder_autoplay_chart(&mut app, first);
        if !cancel {
            let session = app.select.autoplay_folder.as_ref().unwrap();
            assert_eq!(session.chart_ids[session.next_index], second);
            std::fs::remove_file(app.boot.app_paths.data_dir.join("second.bms")).unwrap();
        }

        app.play.play_ending = Some(folder_autoplay_ending());
        if cancel {
            assert!(app.stop_play_like_escape("test Escape during play ending"));
        }
        app.finish_play_ending();
        if !cancel {
            assert_eq!(app.view_state(), AppViewState::Play);
            assert_eq!(app.play.last_started_chart_id, Some(third));
            assert!(app.play.pending_decide.is_none());
            assert!(app.result.finished_play.is_none());
            app.play.play_ending = Some(folder_autoplay_ending());
            app.finish_play_ending();
        } else {
            assert_eq!(app.play.last_started_chart_id, Some(first));
        }
        assert_eq!(app.view_state(), AppViewState::Select);
        assert!(app.select.autoplay_folder.is_none());
        assert!(app.result.finished_play.is_none());
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires an isolated Winit event loop; run alone"]
fn folder_autoplay_retire_controls_cancel_the_queue_during_the_ending() {
    use winit::platform::windows::EventLoopBuilderExtWindows;

    // 既定のキー割り当ては Q / W / E が E1 / E2 / E3。コントローラーと同じ入口で処理する。
    fn route(app: &mut WinitApp, key: &str, pressed: bool) {
        let input = app.test_input(&PhysicalControl::KeyboardKey(key.into()), pressed, false);
        app.route_gamepad_button(&input);
    }

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let (_data, mut app, [first, second, _]) = folder_autoplay_app(&event_loop);
    // 0: E2+E3、1: E1+E2 長押し、2: E1+E2 を長押しの途中で離す。
    for gesture in 0..3 {
        enter_first_folder_autoplay_chart(&mut app, first);
        app.play.play_ending = Some(folder_autoplay_ending());
        if gesture == 0 {
            // 最初の E2 は終了待ちを飛ばすだけで、続く E3 で中断が成立する。
            route(&mut app, "W", true);
            route(&mut app, "E", true);
        } else {
            route(&mut app, "Q", true);
            route(&mut app, "W", true);
            assert!(app.play.play_exit_hold_started_at.is_some());
            // 退出フェードが終わっても、長押しの途中は次の曲へ進まない。
            app.play.play_ending.as_mut().unwrap().fadeout_started_at =
                Some(Instant::now() - Duration::from_secs(60));
            app.advance_play_ending();
            assert_eq!(
                app.play.play_ending.as_ref().map(|ending| ending.completion),
                Some(PlayEndingCompletion::AdvanceAutoplayFolder)
            );
            assert_eq!(app.play.last_started_chart_id, Some(first));
            if gesture == 1 {
                app.play.play_exit_hold_started_at = Some(Instant::now() - Duration::from_secs(60));
                app.advance_play_ending();
            } else {
                route(&mut app, "W", false);
                assert!(app.play.play_exit_hold_started_at.is_none());
                app.advance_play_ending();
                assert_eq!(app.view_state(), AppViewState::Play);
                assert_eq!(app.play.last_started_chart_id, Some(second));
                assert!(app.select.autoplay_folder.is_some());
                app.abort_pending_play_start();
                continue;
            }
        }
        let ending = app.play.play_ending.as_ref().unwrap();
        assert_eq!(ending.completion, PlayEndingCompletion::Select);
        assert!(ending.fadeout_started_at.is_some());
        app.finish_play_ending();
        assert_eq!(app.view_state(), AppViewState::Select);
        assert_eq!(app.play.last_started_chart_id, Some(first));
        assert!(app.select.autoplay_folder.is_none());
    }
}

#[test]
fn autoplay_from_a_chart_row_cycles_the_open_list_from_the_cursor() {
    let (_data, boot, [first, second, _]) = table_boot();
    let source = SelectListSource::from(&boot);
    let catalog = virtual_folders(&boot);
    let folder_path = |items: &[SelectItem], name: &str| {
        items
            .iter()
            .find_map(|item| match item {
                SelectItem::Folder { path, name: row_name, .. }
                    if path.contains(SOURCE_URL) && row_name.contains(name) =>
                {
                    Some(path.clone())
                }
                _ => None,
            })
            .unwrap()
    };
    let root = build_select_items_for_stack(&source, &catalog, &[], &[]).unwrap();
    let table =
        build_select_items_for_stack(&source, &catalog, &[folder_path(&root, "")], &[]).unwrap();
    let level_one =
        build_select_items_for_stack(&source, &catalog, &[folder_path(&table, "★1")], &[]).unwrap();
    let chart_ids_of = |items: &[SelectItem]| {
        items
            .iter()
            .filter_map(|item| match item {
                SelectItem::Chart(row) => row.chart.as_ref().map(|chart| chart.chart_id),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let listed = chart_ids_of(&level_one);
    assert_eq!(listed.len(), 2);
    let cursor = level_one
        .iter()
        .position(|item| matches!(item, SelectItem::Chart(row) if row.chart.as_ref().is_some_and(|chart| chart.chart_id == listed[1])))
        .unwrap();

    let rotated = level_one[cursor..].iter().chain(&level_one[..cursor]);
    let chart_ids = autoplay_folder_chart_ids(&source, &catalog, rotated).unwrap();

    assert_eq!(chart_ids, vec![listed[1], listed[0]]);
    let mut sorted = chart_ids.clone();
    sorted.sort_unstable();
    let mut expected = vec![first, second];
    expected.sort_unstable();
    assert_eq!(sorted, expected);
}

#[test]
fn autoplay_folder_skips_rows_without_charts_to_walk() {
    for kind in [
        SelectRowKind::CourseFolder,
        SelectRowKind::Command,
        SelectRowKind::NewSongFolder,
        SelectRowKind::SettingsRoot,
        SelectRowKind::SettingsFolder,
    ] {
        let item = SelectItem::Folder {
            path: "bmz-command:test".into(),
            name: "test".into(),
            kind,
            summary: None,
        };
        assert!(!autoplay_folder_row_supported(&item), "{kind:?}");
    }
    for kind in [
        SelectRowKind::Folder,
        SelectRowKind::TableFolder,
        SelectRowKind::SearchFolder,
        SelectRowKind::Container,
    ] {
        let item =
            SelectItem::Folder { path: "/songs".into(), name: "test".into(), kind, summary: None };
        assert!(autoplay_folder_row_supported(&item), "{kind:?}");
    }
}

#[test]
fn builtin_virtual_folder_autoplay_walks_queries_new_songs_and_clear_types() {
    use crate::storage::score_db::{ScoreRecord, ScoreSourceKind};
    use bmz_core::clear::{ClearType, GaugeType};
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let (chart_id, _) = register(&mut boot, "virtual-song");
    boot.app_config.songs.roots = vec![PathEntry {
        path: boot.app_paths.data_dir.to_string_lossy().into_owned(),
        enabled: true,
        recursive: true,
        disable_ir: false,
    }];
    let sha = boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
    boot.score_db
        .insert_score(&ScoreRecord {
            freq_semitones: None,
            chart_sha256: sha,
            ln_policy: crate::ln_policy::LnScorePolicy::ForceLn,
            double_option: Default::default(),
            applied_double_option: Default::default(),
            played_at: 1,
            clear_type: ClearType::Normal,
            gauge_type: Some(GaugeType::Normal),
            gauge_value: Some(80.0),
            total_notes: 1,
            playtime_seconds: 0,
            score: Default::default(),
            count_unprocessed_notes: false,
            random_seed: None,
            seed_scheme: String::new(),
            arrange: "Normal".into(),
            arrange_2p: "Normal".into(),
            gauge_option: String::new(),
            rule_mode: String::new(),
            assist_mask: 0,
            autoplay: false,
            device_type: Default::default(),
            replay_path: String::new(),
            source_kind: ScoreSourceKind::Local,
            source_min_bp: None,
        })
        .unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
        as i64;
    boot.library_db.conn().execute("UPDATE chart_files SET first_seen_at = ?1", [now]).unwrap();
    let source = SelectListSource::from(&boot);
    let catalog = virtual_folders(&boot);
    let root = build_select_items_for_stack(&source, &catalog, &[], &[]).unwrap();
    for (path, kind) in [
        ("bmz-filter:my-best", SelectRowKind::Command),
        ("bmz-filter:new", SelectRowKind::NewSongFolder),
        ("bmz-filter:clear-type", SelectRowKind::Container),
    ] {
        let item = root
            .iter()
            .find(|item| {
                matches!(item,
            SelectItem::Folder { path: actual, kind: actual_kind, .. }
                if actual == path && *actual_kind == kind)
            })
            .expect(path);
        assert!(autoplay_folder_row_supported(item));
        assert_eq!(
            autoplay_folder_chart_ids(&source, &catalog, [item]).unwrap(),
            vec![chart_id],
            "{path}"
        );
    }
    let new_items =
        build_select_items_for_stack(&source, &catalog, &["bmz-filter:new".into()], &[]).unwrap();
    let today = new_items
        .iter()
        .find(|item| {
            matches!(item,
        SelectItem::Folder { path, .. } if path == "bmz-filter:new/day-0")
        })
        .unwrap();
    assert_eq!(autoplay_folder_chart_ids(&source, &catalog, [today]).unwrap(), vec![chart_id]);
}
