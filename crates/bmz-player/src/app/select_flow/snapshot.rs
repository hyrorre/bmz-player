use super::*;
use crate::screens::select_model::{VirtualFolderCatalog, search_folder_name};
use crate::screens::settings_model::{CONFIG_ROOT_PATH, settings_folder_name_for_locale};

/// The select list shown while browsing an IR ranking for G-BATTLE.
const IR_BATTLE_FOLDER: &str = "IR RANKING / G-BATTLE";

impl WinitApp {
    pub(super) fn select_snapshot(&self) -> SelectSnapshot {
        let locale = self.boot.profile_config.ui.locale();
        let text = Localizer::new(locale);
        let selected = self.select.select_items.get(self.select.selected_index);
        let details = self.select_chart_details();
        let session_mode = if self.select.ir_battle.active {
            SessionMode::GBattle
        } else {
            self.select.session_mode
        };
        let active_rival_name =
            self.select.select_ir.active_rival_display_name().map(str::to_string);
        let rival = match selected {
            Some(SelectItem::Chart(row)) if active_rival_name.is_some() => {
                self.selected_chart_ir_sha256().and_then(|sha256| {
                    let policy = crate::ln_policy::score_ln_policy(
                        self.boot.profile_config.play.ln_mode_policy,
                        row.chart.as_ref().map(|chart| chart.ln_profile).unwrap_or_default(),
                    );
                    let ln_mode = crate::screens::select_ir::rian_ln_mode_for_chart(
                        row.chart.as_ref().map(|chart| chart.ln_profile).unwrap_or_default(),
                        policy,
                    );
                    let key_mode = row
                        .chart
                        .as_ref()
                        .and_then(|chart| KeyMode::from_str_opt(&chart.mode))
                        .unwrap_or_default();
                    self.select.select_ir.rival_snapshot_for(
                        ScoreKey::with_options(
                            sha256,
                            policy,
                            self.select
                                .double_option
                                .normalize_for_key_mode(key_mode)
                                .score_bucket(),
                            self.boot.profile_config.play.rule_mode,
                        ),
                        ln_mode,
                    )
                })
            }
            _ => self
                .select
                .select_ir
                .rival_for(&self.boot.profile_config.ir, self.selected_chart_ir_sha256()),
        };
        let rival_selected = active_rival_name.is_some() || rival.is_some();
        let selected_course_ir = self.selected_course_ir_target();
        let select_ir_scope_binding = self
            .renderer
            .select_skin_document()
            .map(|document| document.select_ir_scope_binding)
            .unwrap_or_default();
        let directory = if self.select.ir_battle.active {
            directory_string([IR_BATTLE_FOLDER.to_string()])
        } else {
            let table = |source_url: &str| self.table_breadcrumb(source_url);
            let sources = FolderNameSources {
                text,
                virtual_folders: self.select.virtual_folders.as_ref().ok(),
                table: &table,
            };
            folder_directory(
                &self.select.folder_stack,
                &self.select.entered_folder_titles,
                &sources,
            )
        };
        let current_folder = if self.select.ir_battle.active {
            IR_BATTLE_FOLDER.to_string()
        } else {
            match self.select.folder_stack.last() {
                None => String::new(),
                Some(path) if path == FAVORITE_ROOT_PATH => "FAVORITE".to_string(),
                Some(path) if path == FAVORITE_CHART_PATH => "FAVORITE CHART".to_string(),
                Some(path) if path == FAVORITE_SONG_PATH => "FAVORITE SONG".to_string(),
                Some(path) if parse_favorite_song_detail_path(path).is_some() => {
                    "FAVORITE SONG".to_string()
                }
                Some(path) if parse_course_contents_path(path).is_some() => "COURSE".to_string(),
                Some(path) if let Some(query) = parse_search_query(path) => {
                    search_folder_name(query, text)
                }
                Some(path) if path.starts_with(VIRTUAL_FOLDER_PATH_PREFIX) => self
                    .select
                    .virtual_folders
                    .as_ref()
                    .ok()
                    .and_then(|catalog| catalog.breadcrumb(path))
                    .unwrap_or_default(),
                Some(path) if let Some(folder) = parse_same_folder_path(path) => {
                    std::path::Path::new(folder)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string()
                }
                Some(path) if path.starts_with(TABLE_ROOT_PATH) => match parse_table_path(path) {
                    Some(TablePath::Root) | None => text.text("select-difficulty-tables"),
                    Some(TablePath::Table { source_url }) => self.table_breadcrumb_name(source_url),
                    Some(TablePath::Level { source_url, level }) => {
                        let table = self.table_breadcrumb(source_url);
                        crate::screens::select_model::table_level_breadcrumb(
                            &table.name,
                            &table.symbol,
                            level,
                        )
                    }
                },
                Some(path) if in_settings_stack(std::slice::from_ref(path)) => {
                    settings_breadcrumb_for_locale(path, locale)
                }
                Some(path) => std::path::Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string(),
            }
        };
        let (search_word, search_word_alpha, search_caret_byte_index) = self.display_search_word();
        self.ensure_visible_select_chart_distributions(SELECT_VISIBLE_ROWS);
        let chart_distributions = self.select.select_distribution_cache.borrow();
        let mode_config = self
            .selected_play_config_key_mode()
            .map(|mode| self.boot.profile_config.play_mode_config(mode));
        let hispeed_config = mode_config.as_ref().map(PlayModeConfig::hispeed_config);
        let select_floating =
            mode_config.as_ref().is_some_and(|config| match config.floating_policy {
                FloatingPolicyConfig::Disabled => false,
                FloatingPolicyConfig::Locked => true,
                FloatingPolicyConfig::Toggle => self.select.hs_fix_option != HsFixOption::Off,
            });
        let note_display_duration_ms =
            mode_config.as_ref().map(Self::configured_note_display_duration_ms);
        let ln_policy_setting = self.boot.profile_config.play.ln_mode_policy;
        let ln_score_policy = match selected {
            Some(SelectItem::Chart(row)) => row.chart.as_ref().map(|chart| {
                crate::ln_policy::score_ln_policy(ln_policy_setting, chart.ln_profile)
            }),
            Some(SelectItem::Course(row)) => Some(row.ln_policy),
            _ => None,
        };
        let source_ln_profile = match selected {
            Some(SelectItem::Chart(row)) => row.chart.as_ref().map(|chart| chart.ln_profile),
            _ => None,
        };
        let source_key_mode = self.selected_source_key_mode();
        let selected_chart_id = match selected {
            Some(SelectItem::Chart(row)) => row.chart.as_ref().map(|chart| chart.chart_id),
            _ => None,
        };
        let conversion = source_key_mode
            .filter(|mode| self.selected_key_mode_conversion().applies_to(*mode))
            .map(|_| self.selected_key_mode_conversion())
            .unwrap_or(KeyModeConversionConfig::Off);
        let applied_double_option = if conversion == KeyModeConversionConfig::Off {
            self.select.double_option
        } else {
            DoubleOption::Off
        };
        let buttons = self.select_conversion_buttons();
        let skin_attempt = bmz_render::snapshot::SkinAttemptState {
            ghost_display: self.boot.profile_config.play.ghost_display.min(3),
            display_rule_index: None,
            best_score_options: match selected {
                Some(SelectItem::Chart(row)) if !self.select.ir_battle.active => {
                    row.best_score.as_ref().and_then(|best| best.play_options)
                }
                _ => None,
            },
            source_key_mode,
            effective_key_mode: source_key_mode.map(|mode| {
                crate::skin_extension::select_effective_key_mode(
                    mode,
                    applied_double_option,
                    session_mode,
                    conversion,
                )
            }),
            seven_to_six: conversion == KeyModeConversionConfig::SevenToSix,
            seven_to_eight: conversion == KeyModeConversionConfig::SevenToEight,
            key_mode_convert_index: buttons.index,
            double_mirror_auto_scratch: buttons.auto_scratch,
            seven_to_nine_pattern: buttons.pattern,
            seven_to_nine_type: buttons.scratch_type,
            source_ln_profile_bits: source_ln_profile
                .map(crate::skin_extension::source_ln_profile_bits),
            // 1970 reports the selected setting. Keep the effective GBattle mode
            // above for key mode, assist and legacy LR2 compatibility.
            session_mode_index: Some(crate::skin_extension::session_mode_index(
                self.select.session_mode,
            )),
            double_option_index: Some(crate::skin_extension::double_option_index(
                applied_double_option,
            )),
            hsfix_index: mode_config.as_ref().map(|config| {
                crate::skin_extension::hsfix_index(hs_fix_option_from_profile(config.hs_fix))
            }),
            gauge_auto_shift_index: Some(bmz_render::skin::select_gauge_auto_shift_index(
                gauge_auto_shift_as_str(self.select.gauge_auto_shift_option),
            )),
            bottom_shiftable_gauge_index: Some(
                bmz_render::skin::select_bottom_shiftable_gauge_index(
                    bottom_shiftable_gauge_as_str(self.select.bottom_shiftable_gauge_option),
                ),
            ),
            judge_algorithm_index: Some(crate::skin_extension::judge_algorithm_index(
                crate::screens::play_session::judge_algorithm_from_config(
                    self.boot.profile_config.judge.judge_algorithm,
                ),
            )),
            ln_mode_index: ln_score_policy.map(|policy| {
                source_ln_profile.map_or_else(
                    || {
                        crate::skin_extension::long_note_mode_index(
                            crate::skin_extension::ln_score_policy_mode(policy),
                        )
                    },
                    |profile| crate::skin_extension::effective_ln_mode_index(profile, policy),
                )
            }),
            has_bga: match selected {
                Some(SelectItem::Chart(row)) => row.chart.as_ref().map(|chart| chart.has_bga),
                _ => None,
            },
            has_random_sequence: match selected {
                Some(SelectItem::Chart(row)) => {
                    row.chart.as_ref().map(|chart| chart.has_bms_random)
                }
                _ => None,
            },
        };
        let battle_choices =
            if self.select.ir_battle.active { self.select_battle_choices() } else { Vec::new() };
        let displayed_index = if self.select.ir_battle.active {
            self.select.ir_battle.cursor
        } else {
            self.select.selected_index
        };
        let in_difficulty_table_level =
            self.select.folder_stack.last().is_some_and(|path| {
                matches!(parse_table_path(path), Some(TablePath::Level { .. }))
            });
        let battle_source_row = if self.select.ir_battle.active {
            // G-BATTLEでは人物/スコア表示だけを差し替え、譜面そのものの
            // BPM・長さ・ノート数・解析値などは元の選択行から引き継ぐ。
            select_snapshot_rows_with_rival(
                &self.select.select_items,
                self.select.selected_index,
                1,
                &self.boot.profile_config,
                &self.boot.app_config,
                in_difficulty_table_level,
                self.select.key_config_edit.as_ref(),
                &chart_distributions,
                Some((&self.select.select_ir, self.select.double_option)),
            )
            .into_iter()
            .next()
        } else {
            None
        };
        let mut rows = if self.select.ir_battle.active {
            crate::app::select_ir_battle::select_ir_battle_snapshot_rows(
                &battle_choices,
                self.select.ir_battle.cursor,
                SELECT_VISIBLE_ROWS,
                battle_source_row.as_ref(),
            )
        } else {
            select_snapshot_rows_with_rival(
                &self.select.select_items,
                self.select.selected_index,
                SELECT_VISIBLE_ROWS,
                &self.boot.profile_config,
                &self.boot.app_config,
                in_difficulty_table_level,
                self.select.key_config_edit.as_ref(),
                &chart_distributions,
                Some((&self.select.select_ir, self.select.double_option)),
            )
        };
        if !self.select.ir_battle.active {
            self.apply_select_task_progress(&mut rows);
        }
        let selection_time = self.select_bar_time();
        if matches!(selected, Some(SelectItem::Chart(_)))
            && !self.select.ir_battle.active
            && let Some(selected_row) =
                rows.iter_mut().find(|row| row.index as usize == self.select.selected_index)
        {
            selected_row.judge_rank = selected_judge_rank(
                selected_row.judge_rank,
                selected_row.in_library,
                selection_time,
                self.boot.profile_config.play.rule_mode,
            );
            selected_row.replay_slots = self.display_replay_slots();
            selected_row.same_folder_difficulties = details.difficulties;
            selected_row.lr2_option_history = details.history;
        }
        let scroll_remaining = self.select_bar_scroll_remaining();
        let scroll_center = select_scroll_center_index(
            displayed_index,
            if self.select.ir_battle.active {
                battle_choices.len()
            } else {
                self.select.select_items.len()
            },
            scroll_remaining,
        );
        let mut bar_scroll_rows = if scroll_remaining.trunc() == 0.0 {
            None
        } else if self.select.ir_battle.active {
            Some(crate::app::select_ir_battle::select_ir_battle_snapshot_rows(
                &battle_choices,
                scroll_center,
                SELECT_VISIBLE_ROWS,
                battle_source_row.as_ref(),
            ))
        } else {
            let mut displayed_rows = select_snapshot_rows_with_rival(
                &self.select.select_items,
                scroll_center,
                SELECT_VISIBLE_ROWS,
                &self.boot.profile_config,
                &self.boot.app_config,
                in_difficulty_table_level,
                self.select.key_config_edit.as_ref(),
                &chart_distributions,
                Some((&self.select.select_ir, self.select.double_option)),
            );
            self.apply_select_task_progress(&mut displayed_rows);
            // Preserve selection-only replay/history metadata where windows overlap.
            for row in &mut displayed_rows {
                if let Some(selected_row) =
                    rows.iter().find(|candidate| candidate.index == row.index)
                {
                    row.clone_from(selected_row);
                }
            }
            Some(displayed_rows)
        };
        self.apply_select_row_banners(&mut rows);
        if let Some(displayed_rows) = &mut bar_scroll_rows {
            self.apply_select_row_banners(displayed_rows);
        }
        let (detail_options, detail_options_scroll) = self.detail_options_frame();
        let current_folder_summary = self
            .select
            .folder_stack
            .last()
            .filter(|_| !self.select.ir_battle.active)
            .and_then(|path| self.select.select_folder_summaries.current_folder_summary(path));
        SelectSnapshot {
            difficulty_tables: details.memberships,
            screen_size: [0, 0],
            time: self.select_time(),
            player_name: String::new(),
            current_fps: 0,
            operating_time_ms: 0,
            skin_input: bmz_render::snapshot::SkinLogicalInputSnapshot {
                display: skin_display_events::skin_display_options(&self.boot.app_config.video),
                ..Default::default()
            },
            skin_attempt,
            skin_offsets: skin_offset_values_from_config(
                &self.boot.profile_config.skin.select_offsets,
            ),
            selection_time,
            option_panel_time: self.option_panel_time(),
            option_panel_off_times: self
                .select
                .option_panel_off_started_at
                .map(|started_at| started_at.map(elapsed_since)),
            option_panel: self.select.select_option_panel,
            detail_options,
            detail_options_scroll,
            detail_options_closing: self.detail_options_closing_snapshot(),
            chart_count: if self.select.ir_battle.active {
                battle_choices.len()
            } else {
                self.select.select_items.len()
            } as u32,
            selected_index: displayed_index as u32,
            bar_scroll_direction: if scroll_remaining == 0.0 {
                0
            } else {
                scroll_remaining.signum() as i32
            },
            bar_scroll_progress: select_scroll_fraction(scroll_remaining),
            bar_scroll_rows,
            selected_chart_id,
            lane_note_counts: selected_chart_id
                .and_then(|id| chart_distributions.get(&id))
                .map(|chart| chart.lane_note_counts)
                .unwrap_or([None; bmz_core::lane::LANE_COUNT]),
            selected_replay_slot: if self.select.ir_battle.active {
                None
            } else {
                super::play_flow_replay::normalize_replay_slot(
                    self.display_replay_slots(),
                    self.select.selected_replay_slot,
                )
            },
            battle: self.select_battle_preview(&battle_choices),
            selected_title: if self.select.ir_battle.active {
                battle_choices
                    .get(self.select.ir_battle.cursor)
                    .map(crate::app::select_ir_battle::SelectBattleChoice::title)
                    .unwrap_or_default()
            } else {
                selected.map(|item| item.display_name_for_locale(locale)).unwrap_or_default()
            },
            hispeed: mode_config.as_ref().map(|config| config.hispeed).unwrap_or(0.0),
            hispeed_mode_index: i32::from(select_floating),
            base_hispeed_index: mode_config
                .as_ref()
                .map_or(0, |config| i32::from(config.base_hispeed == BaseHispeedConfig::Normal)),
            normal_hispeed_level: mode_config.as_ref().map_or(18, |config| {
                crate::config::play::normalize_normal_hispeed_level(config.normal_hispeed_level)
            }),
            hispeed_config_index: hispeed_config.map_or(4, HispeedConfigPreset::index),
            note_display_duration_ms,
            rows,
            arrange: self.select.arrange_option.as_str().to_string(),
            arrange_2p: self.select.arrange_option_2p.as_str().to_string(),
            // 通常のRANDOMはプレイ開始時に抽選する。将来、選曲中に確定した
            // リプレイ／ライバル配置をここへ渡す。
            lane_shuffle_pattern: Vec::new(),
            target: self.select.target_option.as_string(),
            chart_replication_mode: self
                .boot
                .profile_config
                .rival
                .chart_replication_mode
                .as_str()
                .to_string(),
            gauge: gauge_option_as_str(self.select.gauge_option).to_string(),
            gauge_auto_shift: gauge_auto_shift_as_str(self.select.gauge_auto_shift_option)
                .to_string(),
            bottom_shiftable_gauge: bottom_shiftable_gauge_as_str(
                self.select.bottom_shiftable_gauge_option,
            )
            .to_string(),
            double_option: self.select.double_option.as_str().to_string(),
            hs_fix: mode_config
                .as_ref()
                .map(|config| hs_fix_option_from_profile(config.hs_fix).as_str().to_string())
                .unwrap_or_default(),
            assist: session_mode.as_str().to_string(),
            assist_flags: self.boot.profile_config.play.assist.flags(),
            assist_extra_note_depth: self.boot.profile_config.play.assist.extra_note_depth,
            assist_mine_mode: self.boot.profile_config.play.assist.mine_mode as i64,
            assist_scroll_mode: self.boot.profile_config.play.assist.scroll_mode as i64,
            assist_long_note_mode: self.boot.profile_config.play.assist.long_note_mode as i64,
            auto_scratch: self.boot.profile_config.play.assist.auto_scratch,
            key_mode_conversion: self
                .boot
                .profile_config
                .play
                .key_mode_conversion
                .as_str()
                .to_string(),
            guide_se_enabled: self.boot.profile_config.play.guide_se,
            constant_enabled: mode_config.as_ref().is_some_and(|config| config.constant_enabled),
            select_mode: self.select.select_mode_filter.as_str().to_string(),
            select_difficulty_filter: self.select.select_difficulty_filter.difficulty_code(),
            random_mix_options: {
                let mix = self.boot.profile_config.select.random_mix;
                [
                    mix.target_level,
                    mix.max_level,
                    mix.min_level,
                    mix.bpm_range,
                    mix.max_bpm,
                    mix.min_bpm,
                    mix.stages,
                ]
            },
            select_sort: self.select.select_sort.as_str().to_string(),
            select_ln_mode: self
                .boot
                .profile_config
                .play
                .ln_mode_policy
                .display_label()
                .to_string(),
            rule_mode_index: crate::skin_extension::rule_mode_index(
                self.boot.profile_config.play.rule_mode,
            ),
            ln_policy_setting_index: crate::skin_extension::ln_policy_setting_index(
                ln_policy_setting,
            ),
            ln_score_policy_index: ln_score_policy
                .map(crate::skin_extension::ln_score_policy_index),
            judge_algorithm: self
                .boot
                .profile_config
                .judge
                .judge_algorithm
                .beatoraja_name()
                .to_string(),
            bga: bga_mode_as_str(self.boot.profile_config.play.bga).to_string(),
            first_select: !self.select.left_first_select,
            bga_expanded: self.boot.profile_config.play.bga_expand
                == crate::config::profile_config::BgaExpandConfig::Full,
            judge_timing_offset_ms: mode_config
                .as_ref()
                .map(|config| {
                    (config.visual_offset_us / 1_000).clamp(i32::MIN as i64, i32::MAX as i64) as i32
                })
                .unwrap_or(i32::MIN),
            judge_timing_auto_adjust: self.boot.profile_config.judge.visual_offset_auto_adjust,
            lanecover_enabled: mode_config.as_ref().is_some_and(|config| {
                matches!(
                    config.lane_effect,
                    LaneEffectConfig::Sudden | LaneEffectConfig::HiddenSudden
                )
            }),
            lift_enabled: mode_config.as_ref().is_some_and(|config| config.lift_enabled),
            hidden_enabled: mode_config.as_ref().is_some_and(|config| {
                matches!(
                    config.lane_effect,
                    LaneEffectConfig::Hidden | LaneEffectConfig::HiddenSudden
                )
            }),
            hispeed_auto_adjust: mode_config
                .as_ref()
                .is_some_and(|config| config.hispeed_auto_adjust),
            master_volume: crate::config::play::volume_unit_to_f32(
                self.boot.profile_config.audio_mix.master_volume,
            ),
            key_volume: crate::config::play::volume_unit_to_f32(
                self.boot.profile_config.audio_mix.key_volume,
            ),
            bgm_volume: crate::config::play::volume_unit_to_f32(
                self.boot.profile_config.audio_mix.bgm_volume,
            ),
            current_folder,
            directory,
            current_folder_lamp_counts: current_folder_summary.map(|summary| summary.lamp_counts),
            current_folder_score_rank_counts: current_folder_summary
                .map(|summary| summary.score_rank_counts),
            key_hint: self.select.select_keys.key_hint().to_string(),
            option_hint: self.select.select_keys.option_hint().to_string(),
            exit_hold: self.select_exit_hold_snapshot(),
            overlay: OverlaySnapshot::default(),
            stage_background: self
                .select
                .select_assets
                .meta_image_loaded(SelectMetaImageSlot::Stage),
            stage_image_size: self.select.select_assets.meta_image_size(SelectMetaImageSlot::Stage),
            backbmp_image: self
                .select
                .select_assets
                .meta_image_loaded(SelectMetaImageSlot::Backbmp),
            backbmp_image_size: self
                .select
                .select_assets
                .meta_image_size(SelectMetaImageSlot::Backbmp),
            banner_image: self.select.select_assets.meta_image_loaded(SelectMetaImageSlot::Banner),
            banner_image_size: self
                .select
                .select_assets
                .meta_image_size(SelectMetaImageSlot::Banner),
            in_settings: in_settings_stack(&self.select.folder_stack),
            settings_editing: self.select.settings_edit.is_some()
                || self.select.key_config_edit.is_some(),
            search_word,
            search_word_alpha,
            search_caret_byte_index,
            search_input_active: self.select.search.is_active(),
            skin_cursor_hidden: self.skin_cursor_hidden(),
            mouse_position: self
                .renderer
                .select_skin_mouse_position(self.cursor_position_normalized()),
            ir: selected_course_ir.as_ref().map_or_else(
                || {
                    self.select.select_ir.snapshot_for_binding(
                        &self.boot.profile_config.ir,
                        self.selected_chart_ir_sha256(),
                        select_ir_scope_binding,
                    )
                },
                |target| {
                    self.select
                        .select_ir
                        .course_snapshot_for(&self.boot.profile_config.ir, Some(target))
                },
            ),
            rival,
            rival_selected,
            rival_name: active_rival_name.unwrap_or_default(),
            replay_slot_rule_indices: replay_slot_rule_indices(
                &self.boot.profile_config.replay.slot_rules,
            ),
            player_stats: self.select.player_stats.clone(),
            selected_score_date_sec: match selected {
                Some(SelectItem::Chart(row)) => {
                    row.best_score.as_ref().map_or(0, |score| score.played_at)
                }
                Some(SelectItem::Course(row)) => {
                    row.best_score.as_ref().map_or(0, |score| score.played_at)
                }
                _ => 0,
            },
            lr2_skin_settings: self.lr2_skin_settings_snapshot(),
            last_played_at: match selected {
                Some(SelectItem::Chart(row)) => row.last_played_at,
                Some(SelectItem::Course(row)) => {
                    row.best_score.as_ref().and_then(|score| score.last_played_at)
                }
                _ => None,
            },
        }
    }

    /// 選曲カーソルが曲行のときの chart SHA256。フォルダ / コース行は None。
    pub(super) fn selected_chart_sha256(&self) -> Option<[u8; 32]> {
        match self.select.select_items.get(self.select.selected_index)? {
            SelectItem::Chart(row) => row.score_sha256(),
            _ => None,
        }
    }

    pub(super) fn selected_chart_ir_sha256(&self) -> Option<[u8; 32]> {
        let SelectItem::Chart(row) = self.select.select_items.get(self.select.selected_index)?
        else {
            return None;
        };
        if let Some(provider) =
            crate::ir::provider_key::primary_provider_config(&self.boot.profile_config.ir)
        {
            let provenance =
                row.chart.as_ref().map(|chart| chart.kaleid.clone()).unwrap_or_default();
            if crate::ir::kaleid::select_ranking_block_reason(provider, &provenance).is_some() {
                return None;
            }
        }
        row.score_sha256()
    }

    pub(super) fn selected_course_ir_target(
        &self,
    ) -> Option<crate::screens::select_ir::SelectCourseIrTarget> {
        let SelectItem::Course(row) = self.select.select_items.get(self.select.selected_index)?
        else {
            return None;
        };
        if let Some(provider) =
            crate::ir::provider_key::primary_provider_config(&self.boot.profile_config.ir)
            && (crate::ir::bms_ir::is_bms_ir_config(provider)
                || crate::ir::rian_ir::is_rian_ir_config(provider))
        {
            let course = self.boot.library_db.course_by_id(row.course_id).ok()??;
            for entry in &course.definition.entries {
                let provenance = entry
                    .chart_id
                    .and_then(|id| self.boot.library_db.list_charts_by_ids(&[id]).ok())
                    .and_then(|mut rows| rows.pop())
                    .map(|chart| chart.kaleid)
                    .unwrap_or_default();
                if crate::ir::kaleid::select_ranking_block_reason(provider, &provenance).is_some() {
                    return None;
                }
            }
        }
        Some(crate::screens::select_ir::SelectCourseIrTarget {
            library_course_id: Some(row.course_id),
            local_course_score_id: None,
            course_hash: row.course_hash.clone()?,
            rian_course_hash_v1: row.rian_course_hash_v1.clone()?,
            bms_ir_course_key: row.bms_ir_course_key.clone(),
            double_option: row.ir_double_option(
                self.select.double_option,
                self.boot.profile_config.play.assist.auto_scratch,
            ),
            gauge: crate::screens::play_start::course_gauge_for(self.select.gauge_option)
                .as_str()
                .to_string(),
            ln_policy: row.ln_policy.as_str().to_string(),
            rule_mode: self.boot.profile_config.play.rule_mode,
        })
    }

    pub(super) fn configured_note_display_duration_ms(config: &PlayModeConfig) -> i32 {
        crate::config::play::duration_ms_from_green_number(config.target_green_number.max(1)) as i32
    }

    pub(super) fn ensure_visible_select_chart_distributions(&self, visible_limit: usize) {
        let mut visible_charts: Vec<&ChartListItem> = select_visible_item_indices(
            self.select.select_items.len(),
            self.select.selected_index,
            visible_limit,
        )
        .into_iter()
        .filter_map(|index| match self.select.select_items.get(index) {
            Some(SelectItem::Chart(row)) => row.chart.as_ref(),
            _ => None,
        })
        .collect();
        let selected_id = self
            .selected_chart_row()
            .and_then(|row| row.chart.as_ref())
            .map(|chart| chart.chart_id);
        visible_charts.sort_by_key(|chart| Some(chart.chart_id) != selected_id);
        self.select.select_distributions.borrow_mut().refresh(
            &self.boot.app_paths.library_db,
            &visible_charts,
            &mut self.select.select_distribution_cache.borrow_mut(),
        );
    }

    /// Returns the string to render in the skin's `STRING_SEARCHWORD` (ref=30)
    /// slot along with an alpha multiplier (0.0..=1.0). beatoraja's libgdx
    /// `TextField` uses `messageFontColor=GRAY` for placeholder; we approximate
    /// that by multiplying skin-resolved alpha by `< 1.0` for placeholder /
    /// feedback states.
    pub(super) fn display_search_word(&self) -> (String, f32, Option<usize>) {
        self.select.search.display_word(
            in_settings_stack(&self.select.folder_stack),
            Localizer::new(self.boot.profile_config.ui.locale()).text("select-search-placeholder"),
        )
    }
}

/// beatoraja's directory string for `ref=1000`: each open folder's name followed
/// by " > ", from the top level down. Empty at the top level.
pub(in crate::app) fn directory_string(names: impl IntoIterator<Item = String>) -> String {
    names.into_iter().map(|name| format!("{name} > ")).collect()
}

/// What names an open folder besides its path.
pub(in crate::app) struct FolderNameSources<'a> {
    pub(in crate::app) text: Localizer,
    pub(in crate::app) virtual_folders: Option<&'a VirtualFolderCatalog>,
    pub(in crate::app) table: &'a dyn Fn(&str) -> TableBreadcrumb,
}

pub(in crate::app) fn folder_directory(
    stack: &[String],
    titles: &[Option<String>],
    sources: &FolderNameSources<'_>,
) -> String {
    directory_string(stack.iter().enumerate().map(|(depth, path)| {
        select_folder_name(path, titles.get(depth).and_then(Option::as_deref), sources)
    }))
}

/// The name of an open folder as its bar shows it in the parent list. Names from
/// the library and the settings follow the current data and locale; a same-folder
/// view, a course's charts and a favorite song keep the title of the bar entered.
fn select_folder_name(path: &str, title: Option<&str>, sources: &FolderNameSources<'_>) -> String {
    let text = sources.text;
    let file_name = |path: &str| {
        std::path::Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(path)
            .to_string()
    };
    match path {
        _ if path == FAVORITE_ROOT_PATH => "FAVORITE".to_string(),
        _ if path == FAVORITE_CHART_PATH => "FAVORITE CHART".to_string(),
        _ if path == FAVORITE_SONG_PATH => "FAVORITE SONG".to_string(),
        _ if path == COURSE_ROOT_PATH => "COURSE".to_string(),
        _ if parse_favorite_song_detail_path(path).is_some() => {
            title.unwrap_or("FAVORITE SONG").to_string()
        }
        _ if parse_course_contents_path(path).is_some() => title.unwrap_or("COURSE").to_string(),
        _ if let Some(query) = parse_search_query(path) => search_folder_name(query, text),
        _ if path.starts_with(VIRTUAL_FOLDER_PATH_PREFIX) => sources
            .virtual_folders
            .and_then(|catalog| catalog.folder_name(path))
            .unwrap_or_default(),
        _ if let Some(folder) = parse_same_folder_path(path) => {
            title.map_or_else(|| file_name(folder), str::to_owned)
        }
        _ if path.starts_with(TABLE_ROOT_PATH) => match parse_table_path(path) {
            Some(TablePath::Root) | None => text.text("select-difficulty-tables"),
            Some(TablePath::Table { source_url }) => (sources.table)(source_url).name,
            Some(TablePath::Level { source_url, level }) => {
                format!("{}{level}", (sources.table)(source_url).symbol)
            }
        },
        _ if path.starts_with(CONFIG_ROOT_PATH) => {
            settings_folder_name_for_locale(path, text.locale())
        }
        _ => title.map_or_else(|| file_name(path), str::to_owned),
    }
}
