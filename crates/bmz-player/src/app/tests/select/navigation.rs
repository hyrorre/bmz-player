use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::screens::select_model::SelectCollectionCache;
use crate::screens::settings_model::CONFIG_ROOT_PATH;

fn folder(path: &str) -> SelectItem {
    SelectItem::Folder {
        path: path.to_string(),
        name: path.to_string(),
        kind: SelectRowKind::Folder,
        summary: None,
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn score_deletion_app() -> (ProfileTestDir, EventLoop<AppUserEvent>, Box<WinitApp>) {
    #[cfg(target_os = "windows")]
    use winit::platform::windows::EventLoopBuilderExtWindows;
    #[cfg(target_os = "linux")]
    use winit::platform::x11::EventLoopBuilderExtX11;

    let mut builder = EventLoop::<AppUserEvent>::with_user_event();
    #[cfg(target_os = "linux")]
    builder.with_x11();
    let event_loop = builder.with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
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
    app.select.select_items = vec![SelectItem::Chart(select_chart_row(7))];
    app.select.selected_index = 0;
    (data, event_loop, app)
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
#[ignore = "creates an isolated Winit event loop; run alone (Linux requires X11)"]
fn delete_score_dialog_requires_reconfirmation_after_a_new_play() {
    use crate::storage::score_db::{ChartScoreDeleteScope, ScoreSourceKind};
    use crate::ui::{DeleteScoreDialogAction, DeleteScoreScopeChoice};
    let (_data, _event_loop, mut app) = score_deletion_app();
    let play =
        crate::storage::score_db::fixture_score_record(120, bmz_core::clear::ClearType::Normal);
    let first = app.boot.score_db.insert_score(&play).unwrap();
    app.refresh_player_stats_snapshot();
    assert_eq!(app.select.player_stats.play_count, 1);
    app.open_delete_score_dialog_for_selected();
    let dialog = app.select.delete_score_dialog.as_mut().unwrap();
    dialog.scope = DeleteScoreScopeChoice::AllBuckets;
    assert_eq!(dialog.selected_preview().normal_history_count, 1);
    let confirm = DeleteScoreDialogAction::Confirm(dialog.selected_scope());

    let mut imported = play.clone();
    imported.source_kind = ScoreSourceKind::Beatoraja;
    imported.played_at += 1;
    let second = app.boot.score_db.insert_score(&imported).unwrap();
    app.handle_delete_score_dialog_action(confirm);
    assert!(app.select.delete_score_dialog.is_none());
    assert_eq!(app.select.player_stats.play_count, 2);
    app.handle_delete_score_dialog_action(confirm);
    assert_eq!(app.boot.score_db.existing_score_history_ids(&[first, second]).unwrap().len(), 2);
    // The list reload can clear the synthetic chart, which has no library row.
    app.select.select_items = vec![SelectItem::Chart(select_chart_row(7))];
    app.select.selected_index = 0;
    app.open_delete_score_dialog_for_selected();
    assert_eq!(
        app.select.delete_score_dialog.as_ref().unwrap().all_preview.normal_history_count,
        2
    );

    // Another connection can also remove the last records while the new
    // preview is open. No subsequent successful deletion will refresh totals.
    let scope = ChartScoreDeleteScope::AllBuckets { chart_sha256: play.chart_sha256 };
    app.boot.score_db.delete_chart_scores(scope).unwrap();
    app.handle_delete_score_dialog_action(DeleteScoreDialogAction::Confirm(scope));
    assert!(app.select.delete_score_dialog.is_none());
    assert_eq!(app.select.player_stats.play_count, 1);
    assert_eq!(
        app.boot.score_db.preview_chart_score_deletion(scope).unwrap().normal_history_count,
        0
    );
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
#[ignore = "creates an isolated Winit event loop; run alone (Linux requires X11)"]
fn deleting_imported_chart_scores_refreshes_select_stats_and_keeps_local_totals() {
    use crate::storage::score_db::{ScoreSourceKind, fixture_score_record};
    use crate::ui::{DeleteScoreDialogAction, DeleteScoreScopeChoice};

    let (_data, _event_loop, mut app) = score_deletion_app();
    let mut play = fixture_score_record(120, bmz_core::clear::ClearType::Normal);
    app.boot.score_db.insert_score(&play).unwrap();
    let local = app.boot.score_db.player_stats().unwrap();
    assert_eq!(local.play_count, 1);
    play.source_kind = ScoreSourceKind::Beatoraja;
    play.played_at += 1;
    app.boot.score_db.insert_score(&play).unwrap();
    app.refresh_player_stats_snapshot();
    assert_eq!(app.select.player_stats.play_count, 2);
    app.select.player_stats.session_play_count = 1;

    app.open_delete_score_dialog_for_selected();
    let dialog = app.select.delete_score_dialog.as_mut().unwrap();
    dialog.scope = DeleteScoreScopeChoice::AllBuckets;
    assert_eq!(dialog.selected_preview().normal_history_count, 2);
    let action = DeleteScoreDialogAction::Confirm(dialog.selected_scope());
    app.handle_delete_score_dialog_action(action);

    assert!(app.select.delete_score_dialog.is_none());
    assert_eq!(app.boot.score_db.player_stats().unwrap().play_count, local.play_count);
    assert_eq!(app.select.player_stats.play_count, local.play_count);
    assert_eq!(app.select.player_stats.session_play_count, 1);
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
#[ignore = "creates an isolated Winit event loop; run alone (Linux requires X11)"]
fn folder_navigation_locks_input_and_reissues_refresh_after_cancel() {
    use crate::config::profile_config::{BindingConfigEntry, LaneConfig};
    use crate::input::gamepad::GamepadButtonEvent;
    use bmz_gameplay::input::backend::monotonic_timestamp_ns;
    #[cfg(target_os = "windows")]
    use winit::platform::windows::EventLoopBuilderExtWindows;
    #[cfg(target_os = "linux")]
    use winit::platform::x11::EventLoopBuilderExtX11;

    let mut builder = EventLoop::<AppUserEvent>::with_user_event();
    #[cfg(target_os = "linux")]
    builder.with_x11();
    let event_loop = builder.with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    boot.profile_config.input.select_input_mode = SelectInputModeConfig::Key9;
    boot.profile_config.input.play.entry(KeyMode::K9.play_map_key().into()).or_default().bindings =
        vec![BindingConfigEntry {
            device: "gamepad".into(),
            control: "Button24".into(),
            keyboard_slot: None,
            lane: Some(LaneConfig::Key4),
            action: None,
            scratch: None,
        }];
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
    app.select.folder_stack.clear();
    app.select.select_items = vec![folder("before"), folder("selected"), folder("after")];
    app.select.selected_index = 1;
    let sort = app.select.select_sort;
    let level = "bmz-filter:level";
    assert!(app.change_select_list(SelectListAction::Enter(level.into())));

    app.apply_select_action(SelectAction::Move(SelectMove::Next), None);
    assert_eq!(app.select.selected_index, 1);
    app.route_mouse_wheel(MouseScrollDelta::LineDelta(0.0, 1.0));
    assert_eq!(app.select.selected_index, 1);
    app.execute_select_skin_event(12, 1);
    assert_eq!(app.select.select_sort, sort);

    std::fs::write(
        app.boot.profile_paths.root_dir.join("select-folders.toml"),
        "version = 1\n[[folders]]\nid = 'refresh-test'\nname = 'Refresh test'\nquery = 'level >= 0'\n",
    )
    .unwrap();
    app.reload_select_items();
    let mut button = GamepadButtonEvent {
        name: "Button24".into(),
        device_id: DeviceId(2),
        pressed: true,
        timestamp: DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns()),
        synthesized_analog_axis: false,
    };
    let escape =
        |state| ControlInputEvent::keyboard_parts(PhysicalKey::Code(KeyCode::Escape), state, false);
    assert!(app.route_select_navigation_control(&escape(ElementState::Pressed), true));
    assert!(!app.select_navigation_pending());
    assert!(!app.select.list_loader.loading());
    assert!(app.select.folder_stack.is_empty());

    let mut enter = Stroke {
        physical_key: PhysicalKey::Code(KeyCode::Enter),
        state: ElementState::Pressed,
        repeat: false,
        timestamp: button.timestamp,
        text: None,
        native: true,
    };
    assert!(
        app.prepare_keyboard(&enter, false),
        "an Enter queued before Escape cancelled navigation must not reopen the folder"
    );
    enter.state = ElementState::Released;
    assert!(app.prepare_keyboard(&enter, false));
    enter.state = ElementState::Pressed;
    enter.timestamp = DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns());
    assert!(!app.prepare_keyboard(&enter, false));

    app.route_gamepad_button_event(&button);
    assert_eq!(app.select.selected_index, 1, "the buffered press must not move the cursor");
    button.pressed = false;
    button.timestamp = DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns());
    app.route_gamepad_button_event(&button);
    button.pressed = true;
    app.route_gamepad_button_event(&button);
    assert_eq!(app.select.selected_index, 0, "a fresh press can move the cursor");
    app.route_select_navigation_control(&escape(ElementState::Released), false);

    app.poll_select_list();
    assert!(app.select.list_loader.loading(), "the next poll restarts the deferred refresh");
    assert!(!app.select_navigation_pending(), "a background refresh does not lock input");
    finish_select_list_load(&mut app);
    assert!(
        app.select
            .select_items
            .iter()
            .any(|item| matches!(item, SelectItem::Folder { name, .. } if name == "Refresh test"))
    );

    app.change_select_list(SelectListAction::Enter(level.into()));
    finish_select_list_load(&mut app);
    let level_7k = "bmz-filter:level/7k";
    app.change_select_list(SelectListAction::Enter(level_7k.into()));
    finish_select_list_load(&mut app);
    assert_eq!(app.select.folder_stack, [level, level_7k]);
    app.apply_select_action(SelectAction::ExitFolder, None);
    assert!(app.select_navigation_pending());
    assert!(app.route_select_navigation_control(&escape(ElementState::Pressed), true));
    assert!(app.select_navigation_pending(), "Escape does not cancel a return to the parent");
    finish_select_list_load(&mut app);
    assert_eq!(app.select.folder_stack, [level]);
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
#[ignore = "requires a GPU and an isolated Winit event loop; run alone (Linux requires X11)"]
fn folder_navigation_does_not_dim_the_select_screen() {
    #[cfg(target_os = "windows")]
    use winit::platform::windows::EventLoopBuilderExtWindows;
    #[cfg(target_os = "linux")]
    use winit::platform::x11::EventLoopBuilderExtX11;

    let mut builder = EventLoop::<AppUserEvent>::with_user_event();
    #[cfg(target_os = "linux")]
    builder.with_x11();
    let event_loop = builder.with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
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
    app.select.folder_stack.clear();
    #[allow(deprecated)]
    let window = event_loop
        .create_window(
            Window::default_attributes()
                .with_visible(false)
                .with_inner_size(PhysicalSize::new(320, 180)),
        )
        .unwrap();
    app.ui.egui = Some(EguiLayer::new(&window, false, vec![], app.jobs.ir_manual.clone()));
    app.window = Some(Arc::new(window));
    app.renderer.attach_offscreen(SurfaceSize { width: 320, height: 180 }).unwrap();
    // Use the same skin draw plan so the comparison only sees changes in the egui frame.
    app.renderer.prepare_scene(AppSceneSnapshot::Select(SelectSnapshot::default()));
    let render = |app: &mut WinitApp| {
        app.run_egui_frame(None);
        assert_eq!(app.renderer.render_last_plan().unwrap(), RenderSurfaceStatus::Rendered);
        app.renderer.read_offscreen_rgba().unwrap()
    };
    let before = render(&mut app);
    assert!(before.as_chunks::<4>().0.iter().any(|pixel| pixel[..3] != [0, 0, 0]));

    let level = "bmz-filter:level";
    assert!(app.change_select_list(SelectListAction::Enter(level.into())));
    assert!(app.select_navigation_pending());
    let pending = render(&mut app);
    finish_select_list_load(&mut app);
    let completed = render(&mut app);
    assert_eq!(app.select.folder_stack, [level]);
    assert!(pending == before, "the frame dimmed while the folder was loading");
    assert!(completed == before, "the frame dimmed after the folder finished loading");
}

fn load(
    boot: &BootstrappedApp,
    stack: &[String],
    mode: SelectModeFilter,
) -> Result<(Vec<SelectItem>, SelectModeFilter)> {
    load_items_for_stack(
        SelectListContext {
            boot: boot.into(),
            collections: &mut SelectCollectionCache::default(),
            virtual_folders: &crate::screens::select_model::VirtualFolderCatalog::load(
                &boot.profile_paths.root_dir,
            )
            .map_err(|error| error.to_string()),
        },
        stack,
        &[],
        mode,
        SelectDifficultyFilter::All,
        SelectSort::Title,
    )
}

#[test]
fn virtual_folder_list_and_breadcrumb_share_a_definition_snapshot_until_reload() {
    let data = ProfileTestDir::new();
    let boot = data.boot();
    let path = boot.profile_paths.root_dir.join("select-folders.toml");
    let definition = |name: &str| {
        format!("version = 1\n[[folders]]\nid = 'custom'\nname = '{name}'\nquery = 'level >= 0'\n")
    };
    std::fs::write(&path, definition("Before")).unwrap();
    let catalog =
        crate::screens::select_model::VirtualFolderCatalog::load(&boot.profile_paths.root_dir)
            .map_err(|error| error.to_string());
    std::fs::write(&path, "invalid [").unwrap();
    let (items, _) = load_items_for_stack(
        SelectListContext {
            boot: (&boot).into(),
            collections: &mut SelectCollectionCache::default(),
            virtual_folders: &catalog,
        },
        &[],
        &[],
        SelectModeFilter::All,
        SelectDifficultyFilter::All,
        SelectSort::Title,
    )
    .unwrap();
    assert!(items.iter().any(|item| matches!(item, SelectItem::Folder { path, name, .. } if path == "bmz-filter:custom" && name == "Before")));
    assert_eq!(
        catalog.as_ref().unwrap().breadcrumb("bmz-filter:custom").as_deref(),
        Some("Before")
    );
    assert!(
        crate::screens::select_model::VirtualFolderCatalog::load(&boot.profile_paths.root_dir)
            .is_err()
    );
    std::fs::write(&path, definition("After")).unwrap();
    let refreshed =
        crate::screens::select_model::VirtualFolderCatalog::load(&boot.profile_paths.root_dir)
            .unwrap();
    assert_eq!(refreshed.breadcrumb("bmz-filter:custom").as_deref(), Some("After"));
    let other = tempfile::tempdir().unwrap();
    assert!(
        crate::screens::select_model::VirtualFolderCatalog::load(other.path())
            .unwrap()
            .breadcrumb("bmz-filter:custom")
            .is_none()
    );
}

#[test]
fn download_refresh_keeps_an_empty_filtered_folder_and_its_history() {
    let stack = vec!["table".into(), "level".into()];
    let history = vec![3, 7];
    let prepared =
        prepare_select_list(&SelectListAction::RefreshDownloads, &stack, &history, 2, None, |_| {
            Ok((Vec::new(), SelectModeFilter::K14))
        })
        .unwrap()
        .unwrap();
    assert_eq!(prepared.folder_stack, stack);
    assert_eq!(prepared.selected_index_stack, history);
    assert_eq!(prepared.mode_filter, SelectModeFilter::K14);
    assert!(!prepared.left_empty_folder);
}

#[test]
fn root_function_folders_keep_kinds_and_favorite_follows_my_best() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let (without_favorites, _) = load(&boot, &[], SelectModeFilter::All).unwrap();
    assert!(!without_favorites.iter().any(|item| {
        matches!(item, SelectItem::Folder { path, .. } if path == FAVORITE_ROOT_PATH)
    }));
    for id in
        ["lamp-update", "score-update", "clear-type", "score-rank", "density", "feature", "level"]
    {
        assert!(
            without_favorites.iter().any(|item| {
                matches!(item, SelectItem::Folder { path, kind: SelectRowKind::Container, .. }
                if path == &format!("{VIRTUAL_FOLDER_PATH_PREFIX}{id}"))
            }),
            "{id}"
        );
    }
    assert!(without_favorites.iter().any(|item| {
        matches!(item, SelectItem::Folder { path, kind: SelectRowKind::NewSongFolder, .. }
            if path == "bmz-filter:new")
    }));
    boot.collection_db
        .toggle_favorite_chart([9; 32], &FavoriteHints::new("Favorite", "Artist", "/song"), 1)
        .unwrap();
    for (config, has_best) in [
        ("version = 1\n", true),
        (
            "version = 1\n[[folders]]\nid = 'my-best'\nname = 'Renamed'\nquery = 'level >= 0'\n",
            true,
        ),
        ("version = 1\n[[folders]]\nid = 'my-best'\nenabled = false\n", false),
    ] {
        std::fs::write(boot.profile_paths.root_dir.join("select-folders.toml"), config).unwrap();
        for sort in [
            SelectSort::Title,
            SelectSort::Artist,
            SelectSort::Bpm,
            SelectSort::Length,
            SelectSort::Level,
            SelectSort::Clear,
            SelectSort::Score,
            SelectSort::Bp,
        ] {
            let (items, _) = load_items_for_stack(
                SelectListContext {
                    boot: (&boot).into(),
                    collections: &mut SelectCollectionCache::default(),
                    virtual_folders: &crate::screens::select_model::VirtualFolderCatalog::load(
                        &boot.profile_paths.root_dir,
                    )
                    .map_err(|error| error.to_string()),
                },
                &[],
                &[],
                SelectModeFilter::All,
                SelectDifficultyFilter::All,
                sort,
            )
            .unwrap();
            let favorite = items.iter().position(|item| {
                matches!(item, SelectItem::Folder { path, .. } if path == FAVORITE_ROOT_PATH)
            }).unwrap();
            // FAVORITE is a feature folder (Container), not a difficulty table folder.
            assert!(matches!(
                &items[favorite],
                SelectItem::Folder { kind: SelectRowKind::Container, .. }
            ));
            if has_best {
                assert!(
                    matches!(&items[favorite - 1], SelectItem::Folder { path, .. }
                    if path == "bmz-filter:my-best"),
                    "{sort:?}"
                );
            } else {
                assert!(
                    matches!(
                        &items[favorite + 1],
                        SelectItem::Folder { kind: SelectRowKind::SettingsRoot, .. }
                    ),
                    "{sort:?}"
                );
            }
            assert_eq!(items.iter().filter(|item| {
                matches!(item, SelectItem::Folder { path, .. } if path == FAVORITE_ROOT_PATH)
            }).count(), 1);
        }
    }
    let children = favorite_root_items(&boot.collection_db).unwrap();
    assert!(!children.is_empty());
    assert!(
        children.iter().all(|item| {
            matches!(item, SelectItem::Folder { kind: SelectRowKind::Container, .. })
        })
    );
}

#[test]
fn empty_folder_entry_keeps_parent_list_cursor_history_and_filter() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let empty_root = data.paths.data_dir.join("empty-songs");
    std::fs::create_dir(&empty_root).unwrap();
    boot.app_config.songs.roots = vec![PathEntry {
        path: empty_root.to_string_lossy().into_owned(),
        enabled: true,
        recursive: true,
        disable_ir: false,
    }];
    let new_path = format!("{VIRTUAL_FOLDER_PATH_PREFIX}new");
    for (stack, path) in [
        (vec![new_path.clone()], format!("{new_path}/day-0")),
        (Vec::new(), empty_root.to_string_lossy().into_owned()),
    ] {
        let indices = vec![4; stack.len()];
        let (items, mode) = load(&boot, &stack, SelectModeFilter::K7).unwrap();
        let index = items
            .iter()
            .position(|item| select_item_key(item) == select_item_key(&folder(&path)))
            .unwrap();
        let before_rows =
            select_snapshot_rows(&items, index, 25, &boot.profile_config, None, &HashMap::new());
        let mut loads = 0;
        let prepared = prepare_select_list(
            &SelectListAction::Enter(path.clone()),
            &stack,
            &indices,
            index,
            Some(select_item_key(&items[index])),
            |candidate| {
                loads += 1;
                assert_eq!(candidate.last(), Some(&path));
                load(&boot, candidate, mode)
            },
        )
        .unwrap();
        assert!(prepared.is_none());
        assert_eq!(loads, 1);
        assert_eq!(mode, SelectModeFilter::K7);
        assert_eq!(indices, vec![4; stack.len()]);
        assert_eq!(select_item_key(&items[index]), select_item_key(&folder(&path)));
        assert_eq!(before_rows.len(), 25, "parent wheel must still have rows");
    }
}

#[test]
fn folder_entry_accepts_subfolders_settings_and_course_actions_without_charts() {
    let data = ProfileTestDir::new();
    let boot = data.boot();
    for path in [
        format!("{VIRTUAL_FOLDER_PATH_PREFIX}new"),
        CONFIG_ROOT_PATH.to_string(),
        COURSE_ROOT_PATH.to_string(),
    ] {
        let mut loads = 0;
        let prepared = prepare_select_list(
            &SelectListAction::Enter(path.clone()),
            &[],
            &[],
            3,
            None,
            |stack| {
                loads += 1;
                load(&boot, stack, SelectModeFilter::K7)
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(loads, 1);
        assert!(!prepared.items.is_empty());
        assert!(prepared.items.iter().all(|item| !matches!(item, SelectItem::Chart(_))));
        assert_eq!(prepared.folder_stack, [path]);
        assert_eq!(prepared.selected_index_stack, [3]);
        assert_eq!(prepared.selected_index, 0);
        assert!(!prepared.left_empty_folder);
    }
}

#[test]
fn same_folder_entry_preserves_the_chart_after_random_select_rows() {
    let charts =
        vec![SelectItem::Chart(select_chart_row(1)), SelectItem::Chart(select_chart_row(2))];
    let selected_key = select_item_key(&charts[1]);
    let config = crate::config::profile_config::SelectStateConfig {
        random_select: true,
        ..Default::default()
    };
    let mut items = random_select_items_from_items(&charts, &config);
    assert!(matches!(items.as_slice(), [SelectItem::Executable(_)]));
    items.extend(charts);

    let parent = "parent".to_string();
    let destination = same_folder_path("songs/example");
    let prepared = prepare_select_list(
        &SelectListAction::Enter(destination.clone()),
        std::slice::from_ref(&parent),
        &[5],
        7,
        Some(selected_key.clone()),
        |stack| {
            assert_eq!(stack, [parent.clone(), destination.clone()]);
            Ok((items.clone(), SelectModeFilter::K7))
        },
    )
    .unwrap()
    .unwrap();

    assert_eq!(prepared.selected_index, 2);
    assert_eq!(select_item_key(&prepared.items[prepared.selected_index]), selected_key);
    assert_eq!(prepared.selected_index_stack, [5, 7]);
}

#[test]
fn folder_entry_keeps_missing_table_chart_rows() {
    let mut row = select_chart_row(1);
    row.chart = None;
    row.fallback_title = "Missing chart".to_string();
    let prepared = prepare_select_list(
        &SelectListAction::Enter("table-level".to_string()),
        &[],
        &[],
        2,
        None,
        |_| Ok((vec![SelectItem::Chart(row.clone())], SelectModeFilter::All)),
    )
    .unwrap()
    .unwrap();
    assert_eq!(prepared.items.len(), 1);
    assert_eq!(prepared.items[0].display_name(), "Missing chart");
}

#[test]
fn folder_titles_follow_each_successful_entry_and_exit() {
    let mut stack = Vec::new();
    let mut indices = Vec::new();
    let mut titles = Vec::new();
    let same = same_folder_path("songs/a");
    let chart = |subtitle: &str| {
        let mut row = select_chart_row(7);
        let chart = row.chart.as_mut().unwrap();
        chart.folder_path = "songs/a".into();
        chart.subtitle = subtitle.into();
        SelectItem::Chart(row)
    };
    for (action, parent, expected) in [
        (SelectListAction::Enter(same.clone()), chart("[NORMAL]"), vec![Some("Title 7 [NORMAL]")]),
        (
            SelectListAction::Enter("search".into()),
            chart("[NORMAL]"),
            vec![Some("Title 7 [NORMAL]"), None],
        ),
        (
            SelectListAction::Enter(same),
            chart("[ANOTHER]"),
            vec![Some("Title 7 [NORMAL]"), None, Some("Title 7 [ANOTHER]")],
        ),
        (SelectListAction::Exit, folder("child"), vec![Some("Title 7 [NORMAL]"), None]),
        (SelectListAction::Exit, folder("child"), vec![Some("Title 7 [NORMAL]")]),
    ] {
        let prepared = prepare_select_list(&action, &stack, &indices, 1, None, |_| {
            Ok((vec![folder("child")], SelectModeFilter::All))
        })
        .unwrap()
        .unwrap();
        prepared.update_folder_titles(&action, &[folder("other"), parent], &mut titles);
        assert_eq!(titles.iter().map(Option::as_deref).collect::<Vec<_>>(), expected);
        stack = prepared.folder_stack;
        indices = prepared.selected_index_stack;
    }
}

#[test]
fn folder_entry_checks_emptiness_after_mode_filter_fallback() {
    let data = ProfileTestDir::new();
    let (boot, path, _) = crate::app::tests::boot_chart::registered_charts(&data);
    let folder_path = path.parent().unwrap().to_string_lossy().into_owned();
    let (all_items, _) =
        load(&boot, std::slice::from_ref(&folder_path), SelectModeFilter::All).unwrap();
    assert!(!all_items.is_empty());
    let start_mode = SelectModeFilter::K14;
    let expected_mode =
        resolve_non_empty_mode_filter(&all_items, start_mode, boot.profile_config.score_modes());
    assert_ne!(expected_mode, start_mode);
    let prepared =
        prepare_select_list(&SelectListAction::Enter(folder_path), &[], &[], 0, None, |stack| {
            load(&boot, stack, start_mode)
        })
        .unwrap()
        .unwrap();
    assert!(!prepared.items.is_empty());
    assert_eq!(prepared.mode_filter, expected_mode);
}

#[test]
fn folder_load_error_is_not_reported_as_empty_or_committed() {
    let data = ProfileTestDir::new();
    let boot = data.boot();
    std::fs::write(boot.profile_paths.root_dir.join("select-folders.toml"), "invalid [").unwrap();
    let stack = vec!["parent".to_string()];
    let indices = vec![3];
    let result = prepare_select_list(
        &SelectListAction::Enter(format!("{VIRTUAL_FOLDER_PATH_PREFIX}new/day-0")),
        &stack,
        &indices,
        7,
        None,
        |candidate| load(&boot, candidate, SelectModeFilter::K7),
    );
    assert!(result.is_err(), "a broken catalog is not a successfully loaded empty folder");
    assert_eq!(stack, ["parent"]);
    assert_eq!(indices, [3]);
}

#[test]
fn refresh_empty_folder_returns_to_nearest_parent_and_restores_folder_identity() {
    let stack = vec!["parent".to_string(), "child".to_string()];
    let indices = vec![4, 2];
    let mut visited = Vec::new();
    let prepared = prepare_select_list(
        &SelectListAction::Refresh,
        &stack,
        &indices,
        9,
        Some(SelectItemKey::ChartId(1)),
        |candidate| {
            visited.push(candidate.to_vec());
            let items = if candidate.len() == 2 {
                Vec::new()
            } else {
                vec![folder("child"), folder("other")]
            };
            Ok((items, SelectModeFilter::K7))
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(visited, [stack, vec!["parent".to_string()]]);
    assert_eq!(prepared.folder_stack, ["parent"]);
    assert_eq!(prepared.selected_index_stack, [4]);
    assert_eq!(prepared.selected_index, 0, "restore the folder even when its old index changed");
    assert!(prepared.left_empty_folder);
}

#[test]
fn refresh_last_favorite_removal_returns_to_root() {
    let data = ProfileTestDir::new();
    let (mut boot, path, _) = crate::app::tests::boot_chart::registered_charts(&data);
    let id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let chart = boot.library_db.list_charts_by_ids(&[id]).unwrap().remove(0);
    let hints = FavoriteHints::new(&chart.title, &chart.artist, &chart.folder_path);
    boot.collection_db.toggle_favorite_chart(chart.sha256, &hints, 1).unwrap();
    let stack = vec![FAVORITE_ROOT_PATH.to_string(), FAVORITE_CHART_PATH.to_string()];
    let (before, _) = load(&boot, &stack, SelectModeFilter::All).unwrap();
    assert!(!before.is_empty());
    boot.collection_db.toggle_favorite_chart(chart.sha256, &hints, 2).unwrap();
    let mut visited = Vec::new();
    let prepared = prepare_select_list(
        &SelectListAction::Refresh,
        &stack,
        &[0, 0],
        0,
        Some(select_item_key(&before[0])),
        |candidate| {
            visited.push(candidate.len());
            load(&boot, candidate, SelectModeFilter::All)
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(visited, [2, 1, 0]);
    assert!(prepared.folder_stack.is_empty());
    assert!(prepared.selected_index_stack.is_empty());
    assert!(!prepared.items.is_empty());
    assert!(prepared.left_empty_folder);
}

#[test]
fn exit_skips_empty_parent_and_clamps_saved_cursor_at_root() {
    let prepared = prepare_select_list(
        &SelectListAction::Exit,
        &["parent".to_string(), "child".to_string()],
        &[7, 3],
        0,
        None,
        |stack| {
            Ok((
                if stack.is_empty() { vec![folder("a"), folder("b")] } else { Vec::new() },
                SelectModeFilter::All,
            ))
        },
    )
    .unwrap()
    .unwrap();
    assert!(prepared.folder_stack.is_empty());
    assert!(prepared.selected_index_stack.is_empty());
    assert_eq!(prepared.selected_index, 1);
    assert!(prepared.left_empty_folder);
}

#[test]
fn refresh_error_in_parent_does_not_partially_pop_history() {
    let stack = vec!["parent".to_string(), "child".to_string()];
    let indices = vec![7, 3];
    let result =
        prepare_select_list(&SelectListAction::Refresh, &stack, &indices, 0, None, |candidate| {
            if candidate.len() == 2 {
                Ok((Vec::new(), SelectModeFilter::All))
            } else {
                anyhow::bail!("parent read failed")
            }
        });
    assert!(result.is_err());
    assert_eq!(stack, ["parent", "child"]);
    assert_eq!(indices, [7, 3]);
}

#[test]
fn refresh_nonempty_folder_preserves_selected_item_after_reordering() {
    let prepared = prepare_select_list(
        &SelectListAction::Refresh,
        &["parent".to_string()],
        &[5],
        1,
        Some(SelectItemKey::ChartId(2)),
        |_| {
            Ok((
                vec![
                    SelectItem::Chart(select_chart_row(2)),
                    SelectItem::Chart(select_chart_row(1)),
                ],
                SelectModeFilter::K7,
            ))
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(prepared.selected_index, 0);
    assert_eq!(prepared.selected_index_stack, [5]);
    assert!(!prepared.left_empty_folder);
}

#[test]
fn empty_root_refresh_is_bounded_and_exit_does_not_load() {
    let mut loads = 0;
    let prepared = prepare_select_list(&SelectListAction::Refresh, &[], &[], 12, None, |_| {
        loads += 1;
        Ok((Vec::new(), SelectModeFilter::All))
    })
    .unwrap()
    .unwrap();
    assert_eq!(loads, 1);
    assert_eq!(prepared.selected_index, 0);
    assert!(!prepared.left_empty_folder);
    assert!(
        prepare_select_list(&SelectListAction::Exit, &[], &[], 0, None, |_| panic!(
            "exiting root must not reload"
        ),)
        .unwrap()
        .is_none()
    );
}
