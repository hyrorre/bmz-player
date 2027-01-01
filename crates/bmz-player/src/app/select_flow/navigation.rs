use super::*;
use bmz_core::key_mode::SourceKeyMode;

pub(super) fn choose_random_chart_id(chart_ids: &[i64]) -> Option<i64> {
    crate::random_index::random_index(chart_ids.len())
        .and_then(|index| chart_ids.get(index).copied())
}

pub(in crate::app) fn select_explorer_path(item: &SelectItem) -> Option<PathBuf> {
    let path = match item {
        SelectItem::Chart(row) => row.chart.as_ref().map(|chart| PathBuf::from(&chart.folder_path)),
        SelectItem::Folder { path, kind: bmz_render::scene::SelectRowKind::Folder, .. } => {
            Some(PathBuf::from(path))
        }
        _ => None,
    }?;
    let locator = crate::chart_source::ChartLocator::parse(&path).ok()?;
    if locator.is_archive() {
        locator.container_path().parent().map(Path::to_path_buf)
    } else {
        Some(path)
    }
}

pub(in crate::app) fn select_explorer_file_path(
    db: &LibraryDatabase,
    chart: &crate::storage::library_db::ChartListItem,
) -> Result<Option<PathBuf>> {
    db.available_chart_sources(&[chart])?
        .remove(&chart.chart_id)
        .map(|source| source.locator().map(|locator| locator.container_path().to_path_buf()))
        .transpose()
}

impl WinitApp {
    /// A picker is about to close on a room proposal or a remote selection.
    /// Its current row cannot establish that the ordinary song list is ready.
    pub(super) fn chart_jump_complete(&self, target: ChartJumpTarget) -> bool {
        !external_folders::in_tool_folder(&self.select.folder_stack)
            && self.selected_chart_row().is_some_and(|row| target.matches(row))
    }

    /// The folder comes from the verified library row. A jump is accepted here
    /// but only succeeds once the loader installs a matching row.
    pub(super) fn select_registered_chart(
        &mut self,
        folder: &str,
        target: ChartJumpTarget,
    ) -> bool {
        if !self.select_scene_ready() || self.search_text_active() {
            return false;
        }
        if self.chart_jump_complete(target) {
            return true;
        }
        let items = &self.select.select_items;
        if !external_folders::in_tool_folder(&self.select.folder_stack)
            && let Some(index) = target.index(items)
        {
            let rows = select_row_scroll_rows(self.select.selected_index, index, items.len());
            self.move_selection_with_scroll(
                SelectMove::Next,
                rows,
                self.select_scroll_duration_low(),
            );
            return true;
        }
        !folder.is_empty()
            && self.change_select_list(SelectListAction::ShowChart {
                path: same_folder_path(folder),
                target,
            })
    }

    pub(super) fn move_selection(&mut self, select_move: SelectMove) {
        self.move_selection_with_duration(select_move, self.select_scroll_duration_low());
    }

    pub(super) fn move_selection_with_duration(
        &mut self,
        select_move: SelectMove,
        duration: Duration,
    ) {
        let rows = select_move_scroll_rows(select_move);
        self.move_selection_with_scroll(select_move, rows, duration);
    }

    pub(super) fn move_selection_with_scroll(
        &mut self,
        select_move: SelectMove,
        rows: i32,
        duration: Duration,
    ) {
        if self.select.ir_battle.active {
            self.move_select_ir_battle(select_move, rows, duration);
            return;
        }
        if self.select.select_items.is_empty() {
            return;
        }
        let previous_index = self.select.selected_index;
        self.select.selected_index = if rows == 0 {
            moved_select_index(previous_index, self.select.select_items.len(), select_move)
        } else {
            (previous_index as i64 + i64::from(rows))
                .rem_euclid(self.select.select_items.len() as i64) as usize
        };
        if self.select.selected_index != previous_index
            || (rows != 0 && self.select.select_items.len() > 1)
        {
            self.cancel_select_ir_battle_hold();
            self.select.selection_generation = self.select.selection_generation.wrapping_add(1);
            self.sync_selected_play_mode();
            self.reset_selected_replay_slot();
            self.restart_select_bar_timer_with_scroll(rows, duration);
            self.play_system_sound(crate::system_sound::SoundType::Scratch);
        } else if rows == 0 {
            self.restart_select_bar_timer_without_scroll(Instant::now());
        }
    }

    pub(super) fn advance_select_hold_move(&mut self, now: Instant) {
        if !self.ui.focused {
            self.clear_select_hold();
            return;
        }
        if !matches!(self.view_state(), AppViewState::Select) {
            self.clear_select_hold();
            return;
        }
        self.release_select_hold_without_pressed_control();
        let (Some(hold_move), Some(started_at), Some(last_trigger_at)) = (
            self.select.select_hold_move,
            self.select.select_hold_started_at,
            self.select.select_hold_last_trigger_at,
        ) else {
            return;
        };
        if matches!(hold_move, SelectHoldMove::DetailOption(_)) && !self.detail_options_active() {
            self.clear_select_hold();
            return;
        }
        let elapsed = now.duration_since(started_at);
        if elapsed < select_scroll_repeat_interval(self.select_scroll_duration_low()) {
            return;
        }
        let since_last = now.duration_since(last_trigger_at);
        let duration = self.select_scroll_duration_high();
        if since_last >= select_scroll_repeat_interval(duration) {
            self.select.select_hold_last_trigger_at = Some(now);
            match hold_move {
                SelectHoldMove::List(select_move) => {
                    self.move_selection_with_duration(select_move, duration);
                }
                SelectHoldMove::DetailOption(direction) => {
                    self.move_detail_options_with_scroll(direction, duration);
                }
            }
        }
    }

    pub(super) fn start_select_hold_move(
        &mut self,
        hold_move: SelectHoldMove,
        control: InputSource,
    ) {
        let now = Instant::now();
        self.select.select_hold_move = Some(hold_move);
        self.select.select_hold_started_at = Some(now);
        self.select.select_hold_last_trigger_at = Some(now);
        self.select.select_hold_control = Some(control);
    }

    /// 長押し移動は物理状態を正とし、開始した入力が離されていれば止める。
    /// ゲームパッドの release 経路や bounce filter で release を受け取れなくても止まる。
    pub(super) fn release_select_hold_without_pressed_control(&mut self) {
        if select_hold_control_released(self.select.select_hold_control.as_ref(), &self.input) {
            self.clear_select_hold();
        }
    }

    /// 長押し移動を始めた入力元の Release だけで止める。同名の別機器の Release では止めない。
    pub(super) fn clear_select_hold_control(&mut self, source: &InputSource) {
        if self.select.select_hold_control.as_ref() == Some(source) {
            self.clear_select_hold();
        }
    }

    pub(super) fn clear_select_hold(&mut self) {
        self.select.select_hold_move = None;
        self.select.select_hold_started_at = None;
        self.select.select_hold_last_trigger_at = None;
        self.select.select_hold_control = None;
    }

    pub(super) fn open_advanced_settings_from_select(&mut self) {
        if let Some(egui) = self.ui.egui.as_mut() {
            egui.open_advanced_settings();
        }
        self.play_system_sound(crate::system_sound::SoundType::FolderOpen);
        tracing::info!("opened egui advanced settings from select");
    }

    pub(super) fn open_skin_settings_from_select(&mut self) {
        if let Some(egui) = self.ui.egui.as_mut() {
            egui.open_skin_settings();
        }
        self.play_system_sound(crate::system_sound::SoundType::FolderOpen);
        tracing::info!("opened egui skin settings from select");
    }

    pub(super) fn open_key_config_from_select(&mut self) {
        self.set_search_mode(false);
        if !push_key_config_folder_history(
            &mut self.select.folder_stack,
            &mut self.select.selected_index_stack,
            self.select.selected_index,
        ) {
            return;
        }
        self.select.entered_folder_titles.push(None);
        self.reload_select_items();
        self.select.selected_index = 0;
        self.select.selection_generation = self.select.selection_generation.wrapping_add(1);
        self.reset_selected_replay_slot();
        self.restart_select_bar_timer_without_scroll(Instant::now());
        self.play_system_sound(crate::system_sound::SoundType::FolderOpen);
        tracing::info!("opened key config from select");
    }

    pub(super) fn selected_chart_row(
        &self,
    ) -> Option<&crate::screens::select_model::SelectChartRow> {
        match self.select.select_items.get(self.select.selected_index) {
            Some(SelectItem::Chart(row)) => Some(row),
            _ => None,
        }
    }

    pub(super) fn toggle_favorite_chart_selected(&mut self) {
        let Some(row) = self.selected_chart_row().cloned() else {
            return;
        };
        let Some(sha256) = row.score_sha256() else {
            return;
        };
        let hints = favorite_hints_for_row(&row);
        match self.boot.collection_db.toggle_favorite_chart(sha256, &hints, now_unix_seconds()) {
            Ok(enabled) => {
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
                let text = Localizer::new(self.boot.profile_config.ui.locale());
                self.show_left_overlay_toast(text.text(if enabled {
                    "toast-favorite-chart-added"
                } else {
                    "toast-favorite-chart-removed"
                }));
                self.reload_select_items();
                self.restart_select_bar_timer_without_scroll(Instant::now());
                tracing::info!(enabled, title = row.display_title(), "favorite chart toggled");
            }
            Err(error) => tracing::error!(%error, "failed to toggle favorite chart"),
        }
    }

    pub(super) fn handle_select_open_folder_action(&mut self) {
        let e1_held = self.input.select_e_action_holds.contains(&InputActionConfig::E1);
        let e2_held = self.input.select_e_action_holds.contains(&InputActionConfig::E2);
        // 修飾キーはキーボード既定操作。コントローラーの同名ボタンは含めない。
        let held =
            |key| self.pressed_scene_controls().any(|control| control.standard() == Some(key));
        let ctrl_held = held(StandardKey::LControl) || held(StandardKey::RControl);
        let shift_held = held(StandardKey::LShift) || held(StandardKey::RShift);

        if e1_held {
            self.copy_selected_hash(false);
        } else if e2_held || (ctrl_held && shift_held) {
            self.copy_selected_hash(true);
        } else if ctrl_held {
            self.copy_selected_hash(false);
        } else {
            self.open_selected_chart_folder();
        }
    }

    pub(super) fn copy_selected_hash(&mut self, sha256: bool) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let Some(row) = self.selected_chart_row().cloned() else {
            return;
        };
        let Some(value) = (if sha256 {
            row.score_sha256().map(|hash| hash_to_hex(&hash))
        } else {
            row.chart.as_ref().map(|chart| hash_to_hex(&chart.md5))
        }) else {
            self.show_left_overlay_toast(text.text(if sha256 {
                "toast-chart-hash-unavailable-sha256"
            } else {
                "toast-chart-hash-md5-local-only"
            }));
            return;
        };
        match self.copy_clipboard_text(value.clone()) {
            Ok(()) => {
                self.show_left_overlay_toast(text.text(if sha256 {
                    "toast-chart-hash-copied-sha256"
                } else {
                    "toast-chart-hash-copied-md5"
                }));
                tracing::info!(sha256, hash = %value, "copied chart hash to clipboard");
            }
            Err(error) => {
                tracing::warn!(%error, sha256, "failed to copy chart hash to clipboard");
                self.show_left_overlay_toast(text.text("toast-clipboard-copy-failed"));
            }
        }
    }

    fn copy_clipboard_text(&self, value: String) -> Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(clipboard) = &self.ui.wayland_clipboard {
            return clipboard.copy_text(value);
        }
        arboard::Clipboard::new()?.set_text(value)?;
        Ok(())
    }

    pub(super) fn open_selected_chart_folder(&mut self) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let Some(path) =
            self.select.select_items.get(self.select.selected_index).and_then(select_explorer_path)
        else {
            return;
        };
        let target =
            self.selected_chart_row().and_then(|row| row.chart.as_ref()).and_then(|chart| {
                match select_explorer_file_path(&self.boot.library_db, chart) {
                    Ok(path) => path,
                    Err(error) => {
                        tracing::warn!(%error, "failed to resolve chart file for file browser");
                        None
                    }
                }
            });
        let result = match target {
            Some(target) => reveal_file_in_browser(&target),
            None => open_file_browser_path(&path),
        };
        if let Err(error) = result {
            tracing::warn!(path = %path.display(), %error, "failed to open selected chart folder");
            self.show_left_overlay_toast(text.text("toast-chart-folder-open-failed"));
        } else {
            tracing::info!(path = %path.display(), "opened selected chart folder");
        }
    }

    pub(super) fn open_selected_chart_documents(&mut self) {
        let Some(chart) = self.selected_chart_row().and_then(|row| row.chart.clone()) else {
            return;
        };
        let folder = PathBuf::from(&chart.folder_path);
        if let Ok(crate::chart_source::ChartLocator::Archive { container, entry: folder }) =
            crate::chart_source::ChartLocator::parse(&folder)
        {
            let cache_dir = self.boot.app_paths.cache_dir.clone();
            // Document extraction/opening must not stall the window thread. An external app
            // needs a real file, so only the folder's text entries are extracted.
            thread::spawn(move || {
                let result = (|| -> Result<()> {
                    let control = crate::song_archive::ArchiveControl::default();
                    let index = crate::song_archive::inspect(&container, &control)?;
                    let prefix =
                        if folder.is_empty() { String::new() } else { format!("{folder}/") };
                    for candidate in &index.entries {
                        let Some(name) = candidate.name.strip_prefix(&prefix) else {
                            continue;
                        };
                        if candidate.is_directory
                            || name.contains('/')
                            || !Path::new(name)
                                .extension()
                                .and_then(|ext| ext.to_str())
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
                        {
                            continue;
                        }
                        let path = crate::song_archive::materialize_entry(
                            &container,
                            &index.generation,
                            &candidate.name,
                            &cache_dir,
                            &control,
                        )?;
                        open_file_with_default_app(&path)?;
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    tracing::warn!(error = %format_args!("{error:#}"), "failed to open archive chart documents");
                }
            });
            return;
        }
        #[cfg(target_os = "windows")]
        self.spawn_shell_open(
            move || Ok(Self::open_chart_documents_in_folder(&folder)),
            |app, result| {
                let opened = result.unwrap_or_else(|error| {
                    tracing::warn!(%error, "failed to open chart documents");
                    0
                });
                app.show_chart_documents_opened(opened);
            },
        );
        #[cfg(not(target_os = "windows"))]
        self.show_chart_documents_opened(Self::open_chart_documents_in_folder(&folder));
    }

    fn open_chart_documents_in_folder(folder: &Path) -> usize {
        let mut opened = 0usize;
        match std::fs::read_dir(folder) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let is_text = path
                        .extension()
                        .and_then(|extension| extension.to_str())
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"));
                    if is_text && open_file_with_default_app(&path).is_ok() {
                        opened += 1;
                    }
                }
            }
            Err(error) => {
                tracing::warn!(path = %folder.display(), %error, "failed to read chart documents");
            }
        }
        opened
    }

    fn show_chart_documents_opened(&mut self, opened: usize) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        if opened == 0 {
            self.show_left_overlay_toast(text.text("toast-chart-text-not-found"));
        } else {
            let mut args = FluentArgs::new();
            args.set("count", opened as i64);
            self.show_left_overlay_toast(text.format("toast-chart-text-opened", &args));
        }
    }

    pub(super) fn open_primary_ir_for_selected(&mut self) {
        let identity = match self.select.select_items.get(self.select.selected_index) {
            Some(SelectItem::Chart(row)) => {
                let md5 = row.score_md5().map(|md5| hash_to_hex(&md5));
                let sha256 = row.score_sha256().map(|sha256| hash_to_hex(&sha256));
                let bms_ir_primary = primary_ir_provider_for_profile(&self.boot.profile_config)
                    .is_some_and(crate::ir::bms_ir::is_bms_ir_config);
                if (bms_ir_primary && md5.is_none()) || (!bms_ir_primary && sha256.is_none()) {
                    let text = Localizer::new(self.boot.profile_config.ui.locale());
                    self.show_left_overlay_toast(text.text("toast-ir-chart-hash-missing"));
                    return;
                }
                PrimaryIrPageIdentity::Chart { md5, sha256 }
            }
            Some(SelectItem::Course(row)) => {
                if crate::ir::folder_privacy::check_course(
                    &self.boot.profile_paths.root_dir,
                    Some(row.course_id),
                    None,
                )
                .is_err()
                {
                    self.show_ir_folder_disabled();
                    return;
                }
                PrimaryIrPageIdentity::Course {
                    canonical_hash: row.course_hash.clone(),
                    rian_hash_v1: row.rian_course_hash_v1.clone(),
                    bms_ir_course_key: row.bms_ir_course_key.clone(),
                    double_option: row.ir_double_option(
                        self.select.double_option,
                        self.boot.profile_config.play.assist.auto_scratch,
                    ),
                }
            }
            _ => return,
        };
        self.open_primary_ir_page(identity, None);
    }

    pub(super) fn show_ir_folder_disabled(&mut self) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        self.show_left_overlay_toast(text.text("toast-ir-folder-disabled"));
    }

    pub(super) fn open_primary_ir_page(
        &mut self,
        identity: PrimaryIrPageIdentity,
        local_score_id: Option<i64>,
    ) {
        if let PrimaryIrPageIdentity::Chart { md5, sha256 } = &identity
            && (crate::ir::folder_privacy::RequestPrivacy::Chart {
                profile_root: self.boot.profile_paths.root_dir.clone(),
                local_score_id,
                sha256: sha256.clone(),
                md5: md5.clone(),
            })
            .check()
            .is_err()
        {
            self.show_ir_folder_disabled();
            return;
        }
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let Some(provider) = primary_ir_provider_for_profile(&self.boot.profile_config) else {
            self.show_left_overlay_toast(text.text("toast-primary-ir-not-configured"));
            return;
        };
        let url = match primary_ir_page_url(provider, &identity) {
            Ok(url) => url,
            Err(error) => {
                tracing::warn!(%error, "failed to build primary IR page URL");
                self.show_left_overlay_toast(text.text("toast-primary-ir-open-failed"));
                return;
            }
        };
        self.open_url_from_window(url.clone(), move |app, result| match result {
            Ok(()) => {
                let text = Localizer::new(app.boot.profile_config.ui.locale());
                app.show_left_overlay_toast(text.text("toast-primary-ir-opened"));
                tracing::info!(%url, "opened primary IR page");
            }
            Err(error) => {
                tracing::warn!(%error, %url, "failed to open primary IR page");
                let text = Localizer::new(app.boot.profile_config.ui.locale());
                app.show_left_overlay_toast(text.text("toast-primary-ir-open-failed"));
            }
        });
    }

    pub(super) fn open_selected_chart_download_sites(&mut self) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let Some(row) = self.selected_chart_row() else {
            return;
        };
        let urls = crate::song_download::validated_browser_urls([
            &row.download_metadata.url,
            &row.download_metadata.append_url,
        ]);
        if urls.is_empty() {
            self.show_left_overlay_toast(text.text("toast-chart-source-unavailable"));
            return;
        }
        match open_browser_urls(&urls) {
            Ok(count) => {
                let mut args = FluentArgs::new();
                args.set("count", count as i64);
                self.show_left_overlay_toast(text.format("toast-chart-sources-opened", &args));
            }
            Err(error) => {
                tracing::error!(%error, "failed to open selected chart URLs");
                self.show_left_overlay_toast(text.text("toast-chart-sources-open-failed"));
            }
        }
    }

    pub(super) fn start_autoplay_folder_selected(&mut self) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        if self.select.course_builder.is_some() {
            self.show_select_course_builder_chart_required();
            return;
        }
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let items = &self.select.select_items;
        let selected_index = self.select.selected_index;
        let source: Vec<&SelectItem> = match items.get(selected_index) {
            // フォルダ行: そのフォルダから選曲画面で辿れる譜面を流す。
            Some(item @ SelectItem::Folder { .. }) if autoplay_folder_row_supported(item) => {
                vec![item]
            }
            Some(SelectItem::Folder { .. }) => {
                self.show_left_overlay_toast(text.text("toast-folder-autoplay-only-normal-folder"));
                return;
            }
            // フォルダ内の譜面行: 今開いている一覧を、選択中の譜面から表示順に一巡する。
            Some(SelectItem::Chart(_)) => {
                items[selected_index..].iter().chain(&items[..selected_index]).collect()
            }
            _ => return,
        };
        let path = self.select.folder_stack.last().cloned().unwrap_or_default();
        let chart_ids = match autoplay_folder_chart_ids(
            &SelectListSource::from(&self.boot),
            &self.select.virtual_folders,
            source,
        ) {
            Ok(chart_ids) => chart_ids,
            Err(error) => {
                tracing::warn!(folder = %path, %error, "failed to list autoplay folder charts");
                self.show_left_overlay_toast(text.text("toast-folder-autoplay-charts-load-failed"));
                return;
            }
        };
        self.select.autoplay_folder = Some(AutoplayFolderSession { chart_ids, next_index: 0 });
        let Some(first_chart_id) = self.next_autoplay_folder_chart() else {
            self.select.autoplay_folder = None;
            self.show_left_overlay_toast(text.text("toast-folder-autoplay-empty"));
            return;
        };
        self.clear_active_course_state();
        let mut options = self.play_start_options();
        options.session_mode = SessionMode::Autoplay;
        options.autoplay = true;
        self.begin_decide_for_resolved_chart(first_chart_id, options);
        self.show_left_overlay_toast(text.text("toast-folder-autoplay-started"));
        tracing::info!(folder = %path, first_chart_id, "started folder autoplay");
    }

    pub(super) fn advance_autoplay_folder(&mut self) {
        if self.arena_refuses_ordinary_play() {
            self.abort_pending_play_start();
            return;
        }
        let Some(chart_id) = self.next_autoplay_folder_chart() else {
            self.abort_pending_play_start();
            return;
        };
        let mut options = self.play_start_options();
        options.session_mode = SessionMode::Autoplay;
        options.autoplay = true;
        self.start_resolved_chart_with_options(chart_id, options);
        tracing::info!(chart_id, "advanced folder autoplay");
    }

    /// Folder continuous AUTOPLAY intentionally requires exact hash matches and skips
    /// modified charts rather than refreshing entries implicitly in the background.
    fn next_autoplay_folder_chart(&mut self) -> Option<i64> {
        let session = self.select.autoplay_folder.as_mut()?;
        while let Some(&chart_id) = session.chart_ids.get(session.next_index) {
            session.next_index += 1;
            match self.boot.library_db.verified_chart_source(chart_id) {
                Ok(source) => return Some(source.chart.chart_id),
                Err(error) => tracing::warn!(
                    chart_id,
                    error = %format_error_chain(&error),
                    "skipping unavailable chart in folder autoplay"
                ),
            }
        }
        None
    }

    pub(super) fn toggle_favorite_song_selected(&mut self) {
        let Some(row) = self.selected_chart_row().cloned() else {
            return;
        };
        let Some(sha256) = row.score_sha256() else {
            return;
        };
        let hints = favorite_hints_for_row(&row);
        let result = toggle_favorite_song_for_hints(
            &self.boot.library_db,
            &mut self.boot.collection_db,
            sha256,
            &hints,
            now_unix_seconds(),
        );
        match result {
            Ok(enabled) => {
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
                let text = Localizer::new(self.boot.profile_config.ui.locale());
                self.show_left_overlay_toast(text.text(if enabled {
                    "toast-favorite-song-added"
                } else {
                    "toast-favorite-song-removed"
                }));
                self.reload_select_items();
                self.restart_select_bar_timer_without_scroll(Instant::now());
                tracing::info!(enabled, title = row.display_title(), "favorite song toggled");
            }
            Err(error) => tracing::error!(%error, "failed to toggle favorite song"),
        }
    }

    pub(super) fn open_same_folder_for_selected(&mut self) {
        let selected = self.select.select_items.get(self.select.selected_index);
        let Some((path, description)) = same_folder_target(selected, &self.select.folder_stack)
        else {
            return;
        };
        if self.enter_select_folder(path) {
            tracing::info!(target = %description, "entered related chart view");
        }
    }

    fn chart_play_source_policy_for_select(
        &self,
        row: Option<&SelectChartRow>,
    ) -> crate::app::play_flow_launch_preload::ChartPlaySourcePolicy {
        let in_table_folder = self
            .select
            .folder_stack
            .last()
            .is_some_and(|path| crate::screens::select_model::parse_table_path(path).is_some());
        let is_hash_pinned_row = row.is_some_and(|row| row.entry_sha256.is_some());
        if in_table_folder || is_hash_pinned_row {
            crate::app::play_flow_launch_preload::ChartPlaySourcePolicy::RequireExactHash
        } else {
            crate::app::play_flow_launch_preload::ChartPlaySourcePolicy::AutoRefreshOnHashChange
        }
    }

    pub(super) fn start_random_select(&mut self, chart_ids: &[i64]) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        if let Some(chart_id) = choose_random_chart_id(chart_ids) {
            let policy = self.chart_play_source_policy_for_select(None);
            self.start_chart_with_policy(chart_id, policy);
        }
    }

    pub(super) fn enter_or_play_selected(&mut self) {
        if self.arena_select_locked() || self.confirm_external_folder() {
            return;
        }
        match self.select.select_items.get(self.select.selected_index).cloned() {
            Some(SelectItem::Folder { path, .. }) => {
                self.enter_select_folder(path);
            }
            Some(SelectItem::Chart(row)) => {
                if self.select.course_builder.is_some() {
                    self.add_chart_to_select_course(&row);
                } else if row.in_library() && self.arena_blocks_ordinary_play() {
                    if let Some(chart) = row.chart.as_ref() {
                        self.arena_decide_chart(chart);
                    }
                } else if row.in_library() {
                    let policy = self.chart_play_source_policy_for_select(Some(&row));
                    self.start_chart_with_policy(
                        row.chart.as_ref().expect("in_library row has chart").chart_id,
                        policy,
                    );
                } else {
                    self.acquire_missing_chart(&row);
                }
            }
            Some(SelectItem::Course(row)) => {
                if self.select.course_builder.is_some() {
                    self.show_select_course_builder_chart_required();
                } else if row.exists_all_songs() {
                    self.start_course(row.course_id);
                } else {
                    self.acquire_missing_course(&row);
                }
            }
            Some(SelectItem::Executable(row)) => match row.kind {
                SelectExecutableKind::RandomSelect if self.select.course_builder.is_none() => {
                    self.start_random_select(&row.chart_ids)
                }
                SelectExecutableKind::RandomMix if self.select.course_builder.is_none() => {
                    self.start_random_mix()
                }
                SelectExecutableKind::NewCourse if self.select.course_builder.is_none() => {
                    self.begin_select_course_builder()
                }
                SelectExecutableKind::RandomSelect
                | SelectExecutableKind::RandomMix
                | SelectExecutableKind::NewCourse => {
                    self.show_select_course_builder_chart_required()
                }
            },
            Some(SelectItem::Config(_)) if self.select.course_builder.is_some() => {
                self.show_select_course_builder_chart_required();
            }
            Some(SelectItem::Config(_)) => {}
            Some(SelectItem::AppConfig(_)) if self.select.course_builder.is_some() => {
                self.show_select_course_builder_chart_required();
            }
            Some(SelectItem::AppConfig(_)) => {}
            Some(SelectItem::KeyBinding(row)) => {
                if self.select.course_builder.is_some() {
                    self.show_select_course_builder_chart_required();
                } else {
                    self.begin_key_config_edit(row.key_mode, row.target);
                }
            }
            Some(SelectItem::SettingsHeader(_)) => {}
            Some(SelectItem::SettingsBack | SelectItem::SettingsClose) => {
                self.exit_folder();
            }
            Some(SelectItem::AdvancedSettings) => {
                if self.select.course_builder.is_some() {
                    self.show_select_course_builder_chart_required();
                } else {
                    self.open_advanced_settings_from_select();
                }
            }
            Some(SelectItem::ApplyAudioSettings) => {
                if self.select.course_builder.is_some() {
                    self.show_select_course_builder_chart_required();
                } else {
                    self.apply_select_audio_settings();
                }
            }
            None => {}
        }
    }

    fn enter_select_folder(&mut self, path: String) -> bool {
        self.change_select_list(SelectListAction::Enter(path))
    }

    pub(super) fn acquire_missing_chart(&mut self, row: &SelectChartRow) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let metadata = row.acquisition_metadata();
        let action = choose_missing_chart_action(&self.boot.app_config.downloads, &metadata);
        match action {
            MissingChartAction::Browser(urls) => match open_browser_urls(&urls) {
                Ok(count) => {
                    let mut args = FluentArgs::new();
                    args.set("count", count as i64);
                    self.show_left_overlay_toast(text.format("toast-chart-sources-opened", &args));
                    tracing::info!(title = row.display_title(), count, "opened missing chart URLs");
                }
                Err(error) => {
                    self.show_left_overlay_toast(text.text("toast-chart-sources-open-failed"));
                    tracing::error!(%error, title = row.display_title(), "failed to open chart URLs");
                }
            },
            MissingChartAction::Unavailable => {
                self.show_left_overlay_toast(text.text("toast-chart-source-unavailable"));
                tracing::info!(
                    title = row.display_title(),
                    "missing chart has no available acquisition source"
                );
            }
            action @ (MissingChartAction::Ipfs { .. }
            | MissingChartAction::HttpDifference { .. }
            | MissingChartAction::Http { .. }) => {
                self.spawn_chart_download_batch(
                    vec![(action, row.display_title().to_string(), metadata)],
                    true,
                );
            }
        }
    }

    pub(super) fn acquire_missing_course(
        &mut self,
        row: &crate::screens::select_model::SelectCourseRow,
    ) {
        let items = match load_select_items_for_course_contents(
            &self.boot.library_db,
            &self.boot.score_db,
            row.course_id,
            self.boot.profile_config.play.ln_mode_policy,
            self.boot.profile_config.score_modes(),
        ) {
            Ok(items) => items,
            Err(error) => {
                self.show_left_overlay_toast(
                    Localizer::new(self.boot.profile_config.ui.locale())
                        .text("toast-chart-source-unavailable"),
                );
                tracing::error!(%error, course_id = row.course_id, "failed to load missing course stages");
                return;
            }
        };
        let mut downloads = Vec::new();
        let mut browser_urls = Vec::new();
        let mut unavailable = 0usize;
        for chart in items.into_iter().filter_map(|item| match item {
            SelectItem::Chart(chart) if !chart.in_library() => Some(chart),
            _ => None,
        }) {
            let metadata = chart.acquisition_metadata();
            match choose_missing_chart_action(&self.boot.app_config.downloads, &metadata) {
                action @ (MissingChartAction::Ipfs { .. }
                | MissingChartAction::HttpDifference { .. }
                | MissingChartAction::Http { .. }) => {
                    downloads.push((action, chart.display_title().to_string(), metadata));
                }
                MissingChartAction::Browser(urls) => browser_urls.extend(urls),
                MissingChartAction::Unavailable => unavailable += 1,
            }
        }

        let text = Localizer::new(self.boot.profile_config.ui.locale());
        if !browser_urls.is_empty() {
            match open_browser_urls(&browser_urls) {
                Ok(count) => {
                    let mut args = FluentArgs::new();
                    args.set("count", count as i64);
                    self.show_left_overlay_toast(text.format("toast-chart-sources-opened", &args));
                }
                Err(error) => {
                    self.show_left_overlay_toast(text.text("toast-chart-sources-open-failed"));
                    tracing::error!(%error, course_id = row.course_id, "failed to open course chart URLs");
                }
            }
        }
        if downloads.is_empty() {
            if browser_urls.is_empty() {
                self.show_left_overlay_toast(text.text("toast-chart-source-unavailable"));
            }
            tracing::info!(
                course_id = row.course_id,
                browser_sources = browser_urls.len(),
                unavailable,
                "handled missing course stage acquisition"
            );
            return;
        }
        tracing::info!(
            course_id = row.course_id,
            downloads = downloads.len(),
            browser_sources = browser_urls.len(),
            unavailable,
            "starting missing course stage acquisition"
        );
        self.spawn_chart_download_batch(downloads, false);
    }

    pub(super) fn spawn_chart_download_batch(
        &mut self,
        downloads: Vec<(MissingChartAction, String, crate::song_download::ChartDownloadMetadata)>,
        restore_selection: bool,
    ) {
        let request_count = downloads.len();
        let single = restore_selection && request_count == 1;
        let source =
            downloads
                .first()
                .map(|(action, _, _)| {
                    if matches!(action, MissingChartAction::Ipfs { .. }) { "IPFS" } else { "HTTP" }
                })
                .unwrap_or("HTTP");
        for (action, title, metadata) in downloads {
            let identity = crate::song_download::ChartDownloadIdentity::from_metadata(&metadata);
            let mut merge = crate::song_download::MergeDownload::from_metadata(&metadata);
            merge.prefer_roots = self.boot.app_config.downloads.merge_prefer_roots.clone();
            merge.database = self
                .boot
                .app_config
                .downloads
                .merge_existing
                .then(|| self.boot.app_paths.library_db.clone());
            self.jobs.download_request_id += 1;
            let request_id = self.jobs.download_request_id;
            let save_dir = crate::song_download::save_dir_for_action(
                &self.boot.app_config.downloads,
                &action,
                &self.boot.app_paths.data_dir,
            );
            let request = ChartDownloadRequest {
                keep_archive: self.boot.app_config.downloads.http_keep_archive,
                merge,
                request_id,
                identity: identity.clone(),
                action,
                title,
                save_dir,
            };
            let (task_id, _) = self.jobs.chart_downloads.submit(request);
            if single {
                self.jobs.download_selections.push(DownloadSelection {
                    task_id,
                    selected_index: self.select.selected_index,
                    request_id,
                    identity,
                    folder_stack: self.select.folder_stack.clone(),
                    selected_key: self
                        .select
                        .select_items
                        .get(self.select.selected_index)
                        .map(select_item_key),
                    generation: self.select.selection_generation,
                });
            }
            tracing::info!(task_id, request_id, "submitted chart download");
        }
        self.jobs.chart_downloads.poll(self.boot.app_config.downloads.http_parallelism as usize);
        if request_count > 0 {
            let mut args = FluentArgs::new();
            args.set("source", source);
            args.set("count", request_count as i64);
            self.show_left_overlay_toast(
                Localizer::new(self.boot.profile_config.ui.locale()).format(
                    if request_count == 1 {
                        "toast-chart-download-started"
                    } else {
                        "toast-course-download-started"
                    },
                    &args,
                ),
            );
        }
    }

    pub(super) fn poll_pending_chart_download(&mut self) {
        self.jobs.chart_downloads.poll(self.boot.app_config.downloads.http_parallelism as usize);
        let failures = self.jobs.chart_downloads.take_failure_notices();
        if failures.into_iter().any(|id| {
            self.jobs
                .chart_downloads
                .task(id)
                .is_some_and(|task| task.state() == crate::song_download::DownloadState::Failed)
        }) {
            self.show_left_overlay_toast(
                Localizer::new(self.boot.profile_config.ui.locale())
                    .text("toast-chart-download-failed"),
            );
        }
        self.jobs.download_selections.retain(|selection| {
            self.jobs.chart_downloads.task(selection.task_id).is_some_and(|task| {
                !matches!(
                    task.state(),
                    crate::song_download::DownloadState::Failed
                        | crate::song_download::DownloadState::Cancelled
                )
            })
        });
        let scans = self.jobs.chart_downloads.take_scan_requests();
        if scans.is_empty() {
            return;
        }
        let mut roots = Vec::new();
        let mut changed = false;
        for (id, result) in scans {
            if let Some(parent) = result.residual_path.as_ref().and_then(|p| p.parent()) {
                changed |= crate::songs_cmd::ensure_download_song_root(
                    &mut self.boot.app_config.songs.roots,
                    &parent.to_string_lossy(),
                );
            }
            changed |= crate::songs_cmd::ensure_download_song_root(
                &mut self.boot.app_config.songs.roots,
                &result.root_dir.to_string_lossy(),
            );
            if !self.jobs.song_scan.has_download_scan_for(&result.scan_path)
                && !roots.iter().any(|root: &PathEntry| Path::new(&root.path) == result.scan_path)
            {
                roots.push(PathEntry {
                    path: result.scan_path.to_string_lossy().into_owned(),
                    enabled: true,
                    recursive: true,
                    disable_ir: false,
                });
            }
            self.jobs.download_registrations.push((id, result));
        }
        if changed && let Err(error) = self.save_app_config_now() {
            tracing::error!(%error, "failed to save downloaded song roots");
            self.show_left_overlay_toast(
                Localizer::new(self.boot.profile_config.ui.locale())
                    .text("toast-chart-download-root-save-failed"),
            );
        }
        if !roots.is_empty() {
            self.spawn_song_scan_with_scope(
                roots,
                true,
                "chart download registration".into(),
                SongScanScope::Downloads,
            );
        }
    }

    /// Restores the selection for a registered task. Returns whether the task
    /// failed so the caller can report a whole scan with one toast.
    pub(in crate::app) fn finish_download_selection(&mut self, task_id: u64) -> bool {
        let Some(task) = self.jobs.chart_downloads.task(task_id) else {
            return false;
        };
        let ids: HashSet<_> = task.requests.iter().map(|request| request.request_id).collect();
        let failed = task.state() == crate::song_download::DownloadState::Failed;
        let completed: HashSet<_> = task
            .requests
            .iter()
            .filter(|request| task.registered.contains(&request.identity))
            .map(|request| request.request_id)
            .collect();
        let mut remaining = Vec::new();
        for selection in std::mem::take(&mut self.jobs.download_selections) {
            if !ids.contains(&selection.request_id) {
                remaining.push(selection);
                continue;
            }
            if completed.contains(&selection.request_id)
                && let Some(index) = download_selection_index(
                    &selection,
                    &self.select.folder_stack,
                    self.select.selection_generation,
                    &self.select.select_items,
                )
            {
                self.select.selected_index = index;
                self.sync_selected_play_mode();
                self.reset_selected_replay_slot();
            }
        }
        self.jobs.download_selections = remaining;
        failed
    }

    /// Returns true when the event was consumed by the search input layer
    /// (either because the user is in search mode or pressed the search-toggle
    /// hotkey), which suppresses normal m-select navigation for this event.
    /// Applies a winit IME event (Preedit / Commit / Enabled / Disabled) to the
    /// search query state. Only acts while the user is in search mode on the
    /// select screen — IME events received otherwise are ignored.
    pub(super) fn route_ime_event(&mut self, ime: &winit::event::Ime) {
        if !matches!(self.view_state(), AppViewState::Select) || !self.select.search.is_active() {
            return;
        }
        self.select.search.apply_ime(ime);
    }

    /// Toggles search mode and synchronizes IME enablement on the window.
    /// IME is only enabled while search mode is active to avoid macOS / Linux
    /// IMEs swallowing gameplay keypresses.
    pub(super) fn set_search_mode(&mut self, enabled: bool) {
        if enabled && in_settings_stack(&self.select.folder_stack) {
            return;
        }
        self.select.search.set_active(enabled);
        if enabled {
            self.clear_select_hold();
        }
        self.reconcile_select_ir_battle_hold();
        if let Some(window) = self.window.as_ref() {
            window.set_ime_allowed(enabled);
        }
        if enabled {
            self.update_search_ime_cursor_area();
        }
    }

    /// Positions the OS IME candidate window over the search input region of
    /// the active select skin (beatoraja `STRING_SEARCHWORD`, ref=30). No-op
    /// when not in search mode or when the skin does not define such a text
    /// element. Pixel coords are derived from the current window size and the
    /// skin canvas; letterboxing is approximated by direct proportional scale,
    /// which is close enough for IME candidate positioning.
    pub(super) fn update_search_ime_cursor_area(&self) {
        if !self.select.search.is_active() {
            return;
        }
        let Some(window) = self.window.as_ref() else { return };
        let snapshot = self.select_snapshot();
        let Some(rect) = self.renderer.select_skin_search_input_rect(&snapshot) else {
            return;
        };
        // egui_winit と同じ規約で物理ピクセル top-left を渡す。winit 側で各
        // バックエンドの座標系 (macOS は内部で `to_logical`) に変換される。
        let size = window.inner_size();
        let width = size.width as f32;
        let height = size.height as f32;
        let x = (rect.x * width).round() as i32;
        let y = (rect.y * height).round() as i32;
        let w = (rect.width * width).round().max(1.0) as u32;
        let h = (rect.height * height).round().max(1.0) as u32;
        window.set_ime_cursor_area(
            winit::dpi::PhysicalPosition::new(x, y),
            winit::dpi::PhysicalSize::new(w, h),
        );
    }

    pub(super) fn handle_search_key(&mut self, event: &Stroke) -> bool {
        match self.select.search.handle_key(
            event,
            self.select_e_action_held(),
            in_settings_stack(&self.select.folder_stack),
        ) {
            SearchInputAction::Ignored => false,
            SearchInputAction::Consumed => true,
            SearchInputAction::CursorMoved => {
                self.update_search_ime_cursor_area();
                true
            }
            SearchInputAction::EnterMode => {
                self.set_search_mode(true);
                tracing::info!("entered song search mode");
                true
            }
            SearchInputAction::ExitMode => {
                self.set_search_mode(false);
                tracing::info!("exited song search mode");
                true
            }
            SearchInputAction::Execute => {
                self.execute_song_search();
                true
            }
        }
    }

    pub(super) fn paste_select_search(&mut self, text: &str) {
        if self.select.search.paste(text) {
            self.update_search_ime_cursor_area();
        }
    }

    /// Runs the current `search_query` against the library DB. On hit: appends
    /// to history (dedupe + bounded), pushes a virtual folder onto the stack,
    /// and exits search mode. On miss: clears the query and updates the feedback
    /// message. Load errors retain the query and the current view.
    pub(super) fn execute_song_search(&mut self) {
        let query = self.select.search.trimmed_query();
        if query.is_empty() {
            return;
        }
        if query.eq_ignore_ascii_case("/deletescore") {
            self.set_search_mode(false);
            self.open_delete_score_dialog_for_selected();
            return;
        }
        self.enter_select_folder(format!("{SEARCH_PATH_PREFIX}{query}"));
    }

    pub(in crate::app) fn open_delete_score_dialog_for_selected(&mut self) {
        let locale = self.boot.profile_config.ui.locale();
        let text = Localizer::new(locale);
        let Some(row) = self.selected_chart_row().cloned() else {
            self.show_left_overlay_toast(text.text("toast-delete-score-chart-required"));
            return;
        };
        let Some(chart_sha256) = row.score_sha256() else {
            self.show_left_overlay_toast(text.text("toast-delete-score-chart-required"));
            return;
        };
        let ln_profile = row.chart.as_ref().map(|chart| chart.ln_profile).unwrap_or_default();
        let key_mode = row
            .chart
            .as_ref()
            .and_then(|chart| chart.source_key_mode())
            .unwrap_or(SourceKeyMode::K7);
        let ln_policy = crate::ln_policy::score_ln_policy(
            self.boot.profile_config.source_options_for(key_mode).ln_mode_policy,
            ln_profile,
        );
        let rule_mode = self.boot.profile_config.source_options_for(key_mode).rule_mode;
        let key_mode =
            row.chart.as_ref().and_then(|chart| chart.mode_for_rule(rule_mode)).unwrap_or(key_mode);
        let double_option =
            self.select.double_option.normalize_for_key_mode(key_mode).score_bucket();
        let current_bucket_key =
            ScoreKey::with_options(chart_sha256, ln_policy, double_option, rule_mode);
        let current_bucket_label =
            format!("{} / {} / {}", ln_policy.as_str(), double_option.as_str(), rule_mode.as_str());

        let current_scope =
            crate::storage::score_db::ChartScoreDeleteScope::CurrentBucket(current_bucket_key);
        let all_scope =
            crate::storage::score_db::ChartScoreDeleteScope::AllBuckets { chart_sha256 };

        let current_db_preview =
            match self.boot.score_db.preview_chart_score_deletion(current_scope) {
                Ok(preview) => preview,
                Err(error) => {
                    tracing::error!(%error, "failed to preview local chart score deletion");
                    self.show_left_overlay_toast(text.text("toast-delete-score-failed"));
                    return;
                }
            };
        let all_db_preview = match self.boot.score_db.preview_chart_score_deletion(all_scope) {
            Ok(preview) => preview,
            Err(error) => {
                tracing::error!(%error, "failed to preview all-bucket chart score deletion");
                self.show_left_overlay_toast(text.text("toast-delete-score-failed"));
                return;
            }
        };
        let current_unsent_ir = self
            .boot
            .network_db
            .count_unsent_ir_jobs_for_local_scores(&current_db_preview.normal_history_ids)
            .unwrap_or(0);
        let all_unsent_ir = self
            .boot
            .network_db
            .count_unsent_ir_jobs_for_local_scores(&all_db_preview.normal_history_ids)
            .unwrap_or(0);

        self.select.delete_score_dialog = Some(crate::ui::DeleteScoreDialogState {
            chart_sha256,
            chart_title: row.display_title().to_string(),
            current_bucket_key,
            current_bucket_label,
            scope: crate::ui::DeleteScoreScopeChoice::CurrentBucket,
            current_preview: crate::ui::DeleteScoreBucketSummary::from_preview(
                &current_db_preview,
                current_unsent_ir,
            ),
            all_preview: crate::ui::DeleteScoreBucketSummary::from_preview(
                &all_db_preview,
                all_unsent_ir,
            ),
            error_message: None,
        });
    }

    pub(in crate::app) fn handle_delete_score_dialog_action(
        &mut self,
        action: crate::ui::DeleteScoreDialogAction,
    ) {
        match action {
            crate::ui::DeleteScoreDialogAction::Cancel => {
                self.select.delete_score_dialog = None;
            }
            crate::ui::DeleteScoreDialogAction::Confirm(scope) => {
                let locale = self.boot.profile_config.ui.locale();
                let text = Localizer::new(locale);
                match crate::storage::score_db::execute_local_chart_score_deletion(
                    &mut self.boot.score_db,
                    &mut self.boot.network_db,
                    scope,
                ) {
                    Ok(outcome) => {
                        let result = outcome.result;
                        self.remove_unreferenced_replay_files(&result.unreferenced_replay_paths);
                        self.select.delete_score_dialog = None;
                        self.invalidate_select_folder_summaries();
                        self.select.details.get_mut().invalidate();
                        self.select.replay_slot_cache.replace(None);
                        *self.select.lr2_select_cache.get_mut() = Default::default();
                        self.reload_select_items();
                        tracing::info!(
                            deleted_best_buckets = result.deleted_best_buckets,
                            deleted_history = result.deleted_history_ids.len(),
                            deleted_replay_slots = result.deleted_replay_slots,
                            removed_replay_files = result.unreferenced_replay_paths.len(),
                            ir_sync_warning = outcome.ir_sync_error.is_some(),
                            "deleted local chart scores"
                        );
                        if let Some(ir_error) = outcome.ir_sync_error {
                            tracing::warn!(
                                error = %ir_error,
                                "deleted local scores, but failed to cancel some IR jobs immediately; deferred to outbox reconciliation"
                            );
                            self.show_left_overlay_toast(
                                text.text("toast-delete-score-ir-sync-warning"),
                            );
                        } else {
                            self.show_left_overlay_toast(text.text("toast-delete-score-succeeded"));
                        }
                    }
                    Err(error) => {
                        tracing::error!(%error, "failed to delete local chart scores");
                        if let Some(dialog) = self.select.delete_score_dialog.as_mut() {
                            dialog.error_message = Some(format!("{error:#}"));
                        }
                        self.show_left_overlay_toast(text.text("toast-delete-score-failed"));
                    }
                }
            }
        }
    }

    fn remove_unreferenced_replay_files(&self, relative_paths: &[String]) {
        let Ok(replay_root) = self.boot.profile_paths.replay_dir.canonicalize() else {
            return;
        };
        for rel in relative_paths {
            let candidate = self.boot.profile_paths.root_dir.join(rel);
            let Ok(canonical) = candidate.canonicalize() else {
                continue;
            };
            if !canonical.starts_with(&replay_root) {
                tracing::warn!(path = %candidate.display(), "skipped deleting replay outside replay_dir");
                continue;
            }
            if let Err(error) = std::fs::remove_file(&canonical)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(path = %canonical.display(), %error, "failed to remove unreferenced replay file");
            }
        }
    }

    pub(super) fn exit_folder(&mut self) {
        if self.select.key_config_edit.is_some() {
            self.cancel_key_config_edit();
        }
        if self.select.settings_edit.is_some() {
            self.cancel_settings_edit();
        }
        if !self.select.folder_stack.is_empty() {
            self.change_select_list(SelectListAction::Exit);
        } else if self.select.course_builder.is_some() {
            self.cancel_select_course_builder();
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
#[test]
#[ignore = "creates an isolated Winit event loop; run alone with --ignored"]
fn search_mode_cancels_held_ctrl_scratch_scroll() {
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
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
    app.ui.focused = true;
    app.select.select_items = (0..3)
        .map(|index| SelectItem::Folder {
            path: format!("folder-{index}"),
            name: format!("Folder {index}"),
            kind: bmz_render::scene::SelectRowKind::Folder,
            summary: None,
        })
        .collect();

    let ctrl = ControlInputEvent::keyboard_parts(
        PhysicalKey::Code(KeyCode::ControlLeft),
        ElementState::Pressed,
        false,
    );
    app.input.track_control(&ctrl);
    let input = app.resolve_control_event(ctrl);
    let action = scene_select_action(&input).expect("Ctrl is bound to Scratch Down");
    assert_eq!(action, SelectAction::Move(SelectMove::Next));
    app.apply_select_action(action, input.source());
    assert_eq!(app.select.selected_index, 1);
    assert!(app.select.select_hold_move.is_some());
    let earlier = Instant::now() - Duration::from_secs(5);
    app.select.select_hold_started_at = Some(earlier);
    app.select.select_hold_last_trigger_at = Some(earlier);

    app.set_search_mode(true);
    app.advance_select_hold_move(Instant::now());
    assert_eq!(app.select.selected_index, 1);
    assert!(app.select.select_hold_move.is_none());
}

/// Returns the folder path and log description opened by SAME FOLDER.
/// Like beatoraja `SHOW_SONGS_ON_SAME_FOLDER`, a chart inside a same-folder view
/// does not open another same-folder view on top of it.
pub(in crate::app) fn same_folder_target(
    selected: Option<&SelectItem>,
    folder_stack: &[String],
) -> Option<(String, String)> {
    match selected? {
        SelectItem::Chart(row) => {
            if folder_stack.last().is_some_and(|path| parse_same_folder_path(path).is_some()) {
                return None;
            }
            let folder_path = &row.chart.as_ref()?.folder_path;
            Some((same_folder_path(folder_path), folder_path.clone()))
        }
        SelectItem::Course(row) => Some((course_contents_path(row.course_id), row.title.clone())),
        _ => None,
    }
}

/// The title of the folder an item opens, as beatoraja names the bar it enters:
/// a same-folder view after the song's full title, a course's charts after the course.
pub(in crate::app) fn entered_folder_title(item: &SelectItem, path: &str) -> Option<String> {
    match item {
        SelectItem::Folder { name, path: target, .. } if target == path => Some(name.clone()),
        SelectItem::Chart(row) => {
            let chart = row.chart.as_ref()?;
            (parse_same_folder_path(path) == Some(chart.folder_path.as_str()))
                .then(|| bmz_render::skin::full_label(row.display_title(), &chart.subtitle))
        }
        SelectItem::Course(row) if parse_course_contents_path(path) == Some(row.course_id) => {
            Some(row.title.clone())
        }
        _ => None,
    }
}

pub(in crate::app) fn push_key_config_folder_history(
    folder_stack: &mut Vec<String>,
    selected_index_stack: &mut Vec<usize>,
    selected_index: usize,
) -> bool {
    if folder_stack.last().is_some_and(|path| path == CONFIG_KEYS_PATH) {
        return false;
    }
    selected_index_stack.push(selected_index);
    folder_stack.push(CONFIG_KEYS_PATH.to_string());
    true
}
