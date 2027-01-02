use super::*;
use crate::config::profile_config::SevenToNinePattern;

impl WinitApp {
    pub(super) fn apply_skin_mixer_change(&mut self, lua_scene: Option<AppSceneKind>) {
        if let Some(runtime) = &self.audio.audio_runtime {
            runtime.set_mixer(self.boot.profile_config.audio_mix.mixer);
        }
        // Transient viewer playback must not persist the skin's audio changes.
        if self.viewer_mode && !self.viewer_resident {
            return;
        }
        self.boot.profile_config.updated_at = now_unix_seconds();
        self.select.detail_options.mixer_changed_at = Some((Instant::now(), lua_scene));
    }

    pub(super) fn owned_key_filter_active(&self) -> bool {
        self.renderer.select_skin_document().is_some_and(|d| d.uses_owned_key_filter())
    }

    fn select_sibling_difficulty(&mut self, difficulty: u8) {
        let Some(chart) = self.selected_chart_row().and_then(|row| row.chart.as_ref()) else {
            return;
        };
        if difficulty_code(&chart.difficulty_name) == difficulty {
            return;
        }
        let folder = &chart.folder_path;
        if let Some(index) = sibling_chart_index(&self.select.select_items, folder, difficulty) {
            let rows = select_row_scroll_rows(
                self.select.selected_index,
                index,
                self.select.select_items.len(),
            );
            self.move_selection_with_scroll(
                SelectMove::Next,
                rows,
                self.select_scroll_duration_low(),
            );
        } else {
            let path = same_folder_path(folder);
            self.change_select_list(SelectListAction::EnterDifficulty { path, difficulty });
        }
    }

    pub(super) fn select_skin_event_blocked(&self) -> bool {
        self.select_navigation_pending()
            || self.ui.egui.as_ref().is_some_and(EguiLayer::import_deletion_blocks_input)
    }

    pub(super) fn execute_select_skin_event(&mut self, event_id: i32, arg: i32) {
        // Lua custom events can request play without a fresh key or pointer event.
        if self.select_skin_event_blocked() {
            return;
        }
        // Like queued Lua edits, native and LR2 mixer buttons do not affect the decision.
        if let Some(button) = bmz_render::skin::mixer::panel_button_id(event_id) {
            bmz_render::skin::mixer::click(
                &mut self.boot.profile_config.audio_mix.mixer,
                button,
                arg,
            );
            self.apply_skin_mixer_change(None);
            return;
        }
        if self.arena_select_locked() {
            return;
        }
        // A Lua `act` function runs in the skin's runtime VM on its next frame.
        if self.renderer.queue_skin_lua_act(SkinRuntimeScene::Select, event_id, arg, 0) {
            return;
        }
        if bmz_render::skin::is_detail_options_event(event_id) {
            self.execute_detail_options_event(event_id, arg);
            return;
        }
        if (bmz_render::skin::LR2_BUTTON_BASE..=bmz_render::skin::LR2_BUTTON_LAST)
            .contains(&event_id)
        {
            self.execute_lr2_select_button(event_id - bmz_render::skin::LR2_BUTTON_BASE, arg);
            return;
        }
        match event_id {
            1..=7 if !self.detail_options_enabled() => {
                self.execute_lr2_select_button(event_id, arg);
            }
            56 if self.owned_key_filter_active() => {
                self.execute_lr2_select_button(event_id, arg);
            }
            71 if self.owned_key_filter_active() => {
                let ghost = &mut self.boot.profile_config.play.ghost_display;
                *ghost = cycle_u8((*ghost).min(3), 4, arg >= 0);
                self.boot.profile_config.updated_at = now_unix_seconds();
                self.invalidate_play_preload();
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            73 if self.owned_key_filter_active() => {
                use crate::config::profile_config::BgaExpandConfig;
                let expand = &mut self.boot.profile_config.play.bga_expand;
                *expand = if *expand == BgaExpandConfig::Full {
                    BgaExpandConfig::KeepAspect
                } else {
                    BgaExpandConfig::Full
                };
                self.boot.profile_config.updated_at = now_unix_seconds();
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            92..=96 if self.owned_key_filter_active() => {
                self.select_sibling_difficulty((event_id - 91) as u8);
            }
            // beatoraja EventFactory: difficulty / skin config / documents.
            10 => self.cycle_select_difficulty_filter(arg),
            14 => self.open_skin_settings_from_select(),
            17 => self.open_selected_chart_documents(),
            SKIN_EVENT_IR_SCOPE_GLOBAL => {
                self.select_select_ir_scope(
                    crate::screens::select_ir::SelectIrRankingScope::Global,
                );
            }
            SKIN_EVENT_IR_SCOPE_RIVAL => {
                self.select_select_ir_scope(
                    crate::screens::select_ir::SelectIrRankingScope::SelfAndRivals,
                );
            }
            SKIN_EVENT_IR_SCOPE_TOGGLE => {
                self.toggle_select_ir_scope();
            }
            SKIN_EVENT_DAILY_STATISTICS_RESET => self.reset_daily_statistics(),
            SKIN_EVENT_SELECT_SESSION_MODE => {
                let mode = self.select.session_mode;
                if arg > 0 && matches!(mode, SessionMode::GBattle | SessionMode::LocalBattle) {
                    self.set_session_mode(SessionMode::Normal);
                } else if arg < 0 && matches!(mode, SessionMode::Normal | SessionMode::LocalBattle)
                {
                    self.set_session_mode(SessionMode::GBattle);
                } else {
                    self.cycle_select_session_mode(arg);
                }
            }
            -10020 => self.cycle_select_session_mode(arg),
            -10023 if arg != 0 => {
                self.set_session_mode(if self.local_battle_selected() {
                    SessionMode::Normal
                } else {
                    SessionMode::LocalBattle
                });
            }
            -10021 => {
                if let Some(egui) = self.ui.egui.as_mut() {
                    egui.open_battle_profile();
                }
            }
            -10022 | -10046..=-10030 => {
                if self.change_player2_option(event_id, arg.signum()) {
                    self.play_system_sound(crate::system_sound::SoundType::OptionChange);
                }
            }
            41 | 43 | 51 | 58 if self.local_battle_selected() => {
                let action = match event_id {
                    41 => -10030,
                    43 => -10022,
                    _ => event_id,
                };
                if self.change_player2_option(action, if arg < 0 { -1 } else { 1 }) {
                    self.play_system_sound(crate::system_sound::SoundType::OptionChange);
                }
            }
            // beatoraja EventFactory: open key configuration.
            13 => self.open_key_config_from_select(),
            // beatoraja EventFactory: play / autoplay / practice.
            15 => {
                // In an arena room `enter_or_play_selected` says why nothing starts: the
                // session mode is left as it is.
                if !self.arena_blocks_ordinary_play()
                    && self.select.session_mode != SessionMode::LocalBattle
                    && (!self.owned_key_filter_active() || !self.select.session_mode.is_battle())
                {
                    self.set_session_mode(SessionMode::Normal);
                }
                self.enter_or_play_selected();
            }
            16 | 315 if self.arena_blocks_ordinary_play() => {
                self.arena_refuses_ordinary_play();
            }
            // AUTO / PRACTICE apply to this start only: the SESSION MODE setting is kept.
            16 => self.with_session_mode_once(SessionMode::Autoplay, Self::enter_or_play_selected),
            315 => self.with_session_mode_once(SessionMode::Practice, Self::enter_or_play_selected),
            // beatoraja event 19 starts the currently selected replay slot.
            19 => {
                if !self.start_selected_replay_slot() {
                    tracing::info!("select skin replay click ignored; no replay is selected");
                }
            }
            316..=318 => {
                let slot = (event_id - 315) as u8;
                if !self.start_replay_for_selected(slot) {
                    tracing::info!(slot, "select skin replay click ignored; slot is empty");
                }
            }
            11 => self.cycle_select_mode_filter(arg),
            12 => self.cycle_select_sort(arg),
            40 => self.cycle_select_gauge(arg),
            42 => self.cycle_select_arrange(arg),
            43 => self.cycle_select_arrange_2p(arg),
            54 => self.cycle_select_double_option(arg),
            55 => self.cycle_select_hs_fix(arg),
            57 => self.adjust_select_hispeed(arg),
            59 => self.adjust_select_note_display_duration(arg),
            72 => self.cycle_select_bga(arg),
            73 => self.cycle_select_bga_expand(arg),
            74 => {
                if self.adjust_visual_offset_ms(if arg >= 0 { 1 } else { -1 }) {
                    self.play_system_sound(crate::system_sound::SoundType::OptionChange);
                }
            }
            75 => {
                self.toggle_visual_offset_auto_adjust();
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            77 => self.cycle_select_target(arg),
            79 => self.cycle_active_rival(arg),
            78 => self.cycle_select_gauge_auto_shift(arg),
            80 | 82 => {
                self.try_skin_display_event(event_id);
            }
            89 => self.toggle_favorite_song_selected(),
            90 => self.toggle_favorite_chart_selected(),
            210 => self.open_primary_ir_for_selected(),
            211 => self.reload_from_select_context(),
            212 => self.open_selected_chart_folder(),
            213 => self.open_selected_chart_download_sites(),
            341 => self.cycle_select_bottom_shiftable_gauge(arg),
            340 => self.cycle_select_judge_algorithm(arg),
            308 => self.cycle_select_ln_mode(arg),
            309 => self.cycle_select_difficulty_filter(arg),
            260..=266 => self.adjust_random_mix_skin_option(event_id, arg),
            301..=307 => {
                if self.boot.profile_config.play.assist.toggle_beatoraja_button(event_id) {
                    self.finish_global_assist_event();
                }
            }
            312 => {
                // BMZ only exposes beatoraja's default sorter set for now.
                self.cycle_select_sort(arg);
            }
            321..=324 => self.cycle_replay_slot_rule(event_id, arg),
            330 => {
                if !self.begin_selected_play_mode_edit() {
                    return;
                }
                self.boot.profile_config.play.lane_effect =
                    toggled_select_sudden(self.boot.profile_config.play.lane_effect);
                self.finish_selected_play_mode_edit();
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            331 => {
                if !self.begin_selected_play_mode_edit() {
                    return;
                }
                self.boot.profile_config.lane.lift_enabled =
                    !self.boot.profile_config.lane.lift_enabled;
                self.finish_selected_play_mode_edit();
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            332 => {
                if !self.begin_selected_play_mode_edit() {
                    return;
                }
                self.boot.profile_config.play.lane_effect =
                    toggled_select_hidden(self.boot.profile_config.play.lane_effect);
                self.finish_selected_play_mode_edit();
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            342 => {
                if !self.begin_selected_play_mode_edit() {
                    return;
                }
                self.boot.profile_config.lane.hispeed_auto_adjust =
                    !self.boot.profile_config.lane.hispeed_auto_adjust;
                self.finish_selected_play_mode_edit();
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            344 => self.cycle_chart_replication_mode(arg),
            343 => {
                self.boot.profile_config.play.guide_se = !self.boot.profile_config.play.guide_se;
                self.boot.profile_config.updated_at = now_unix_seconds();
                self.invalidate_play_preload();
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            350 => self.cycle_extra_note_depth(arg),
            351 => self.cycle_assist_mine_mode(arg),
            352 => self.cycle_assist_scroll_mode(arg),
            353 => self.cycle_assist_long_note_mode(arg),
            355 => self.cycle_key_mode_convert(arg),
            356 => self.toggle_double_mirror_scratch(),
            360 => self.cycle_seven_to_nine_pattern(arg),
            361 => self.cycle_seven_to_nine_type(arg),
            400 => self.toggle_select_constant(),
            _ => {
                tracing::debug!(event_id, arg, "unsupported select skin event");
            }
        }
    }

    pub(super) fn reset_daily_statistics(&mut self) {
        match self.boot.score_db.reset_daily_statistics(now_unix_seconds()) {
            Ok(()) => {
                self.refresh_player_stats_snapshot();
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            Err(error) => tracing::warn!(%error, "failed to reset daily statistics"),
        }
    }

    pub(super) fn cycle_select_mode_filter(&mut self, arg: i32) {
        if self.owned_key_filter_active() {
            self.change_select_list(SelectListAction::CycleOwnedKeys(arg >= 0));
            return;
        }
        self.select.selection_generation = self.select.selection_generation.wrapping_add(1);
        self.select.select_mode_filter = if arg >= 0 {
            self.select.select_mode_filter.next()
        } else {
            self.select.select_mode_filter.previous()
        };
        // reload_select_items 内で beatoraja 準拠の自動送りと profile config への
        // 永続化（退出 / プレイ後の save_current_play_options 用）を行う。
        let previous_len = self.select.select_items.len();
        self.reload_select_items();
        tracing::info!(
            mode = self.select.select_mode_filter.as_str(),
            previous_len,
            current_len = self.select.select_items.len(),
            "select mode filter changed"
        );
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_difficulty_filter(&mut self, arg: i32) {
        self.select.selection_generation = self.select.selection_generation.wrapping_add(1);
        self.select.select_difficulty_filter = if arg >= 0 {
            self.select.select_difficulty_filter.next()
        } else {
            self.select.select_difficulty_filter.previous()
        };
        self.boot.profile_config.select.difficulty_filter =
            self.select.select_difficulty_filter.as_str().to_string();
        self.reload_select_items_for_difficulty_filter();
        tracing::info!(
            difficulty = self.select.select_difficulty_filter.as_str(),
            "select difficulty filter changed"
        );
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_gauge(&mut self, arg: i32) {
        self.select.gauge_option = cycle_gauge_option_with_direction(self.select.gauge_option, arg);
        tracing::info!(gauge = ?self.select.gauge_option, "gauge option changed");
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_arrange(&mut self, arg: i32) {
        self.select.arrange_option =
            cycle_arrange_option_with_direction(self.select.arrange_option, arg);
        tracing::info!(arrange = self.select.arrange_option.as_str(), "arrange option changed");
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_arrange_2p(&mut self, arg: i32) {
        self.select.arrange_option_2p =
            cycle_arrange_option_with_direction(self.select.arrange_option_2p, arg);
        tracing::info!(arrange_2p = self.select.arrange_option_2p.as_str(), "2P arrange changed");
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_double_option(&mut self, arg: i32) {
        self.boot.profile_config.play.double_mirror_auto_scratch =
            self.select_conversion_buttons().auto_scratch;
        self.select.double_option =
            cycle_double_option_with_direction(self.select.double_option, arg);
        if matches!(
            self.select.double_option,
            DoubleOption::Battle | DoubleOption::BattleAutoScratch
        ) && self.boot.profile_config.play.key_mode_conversion != KeyModeConversionConfig::Off
        {
            self.boot.profile_config.play.key_mode_conversion = KeyModeConversionConfig::Off;
            self.boot.profile_config.updated_at = now_unix_seconds();
            self.invalidate_play_preload();
            self.play.play_media_cache = None;
        }
        tracing::info!(double_option = self.select.double_option.as_str(), "double option changed");
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn select_conversion_buttons(&self) -> bmz_render::snapshot::SkinConversionButtons {
        conversion_buttons_for_profile(&self.boot.profile_config, self.select.double_option)
    }

    fn cycle_key_mode_convert(&mut self, arg: i32) {
        let buttons = self.select_conversion_buttons();
        // beatoraja 0.9.0 KEY MODE CONVERT: OFF, 7→9, DOUBLE MIRROR, BATTLE.
        let next = cycle_u8(buttons.index, 4, arg >= 0);
        let auto = if self.local_battle_selected() {
            self.boot.profile_config.play.double_mirror_auto_scratch
        } else {
            buttons.auto_scratch
        };
        self.boot.profile_config.play.double_mirror_auto_scratch = auto;
        if next == 3 {
            self.set_session_mode(SessionMode::LocalBattle);
        } else if self.local_battle_selected()
            || (next != 0 && self.select.session_mode.is_battle())
        {
            self.set_session_mode(SessionMode::Normal);
        }
        self.boot.profile_config.play.key_mode_conversion = if next == 1 {
            KeyModeConversionConfig::SevenToNine
        } else {
            KeyModeConversionConfig::Off
        };
        if next == 2 {
            self.select.double_option = DoubleOption::Battle.with_auto_scratch(auto);
        } else if self.select.double_option.is_battle() {
            self.select.double_option = DoubleOption::Off;
        }
        self.finish_skin_conversion_change();
    }

    fn toggle_double_mirror_scratch(&mut self) {
        if self.local_battle_selected() {
            let enabled = !self.boot.profile_config.play.assist.auto_scratch;
            self.boot.profile_config.play.set_auto_scratch(enabled);
            self.local_battle.player.auto_scratch = enabled;
            self.finish_skin_conversion_change();
            return;
        }
        let auto = !self.select_conversion_buttons().auto_scratch;
        self.boot.profile_config.play.double_mirror_auto_scratch = auto;
        self.select.double_option = self.select.double_option.with_auto_scratch(auto);
        self.finish_skin_conversion_change();
    }

    fn finish_skin_conversion_change(&mut self) {
        self.boot.profile_config.play.double_option =
            double_config_from_option(self.select.double_option);
        self.boot.profile_config.updated_at = now_unix_seconds();
        self.invalidate_play_preload();
        self.play.play_media_cache = None;
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_seven_to_nine_pattern(&mut self, arg: i32) {
        let buttons = self.select_conversion_buttons();
        let current = buttons.pattern;
        let next = if arg >= 0 {
            (current + 1) % 7
        } else if current == 0 {
            6
        } else {
            current - 1
        };
        self.boot.profile_config.play.double_mirror_auto_scratch = buttons.auto_scratch;
        if next == 0 {
            self.boot.profile_config.play.key_mode_conversion = KeyModeConversionConfig::Off;
        } else if let Ok(pattern) = SevenToNinePattern::try_from(next) {
            self.boot.profile_config.play.key_mode_conversion =
                KeyModeConversionConfig::SevenToNine;
            self.boot.profile_config.play.seven_to_nine_pattern = pattern;
            self.select.double_option = DoubleOption::Off;
        }
        self.finish_skin_conversion_change();
    }

    pub(super) fn cycle_seven_to_nine_type(&mut self, arg: i32) {
        self.boot.profile_config.play.seven_to_nine_type =
            self.boot.profile_config.play.seven_to_nine_type.next(arg >= 0);
        self.finish_skin_conversion_change();
    }

    pub(super) fn cycle_select_hs_fix(&mut self, arg: i32) {
        if !self.begin_selected_play_mode_edit() {
            return;
        }
        self.select.hs_fix_option =
            cycle_hs_fix_option_with_direction(self.select.hs_fix_option, arg);
        self.boot.profile_config.play.hs_fix = hs_fix_config_from_option(self.select.hs_fix_option);
        self.finish_selected_play_mode_edit();
        tracing::info!(hs_fix = self.select.hs_fix_option.as_str(), "HS-FIX option changed");
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_bga(&mut self, arg: i32) {
        self.boot.profile_config.play.bga =
            cycle_bga_option_with_direction(self.boot.profile_config.play.bga, arg);
        tracing::info!(
            bga = bga_mode_as_str(self.boot.profile_config.play.bga),
            "bga option changed"
        );
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_bga_expand(&mut self, arg: i32) {
        self.boot.profile_config.play.bga_expand =
            cycle_bga_expand_with_direction(self.boot.profile_config.play.bga_expand, arg);
        tracing::info!(
            bga_expand = ?self.boot.profile_config.play.bga_expand,
            "bga expand changed"
        );
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_target(&mut self, arg: i32) {
        let cycle = if arg >= 0 { TargetCycle::Next } else { TargetCycle::Previous };
        self.apply_target_option_cycle(cycle);
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_active_rival(&mut self, arg: i32) {
        let Some(next) =
            crate::screens::select_ir::next_select_rival_id(&self.boot.profile_config, arg >= 0)
        else {
            return;
        };

        let current = std::mem::replace(&mut self.boot.profile_config.rival.active_rival, next);
        let previous_updated_at = self.boot.profile_config.updated_at;
        self.boot.profile_config.updated_at = now_unix_seconds();
        if let Err(error) = self.save_profile_config_now() {
            self.boot.profile_config.rival.active_rival = current;
            self.boot.profile_config.updated_at = previous_updated_at;
            tracing::error!(%error, "failed to save active rival");
            return;
        }
        let target = crate::screens::select_ir::SelectRivalFetchTarget::from_profile(
            &self.boot.profile_config,
        );
        self.select.select_ir.update_rival(target, &self.boot.profile_paths.root_dir);
        self.update_local_rival();
        tracing::info!(
            rival = %self.boot.profile_config.rival.active_rival,
            "active rival changed"
        );
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_chart_replication_mode(&mut self, arg: i32) {
        let previous = self.boot.profile_config.rival.chart_replication_mode;
        self.boot.profile_config.rival.chart_replication_mode = previous.cycle(arg >= 0);
        self.boot.profile_config.updated_at = now_unix_seconds();
        if let Err(error) = self.save_profile_config_now() {
            self.boot.profile_config.rival.chart_replication_mode = previous;
            tracing::error!(%error, "failed to save chart replication mode");
            return;
        }
        tracing::info!(
            mode = self.boot.profile_config.rival.chart_replication_mode.as_str(),
            "chart replication mode changed"
        );
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_gauge_auto_shift(&mut self, arg: i32) {
        self.select.gauge_auto_shift_option =
            cycle_gauge_auto_shift_option_with_direction(self.select.gauge_auto_shift_option, arg);
        self.boot.profile_config.play.gauge_auto_shift = self.select.gauge_auto_shift_option;
        self.finish_selected_play_mode_edit();
        tracing::info!(
            gauge_auto_shift = gauge_auto_shift_as_str(self.select.gauge_auto_shift_option),
            "gauge auto shift changed"
        );
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_bottom_shiftable_gauge(&mut self, arg: i32) {
        self.boot.profile_config.play.bottom_shiftable_gauge =
            self.select.bottom_shiftable_gauge_option;
        self.adjust_detail_setting(
            crate::select_detail_options::DetailOptionDef::for_setting(
                SettingsEntryId::BottomShiftableGauge,
            )
            .expect("catalog setting"),
            if arg >= 0 { 1 } else { -1 },
        );
    }

    pub(super) fn cycle_select_judge_algorithm(&mut self, arg: i32) {
        if !settings_entry_editable(&self.boot.profile_config, SettingsEntryId::JudgeAlgorithm) {
            return;
        }
        self.boot.profile_config.judge.judge_algorithm = cycle_judge_algorithm_with_direction(
            self.boot.profile_config.judge.judge_algorithm,
            arg,
        );
        self.boot.profile_config.sync_active_play_mode();
        self.boot.profile_config.updated_at = now_unix_seconds();
        self.sync_realtime_profile_settings();
        self.invalidate_play_preload();
        tracing::info!(
            judge_algorithm = self.boot.profile_config.judge.judge_algorithm.beatoraja_name(),
            "judge algorithm changed"
        );
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_sort(&mut self, arg: i32) {
        self.select.select_sort = if arg >= 0 {
            self.select.select_sort.next()
        } else {
            self.select.select_sort.previous()
        };
        // 退出 / プレイ後の save_current_play_options で永続化されるよう、
        // profile config をメモリ上で先に更新しておく。
        self.boot.profile_config.select.sort = self.select.select_sort.as_str().to_string();
        self.reload_select_items();
        tracing::info!(sort = self.select.select_sort.as_str(), "select sort changed");
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_select_ln_mode(&mut self, arg: i32) {
        self.adjust_detail_setting(
            crate::select_detail_options::DetailOptionDef::for_setting(
                SettingsEntryId::LnModePolicy,
            )
            .expect("LN MODE catalog entry"),
            if arg >= 0 { 1 } else { -1 },
        );
        tracing::info!(
            ln_mode = self.boot.profile_config.play.ln_mode_policy.display_label(),
            "select LN mode policy changed"
        );
    }

    pub(super) fn cycle_replay_slot_rule(&mut self, event_id: i32, arg: i32) {
        let slot = (event_id - 321) as usize;
        if slot >= 4 {
            return;
        }
        let rule = &mut self.boot.profile_config.replay.slot_rules[slot];
        let next = rule.cycle(arg >= 0);
        if next == *rule {
            return;
        }
        *rule = next;
        tracing::info!(slot, ?next, "select replay autosave rule changed");
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn adjust_select_hispeed(&mut self, arg: i32) {
        if !self.begin_selected_play_mode_edit() {
            return;
        }
        let mode = match self.boot.profile_config.lane.floating_policy {
            FloatingPolicyConfig::Disabled => {
                base_hispeed_mode_from_config(self.boot.profile_config.lane.base_hispeed)
            }
            FloatingPolicyConfig::Locked => HispeedMode::Floating,
            FloatingPolicyConfig::Toggle if self.select.hs_fix_option != HsFixOption::Off => {
                HispeedMode::Floating
            }
            FloatingPolicyConfig::Toggle => {
                base_hispeed_mode_from_config(self.boot.profile_config.lane.base_hispeed)
            }
        };
        let change = if arg >= 0 { HispeedChange::Up } else { HispeedChange::Down };
        if mode == HispeedMode::Normal {
            let current = self.boot.profile_config.lane.normal_hispeed_level;
            let next = adjusted_normal_hispeed_level(current, change);
            if next == current {
                return;
            }
            self.boot.profile_config.lane.normal_hispeed_level = next;
            self.finish_selected_play_mode_edit();
            self.sync_realtime_profile_settings();
            self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            return;
        }
        let step = hispeed_step_for_profile(&self.boot.profile_config, mode);
        let current = self.boot.profile_config.lane.hispeed;
        let next = adjusted_hispeed(current, change, step);
        if next == current {
            return;
        }
        self.boot.profile_config.lane.hispeed = next;
        self.finish_selected_play_mode_edit();
        self.sync_realtime_profile_settings();
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn adjust_select_note_display_duration(&mut self, arg: i32) {
        if !self.begin_selected_play_mode_edit() {
            return;
        }
        if self.boot.profile_config.lane.floating_policy == FloatingPolicyConfig::Disabled {
            return;
        }
        let current = self.boot.profile_config.lane.target_green_number;
        let next = crate::config::play::adjust_green_number_by_duration_ms(
            current,
            if arg >= 0 { 1 } else { -1 },
        );
        if next == current {
            return;
        }
        self.boot.profile_config.lane.target_green_number = next;
        self.finish_selected_play_mode_edit();
        self.sync_realtime_profile_settings();
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn cycle_extra_note_depth(&mut self, arg: i32) {
        let current = self.boot.profile_config.play.assist.extra_note_depth.min(3);
        self.boot.profile_config.play.assist.extra_note_depth = cycle_u8(current, 4, arg >= 0);
        self.finish_global_assist_event();
    }

    pub(super) fn cycle_assist_mine_mode(&mut self, arg: i32) {
        use crate::config::profile_config::AssistMineMode::*;
        let values = [Off, Remove, AddRandom, AddNear, AddBlank];
        self.boot.profile_config.play.assist.mine_mode =
            cycle_copy(values, self.boot.profile_config.play.assist.mine_mode, arg >= 0);
        self.finish_global_assist_event();
    }

    pub(super) fn cycle_assist_scroll_mode(&mut self, arg: i32) {
        use crate::config::profile_config::AssistScrollMode::*;
        let values = [Off, Remove, Add];
        self.boot.profile_config.play.assist.scroll_mode =
            cycle_copy(values, self.boot.profile_config.play.assist.scroll_mode, arg >= 0);
        self.finish_global_assist_event();
    }

    pub(super) fn cycle_assist_long_note_mode(&mut self, arg: i32) {
        use crate::config::profile_config::AssistLongNoteMode::*;
        let values = [Off, Remove, AddLn, AddCn, AddHcn, AddAll];
        self.boot.profile_config.play.assist.long_note_mode =
            cycle_copy(values, self.boot.profile_config.play.assist.long_note_mode, arg >= 0);
        self.finish_global_assist_event();
    }

    fn finish_global_assist_event(&mut self) {
        self.boot.profile_config.updated_at = now_unix_seconds();
        self.invalidate_play_preload();
        self.play.play_media_cache = None;
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }

    pub(super) fn toggle_select_constant(&mut self) {
        if self.arena_options_fixed() || !self.begin_selected_play_mode_edit() {
            return;
        }
        self.boot.profile_config.lane.constant_enabled =
            !self.boot.profile_config.lane.constant_enabled;
        self.finish_selected_play_mode_edit();
        self.sync_realtime_profile_settings();
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
    }
}

fn cycle_u8(current: u8, count: u8, forward: bool) -> u8 {
    if forward { (current + 1) % count } else { (current + count - 1) % count }
}

fn cycle_copy<T: Copy + PartialEq, const N: usize>(values: [T; N], current: T, forward: bool) -> T {
    let index = values.iter().position(|value| *value == current).unwrap_or(0);
    let next = if forward { (index + 1) % N } else { (index + N - 1) % N };
    values[next]
}
