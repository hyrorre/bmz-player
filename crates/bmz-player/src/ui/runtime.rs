use super::*;
use winit::event::ElementState;
use winit::keyboard::{Key, KeyCode, PhysicalKey};

/// 設定パネルの出力デバイス選択 ComboBox 用キャッシュ。
#[derive(Default)]
pub(super) struct AudioDevicePickerState {
    /// 列挙済み出力デバイス名(ASIO ならドライバ名)。
    pub(super) names: Vec<String>,
    /// `names` を列挙したときのバックエンド。変化したら再列挙する。
    pub(super) backend: Option<AudioBackend>,
}

impl EguiLayer {
    /// `show_fps` は右上 FPS オーバーレイの初期表示状態。
    pub fn new(
        window: &Window,
        show_fps: bool,
        font_search_paths: Vec<PathBuf>,
        ir_manual: crate::ir::manual_job::IrManualHandle,
    ) -> Self {
        let ctx = egui::Context::default();
        // 倍率はプロファイル設定で管理し、egui 標準ショートカットとの競合を避ける。
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
        let font_coverage = bmz_render::FontCoverage::Japanese;
        install_cjk_fonts(&ctx, font_coverage, &font_search_paths);
        let state = egui_winit::State::new(
            ctx.clone(),
            ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        Self {
            ctx,
            state,
            last_cursor_icon: None,
            cursor_icon_changed: false,
            text_focus: false,
            #[cfg(windows)]
            deferred_editor: Vec::new(),
            #[cfg(windows)]
            raw_keys: Default::default(),
            font_coverage,
            font_search_paths,
            visible: false,
            last_menu_page: None,
            settings_diff: SettingsDiffTracker::default(),
            result_panel: ResultPanelState::default(),
            merge_folders: Default::default(),
            download_list: Default::default(),
            debug_log_filter: DebugLogFilter::default(),
            debug_log_autoscroll: true,
            show_fps,
            key_config: EguiKeyConfigUiState::default(),
            course_editor: CourseEditorUiState::default(),
            skin_ui_path_cache: SkinUiPathCache::default(),
            license_notice_text: None,
            update_dialog_active: false,
            select_modal_dialog_active: false,
            offset_check: Default::default(),
            arena_panel: Default::default(),
            library_settings: LibrarySettingsState::default(),
            audio_device_picker: AudioDevicePickerState::default(),
            obs_scene_picker: ObsScenePickerState::default(),
            ir_login: IrLoginUiState::default(),
            ir_device_key: IrDeviceKeyUiState::default(),
            ir_manual: IrManualUi::new(ir_manual),
            profile_manager: ProfileManagerUiState::default(),
            directory_open_status: None,
            storage_description: None,
            cache_cleanup: None,
            textures_lost: false,
        }
    }

    /// The new renderer has no egui textures. egui sends textures only as
    /// deltas, so the next frame carries the whole font atlas again.
    pub fn restore_textures_after_renderer_recreation(&mut self) {
        self.textures_lost = true;
    }

    /// Fonts exist only after `run_ui`, so this runs on that frame's output.
    fn resend_lost_textures(&mut self, delta: &mut egui::TexturesDelta) {
        if std::mem::take(&mut self.textures_lost) {
            prepend_full_font_texture(&self.ctx, delta);
        }
    }

    fn open_bmz_menu(&mut self) {
        open_menu_window(&self.ctx, &mut self.visible);
        self.last_menu_page = None;
        self.profile_manager.summaries.invalidate();
    }

    fn reset_menu_session_caches(&mut self) {
        self.library_settings.score.deletion.dismiss_preview();
        self.last_menu_page = None;
        self.profile_manager.summaries.invalidate();
        self.settings_diff.clear();
    }

    pub(crate) fn close_menu(&mut self) {
        if self.visible {
            self.toggle();
        }
    }

    /// BMZ メニューの表示状態を反転する (F1)。
    pub fn toggle(&mut self) {
        // The sync check keeps the menu for its return to the settings pages.
        if self.offset_check.in_play() {
            return;
        }
        if self.visible {
            self.visible = false;
            self.cancel_key_config_listening();
            self.offset_check.close();
            self.reset_menu_session_caches();
        } else {
            self.open_bmz_menu();
            self.result_panel.request_raise();
        }
        tracing::info!(visible = self.visible, "egui menu toggled");
    }

    /// ESC で BMZ メニューを閉じる。
    ///
    /// 文字入力中など egui が ESC を消費したときと、プルダウン等のポップアップを
    /// 表示中は、egui 側の「入力・ポップアップを閉じる」を優先してメニューは残す。
    /// ポップアップはキーボードフォーカスを持たず egui-winit が未消費と報告するため、
    /// その ESC は [`MenuEscape::KeptForPopup`] として画面側へ渡さない。
    pub fn close_on_escape(&mut self, egui_consumed: bool) -> MenuEscape {
        let action = menu_escape_action(&self.ctx, self.visible, egui_consumed);
        if action == MenuEscape::ClosedMenu {
            self.toggle();
        }
        action
    }

    /// 選曲画面の「詳細設定」から BMZ メニューを開く。表示中のページは維持する。
    pub fn open_advanced_settings(&mut self) {
        self.open_bmz_menu();
        tracing::info!("egui advanced settings opened from select");
    }

    /// 選曲スキンの beatoraja event 14 からスキン設定を直接開く。
    pub fn open_skin_settings(&mut self) {
        self.open_bmz_menu();
        SettingsNavigation::select(&self.ctx, SettingsPage::Skin);
        tracing::info!("egui skin settings opened from select");
    }

    pub fn open_random_trainer(&mut self) {
        self.open_bmz_menu();
        SettingsNavigation::select(&self.ctx, SettingsPage::RandomTrainer);
    }

    /// profile側からFPS表示設定が変更されたとき、eguiのcheckbox状態も揃える。
    pub fn set_show_fps(&mut self, show_fps: bool) {
        self.show_fps = show_fps;
    }

    pub(crate) fn import_deletion_blocks_input(&self) -> bool {
        self.library_settings.score.deletion.blocks_game_input()
    }

    pub(crate) fn begin_import_deletion(&mut self, request: &ImportDeleteRequest) {
        self.library_settings.score.deletion.begin(request);
    }

    pub(crate) fn finish_import_deletion(
        &mut self,
        preview: Option<Box<crate::storage::score_db::delete_imports::ImportDeletion>>,
        message: String,
        error: bool,
    ) {
        self.library_settings.score.deletion.finish(preview, ImportFeedback { message, error });
    }

    pub fn set_score_import_status(&mut self, status: String, error: bool) {
        self.library_settings.score.feedback = ImportFeedback { message: status, error };
    }

    pub fn set_replay_import_status(&mut self, status: String, error: bool) {
        self.library_settings.replay.feedback = ImportFeedback { message: status, error };
    }

    pub fn set_replay_import_progress(&mut self, progress: Option<ReplayImportProgress>) {
        self.library_settings.replay.progress = progress;
    }

    pub(crate) fn sync_midi(&mut self, capture: &mut crate::input::midi::MidiCapture) {
        if std::mem::take(&mut self.key_config.reconnect_midi) {
            capture.reconnect();
        }
        self.key_config.midi = capture.status();
    }

    pub(crate) fn editing_text(&self) -> bool {
        self.text_focus && !self.key_config_listening()
    }

    #[cfg(windows)]
    pub(crate) fn keyboard_target(&self) -> Option<(KeyMode, KeyBindingTarget)> {
        self.key_config.listening.map(|t| (t.key_mode, t.target))
    }

    #[cfg(windows)]
    pub(crate) fn defer_editor_event(
        &mut self,
        window: &Window,
        event: &WindowEvent,
        queue: &crate::input::keyboard::KeyboardUi,
    ) {
        // Translate with the current modifiers and clipboard, but keep the
        // resulting events out of egui until raw ownership is known.
        let first = self.state.egui_input().events.len();
        let _ = self.state.on_window_event(window, event);
        let events = &mut self.state.egui_input_mut().events;
        if events.len() > first {
            if self.deferred_editor.len() + events.len() - first > 4096 {
                self.deferred_editor.clear();
                events.truncate(first);
                return;
            }
            self.deferred_editor.extend(events.drain(first..));
            queue.defer_editor();
        }
    }

    #[cfg(windows)]
    pub(crate) fn has_deferred_editor_events(&self) -> bool {
        !self.deferred_editor.is_empty()
    }

    #[cfg(windows)]
    pub(crate) fn finish_editor_events(&mut self, ready: bool, blocked: bool) {
        if self.deferred_editor.is_empty() {
            return;
        }
        if blocked || !self.editing_text() {
            self.deferred_editor
                .retain(|event| matches!(event, egui::Event::Key { pressed: false, .. }));
        } else if !ready {
            return;
        }
        self.state.egui_input_mut().events.append(&mut self.deferred_editor);
    }

    #[cfg(windows)]
    pub(crate) fn reset_raw_keys(&mut self) {
        self.finish_editor_events(false, true);
        let input = self.state.egui_input_mut();
        for key in self.raw_keys.drain() {
            input.events.push(egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: false,
                repeat: false,
                modifiers: input.modifiers,
            });
        }
    }

    #[cfg(windows)]
    pub(crate) fn raw_keyboard(
        &mut self,
        event: &crate::input::keyboard::Stroke,
        owns: bool,
        practice: bool,
        course: bool,
    ) -> bool {
        let pressed = event.state == ElementState::Pressed;
        if (!pressed || (!self.editing_text() && !owns))
            && let Some(bmz_gameplay::input::backend::PhysicalControl::KeyboardKey(name)) =
                crate::input::winit::physical_key_to_control(event.physical_key)
            && let Some(key) = egui::Key::from_name(name.strip_prefix("Numpad").unwrap_or(&name))
            && (if !pressed {
                self.raw_keys.remove(&key)
            } else if event.repeat {
                self.raw_keys.contains(&key)
            } else {
                self.raw_keys.insert(key)
            })
        {
            let input = self.state.egui_input_mut();
            input.events.push(egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: event.repeat,
                modifiers: input.modifiers,
            });
        }
        egui_consumed_game_input(
            self.visible,
            practice,
            course,
            self.modal_dialog_active(),
            self.profile_manager.busy,
            self.ctx.egui_wants_keyboard_input()
                || event.physical_key == PhysicalKey::Code(KeyCode::Tab),
        )
    }

    #[cfg(all(test, windows))]
    pub(crate) fn stage_editor_text_for_test(
        &mut self,
        queue: &crate::input::keyboard::KeyboardUi,
    ) {
        self.text_focus = true;
        self.deferred_editor.push(egui::Event::Text("1".into()));
        queue.defer_editor();
    }

    #[cfg(all(test, windows))]
    pub(crate) fn has_editor_text_for_test(&self) -> bool {
        self.state.egui_input().events.iter().any(|e| matches!(e, egui::Event::Text(_)))
    }

    #[cfg(all(test, windows))]
    pub(crate) fn listen_for_test(&mut self, key_mode: KeyMode, target: KeyBindingTarget) {
        self.key_config.listening = Some(EguiKeyConfigListenTarget { key_mode, target });
    }

    pub(crate) fn set_offset_check_available(&self, available: bool) {
        offset_check::set_available(&self.ctx, available);
    }

    pub fn key_config_listening(&self) -> bool {
        self.key_config.listening.is_some()
    }

    pub fn key_config_controller_listening(&self) -> bool {
        self.key_config.listening.is_some_and(|active| active.target.slot().is_controller())
    }

    pub fn cancel_key_config_listening(&mut self) {
        self.key_config.listening = None;
    }

    pub fn capture_key_config_keyboard(&mut self, control: &str) -> EguiKeyConfigInput {
        self.key_config.capture_keyboard(control)
    }

    pub fn capture_key_config_button(&mut self, control: &str, midi: bool) -> EguiKeyConfigInput {
        self.key_config.capture_button(control, midi)
    }

    pub fn set_key_config_status(&mut self, message: String, error: bool) {
        self.key_config.status = Some(EguiKeyConfigStatus { message, error });
    }

    pub(crate) fn menu_or_modal_open(&self) -> bool {
        self.visible || self.blocks_game_input(false)
    }

    pub(crate) fn uses_system_cursor(&self) -> bool {
        self.menu_or_modal_open() || self.ctx.egui_wants_pointer_input()
    }

    pub(crate) fn take_cursor_icon_changed(&mut self) -> bool {
        std::mem::take(&mut self.cursor_icon_changed)
    }

    fn handle_platform_output(&mut self, window: &Window, output: egui::PlatformOutput) {
        let icon = output.cursor_icon;
        self.cursor_icon_changed |= self.last_cursor_icon != Some(icon);
        self.last_cursor_icon = Some(icon);
        self.state.handle_platform_output(window, output);
    }

    pub fn course_editor_visible(&self) -> bool {
        self.visible && SettingsNavigation::load(&self.ctx).page == SettingsPage::CourseEditor
    }

    pub fn course_editor_search_query(&self) -> &str {
        &self.course_editor.search_query
    }

    pub(crate) fn course_editor_entries(&self) -> &[bmz_core::course::CourseEntry] {
        self.course_editor.draft.as_ref().map_or(&[], |draft| draft.entries.as_slice())
    }

    pub fn finish_course_editor_action(&mut self, result: CourseEditorResult) {
        self.course_editor.finish(result);
    }

    pub(crate) fn refresh_course_editor_selection(&mut self, data: &CourseEditorData) {
        self.course_editor.refresh_selected(data);
    }

    /// winit イベントを egui へ供給する。
    ///
    /// 戻り値が true のとき、その入力は egui が消費したのでゲーム側へ伝播させない。
    /// メニュー非表示中は egui に状態は渡すが消費とは扱わず、ゲーム操作を妨げない。
    pub fn on_window_event(
        &mut self,
        window: &Window,
        event: &WindowEvent,
        practice_overlay: bool,
        select_course_builder: bool,
        search_active: bool,
    ) -> (bool, Option<String>) {
        let first_new_event = self.state.egui_input().events.len();
        let response = self.state.on_window_event(window, event);
        let consumed = egui_consumed_game_input(
            self.visible,
            practice_overlay,
            select_course_builder,
            self.modal_dialog_active(),
            self.profile_manager.busy,
            response.consumed,
        );
        let paste = if search_active
            && !consumed
            && !self.blocks_game_input(practice_overlay)
            && let WindowEvent::KeyboardInput { event, is_synthetic: false, .. } = event
            && event.state == ElementState::Pressed
        {
            let input = self.state.egui_input_mut();
            if input.modifiers.alt {
                // AltGr can appear as Ctrl+Alt and still be ordinary text input.
                None
            } else {
                take_paste_event(&mut input.events, first_new_event).or_else(|| {
                    // egui-winit emits no event when the clipboard has no text.
                    // Consume Ctrl/Cmd+V even if winit supplies a literal "v".
                    (input.events.len() == first_new_event
                        && input.modifiers.command
                        && (event.physical_key == PhysicalKey::Code(KeyCode::KeyV)
                            || matches!(&event.logical_key, Key::Character(key)
                                if key.eq_ignore_ascii_case("v"))))
                    .then(String::new)
                })
            }
        } else {
            None
        };
        (consumed, paste)
    }

    fn modal_dialog_active(&self) -> bool {
        // A preview can arrive between frames, and a confirmed write outlives the menu.
        self.update_dialog_active
            || self.select_modal_dialog_active
            || self.import_deletion_blocks_input()
    }

    /// egui のモーダル状態が、画面側の入力を専有するか。
    ///
    /// F1 メニューは表示中でも入力を一律には専有せず、各 window event の consumed 状態で伝播を決める。
    pub fn blocks_game_input(&self, practice_overlay: bool) -> bool {
        blocks_game_input_for_modal_state(
            practice_overlay,
            self.modal_dialog_active(),
            self.profile_manager.busy,
        )
    }

    /// 設定 metadata や profile 差分検出を含む完全な egui frame が必要かを返す。
    ///
    /// F1 menu 等が閉じている場合は、winit/egui の入力状態と texture delta だけを
    /// 進める idle frame へ切り替えられる。
    pub fn needs_full_frame(
        &self,
        scene: &str,
        practice_overlay: bool,
        select_course_builder: bool,
        has_update_dialog: bool,
    ) -> bool {
        self.profile_manager.busy
            || self.profile_operations_busy()
            || SettingsFeedback::has_pending(&self.ctx)
            || egui_frame_needs_full_state(
                self.visible,
                practice_overlay,
                select_course_builder,
                has_update_dialog,
                scene,
            )
    }

    pub(crate) fn cancel_select_navigation_input(&mut self) {
        self.state.egui_input_mut().events.retain(|event| {
            matches!(
                event,
                egui::Event::PointerMoved(_)
                    | egui::Event::PointerGone
                    | egui::Event::WindowFocused(_)
            )
        });
        self.ctx.stop_dragging();
        self.ctx.input_mut(|input| {
            input.pointer = Default::default();
            input.keys_down.clear();
        });
    }

    /// UI が非表示のフレームを最小構成で進める。
    ///
    /// `take_egui_input` と `textures_delta` の消費は継続し、F1 で再表示したときに
    /// 入力状態や managed texture が不整合にならないようにする。
    pub fn run_idle_frame(
        &mut self,
        window: &Window,
        font_coverage: bmz_render::FontCoverage,
    ) -> EguiFrame {
        if font_coverage != self.font_coverage {
            install_cjk_fonts(&self.ctx, font_coverage, &self.font_search_paths);
            self.font_coverage = font_coverage;
        }
        self.update_dialog_active = false;
        self.select_modal_dialog_active = false;
        self.reset_menu_session_caches();
        let raw_input = self.state.take_egui_input(window);
        let full_output = self.ctx.run_ui(raw_input, |_| {});
        self.text_focus = full_output.platform_output.ime.is_some();
        self.handle_platform_output(window, full_output.platform_output);
        let primitives = self.ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        let mut textures_delta = full_output.textures_delta;
        self.resend_lost_textures(&mut textures_delta);
        EguiFrame { primitives, textures_delta, pixels_per_point: full_output.pixels_per_point }
    }

    /// 1 フレーム分の UI を構築し、描画データと要求されたアクションを返す。
    pub fn run(&mut self, window: &Window, context: EguiRunContext<'_>) -> EguiOutput {
        let EguiRunContext {
            info,
            log_buffer,
            settings:
                EguiSettingsInput {
                    app_config,
                    profile_config,
                    app_paths,
                    profile_root,
                    skin_meta,
                    skin_catalog,
                },
            devices,
            library: library_input,
            mut select,
            mut result,
            mut practice,
            update_dialog,
            chart_tools,
            arena,
        } = context;
        let font_coverage = profile_config.ui.locale().font_coverage();
        if font_coverage != self.font_coverage {
            install_cjk_fonts(&self.ctx, font_coverage, &self.font_search_paths);
            self.font_coverage = font_coverage;
        }
        let text = Localizer::new(profile_config.ui.locale());
        self.ctx.set_zoom_factor(profile_config.ui.zoom_factor());
        let raw_input = self.state.take_egui_input(window);
        let ctx = self.ctx.clone();
        SettingsFeedback::profile_changed(&ctx, &profile_config.id);
        let mut settings = EguiSettingsActions::default();
        let mut library = EguiLibraryActions::default();
        let mut scene = EguiSceneActions::default();
        let show_fps = &mut self.show_fps;
        let license_notice_text = &mut self.license_notice_text;
        self.ir_device_key.poll(text);
        let profile_change_busy = self.profile_manager.busy;
        if let Some(path) = self.merge_folders.poll() {
            library.song_scans.push(SongScanRequest {
                roots: vec![PathEntry {
                    disable_ir: false,
                    path: crate::paths::normalize_library_path(&path.to_string_lossy()),
                    enabled: true,
                    recursive: true,
                }],
                force: false,
                label: text.text("merge-title"),
            });
        }
        // What was decided in an arena room stays until the attempt ends.
        let arena_fixed = arena.as_ref().is_some_and(|view| view.options_fixed);
        ctx.data_mut(|data| data.insert_temp(super::arena_panel::options_fixed_id(), arena_fixed));
        let settings_editable =
            !result.course_stage && !arena_fixed && !scene_restricts_settings(info.scene);
        SettingsNavigation::show_arena(&ctx, arena.is_some());
        let arena_panel = &mut self.arena_panel;
        let visible_flag = &mut self.visible;
        let ir_login = &mut self.ir_login;
        let directory_open_status = &mut self.directory_open_status;
        let update_dialog_allowed =
            update_dialog.is_some() && (info.scene == "Select" || *visible_flag);
        self.update_dialog_active = update_dialog_allowed;
        let delete_score_dialog_allowed =
            select.delete_score_dialog.is_some() && info.scene == "Select";
        let removal_review = select.removal_review.filter(|_| {
            info.scene == "Select" && !update_dialog_allowed && !delete_score_dialog_allowed
        });
        self.select_modal_dialog_active = delete_score_dialog_allowed || removal_review.is_some();
        let full_output = ctx.run_ui(raw_input, |ui| {
            if crate::cli::latency_validation_enabled() {
                egui::Area::new(egui::Id::new("latency_test_banner"))
                    .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 8.0))
                    .interactable(false)
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.label(tr!(text, "latency-test-no-save"));
                        });
                    });
            }
            if profile_change_busy {
                egui::Window::new(tr!(text, "profile-manager-title"))
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                    .show(ui.ctx(), |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr!(text, "profile-manager-switching"));
                        });
                    });
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                return;
            }
            if update_dialog_allowed && let Some(dialog) = update_dialog {
                settings.update_dialog =
                    build_update_dialog(ui.ctx(), dialog, &app_paths.data_dir, text);
            }
            if let Some(count) = removal_review {
                let modal =
                    egui::Modal::new(egui::Id::new("review_song_removals")).show(ui.ctx(), |ui| {
                        ui.set_max_width(480.0);
                        ui.heading(tr!(text, "library-review-title"));
                        let mut args = FluentArgs::new();
                        args.set("count", count as i64);
                        ui.label(text.format("library-review-message", &args));
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui.button(tr!(text, "library-review-keep")).clicked() {
                                scene.removal_action = Some(RemovalAction::Keep);
                            }
                            if ui.button(tr!(text, "library-review-rescan")).clicked() {
                                scene.removal_action = Some(RemovalAction::Rescan);
                            }
                            if ui.button(tr!(text, "library-review-remove")).clicked() {
                                scene.removal_action = Some(RemovalAction::Remove);
                            }
                        });
                    });
                if modal.should_close() {
                    scene.removal_action = Some(RemovalAction::Keep);
                }
            }
            if delete_score_dialog_allowed
                && let Some(dialog) = select.delete_score_dialog.as_deref_mut()
            {
                scene.delete_score_dialog = build_delete_score_dialog(ui.ctx(), dialog, text);
            }
            if let Some(practice_ctx) = practice.as_mut() {
                scene.record_practice(build_practice_panel(ui.ctx(), practice_ctx, text));
            }
            if let Some(builder) = select.course_builder.as_mut() {
                scene.course_builder = build_select_course_builder_panel(ui.ctx(), builder, text);
            }
            if !*visible_flag && info.scene != "Play" {
                chart_tools.video_export.progress_overlay(ui.ctx(), text);
            }
            // Over its play screen the sync check replaces the menu.
            if self.offset_check.in_play() {
                self.offset_check.show_play_panel(ui.ctx(), text);
                return;
            }
            let mut import_page_active = false;
            if *visible_flag {
                let ctx = ui.ctx();
                if let Some(preview) = select.course_preview {
                    build_course_preview_panel(ctx, preview, text);
                }
                let profile_name = profile_config.display_name.clone();
                let last_menu_page = &mut self.last_menu_page;
                let build_contents = |ui: &mut egui::Ui, page| {
                    if *last_menu_page != Some(page) {
                        *last_menu_page = Some(page);
                        self.skin_ui_path_cache.clear();
                        self.storage_description = None;
                        self.profile_manager.summaries.invalidate();
                    }
                    match page {
                        SettingsPage::VideoExport => {
                            chart_tools.video_export.show(
                                ui,
                                chart_tools.target,
                                app_paths,
                                profile_config,
                                chart_tools.profile,
                                &mut self.profile_manager.summaries,
                                text,
                            );
                        }
                        SettingsPage::SongMerge => self.merge_folders.show(
                            ui,
                            app_paths,
                            app_config,
                            info.scene == "Select" && library_input.song_scan_status.is_none(),
                            text,
                        ),
                        SettingsPage::Downloads => {
                            ui.add_enabled_ui(settings_editable, |ui| {
                                settings.save_app |= ui
                                    .checkbox(
                                        &mut app_config.downloads.merge_existing,
                                        text.text("merge-download-setting"),
                                    )
                                    .changed();
                                settings.save_app |= downloads::build_archive_setting(
                                    ui,
                                    &mut app_config.downloads.http_keep_archive,
                                    text,
                                );
                            });
                            ui.separator();
                            library.downloads.extend(downloads::build_download_page(
                                ui,
                                library_input.downloads,
                                &mut self.download_list,
                                library_input.download_preview,
                                library_input.download_scope.as_ref(),
                                info.scene == "Select",
                                library_input.difficulty_tables,
                                text,
                            ));
                        }
                        SettingsPage::CourseEditor => {
                            scene.course_editor = build_course_editor_page(
                                ui,
                                &mut self.course_editor,
                                select.course_editor,
                                profile_root,
                                info.scene == "Select",
                                text,
                            );
                        }
                        SettingsPage::RandomTrainer => {
                            build_random_trainer_page(ui, select.random_trainer, text);
                        }
                        SettingsPage::Arena => {
                            if let Some(view) = &arena {
                                super::arena_panel::build_arena_page(
                                    ui,
                                    arena_panel,
                                    view,
                                    text,
                                    &mut scene.arena,
                                );
                            }
                        }
                        SettingsPage::Debug => build_debug_page(
                            ui,
                            info,
                            log_buffer,
                            &mut self.debug_log_filter,
                            &mut self.debug_log_autoscroll,
                            text,
                        ),
                        _ => {
                            self.settings_diff.sync_before(app_config, profile_config);
                            let profile_settings_actions = build_profile_settings_panel(
                                ui,
                                ProfileSettingsPanelContext {
                                    app_paths,
                                    profile: profile_config,
                                    app_config,
                                    show_fps,
                                    ir_login,
                                    ir_device_key: &mut self.ir_device_key,
                                    ir_manual: &mut self.ir_manual,
                                    profile_manager: &mut self.profile_manager,
                                    key_config: &mut self.key_config,
                                    profile_root,
                                    unrestricted: settings_editable,
                                    text,
                                },
                            );
                            settings.record_profile(profile_settings_actions);
                            // Decide / Play 中は IR 設定と同様に、一括操作・再送信を開かない。
                            if settings_editable {
                                build_ir_queue_section(
                                    ui,
                                    &profile_config.ir,
                                    &mut self.ir_manual,
                                    text,
                                );
                            }
                            build_settings_panel(
                                ui,
                                app_config,
                                profile_config,
                                show_fps,
                                settings_editable,
                                text,
                                SettingsPanelState {
                                    window,
                                    library_input: &library_input,
                                    library: &mut self.library_settings,
                                    devices: &devices,
                                    audio_device_picker: &mut self.audio_device_picker,
                                    obs_scene_picker: &mut self.obs_scene_picker,
                                    key_config: &mut self.key_config,
                                    data_dir: &app_paths.data_dir,
                                    profile_root,
                                },
                                &mut settings,
                                &mut library,
                            );
                            SettingsSection::new(
                                SettingsPage::Select,
                                tr!(text, "delete-score-section-title"),
                            )
                            .scope(tr!(text, "settings-scope-profile"))
                            .id_salt("select_delete_local_score")
                            .show(ui, |ui| {
                                ui.small(tr!(text, "delete-score-section-help"));
                                ui.add_space(4.0);
                                let selected_chart =
                                    match chart_tools.target {
                                        Some(super::chart_tools::VideoExportTarget::Select(
                                            row,
                                        )) if row.score_sha256().is_some() => Some(row),
                                        _ => None,
                                    };
                                if let Some(row) = selected_chart {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.strong(tr!(text, "delete-score-target-chart"));
                                        ui.label(row.display_title());
                                    });
                                    ui.add_space(4.0);
                                    let button_label = text.text("delete-score-open-button");
                                    if ui.add(widgets::danger_button(ui, &button_label)).clicked() {
                                        scene.open_delete_score_dialog = true;
                                    }
                                } else {
                                    ui.small(tr!(text, "delete-score-chart-required"));
                                    let button_label = text.text("delete-score-open-button");
                                    ui.add_enabled(
                                        false,
                                        widgets::danger_button(ui, &button_label),
                                    );
                                }
                            });
                            SettingsSection::new(SettingsPage::General, tr!(text, "menu-storage"))
                                .id_salt("settings_general_directories")
                                .show(ui, |ui| {
                                    build_storage_section(
                                        ui,
                                        app_paths,
                                        profile_root,
                                        directory_open_status,
                                        &mut self.storage_description,
                                        &mut self.cache_cleanup,
                                        text,
                                    );
                                });
                            build_third_party_notice_page(ui, app_paths, license_notice_text);
                            let skin_actions = build_skin_panel(
                                ui,
                                &mut profile_config.skin,
                                skin_meta,
                                skin_catalog,
                                app_paths,
                                &mut self.skin_ui_path_cache,
                                text,
                            );
                            settings.record_skin(skin_actions);
                            // Inside the diff so an applied result is saved.
                            self.offset_check.show(ui.ctx(), profile_config, text);
                            let diff = self.settings_diff.finish(app_config, profile_config);
                            SettingsFeedback::changed(ctx, diff.app, diff.profile);
                            settings.devices.sync_obs |= diff.obs;
                            library.refresh_select |= diff.table_sources;
                        }
                    }
                };
                let menu_expanded = build_menu_window(
                    ctx,
                    visible_flag,
                    &profile_name,
                    text,
                    result.course_stage,
                    build_contents,
                );
                if !*visible_flag {
                    self.last_menu_page = None;
                    self.profile_manager.summaries.invalidate();
                    self.settings_diff.clear();
                    self.offset_check.close();
                }
                let result_details = result.course.map(ResultPanelDetails::Course).or_else(|| {
                    result.play.map(|play| ResultPanelDetails::Play(play.displayed_lanes()))
                });
                if let Some(details) = result_details.filter(|_| *visible_flag) {
                    self.result_panel.show(
                        ctx,
                        details,
                        result
                            .ir
                            .as_deref_mut()
                            .filter(|_| result.play.is_none_or(|play| play.comparison().is_none())),
                        result.started_at,
                        text,
                    );
                }
                if settings_editable {
                    build_ir_confirm_modal(ctx, &profile_config.ir, &mut self.ir_manual, text);
                }
                let navigation = SettingsNavigation::load(ctx);
                import_page_active = menu_expanded
                    && library_input.can_delete_imports
                    && settings_editable
                    && navigation.score_import_selected();
                self.select_modal_dialog_active |= *visible_flag
                    && menu_expanded
                    && settings_editable
                    && navigation.page == SettingsPage::Play
                    && PlayModeTab::copying(ctx);
                if !menu_expanded || self.offset_check.page() != Some(navigation.page) {
                    self.offset_check.close();
                }
                self.select_modal_dialog_active |= self.offset_check.is_open();
                if !menu_expanded || navigation.page != SettingsPage::Ir || !settings_editable {
                    self.ir_manual.queue_hidden();
                }
                if !menu_expanded || !navigation.accepts_key_capture() {
                    self.key_config.listening = None;
                }
            }
            if !import_page_active {
                self.library_settings.score.deletion.dismiss_preview();
                library.imports.delete = None;
            }
        });
        settings.resolve_autosave(&self.ctx, !self.visible);
        library.refresh_select |= std::mem::take(&mut self.merge_folders.batch_changed);
        self.text_focus = full_output.platform_output.ime.is_some();
        self.handle_platform_output(window, full_output.platform_output);
        let primitives = self.ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        let mut textures_delta = full_output.textures_delta;
        self.resend_lost_textures(&mut textures_delta);
        EguiOutput {
            frame: EguiFrame {
                primitives,
                textures_delta,
                pixels_per_point: full_output.pixels_per_point,
            },
            settings,
            library,
            scene,
        }
    }
}

fn take_paste_event(events: &mut Vec<egui::Event>, first_new_event: usize) -> Option<String> {
    let offset = events[first_new_event..]
        .iter()
        .position(|event| matches!(event, egui::Event::Paste(_)))?;
    match events.remove(first_new_event + offset) {
        egui::Event::Paste(text) => Some(text),
        _ => unreachable!(),
    }
}

#[cfg(test)]
#[test]
fn search_takes_only_the_paste_for_the_current_key() {
    let earlier = vec![egui::Event::Paste("menu text".into()), egui::Event::Copy];
    let mut events = earlier.clone();
    assert_eq!(take_paste_event(&mut events, earlier.len()), None);
    events.push(egui::Event::Paste("楽曲".into()));
    assert_eq!(take_paste_event(&mut events, earlier.len()).as_deref(), Some("楽曲"));
    assert_eq!(events, earlier);
}

pub(super) fn egui_consumed_game_input(
    menu_visible: bool,
    practice_overlay: bool,
    select_course_builder: bool,
    update_dialog_active: bool,
    profile_manager_busy: bool,
    event_consumed: bool,
) -> bool {
    (menu_visible
        || select_course_builder
        || blocks_game_input_for_modal_state(
            practice_overlay,
            update_dialog_active,
            profile_manager_busy,
        ))
        && event_consumed
}

/// BMZ メニュー表示中の ESC の扱い。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuEscape {
    /// メニューを閉じた。画面側へは渡さない。
    ClosedMenu,
    /// メニュー内のポップアップを閉じるために egui へ残す。画面側へは渡さない。
    KeptForPopup,
    /// メニューは関与しない。
    NotHandled,
}

impl MenuEscape {
    /// 画面側 (フォルダを閉じる等) へ ESC を渡してはいけないか。
    pub fn handled(self) -> bool {
        self != Self::NotHandled
    }
}

pub(super) fn menu_escape_action(
    ctx: &egui::Context,
    menu_visible: bool,
    egui_consumed: bool,
) -> MenuEscape {
    // The winit event arrives between egui passes. Popup memory can already
    // contain an open popup before the current pass has registered it.
    if !menu_visible || egui_consumed {
        MenuEscape::NotHandled
    } else if egui::Popup::is_any_open(ctx)
        || ctx.any_popup_open()
        || ctx.memory(|memory| memory.top_modal_layer().is_some())
    {
        MenuEscape::KeptForPopup
    } else {
        MenuEscape::ClosedMenu
    }
}

pub(super) fn blocks_game_input_for_modal_state(
    practice_overlay: bool,
    update_dialog_active: bool,
    profile_manager_busy: bool,
) -> bool {
    practice_overlay || update_dialog_active || profile_manager_busy
}

impl EguiKeyConfigUiState {
    fn capture_keyboard(&mut self, control: &str) -> EguiKeyConfigInput {
        let Some(active) = self.listening else {
            return EguiKeyConfigInput::NotHandled;
        };
        match control {
            "Escape" => {
                self.listening = None;
                EguiKeyConfigInput::Consumed
            }
            "Delete" | "Backspace" => {
                self.listening = None;
                EguiKeyConfigInput::Action(EguiKeyConfigAction::Clear {
                    key_mode: active.key_mode,
                    target: active.target,
                })
            }
            _ if !active.target.slot().is_keyboard() => EguiKeyConfigInput::Consumed,
            _ => {
                self.listening = None;
                EguiKeyConfigInput::Action(EguiKeyConfigAction::Bind {
                    key_mode: active.key_mode,
                    target: active.target,
                    control: control.to_string(),
                })
            }
        }
    }

    fn capture_button(&mut self, control: &str, midi: bool) -> EguiKeyConfigInput {
        let Some(active) = self.listening else {
            return EguiKeyConfigInput::NotHandled;
        };
        if !active.target.slot().accepts_button(midi) {
            return EguiKeyConfigInput::Consumed;
        }
        self.listening = None;
        EguiKeyConfigInput::Action(EguiKeyConfigAction::Bind {
            key_mode: active.key_mode,
            target: active.target,
            control: control.to_string(),
        })
    }
}

pub(super) fn egui_frame_needs_full_state(
    visible: bool,
    practice_overlay: bool,
    select_course_builder: bool,
    has_update_dialog: bool,
    scene: &str,
) -> bool {
    visible || practice_overlay || select_course_builder || (has_update_dialog && scene == "Select")
}

/// egui のデフォルトフォントは CJK グリフを含まないため、locale の地域別字形を
/// 優先した全 CJK face を各フォントファミリの末尾 fallback として登録する。
pub(super) fn install_cjk_fonts(
    ctx: &egui::Context,
    preferred: bmz_render::FontCoverage,
    font_search_paths: &[PathBuf],
) {
    let started_at = std::time::Instant::now();
    let fallbacks = bmz_render::renderer::load_cjk_font_fallback_data(preferred, font_search_paths);
    let font_count = fallbacks.len();
    ctx.set_fonts(super::fonts::cjk_font_definitions(fallbacks));
    tracing::info!(
        ?preferred,
        font_count,
        font_load_ms = started_at.elapsed().as_millis(),
        "egui font fallbacks loaded"
    );
}

#[cfg(test)]
mod key_config_capture_tests {
    use super::*;
    use crate::config::profile_config::{InputActionConfig, LaneConfig};

    fn keyboard_target() -> EguiKeyConfigListenTarget {
        EguiKeyConfigListenTarget {
            key_mode: KeyMode::K7,
            target: KeyBindingTarget::Key {
                lane: LaneConfig::Key1,
                slot: KeyBindingSlot::KeyboardPrimary,
            },
        }
    }

    fn controller_target() -> EguiKeyConfigListenTarget {
        EguiKeyConfigListenTarget {
            key_mode: KeyMode::K7,
            target: KeyBindingTarget::Action {
                action: InputActionConfig::E1,
                slot: KeyBindingSlot::Controller,
            },
        }
    }

    #[test]
    fn keyboard_listener_ignores_gamepad_and_captures_keyboard() {
        let mut state =
            EguiKeyConfigUiState { listening: Some(keyboard_target()), ..Default::default() };
        assert_eq!(state.capture_button("Button1", false), EguiKeyConfigInput::Consumed);
        assert!(state.listening.is_some());
        assert!(matches!(
            state.capture_keyboard("Q"),
            EguiKeyConfigInput::Action(EguiKeyConfigAction::Bind { control, .. }) if control == "Q"
        ));
        assert!(state.listening.is_none());
    }

    #[test]
    fn controller_listener_supports_axis_clear_and_escape() {
        let mut state =
            EguiKeyConfigUiState { listening: Some(controller_target()), ..Default::default() };
        assert!(matches!(
            state.capture_button("Axis1+", false),
            EguiKeyConfigInput::Action(EguiKeyConfigAction::Bind { control, .. }) if control == "Axis1+"
        ));

        state.listening = Some(controller_target());
        assert!(matches!(
            state.capture_keyboard("Delete"),
            EguiKeyConfigInput::Action(EguiKeyConfigAction::Clear { .. })
        ));

        state.listening = Some(controller_target());
        assert_eq!(state.capture_keyboard("Escape"), EguiKeyConfigInput::Consumed);
        assert!(state.listening.is_none());
    }
}

/// Puts the whole font atlas first in `delta`, replacing this frame's partial
/// updates of it: the atlas image already contains them. BMZ allocates no other
/// managed egui textures; any other one stays missing until egui sends it again.
pub(super) fn prepend_full_font_texture(ctx: &egui::Context, delta: &mut egui::TexturesDelta) {
    let id = egui::TextureId::default();
    let image = ctx.fonts(|fonts| fonts.image());
    delta.set.retain(|(texture, _)| *texture != id);
    delta.set.insert(
        0,
        (id, egui::epaint::ImageDelta::full(image, egui::epaint::TextureAtlas::texture_options())),
    );
    let others =
        ctx.tex_manager().read().allocated().filter(|(texture, _)| **texture != id).count();
    if others > 0 {
        tracing::warn!(others, "egui textures other than the font atlas were not restored");
    }
}

#[cfg(test)]
mod renderer_recreation_tests {
    use super::*;

    #[test]
    fn full_font_atlas_replaces_partial_updates_and_keeps_other_textures() {
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("BMZ");
        });
        let font = egui::TextureId::default();
        let other = egui::TextureId::Managed(9);
        let partial = egui::epaint::ImageDelta::partial(
            [0, 0],
            egui::ColorImage::filled([1, 1], egui::Color32::WHITE),
            egui::TextureOptions::LINEAR,
        );
        let image = egui::epaint::ImageDelta::full(
            egui::ColorImage::filled([2, 2], egui::Color32::RED),
            egui::TextureOptions::NEAREST,
        );
        let mut delta = egui::TexturesDelta {
            set: vec![(other, image), (font, partial)],
            free: vec![egui::TextureId::Managed(3)],
        };
        prepend_full_font_texture(&ctx, &mut delta);
        let (id, full) = &delta.set[0];
        assert_eq!(*id, font);
        assert!(full.pos.is_none());
        assert_eq!(full.image.size(), ctx.fonts(|fonts| fonts.font_image_size()));
        assert_eq!(delta.set.iter().filter(|(id, _)| *id == font).count(), 1);
        assert_eq!(delta.set[1].0, other);
        assert_eq!(delta.free, [egui::TextureId::Managed(3)]);
    }
}
