use super::*;

impl WinitApp {
    pub(super) fn new(
        boot: BootstrappedApp,
        options: AppOptions,
        startup_started_at: Instant,
        audio_runtime: Option<AudioRuntime>,
        system_audio: Option<crate::audio::SystemAudio>,
        shutdown_requested: Arc<AtomicBool>,
        event_proxy: EventLoopProxy<AppUserEvent>,
        log_buffer: LogBuffer,
        maintenance_select_tx: tokio::sync::watch::Sender<bool>,
        raw_input_bridge: Option<crate::input::rawinput::RawInputBridge>,
    ) -> Result<Box<Self>> {
        let constructor_started_at = Instant::now();
        let constructor_phase = StartupPhase::begin(startup_started_at, "winit_app_new");
        let phase = StartupPhase::begin(startup_started_at, "constructor_options_and_ir_handle");
        crate::cli::configure_latency_stall_test(options.latency_stall_test);
        crate::cli::configure_latency_event_loop_probe(options.latency_event_loop_probe);
        crate::cli::configure_latency_legacy_wayland_present(
            options.latency_legacy_wayland_present,
        );
        let ir_manual_handle = crate::ir::manual_job::IrManualHandle::new();
        {
            let proxy = std::sync::Mutex::new(event_proxy.clone());
            ir_manual_handle.set_wake(Arc::new(move || {
                if let Ok(proxy) = proxy.lock() {
                    let _ = proxy.send_event(AppUserEvent::IrManual);
                }
            }));
        }
        let mut boot = boot;
        let viewer_mode = options.viewer_play;
        if let Some(cli_renderer) = &options.renderer {
            tracing::info!(?cli_renderer, "overriding renderer backend via CLI option");
        }

        phase.complete();
        let phase = StartupPhase::begin(startup_started_at, "initial_select_settings");
        let startup_rival_sync = if viewer_mode {
            None
        } else {
            RianRivalSyncRequest::from_profile(&boot.profile_config)
        };

        let folder_stack = initial_folder_stack(&boot.app_config);
        let initial_mode_filter =
            SelectModeFilter::from_str_or_default(&boot.profile_config.select.mode_filter);
        let select_difficulty_filter = SelectDifficultyFilter::from_str_or_default(
            &boot.profile_config.select.difficulty_filter,
        );
        let select_sort = SelectSort::from_str_or_default(&boot.profile_config.select.sort);
        let mut collection_cache = crate::screens::select_model::SelectCollectionCache::default();
        phase.complete();
        let phase = StartupPhase::begin(startup_started_at, "virtual_folder_catalog_load");
        let virtual_folders = phase
            .result(crate::screens::select_model::VirtualFolderCatalog::load(
                &boot.profile_paths.root_dir,
            ))
            .map_err(|error| format!("{error:#}"));
        let phase = StartupPhase::begin(startup_started_at, "load_items_for_stack");
        let (select_items, select_mode_filter) = if viewer_mode {
            phase.complete();
            (Vec::new(), initial_mode_filter)
        } else {
            phase.result(load_items_for_stack_at_startup(
                SelectListContext {
                    boot: (&boot).into(),
                    collections: &mut collection_cache,
                    virtual_folders: &virtual_folders,
                },
                &folder_stack,
                &[],
                initial_mode_filter,
                select_difficulty_filter,
                select_sort,
                startup_started_at,
            ))?
        };
        let phase =
            StartupPhase::begin(startup_started_at, "startup_play_options_and_input_bindings");
        boot.profile_config.select.mode_filter = select_mode_filter.as_str().to_string();
        let boot_chart_id = resolve_boot_chart_id(&boot.library_db, &options);
        log_startup_options(&options);

        let session_mode = if options.local_battle_on_start {
            SessionMode::LocalBattle
        } else {
            initial_session_mode(
                options.battle_on_start,
                options.autoplay_on_start,
                options.boot_practice,
            )
        };
        // CLIでmodeを指定しない起動は常にNormalとし、保存済みの旧auto_play値が
        // session構築時に再びautoplayを有効化しないようprocess内設定も同期する。
        boot.profile_config.play.session_mode = Some(session_mode);
        boot.profile_config.play.auto_play = session_mode.primary_autoplay();
        let selected_replay_slot =
            select_items.first().and_then(crate::app::play_flow_replay::first_replay_slot_for_item);
        let gauge_option = if boot.profile_config.play.gauge == GaugeTypeConfig::AutoShift {
            GaugeTypeConfig::ExHard
        } else {
            boot.profile_config.play.gauge
        };
        let arrange_option = arrange_option_from_profile(boot.profile_config.play.random);
        let arrange_option_2p = arrange_option_from_profile(boot.profile_config.play.random2);
        let double_option = double_option_from_profile(boot.profile_config.play.double_option);
        if !viewer_mode {
            let options = crate::play_key_modes::PlayKeyOptions::for_profile(
                session_mode,
                false,
                double_option,
                boot.profile_config.play.key_mode_conversion,
            );
            if let Some(mode) = crate::app::select_flow_mode_config::select_item_play_mode(
                select_items.first(),
                select_mode_filter,
                options,
                boot.profile_config.score_modes(),
            ) {
                let source = crate::app::select_flow_mode_config::select_item_source_mode(
                    select_items.first(),
                    select_mode_filter,
                )
                .unwrap_or(bmz_core::key_mode::SourceKeyMode::K7);
                boot.profile_config.activate_chart_modes(source, mode);
            }
        }
        let gauge_auto_shift_option =
            if boot.profile_config.play.gauge == GaugeTypeConfig::AutoShift {
                GaugeAutoShiftConfig::BestClear
            } else {
                boot.profile_config.play.gauge_auto_shift
            };
        let bottom_shiftable_gauge_option = boot.profile_config.play.bottom_shiftable_gauge;
        let hs_fix_option = hs_fix_option_from_profile(boot.profile_config.play.hs_fix);
        let target_option = target_option_from_profile(boot.profile_config.play.target);
        let select_keys = SceneInputResolver::from_profile(&boot.profile_config.input);
        phase.complete();
        let phase = StartupPhase::begin(startup_started_at, "renderer_default");
        let mut renderer = Box::new(Renderer::default());
        phase.complete();
        let phase = StartupPhase::begin(startup_started_at, "renderer_initial_configuration");
        renderer.set_backend(config_renderer_backend(
            options.renderer.clone().unwrap_or_else(|| boot.app_config.video.renderer.clone()),
        ));
        renderer.set_default_font_search_paths(vec![boot.app_paths.bundled_noto_cjk_font_root()]);
        renderer.set_default_font_coverage(boot.profile_config.ui.locale().font_coverage());
        renderer
            .set_internal_resolution_mode(config_internal_resolution_mode(&boot.app_config.video));
        phase.complete();
        let before_catalog_ms = constructor_started_at.elapsed().as_millis();
        let phase = StartupPhase::begin(startup_started_at, "skin_catalog_scan_dispatch");
        // 一覧のheader走査は選曲スキンのdecodeと独立しているため並行する。
        // 起動では待たず、設定画面等が最初に一覧を使うときにjoinする。
        let skin_catalog = if viewer_mode {
            phase.complete();
            SkinCatalogState::ready(SkinCatalog::default())
        } else {
            phase.result(SkinCatalogState::scan(boot.app_paths.clone()))?
        };
        let phase = StartupPhase::begin(startup_started_at, "player_stats_snapshot");
        // Frontend skins read the profile statistics while loading.
        let player_stats = if viewer_mode {
            PlayerStatsSnapshot::default()
        } else {
            player_stats_snapshot(
                &boot.score_db,
                &boot.library_db,
                boot.profile_config.statistics.day_start_hour,
            )
        };
        phase.complete();
        let skins_started_at = Instant::now();
        let phase = StartupPhase::begin(startup_started_at, "load_initial_skin_textures");
        let mut skin_pipeline = SkinPipelineRuntime::new();
        skin_pipeline.external_access.clone_from(&boot.profile_config.skin.external_access);
        let (
            default_skin_manifest,
            initial_skin_video_sources,
            pending_select_skin,
            pending_decide_skin,
            pending_result_skin,
        ) = load_initial_skin_textures(
            renderer.as_mut(),
            &boot.app_paths,
            &mut skin_pipeline,
            0,
            &boot.profile_config,
            &player_stats,
            !viewer_mode,
            options.lua_skin_runtime_mode,
            &boot.app_config,
            startup_started_at,
        );
        skin_pipeline.set_pending(SkinKind::Select, pending_select_skin);
        skin_pipeline.set_pending(SkinKind::Decide, pending_decide_skin);
        skin_pipeline.set_pending(SkinKind::Result, pending_result_skin);
        phase.complete();
        let skins_ms = skins_started_at.elapsed().as_millis();
        let now = Instant::now();

        let phase = StartupPhase::begin(startup_started_at, "gamepad_initialization");
        let mut gamepad = if boot.app_config.input.gamepad_enabled {
            initialize_gamepad_backend(
                boot.app_config.input.gamepad_backend,
                gamepad_scratch_configs(&boot.profile_config.input),
                raw_input_bridge.clone(),
            )
        } else {
            crate::input::capture::InputCapture::new(
                None,
                gamepad_scratch_configs(&boot.profile_config.input),
                raw_input_bridge.clone(),
            )
            .ok()
        };
        let gamepad_slots = resolve_gamepad_runtime_slots(&boot.app_config.input, gamepad.as_ref());
        if let Some(backend) = &mut gamepad {
            backend.set_analog_config(
                gamepad_scratch_configs(&boot.profile_config.input),
                crate::input::gamepad::GamepadSlotMap::from_device_ids(gamepad_slots),
            );
        }

        phase.complete();
        let phase = StartupPhase::begin(startup_started_at, "obs_and_system_sound_catalog");
        let initial_window_mode = boot.app_config.video.mode.clone();
        let initial_monitor_name = boot.app_config.video.monitor_name.clone();
        let applied_obs_config = boot.app_config.obs.clone();
        let obs_controller = crate::obs::ObsController::spawn(applied_obs_config.clone());

        // システム SE / BGM の候補を起動時に一度だけスキャンする。
        // - `profile.[system_sound].bgm_dir` / `se_dir` が指定されていれば再帰スキャンして
        //   セットを集め、その中からランダム選択する(beatoraja 互換)。選曲画面へ戻る
        //   ときはスキャン済み候補から再抽選する。
        // - 空なら scan を省略し、`default_sound_dir` だけにフォールバックする。
        // - 既定値のままセットが無ければ、同梱スキンのセットを直接参照する。
        let system_sound_catalog = if viewer_mode {
            crate::system_sound::SoundSetCatalog::default()
        } else {
            system_sound_catalog_from_boot(&boot)
        };
        phase.complete();
        let phase = StartupPhase::begin(startup_started_at, "select_assets_and_result_signature");
        let select_preview =
            system_audio.as_ref().map(|audio| SelectChartPreview::new(audio.engine()));
        let select_assets = SelectAssetRuntime::new(
            select_preview,
            boot.app_paths.library_db.clone(),
            boot.app_paths.cache_dir.clone(),
        );
        let audio_output_open_attempted = audio_runtime.is_some();
        let initial_result_skin_signature = (!viewer_mode).then(|| {
            result_skin_signature_for_config(
                &boot.profile_config.skin,
                ResultSkinSlot::Normal,
                lua_runtime_state_with_mode(
                    lua_runtime_state_for_result(
                        false,
                        None,
                        false,
                        false,
                        bmz_render::snapshot::SkinKeyState::Unknown,
                        BTreeMap::new(),
                        [None; bmz_core::lane::LANE_COUNT],
                        &boot.profile_config.display_name,
                    ),
                    options.lua_skin_runtime_mode,
                ),
            )
        });
        phase.complete();
        let phase = StartupPhase::begin(startup_started_at, "select_folder_summary_runtime");
        let (select_folder_summary_ln_policy, select_folder_summary_rule_mode) =
            boot.profile_config.score_modes_with_fallback();
        let select_folder_summaries = if viewer_mode {
            let summaries = SelectFolderSummaryRuntime::disabled(
                &folder_stack,
                select_folder_summary_ln_policy,
                select_folder_summary_rule_mode,
            );
            phase.complete();
            summaries
        } else {
            phase.result(SelectFolderSummaryRuntime::new(
                boot.app_paths.library_db.clone(),
                boot.profile_paths.score_db.clone(),
                &folder_stack,
                select_folder_summary_ln_policy,
                select_folder_summary_rule_mode,
            ))?
        };
        let phase = StartupPhase::begin(startup_started_at, "app_state_assembly");
        let rian_table_identity = (!viewer_mode)
            .then(|| RianTableIdentity::from_ir_config(&boot.profile_config.ir))
            .flatten();
        let table_fetch = TableFetchRuntime::new(!viewer_mode, rian_table_identity);
        let queued_update_check = (!viewer_mode
            && boot.app_config.updates.enabled
            && boot.app_config.updates.check_on_startup)
            .then_some(("startup update check", false));
        let video_export = Box::new(crate::ui::chart_tools::VideoExportPanel::new({
            let proxy = event_proxy.clone();
            move || {
                let _ = proxy.send_event(AppUserEvent::VideoExportFinished);
            }
        }));

        let applied_ir_roots =
            boot.app_config.songs.roots.iter().filter(|root| root.disable_ir).cloned().collect();

        // Return the heap-owned app directly. Returning `Self` first also reserves
        // full-size temporaries in the async startup frame in debug builds, leaving
        // too little of Windows' main-thread stack for synchronous skin decoding.
        let mut app = Box::new(Self {
            startup_error: None,
            surface_error: None,
            renderer_recovery: renderer_recovery::RendererRecovery::new(
                options
                    .simulate_device_loss_secs
                    .map(|seconds| Duration::from_secs(seconds.into())),
            ),
            local_battle: Box::new(crate::local_battle::LocalBattleState::new(
                &boot.app_paths,
                &boot.profile_config,
            )),
            boot,
            window: None,
            first_frame_startup_completed: false,
            shutdown_requested,
            renderer,
            input: AppInputRuntime::with_gamepad_slots(
                crate::input::gamepad::GamepadSlotMap::from_device_ids(gamepad_slots),
            ),
            raw_input_bridge,
            gamepad,
            midi: Default::default(),
            event_loop_probe: if options.latency_event_loop_probe {
                Some(event_loop_probe::Probe::start(event_proxy.clone())?)
            } else {
                None
            },
            event_proxy,
            chart_queries: Default::default(),
            control: Default::default(),
            frame: FrameRuntime::new(now),
            deferred_boot: deferred_boot_action(boot_chart_id, &options),
            viewer_mode: options.viewer_play,
            viewer_resident: options.viewer_resident,
            select_viewer: None,
            chart_drop_since_redraw: false,
            viewer_waiting: false,
            viewer_seeks: Default::default(),
            viewer_chart_path: options.boot_play_path.as_deref().map(PathBuf::from),
            viewer_bms_random_seed: options.boot_bms_random_seed,
            viewer_paused: false,
            viewer_paused_play_elapsed: None,
            skip_result: options.skip_result,
            select: SelectRuntimeState {
                list_loader: Default::default(),
                autoplay_folder: None,
                select_ir: crate::screens::select_ir::SelectIrRanking::default(),
                applied_ir_roots,
                ir_battle: crate::app::select_ir_battle::SelectIrBattleRuntime::default(),
                player_stats,
                course_builder: None,
                delete_score_dialog: None,
                select_items,
                replay_slot_cache: RefCell::new(None),
                select_distribution_cache: RefCell::new(HashMap::new()),
                details: Box::default(),
                lr2_select_cache: Box::default(),
                lr2_skin_settings: Box::default(),
                virtual_folders,
                select_distributions: RefCell::new(Default::default()),
                difficulty_tables: Vec::new(),
                table_breadcrumb_cache: RefCell::new(HashMap::new()),
                entered_folder_titles: Vec::new(),
                difficulty_table_memberships: Default::default(),
                difficulty_table_revision: 0,
                select_folder_summaries,
                selected_index_stack: vec![0; folder_stack.len()],
                folder_stack,
                selected_index: 0,
                selection_generation: 0,
                arrange_option,
                arrange_option_2p,
                random_trainer: RandomTrainerState::default(),
                target_option,
                gauge_option,
                gauge_auto_shift_option,
                bottom_shiftable_gauge_option,
                double_option,
                hs_fix_option,
                session_mode,
                session_mode_once: None,
                reset_autoplay_on_return: false,
                autoplay_from_cli: session_mode.primary_autoplay(),
                select_mode_filter,
                select_difficulty_filter,
                selected_replay_slot,
                select_sort,
                select_keys,
                select_bar_scroll: SelectBarScroll::default(),
                select_hold_move: None,
                select_hold_started_at: None,
                select_hold_last_trigger_at: None,
                select_hold_control: None,
                select_analog_scroll_buffer: 0,
                select_analog_last_tick_at: None,
                select_analog_suppress_until_idle: false,
                select_scene_timer_armed: false,
                select_scene_started_at: now,
                left_first_select: false,
                select_bar_started_at: now,
                option_panel_started_at: now,
                option_panel_off_started_at: [None; 7],
                select_option_panel: 0,
                option_session: Default::default(),
                detail_options: Default::default(),
                select_exit_hold_started_at: None,
                select_exit_requested: false,
                select_assets,
                settings_edit: None,
                key_config_edit: None,
                search: SelectSearchRuntime::new(now),
                slider_drag: SkinSliderDrag::Idle,
            },
            play: Box::new(PlayRuntimeState {
                active_play: None,
                key_press_profile: None,
                active_course: None,
                last_play_snapshot: None,
                pending_decide: None,
                pending_play_start: None,
                pending_play_preload: None,
                result_saves_left_by_renderer_loss: Vec::new(),
                pending_course_stage_launch: None,
                pending_course_metrics: None,
                preloaded_play_session: None,
                play_preload_generation: 0,
                play_audio_preparation: Arc::default(),
                course_metrics_generation: 0,
                play_media_cache: None,
                play_ending: None,
                last_started_chart_id: None,
                replay_retry: None,
                last_battle_target: None,
                last_player2_profile: None,
                battle_bests: Default::default(),
                started_with_local_setting: false,
                play_table_text_primary: String::new(),
                play_table_text_secondary: String::new(),
                play_table_text_fallback: String::new(),
                difficulty_table_memberships: Default::default(),
                play_option_input: None,
                play_analog_scroll_buffer: 0,
                play_analog_last_tick_at: None,
                lane_cover_key_hold: None,
                lane_cover_wheel: Default::default(),
                play_entry_presentation: PlayEntryPresentation::Normal,
                play_scene_started_at: now,
                play_ready_sound_started_at: None,
                presentation: Default::default(),
                viewer_ready_timer_offset: TimeUs(0),
                play_ready_last_control_hold_at: None,
                decide_sound_stopped_for_chart_start: false,
                bga_preload: BgaPreloadRuntime::default(),
                play_stagefile_source: None,
                play_stagefile_loaded: false,
                play_stagefile_size: None,
                play_backbmp_source: None,
                play_backbmp_loaded: false,
                last_play_start_press_at: None,
                play_lane_target: PlayLaneTarget::Lift,
                player2_controls: Default::default(),
                decide_e1_held: false,
                play_e1_held: false,
                play_e2_held: false,
                play_e3_held: false,
                pre_start_rearrange_requested: false,
                play_exit_hold_started_at: None,
                practice_session: None,
                pending_practice_audio: None,
                previous_play_pcm: None,
                practice_chart_zero_time: None,
            }),
            result: Box::new(ResultRuntimeState {
                prepared_course_finish: None,
                finished_course: None,
                course_replay_retry: None,
                finished_course_skin_summary: None,
                finished_course_hash: None,
                finished_course_rian_hash_v1: None,
                finished_course_bms_ir_key: None,
                finished_course_ir_attempted: false,
                finished_play: None,
                result_favorite_chart: false,
                result_favorite_song: false,
                result_ir: None,
                last_play_session_mode: SessionMode::Normal,
                last_play_freq_semitones: 0,
                result_scene_started_at: now,
                auto_exit_pause: Default::default(),
                result_rule_switched_at: None,
                lr2_result_progress: Default::default(),
                lr2_result_epoch: None,
                result_skin_audio: None,
                result_exit: None,
                result_key5_held: false,
                result_key7_held: false,
                result_gauge_graph_type: GaugeType::Normal as i32,
                result_panel: 0,
                result_panel_changed_at_ms: None,
                result_ir_scroll: ResultIrScrollRuntime::default(),
            }),
            jobs: AppJobs {
                config_saver: config_saver::ConfigSaver::new(),
                profile_change: None,
                ir_sync: None,
                ir_manual: ir_manual_handle,
                pending_locale_refresh: false,
                table_fetch,
                song_scan: SongScanRuntime::default(),
                pending_replay_import: None,
                import_deletion: None,
                dropped_replay: None,
                chart_downloads: Default::default(),
                bulk_download: Default::default(),
                pending_bulk_download: None,
                download_request_id: 0,
                download_selections: Vec::new(),
                download_registrations: Vec::new(),
                updates: update_runtime::AppUpdateRuntime {
                    queued_check: queued_update_check,
                    #[cfg(target_os = "linux")]
                    linux_notice_pending: !viewer_mode,
                    ..Default::default()
                },
                startup_rival_sync,
                pending_rival_sync: None,
                startup_course_link_repair: !viewer_mode,
                pending_course_link_repair: None,
                maintenance_select_tx,
            },
            integrations: IntegrationRuntimeState {
                playback: None,
                oraja_helper: Default::default(),
                obs_config_deferred: false,
                obs_controller,
                applied_obs_config,
                exit_configs_saved: false,
                exit_prepared: false,
                last_scene_kind: None,
                discord_presence: None,
                discord_presence_config: None,
                last_obs_event_key: None,
                last_obs_viewer_play: None,
            },
            screenshots: Default::default(),
            smoke: SmokeRuntime {
                smoke_exit_after_frames: options.smoke_exit_after_frames,
                smoke_exit_after_play_frames: options.smoke_exit_after_play_frames,
                smoke_exit_after_result_frames: options.smoke_exit_after_result_frames,
                smoke_exit_on_result: options.smoke_exit_on_result,
                smoke_screenshot_path: options.smoke_screenshot_path.as_ref().map(PathBuf::from),
                left_overlay_toast: None,
                rendered_frames: 0,
                rendered_play_frames: 0,
                rendered_result_frames: 0,
                app_started_at: now,
                startup_started_at,
                first_present_logged: false,
                first_present_phase: None,
            },
            skin: SkinRuntimeState {
                scene_entry_waits: HashSet::new(),
                lua_runtime_mode: options.lua_skin_runtime_mode,
                skin_catalog,
                skin_defs_cache: BTreeMap::new(),
                skin_header_checks: BTreeMap::new(),
                default_skin_manifest,
                skin_pipeline: Box::new(skin_pipeline),
                skin_video_sources: initial_skin_video_sources,
                pending_skin_render_probe: None,
                last_play_skin_signature: None,
                last_result_skin_signature: initial_result_skin_signature.map(Box::new),
                result_skin_prewarm: None,
                select_skin_prewarm: None,
            },
            audio: AppAudioRuntimeState {
                pending_audio_apply: false,
                draining_audio: None,
                audio_runtime,
                audio_output_open_attempted,
                audio_diagnostics_last_log_at: now,
                audio_diagnostics_last: None,
                audio_open_error: None,
                system_audio,
                system_sound_catalog,
                system_sound_selection: None,
                system_sound: None,
                select_enter_pending: false,
                select_bgm_pending: false,
                pending_system_sound: None,
                pending_system_sound_normalization: None,
                system_sound_generation: 0,
                system_sound_normalization_generation: 0,
                skin_lua_audio: Default::default(),
            },
            ui: UiRuntimeState {
                egui: None,
                video_export,
                #[cfg(target_os = "linux")]
                wayland_clipboard: None,
                #[cfg(target_os = "linux")]
                idle_inhibitor: None,
                log_buffer,
                applied_window_mode: initial_window_mode,
                skin_display_toggles: Default::default(),
                applied_monitor_name: initial_monitor_name,
                exclusive_fullscreen_fallback_active: false,
                focused: true,
                last_cursor_action_at: now,
                last_cursor_position: None,
                cursor_visible: None,
            },
            course_editor_cache: course_editor::CourseEditorDataCache::default(),
            arena: arena_flow::state::ArenaState::new(arena_flow::state::ArenaRelay::from_env(
                std::env::var_os(arena_flow::state::RELAY_URL_ENV),
            )),
            meta_animations: Default::default(),
        });
        phase.complete();
        let phase = StartupPhase::begin(startup_started_at, "constructor_final_setup");
        if options.boot_result_sample {
            tracing::info!("booting directly into synthetic result screen");
            app.result.finished_play = Some(debug_boot_finished_play_session());
            app.result.result_gauge_graph_type = app
                .result
                .finished_play
                .as_ref()
                .map(|finished| finished.summary.gauge_type as i32)
                .unwrap_or(GaugeType::Normal as i32);
            app.result.result_key5_held = false;
            app.result.result_key7_held = false;
            app.result.result_scene_started_at = Instant::now();
            app.spawn_result_skin_decode_for(ResultSkinSlot::Normal);
        }
        if app.audio.system_audio.is_some() && !app.viewer_mode {
            app.start_system_sound_load();
        }
        app.sync_discord_presence_config();
        if !app.viewer_mode {
            app.record_launched_version();
        }
        phase.complete();
        tracing::info!(
            before_catalog_ms,
            skins_ms,
            after_skins_ms = now.elapsed().as_millis(),
            constructor_total_ms = constructor_started_at.elapsed().as_millis(),
            "startup constructor timings"
        );
        if app.local_battle_selected() && app.local_battle.unavailable {
            let text = Localizer::new(app.boot.profile_config.ui.locale());
            app.show_left_overlay_toast(text.text("toast-local-battle-guest"));
        }
        constructor_phase.complete();
        if let Some(report) = &mut app.boot.startup_scan
            && !report.removals.is_empty()
        {
            app.jobs.song_scan.review = Some(QueuedSongScan {
                roots: Vec::new(),
                force: false,
                label: "startup cleanup review".into(),
                scope: SongScanScope::Library,
                start_failures: 0,
                approved: Some(Arc::new(std::mem::take(&mut report.removals))),
            });
        }
        Ok(app)
    }
}

pub(super) const fn initial_session_mode(
    battle_on_start: bool,
    autoplay_on_start: bool,
    practice_on_start: bool,
) -> SessionMode {
    if battle_on_start && autoplay_on_start {
        SessionMode::AutoplayBattle
    } else if battle_on_start {
        SessionMode::GBattle
    } else if practice_on_start {
        SessionMode::Practice
    } else if autoplay_on_start {
        SessionMode::Autoplay
    } else {
        SessionMode::Normal
    }
}
