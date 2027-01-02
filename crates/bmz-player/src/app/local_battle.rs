use super::*;
use crate::screens::result_model::BattleBest;
use crate::storage::score_db::ScoreDatabase;
use bmz_core::key_mode::InputKeyMode;

// score_best aggregates lamp, EX and BP independently of the representative replay.
pub(super) fn battle_best(db: &ScoreDatabase, key: ScoreKey) -> Option<BattleBest> {
    let s = db.best_scores_for_charts(&[key]).ok()?.pop()?;
    Some(BattleBest {
        clear: bmz_core::clear::ClearType::from_label(&s.clear_type),
        ex_score: s.numeric_score_available.then_some(s.ex_score),
        bp: s.numeric_score_available.then_some(s.bp),
    })
}

#[derive(Default)]
pub(super) struct Player2Controls {
    pub(super) holds: (bool, bool, bool),
    pub(super) exit_since: Option<Instant>,
    pub(super) last_start: Option<Instant>,
    pub(super) lane_target: PlayLaneTarget,
    pub(super) analog_buffer: i32,
    pub(super) analog_at: Option<Instant>,
}

impl Player2Controls {
    pub(super) fn changing(&self) -> bool {
        self.holds.0 || self.holds.1
    }

    pub(super) fn update(&mut self, holds: (bool, bool, bool), now: Instant) -> bool {
        if (self.holds.0, self.holds.1) != (holds.0, holds.1) {
            self.analog_buffer = 0;
            self.analog_at = None;
        }
        update_play_exit_hold_started_at(&mut self.exit_since, holds.0, holds.1, now);
        std::mem::replace(&mut self.holds, holds) != holds
    }
}

impl WinitApp {
    pub(super) fn input_is_player2(&self, input: &ResolvedInput) -> bool {
        self.play
            .play_option_input
            .as_ref()
            .is_some_and(|play| input.source().is_some_and(|s| play.player2(s.device, &s.control)))
    }

    pub(super) fn modifier_holds(&self, input: &ResolvedInput) -> (bool, bool) {
        if self.input_is_player2(input) {
            let (e1, e2, _) = self.play.player2_controls.holds;
            (e1, e2)
        } else {
            (self.play.play_e1_held, self.play.play_e2_held)
        }
    }

    pub(super) fn apply_lane_action_from_input(
        &mut self,
        input: &ResolvedInput,
        action: PlayLaneAction,
    ) -> bool {
        if self.input_is_player2(input) {
            self.apply_player2_lane_action(action)
        } else {
            self.apply_play_lane_action(action)
        }
    }

    pub(super) fn double_press_from_input(&mut self, input: &ResolvedInput) -> bool {
        if !self.input_is_player2(input) {
            return self.handle_play_start_double_press();
        }
        let enabled = if let Some(active) = &self.play.active_play {
            active.running.session.local_player.as_deref().is_some_and(|p| p.lanecover_enabled)
        } else {
            self.play
                .pending_play_start
                .as_ref()
                .and_then(|pending| pending.local_lane.as_ref())
                .is_some_and(|p| p.lane.sudden_enabled)
        };
        if !enabled {
            self.play.player2_controls.last_start = None;
            return false;
        }
        register_play_start_double_press(&mut self.play.player2_controls.last_start, Instant::now())
            && self.apply_player2_lane_action(PlayLaneAction::ToggleLaneCoverVisibility)
    }

    pub(super) fn apply_player2_lane_action(&mut self, action: PlayLaneAction) -> bool {
        let Some(active) = &mut self.play.active_play else {
            let Some(pending) = self.play.pending_play_start.as_mut() else { return false };
            let Some(second) = pending.local_lane.as_mut() else { return false };
            let Some(snapshot) = &mut self.play.last_play_snapshot else { return false };
            if !apply_pending_play_lane_action_to_state(
                &mut second.lane,
                action,
                second.profile.mode_adjustments(pending.key_modes.input()),
                pending.start_bpm,
                false,
            ) {
                return false;
            }
            second.actions.push(action);
            second.lane.apply_to_player2(snapshot);
            return true;
        };
        let Some(other) = active.running.session.local_player.as_deref() else { return false };
        let steps = self.local_battle.player.adjustments(other.key_modes().input());
        let target = &mut self.play.player2_controls.lane_target;
        if action == PlayLaneAction::ToggleHispeedMode && other.lift_enabled && other.hidden_enabled
        {
            *target = target.toggled_lift_hidden();
            return true;
        }
        let mut lane = *target;
        if !active.running.gameplay.edit(move |session| {
            if let Some(player) = &mut session.opponent.local {
                let applied = apply_play_lane_action_to_session(
                    &mut player.session,
                    &mut lane,
                    action,
                    false,
                    steps,
                );
                player.lane_edited |= applied
                    && action.changes_settings(
                        player.session.lift_enabled,
                        player.session.hidden_enabled,
                    );
            }
        }) {
            return false;
        }
        update_pre_ready_play_snapshot_options_for_runtime(
            &mut self.play.last_play_snapshot,
            &active.running.gameplay,
            &active.running.applied_arrange,
        );
        true
    }

    pub(super) fn commit_player2_lane(&mut self) {
        let player = &mut self.local_battle.player;
        let (mode, hispeed, lane) = if let Some(active) = &self.play.active_play {
            let Some(other) = active.running.session.local_player.as_deref() else { return };
            let mode = other.key_modes().input();
            if other.input_offset_auto_adjust.is_some() {
                player.mode_mut(mode).visual_offset_us = other.offsets.visual_offset_us;
            }
            // Starting a song may calculate a different effective HS. Do not
            // persist that as a user edit when the player did not touch it.
            if !active.running.session.local_lane_edited {
                return;
            }
            (mode, other.display_hispeed, active_lane_state_for_observation(other))
        } else if let Some(pending) = &self.play.pending_play_start {
            let Some(second) = pending.local_lane.as_ref() else { return };
            if !second.settings_edited() {
                return;
            }
            (pending.key_modes.input(), second.lane.display_hispeed(), second.lane.into())
        } else {
            return;
        };
        let host = &self.boot.profile_config;
        let mut projected = player.play_profile_for_source(host, host.active_source_mode, mode);
        // Floating HS is derived from BPM and cover. Keep the configured
        // Classic value for the next song when only the green number changed.
        let classic = (lane.hispeed_mode != HispeedMode::Floating).then_some(hispeed);
        apply_lane_state_to_profile(&mut projected, classic, Some(lane));
        *player.mode_mut(mode) = projected.play_mode_config(mode);
    }

    pub(super) fn reset_local_battle_player(&mut self) {
        *self.local_battle = crate::local_battle::LocalBattleState::new(
            &self.boot.app_paths,
            &self.boot.profile_config,
        );
        if self.local_battle.unavailable {
            let text = Localizer::new(self.boot.profile_config.ui.locale());
            self.show_left_overlay_toast(text.text("toast-local-battle-guest"));
        }
    }

    pub(super) fn join_local_battle_player(&mut self) {
        self.reset_local_battle_player();
        // The option panel can be ahead of the saved profile. Joining via
        // the mode switch and choosing GUEST from settings must agree.
        if self.local_battle.player.profile_id.is_none() {
            // Result can still be using the CLI settings for this attempt.
            // Only bring across selections the user could keep on return.
            let temporary = |key: &str| {
                self.boot
                    .profile_config
                    .cli_play
                    .as_ref()
                    .is_some_and(|cli| cli.0.values.contains_key(key))
            };
            let source = self.boot.profile_config.active_source_mode;
            let guest = &mut self.local_battle.player;
            if !temporary("gauge") {
                guest.gauge = self.select.gauge_option;
            }
            if let Some(shift) = guest.shift_mut(source) {
                if !temporary("gas") {
                    shift.gauge_auto_shift = self.select.gauge_auto_shift_option;
                }
                if !temporary("gas-bottom") {
                    shift.bottom_shiftable_gauge = self.select.bottom_shiftable_gauge_option;
                }
            }
            if !temporary("arrange") {
                guest.random = random_config_from_arrange(self.select.arrange_option);
            }
        }
    }

    pub(super) fn local_battle_selected(&self) -> bool {
        self.select.session_mode == SessionMode::LocalBattle && !self.select.ir_battle.active
    }

    pub(super) fn battle_bests(
        &self,
        key: ScoreKey,
        participant: Option<(&str, i64)>,
    ) -> [BattleBest; 2] {
        let other = participant.and_then(|(id, created)| {
            let paths = &self.boot.app_paths;
            let player =
                crate::local_battle::load_player(paths, &self.boot.profile_config.id, id).ok()?;
            if player.participant()? != (id, created) {
                return None;
            }
            let path = crate::paths::resolve_profile_paths(paths, id).ok()?.score_db;
            battle_best(&crate::screens::select_ir::open_rival_database(&path).ok()?, key)
        });
        [battle_best(&self.boot.score_db, key), other].map(Option::unwrap_or_default)
    }

    pub(super) fn selected_player2_snapshot(&self) -> bmz_render::snapshot::LocalBattleSnapshot {
        let profile = &self.boot.profile_config;
        let mut snapshot = self.local_battle.player.snapshot_for_source(
            self.selected_source_key_mode().unwrap_or(profile.active_source_mode),
            self.selected_play_config_key_mode().unwrap_or_default(),
            profile.play.assist.auto_scratch,
        );
        if let Some(row) = self.selected_chart_row()
            && let Some(key) = row.score_key(profile.play.ln_mode_policy, profile.score_modes())
        {
            snapshot.bests[0] = row
                .best_score
                .as_ref()
                .filter(|s| {
                    s.numeric_score_available
                        && s.chart_sha256 == key.chart_sha256
                        && s.rule_mode == key.rule_mode
                        && s.ln_policy == key.ln_policy
                        && s.double_option == key.double_option
                })
                .map(|s| s.ex_score);
            snapshot.bests[1] = self
                .local_battle
                .player
                .participant()
                .and_then(|p| self.select.select_ir.battle_best(p, key));
        }
        snapshot
    }

    /// JSON/Lua actions and physical controls edit the same in-memory preferences.
    /// Positive LR2 buttons keep their original, shorter option lists.
    pub(super) fn change_player2_option(&mut self, event: i32, direction: i32) -> bool {
        if !self.local_battle_selected() || direction == 0 {
            return false;
        }
        let mode = self.selected_play_config_key_mode();
        let source = self.selected_source_key_mode();
        let player = &mut self.local_battle.player;
        let before = player.clone();
        match event {
            -10022 | 43 => {
                let current = arrange_option_from_profile(player.random);
                let next = if event == 43 {
                    cycle_lr2_value(LR2_ARRANGES, current, direction)
                } else {
                    cycle_arrange_option_with_direction(current, direction)
                };
                player.random = random_config_from_arrange(next);
            }
            41 => player.gauge = cycle_lr2_value(LR2_GAUGES, player.gauge, direction),
            -10030 => player.gauge = cycle_gauge_option_with_direction(player.gauge, direction),
            -10033 | 45 => player.auto_scratch = !player.auto_scratch,
            -10031 | -10043 => {
                let Some(shift) = source.and_then(|source| player.shift_mut(source)) else {
                    return false;
                };
                if event == -10031 {
                    shift.gauge_auto_shift = cycle_gauge_auto_shift_option_with_direction(
                        shift.gauge_auto_shift,
                        direction,
                    );
                } else {
                    shift.bottom_shiftable_gauge = cycle_bottom_shiftable_gauge_with_direction(
                        shift.bottom_shiftable_gauge,
                        direction,
                    );
                }
            }
            _ => {
                let Some(mode @ (InputKeyMode::K5 | InputKeyMode::K7)) = mode else { return false };
                let classic = player.adjustments(mode).classic_hispeed_step;
                let lane = player.mode_mut(mode);
                match event {
                    -10039 => {
                        let Some(judge) = lane.judge.as_mut() else { return false };
                        judge.visual_offset_auto_adjust = !judge.visual_offset_auto_adjust;
                    }
                    -10032 => {
                        lane.hs_fix = hs_fix_config_from_option(cycle_hs_fix_option_with_direction(
                            lane.hs_fix.into(),
                            direction,
                        ))
                    }
                    -10034 | 51 => {
                        lane.lane_effect =
                            cycle_lr2_value(LR2_LANE_EFFECTS, lane.lane_effect, direction)
                    }
                    -10035 => {
                        crate::config::settings_registry::adjust_offset_ms(
                            &mut lane.visual_offset_us,
                            direction,
                        );
                    }
                    -10036 | 58 => {
                        let change =
                            if direction > 0 { HispeedChange::Up } else { HispeedChange::Down };
                        let is_floating = match lane.floating_policy {
                            FloatingPolicyConfig::Locked => true,
                            FloatingPolicyConfig::Toggle => lane.hs_fix != HsFixConfig::Off,
                            FloatingPolicyConfig::Disabled => false,
                        };
                        if is_floating {
                            // Floating HS is derived from the green number on song load.
                            lane.target_green_number = adjusted_green_number(
                                lane.target_green_number,
                                -direction.signum(),
                            );
                        } else if lane.base_hispeed == BaseHispeedConfig::Normal {
                            lane.normal_hispeed_level =
                                adjusted_normal_hispeed_level(lane.normal_hispeed_level, change);
                        } else {
                            lane.hispeed = adjusted_hispeed(lane.hispeed, change, classic);
                        }
                    }
                    -10037 if lane.floating_policy != FloatingPolicyConfig::Disabled => {
                        lane.target_green_number =
                            adjusted_green_number(lane.target_green_number, direction)
                    }
                    -10038 => lane.constant_enabled = !lane.constant_enabled,
                    -10040 => lane.lane_effect = toggled_select_sudden(lane.lane_effect),
                    -10041 => lane.lift_enabled = !lane.lift_enabled,
                    -10042 => lane.lane_effect = toggled_select_hidden(lane.lane_effect),
                    -10044 => {
                        lane.sudden =
                            lane.sudden.saturating_add_signed(direction).min(
                                crate::config::play::lane_unit_max_for_other(
                                    if lane.lift_enabled { lane.lift } else { 0 },
                                ),
                            )
                    }
                    -10045 => {
                        lane.lift = lane.lift.saturating_add_signed(direction).min(
                            crate::config::play::lane_unit_max_for_other(
                                if lane.lane_effect.sudden_enabled() { lane.sudden } else { 0 },
                            ),
                        )
                    }
                    -10046 => lane.hidden = lane.hidden.saturating_add_signed(direction).min(1000),
                    _ => return false,
                }
            }
        }
        if *player == before {
            return false;
        }
        self.invalidate_play_preload();
        true
    }

    pub(super) fn save_local_battle_player(&self) {
        if let Some(save) = self.local_battle.save_request(&self.boot.app_paths) {
            self.jobs.config_saver.queue_player2(save, self.event_proxy.clone());
        }
    }

    pub(super) fn show_local_battle_unavailable(&mut self) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        self.show_left_overlay_toast(text.text("toast-local-battle-unavailable"));
    }

    pub(super) fn apply_local_battle_options(&self, options: &mut PlayStartOptions) {
        let player = self.local_battle.player_for_start(&self.boot.profile_config);
        options.key_mode_conversion = KeyModeConversionConfig::Off;
        options.double_option = DoubleOption::Off;
        options.arrange_2p = arrange_option_from_profile(player.random);
        options.s_random_scheme_2p =
            Some(crate::screens::play_session::SRandomScheme::from_correction(
                player.s_random_correction,
            ));
        options.local_battle = Some(Box::new(player));
        options.score_save_disabled = true;
        options.target = TargetOption::None;
    }
}
