use super::*;
use crate::config::profile_config::RivalSourceConfig;
use crate::screens::play_start::{BattleTarget, BattleTargetPlayback, SeedScheme};
use crate::storage::score_db::ScoreKey;
use bmz_core::key_mode::SourceKeyMode;

use sha2::{Digest, Sha256};
use std::sync::mpsc::TryRecvError;

const IR_BATTLE_HOLD_DURATION: Duration = Duration::from_millis(120);
const IR_BATTLE_REPLAY_MAX_EVENTS: usize = 2_000_000;

#[derive(Default)]
pub(super) struct SelectIrBattleRuntime {
    pub(super) active: bool,
    pub(super) pinned: bool,
    pub(super) cursor: usize,
    pub(super) source_chart_id: Option<i64>,
    pub(super) source_sha256: Option<[u8; 32]>,
    // Pending holds and temporary lists belong to one physical input source.
    // A pinned (Tab) list has no hold owner; resync must never synthesize gestures.
    pub(super) hold_started_at: Option<Instant>,
    pub(super) hold_control: Option<InputSource>,
    pub(super) hold_short_action: Option<SelectAction>,
    pub(super) generation: u64,
    pub(super) loading: bool,
    pub(super) pending: Option<Receiver<SelectIrBattleResult>>,
    pub(super) preview: super::select_ir_battle_preview::SelectBattlePreviewRuntime,
    mybest_ghost: Option<(ScoreKey, BattleTarget)>,
}

pub(super) struct SelectIrBattleResult {
    generation: u64,
    chart_id: i64,
    target: std::result::Result<crate::screens::play_start::BattleTarget, String>,
}

#[derive(Debug, Clone)]
pub(in crate::app) enum SelectBattleChoice {
    Off,
    MyBest { available: bool },
    Replay { slot: u8, available: bool },
    Rival { name: String, available: bool },
    Ranking(Box<crate::screens::select_ir::SelectIrBattleEntry>),
}

impl WinitApp {
    fn mybest_ghost_key(&self) -> Option<(ScoreKey, u32)> {
        let best = self.selected_chart_row()?.best_score.as_ref()?;
        if !best.replay_path.is_empty()
            || Some(best.chart_sha256) != self.select.ir_battle.source_sha256
        {
            return None;
        }
        let key = ScoreKey::with_options(
            best.chart_sha256,
            best.ln_policy,
            best.double_option,
            best.rule_mode,
        );
        Some((key, best.ex_score))
    }

    pub(super) fn selected_mybest_ghost(&self) -> Option<&BattleTarget> {
        let (key, target) = self.select.ir_battle.mybest_ghost.as_ref()?;
        (self.mybest_ghost_key()? == (*key, target.ex_score)).then_some(target)
    }

    fn load_mybest_battle_ghost(&self) -> Option<(ScoreKey, BattleTarget)> {
        let (key, ex_score) = self.mybest_ghost_key()?;
        let record = self
            .boot
            .score_db
            .best_battle_ghost(key)
            .map_err(|error| {
                tracing::warn!(%error, "could not read MYBEST ghost");
            })
            .ok()??;
        if record.ex_score != ex_score {
            return None;
        }
        Some((key, mybest_ghost_target(record)?))
    }

    pub(super) fn selected_ir_battle_entries(
        &self,
    ) -> &[crate::screens::select_ir::SelectIrBattleEntry] {
        let source = self.select.ir_battle.source_sha256;
        let selected = self.selected_ranking_sha256().filter(|sha256| Some(*sha256) == source);
        self.select.select_ir.battle_entries_for(selected)
    }

    pub(super) fn select_battle_choices(&self) -> Vec<SelectBattleChoice> {
        let row = self.selected_chart_row();
        let best_available = row.and_then(|row| row.best_score.as_ref()).is_some_and(|score| {
            !score.replay_path.is_empty() || self.selected_mybest_ghost().is_some()
        });
        let slots = self.display_replay_slots();
        let rival_name = self
            .boot
            .profile_config
            .rival
            .entries
            .iter()
            .find(|entry| entry.id == self.boot.profile_config.rival.active_rival)
            .filter(|entry| matches!(entry.source, RivalSourceConfig::Ir))
            .map(|entry| entry.display_name.clone())
            .filter(|name| !name.is_empty());
        let mut choices =
            vec![SelectBattleChoice::Off, SelectBattleChoice::MyBest { available: best_available }];
        choices.extend(
            (0..4).map(|slot| SelectBattleChoice::Replay { slot, available: slots[slot as usize] }),
        );
        choices.push(SelectBattleChoice::Rival {
            name: rival_name.clone().unwrap_or_else(|| "--".to_string()),
            available: rival_name.is_some(),
        });
        choices.extend(
            self.selected_ir_battle_entries()
                .iter()
                .cloned()
                .map(Box::new)
                .map(SelectBattleChoice::Ranking),
        );
        choices
    }

    pub(super) fn select_ir_battle_source(&self) -> Option<(i64, [u8; 32], SourceKeyMode)> {
        let row = self.selected_chart_row()?;
        let chart = row.chart.as_ref()?;
        Some((
            chart.chart_id,
            row.score_sha256()?,
            chart.mode_for_rule(self.boot.profile_config.play.rule_mode)?,
        ))
    }

    fn select_ir_battle_is_available(&self) -> bool {
        self.ui.focused
            && matches!(self.view_state(), AppViewState::Select)
            && !self.viewer_waiting
            && self.jobs.profile_change.is_none()
            && !self.ui.egui.as_ref().is_some_and(|ui| ui.blocks_game_input(false))
            && self.select.key_config_edit.is_none()
            && self.select_ir_battle_list_is_available()
    }

    fn select_ir_battle_list_is_available(&self) -> bool {
        if self.select.select_option_panel != 0
            || self.select.search.is_active()
            || self.select.course_builder.is_some()
            || in_settings_stack(&self.select.folder_stack)
        {
            return false;
        }
        let Some((_, _, _)) = self.select_ir_battle_source() else {
            return false;
        };
        true
    }

    /// KEY4 (9K: KEY8) press is deferred on an eligible chart row.
    /// A short press retains the key's normal action; a 120 ms hold temporarily swaps
    /// the song list for the ranking, matching LR2's interaction.
    pub(super) fn begin_select_ir_battle_hold(
        &mut self,
        control: InputSource,
        short_action: Option<SelectAction>,
    ) -> bool {
        if self.arena_blocks_ordinary_play() {
            return false;
        }
        if !self.select_ir_battle_is_available() {
            return false;
        }
        if self.select.ir_battle.active || self.select.ir_battle.hold_control.is_some() {
            return true;
        }
        let Some((chart_id, sha256, _)) = self.select_ir_battle_source() else {
            return false;
        };
        self.select.ir_battle.source_chart_id = Some(chart_id);
        self.select.ir_battle.source_sha256 = Some(sha256);
        self.select.ir_battle.hold_started_at = Some(Instant::now());
        self.select.ir_battle.hold_control = Some(control);
        self.select.ir_battle.hold_short_action = short_action;
        true
    }

    pub(super) fn finish_select_ir_battle_hold(&mut self, control: &InputSource) -> bool {
        if self.select.ir_battle.hold_control.as_ref() != Some(control) {
            return false;
        }
        // Match the recorded source before consulting the current bindings. A rebind
        // invalidates the gesture; it must not turn its release into a short press.
        if !self.select_ir_battle_hold_context_is_valid() {
            self.cancel_select_ir_battle_hold();
            return true;
        }
        let held_long_enough = self
            .select
            .ir_battle
            .hold_started_at
            .is_some_and(|started| started.elapsed() >= IR_BATTLE_HOLD_DURATION);
        self.select.ir_battle.hold_started_at = None;
        self.select.ir_battle.hold_control = None;
        let short_action = self.select.ir_battle.hold_short_action.take();
        if self.select.ir_battle.active || held_long_enough {
            if !self.select.ir_battle.pinned {
                self.close_select_ir_battle();
            }
        } else {
            if let Some(action) = short_action {
                self.apply_select_action(action, None);
            }
        }
        true
    }

    /// Runs before panel/modal routing and before pressed-state repair. Only an
    /// accepted real release may execute the deferred short action.
    pub(super) fn release_select_ir_battle_hold(
        &mut self,
        input: &ResolvedInput,
        event: Option<DeviceInputEvent>,
    ) -> bool {
        if input.pressed()
            || input.source() != self.select.ir_battle.hold_control.as_ref()
            || self.select.ir_battle.hold_control.is_none()
        {
            return false;
        }
        if event.is_none_or(|event| self.filter_app_input_bounce(event).is_some()) {
            self.finish_select_ir_battle_hold(input.source().unwrap())
        } else {
            self.cancel_select_ir_battle_hold();
            true
        }
    }

    pub(super) fn cancel_select_ir_battle_hold(&mut self) {
        if self.select.ir_battle.hold_control.is_none() {
            return;
        }
        if self.select.ir_battle.pinned {
            self.select.ir_battle.hold_started_at = None;
            self.select.ir_battle.hold_control = None;
            self.select.ir_battle.hold_short_action = None;
        } else {
            self.close_select_ir_battle_with_sound(self.select.ir_battle.active);
        }
    }

    fn select_ir_battle_source_matches(&self) -> bool {
        self.select_ir_battle_source().is_some_and(|(chart_id, sha256, _)| {
            self.select.ir_battle.source_chart_id == Some(chart_id)
                && self.select.ir_battle.source_sha256 == Some(sha256)
        })
    }

    fn select_ir_battle_hold_context_is_valid(&self) -> bool {
        self.select_ir_battle_is_available()
            && self.select.ir_battle.hold_control.as_ref().is_some_and(|source| {
                self.resolve_scene_source(source.device, &source.control).is_ir_battle_hold()
            })
            && self.select_ir_battle_source_matches()
    }

    /// Repair only: never start a hold, execute a short action, or pin a list.
    pub(super) fn reconcile_select_ir_battle_hold(&mut self) {
        // Keep the existing lifetime of pinned lists. A blocking UI cancels an
        // input-owned gesture, but does not itself close a Tab-pinned list.
        if !self.ui.focused
            || !matches!(self.view_state(), AppViewState::Select)
            || !self.select_ir_battle_list_is_available()
            || (self.select.ir_battle.active && !self.select_ir_battle_source_matches())
        {
            if self.select.ir_battle.active
                || self.select.ir_battle.hold_started_at.is_some()
                || self.select.ir_battle.pending.is_some()
            {
                self.close_select_ir_battle_with_sound(self.select.ir_battle.active);
            }
            return;
        }
        if let Some(source) = &self.select.ir_battle.hold_control
            && (!self.input.source_held(source.device, &source.control)
                || !self.select_ir_battle_hold_context_is_valid())
        {
            self.cancel_select_ir_battle_hold();
        }
    }

    pub(super) fn advance_select_ir_battle_hold(&mut self) {
        self.reconcile_select_ir_battle_hold();
        if self.select.ir_battle.active {
            return;
        }
        if self
            .select
            .ir_battle
            .hold_started_at
            .is_some_and(|started| started.elapsed() >= IR_BATTLE_HOLD_DURATION)
        {
            self.select.ir_battle.active = true;
            self.select.ir_battle.cursor = 0;
            self.select.ir_battle.mybest_ghost = self.load_mybest_battle_ghost();
            self.restart_select_bar_timer_without_scroll(Instant::now());
            self.play_system_sound(crate::system_sound::SoundType::FolderOpen);
        }
    }

    pub(super) fn toggle_select_ir_battle(&mut self) -> bool {
        if self.select.ir_battle.active {
            self.close_select_ir_battle();
            return true;
        }
        self.open_select_ir_battle()
    }

    pub(super) fn open_select_ir_battle(&mut self) -> bool {
        if self.arena_refuses_ordinary_play() {
            return true;
        }
        if !self.select_ir_battle_is_available() {
            let text = Localizer::new(self.boot.profile_config.ui.locale());
            self.show_left_overlay_toast(text.text("toast-ir-battle-unavailable"));
            return true;
        }
        let Some((chart_id, sha256, _)) = self.select_ir_battle_source() else {
            return true;
        };
        self.cancel_select_ir_battle_hold();
        self.select.ir_battle.source_chart_id = Some(chart_id);
        self.select.ir_battle.source_sha256 = Some(sha256);
        self.select.ir_battle.cursor = 0;
        self.select.ir_battle.active = true;
        self.select.ir_battle.pinned = true;
        self.select.ir_battle.mybest_ghost = self.load_mybest_battle_ghost();
        self.restart_select_bar_timer_without_scroll(Instant::now());
        self.play_system_sound(crate::system_sound::SoundType::FolderOpen);
        true
    }

    pub(super) fn close_select_ir_battle(&mut self) -> bool {
        self.close_select_ir_battle_with_sound(true)
    }

    fn close_select_ir_battle_for_start(&mut self) -> bool {
        self.close_select_ir_battle_with_sound(false)
    }

    fn close_select_ir_battle_with_sound(&mut self, play_close_sound: bool) -> bool {
        let was_open =
            self.select.ir_battle.active || self.select.ir_battle.hold_started_at.is_some();
        self.select.ir_battle.active = false;
        self.select.ir_battle.pinned = false;
        self.select.ir_battle.cursor = 0;
        self.select.ir_battle.source_chart_id = None;
        self.select.ir_battle.source_sha256 = None;
        self.select.ir_battle.hold_started_at = None;
        self.select.ir_battle.hold_control = None;
        self.select.ir_battle.hold_short_action = None;
        self.select.ir_battle.loading = false;
        self.select.ir_battle.pending = None;
        self.select.ir_battle.preview = Default::default();
        self.select.ir_battle.mybest_ghost = None;
        self.select.ir_battle.generation = self.select.ir_battle.generation.wrapping_add(1);
        if was_open {
            self.restart_select_bar_timer_without_scroll(Instant::now());
            if let Some(sound_type) = select_ir_battle_close_sound(was_open, play_close_sound) {
                self.play_system_sound(sound_type);
            }
        }
        was_open
    }

    pub(super) fn move_select_ir_battle(
        &mut self,
        select_move: SelectMove,
        rows: i32,
        duration: Duration,
    ) {
        if self.select.ir_battle.loading {
            return;
        }
        let len = self.select_battle_choices().len();
        if len == 0 {
            self.close_select_ir_battle();
            return;
        }
        let previous = self.select.ir_battle.cursor;
        self.select.ir_battle.cursor = if rows == 0 {
            moved_select_index(previous, len, select_move)
        } else {
            (previous as i64 + i64::from(rows)).rem_euclid(len as i64) as usize
        };
        if previous != self.select.ir_battle.cursor || (rows != 0 && len > 1) {
            self.restart_select_bar_timer_with_scroll(rows, duration);
            self.play_system_sound(crate::system_sound::SoundType::Scratch);
        } else if rows == 0 {
            self.restart_select_bar_timer_without_scroll(Instant::now());
        }
    }

    pub(super) fn start_selected_battle(&mut self) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        if self.select.ir_battle.loading {
            return;
        }
        if !self.select_ir_battle_source_matches() {
            self.close_select_ir_battle();
            return;
        }
        let Some(chart_id) = self.select.ir_battle.source_chart_id else {
            return;
        };
        let Some(choice) = self.select_battle_choices().get(self.select.ir_battle.cursor).cloned()
        else {
            return;
        };
        if self.select.session_mode == SessionMode::LocalBattle
            && !matches!(choice, SelectBattleChoice::Off)
        {
            self.show_local_battle_unavailable();
            return;
        }
        match choice {
            SelectBattleChoice::Off => {
                let mut options = self.play_start_options();
                options.battle_target = None;
                if self.prepare_session_mode_or_show_error(chart_id, &mut options) {
                    self.close_select_ir_battle_for_start();
                    self.begin_decide_for_chart(chart_id, options);
                }
            }
            SelectBattleChoice::MyBest { available } => {
                if !available {
                    self.show_ir_battle_error("MYBEST has no replay or usable ghost");
                    return;
                }
                let Some(best) = self.selected_chart_row().and_then(|row| row.best_score.clone())
                else {
                    self.show_ir_battle_error("MYBEST is not available");
                    return;
                };
                if best.replay_path.is_empty() {
                    if let Some(target) = self.selected_mybest_ghost().cloned() {
                        self.launch_battle_target(chart_id, target);
                    }
                    return;
                }
                let path = self.boot.profile_paths.root_dir.join(&best.replay_path);
                self.start_local_battle_target(
                    chart_id,
                    &path,
                    "MYBEST".to_string(),
                    best.ex_score,
                    gauge_type_from_ir(&best.gauge_type),
                );
            }
            SelectBattleChoice::Replay { slot, .. } => {
                // The displayed slots can still be loading. Check the chosen slot directly.
                self.start_replay_slot_battle(chart_id, slot);
            }
            SelectBattleChoice::Rival { available, .. } => {
                if !available || !self.start_active_rival_battle(chart_id) {
                    self.show_ir_battle_error("RIVAL score is not available for this chart");
                }
            }
            SelectBattleChoice::Ranking(entry) => self.start_ir_ranking_battle(chart_id, *entry),
        }
    }

    fn start_ir_ranking_battle(
        &mut self,
        chart_id: i64,
        entry: crate::screens::select_ir::SelectIrBattleEntry,
    ) {
        let Some(sha256) = self.select.ir_battle.source_sha256 else {
            return;
        };
        let chart_hash = crate::storage::common::hash_to_hex(&sha256);
        if crate::ir::folder_privacy::check_chart(
            &self.boot.profile_paths.root_dir,
            None,
            Some(&chart_hash),
            None,
        )
        .is_err()
        {
            self.show_ir_folder_disabled();
            return;
        }
        let Some((selected_id, selected_hash, key_mode)) = self.select_ir_battle_source() else {
            return;
        };
        if selected_id != chart_id || selected_hash != sha256 {
            return;
        }
        let is_bms_ir =
            crate::ir::provider_key::primary_provider_config(&self.boot.profile_config.ir)
                .is_some_and(crate::ir::bms_ir::is_bms_ir_config);
        let has_score_id = entry.score_id.as_deref().is_some_and(|value| !value.is_empty());
        match ir_ranking_battle_route(
            is_bms_ir,
            has_score_id,
            entry.ghost_available,
            entry.seed_for(key_mode).is_some(),
        ) {
            IrRankingBattleRoute::Replay | IrRankingBattleRoute::Ghost => {}
            IrRankingBattleRoute::Seed => {
                let provider =
                    crate::ir::provider_key::primary_provider_config(&self.boot.profile_config.ir)
                        .and_then(crate::ir::provider_key::configured_provider_key)
                        .unwrap_or("rianIR")
                        .to_string();
                let target = seed_battle_target(provider, entry, key_mode);
                self.launch_battle_target(chart_id, target);
                return;
            }
            IrRankingBattleRoute::Missing => {
                self.show_ir_battle_error(if is_bms_ir {
                    "ranking entry has neither a usable ghost nor arrangement seed"
                } else {
                    "ranking entry has neither replay nor arrangement seed"
                });
                return;
            }
        }
        let Some(score_id) = entry.score_id.clone().filter(|value| !value.is_empty()) else {
            self.show_ir_battle_error("ranking entry has neither replay nor arrangement seed");
            return;
        };
        let Some(provider) =
            crate::ir::provider_key::primary_provider_config(&self.boot.profile_config.ir).cloned()
        else {
            self.show_ir_battle_error("primary IR provider is not configured");
            return;
        };
        let Some(provider_key) =
            crate::ir::provider_key::configured_provider_key(&provider).map(str::to_string)
        else {
            self.show_ir_battle_error("primary IR provider key is missing");
            return;
        };
        let ln_policy = self
            .selected_chart_row()
            .map(|row| {
                crate::ln_policy::score_ln_policy(
                    self.boot.profile_config.play.ln_mode_policy,
                    row.chart.as_ref().map(|chart| chart.ln_profile).unwrap_or_default(),
                )
            })
            .unwrap_or(crate::ln_policy::LnScorePolicy::ForceLn);
        let replay_dir = self.boot.profile_paths.replay_dir.clone();
        let profile_root = self.boot.profile_paths.root_dir.clone();
        let battle_query = if is_bms_ir {
            let Some(query) = self.select.select_ir.bms_ir_battle_query(
                &self.boot.profile_config.ir,
                &profile_root,
                sha256,
            ) else {
                self.show_ir_battle_error("BMS-IR ranking changed");
                return;
            };
            Some(query)
        } else {
            None
        };
        let generation = self.select.ir_battle.generation.wrapping_add(1);
        self.select.ir_battle.generation = generation;
        let (sender, receiver) = mpsc::channel();
        self.select.ir_battle.pending = Some(receiver);
        self.select.ir_battle.loading = true;
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        self.show_left_overlay_toast(text.text("toast-ir-battle-loading"));

        tokio::spawn(async move {
            let target = if let Some(query) = battle_query {
                let ghost = crate::ir::ranking::fetch_bms_ir_battle_ghost(&query, &score_id).await;
                bms_ir_battle_target(provider_key, entry, key_mode, ghost)
            } else {
                download_ir_battle_target(
                    &profile_root,
                    &provider.base_url,
                    &provider_key,
                    &score_id,
                    sha256,
                    ln_policy,
                    &replay_dir,
                    entry,
                )
                .await
            }
            .map_err(|error| format!("{error:#}"));
            let _ = sender.send(SelectIrBattleResult { generation, chart_id, target });
        });
    }

    fn start_local_battle_target(
        &mut self,
        chart_id: i64,
        path: &Path,
        player_name: String,
        ex_score: u32,
        gauge: Option<GaugeType>,
    ) {
        let replay = match crate::storage::replay::load_replay(path) {
            Ok(replay) => replay,
            Err(error) => {
                self.show_ir_battle_error(&format!("failed to load replay: {error:#}"));
                return;
            }
        };
        self.launch_battle_target(
            chart_id,
            crate::screens::play_start::BattleTarget {
                provider: "local".to_string(),
                score_id: String::new(),
                player_id: String::new(),
                player_name,
                rank: 0,
                ex_score,
                gauge,
                playback: crate::screens::play_start::BattleTargetPlayback::Replay(Box::new(
                    replay,
                )),
            },
        );
    }

    fn start_replay_slot_battle(&mut self, chart_id: i64, slot: u8) {
        let Some(row) = self.selected_chart_row() else {
            return;
        };
        let Some(chart) = row.chart.as_ref() else {
            return;
        };
        let key_mode = chart
            .mode_for_rule(self.boot.profile_config.play.rule_mode)
            .unwrap_or(SourceKeyMode::K7);
        let key = crate::storage::score_db::ScoreKey::with_options(
            chart.sha256,
            crate::ln_policy::score_ln_policy(
                self.boot.profile_config.play.ln_mode_policy,
                chart.ln_profile,
            ),
            self.select.double_option.normalize_for_key_mode(key_mode).score_bucket(),
            self.boot.profile_config.play.rule_mode,
        );
        let record = match self.boot.score_db.replay_slot(key, slot) {
            Ok(Some(record)) => record,
            Ok(None) => {
                self.show_ir_battle_error(&format!("REPLAY {} is empty", slot + 1));
                return;
            }
            Err(error) => {
                self.show_ir_battle_error(&format!("failed to read replay slot: {error:#}"));
                return;
            }
        };
        let path = self.boot.profile_paths.root_dir.join(&record.replay_path);
        self.start_local_battle_target(
            chart_id,
            &path,
            format!("REPLAY {}", slot + 1),
            record.ex_score.unwrap_or(0),
            None,
        );
    }

    fn start_active_rival_battle(&mut self, chart_id: i64) -> bool {
        let configured_rival = self
            .boot
            .profile_config
            .rival
            .entries
            .iter()
            .find(|entry| entry.id == self.boot.profile_config.rival.active_rival)
            .cloned();
        let Some(row) = self.selected_chart_row() else {
            return false;
        };
        let Some(chart) = row.chart.as_ref() else {
            return false;
        };
        let key_mode = chart.source_key_mode().unwrap_or(SourceKeyMode::K7);
        let source = self.boot.profile_config.source_options_for(key_mode);
        let key_mode = chart.mode_for_rule(source.rule_mode).unwrap_or(key_mode);
        let policy = crate::ln_policy::score_ln_policy(source.ln_mode_policy, chart.ln_profile);
        let ln_mode = crate::screens::select_ir::rian_ln_mode_for_chart(chart.ln_profile, policy);
        let double_option =
            self.select.double_option.normalize_for_key_mode(key_mode).score_bucket();
        let Some(score) = self
            .select
            .select_ir
            .active_rival_score(
                ScoreKey::with_options(chart.sha256, policy, double_option, source.rule_mode),
                ln_mode,
            )
            .cloned()
        else {
            let Some(rival) = configured_rival else {
                return false;
            };
            let Some(entry) = self
                .selected_ir_battle_entries()
                .iter()
                .find(|entry| entry.player_id == rival.ir_user_id)
                .cloned()
            else {
                return false;
            };
            self.start_ir_ranking_battle(chart_id, entry);
            return true;
        };
        let name = self
            .select
            .select_ir
            .active_rival_display_name()
            .map(str::to_string)
            .or_else(|| configured_rival.map(|rival| rival.display_name))
            .unwrap_or_else(|| "RIVAL".to_string());
        let (arrange, arrange_2p, double_option) =
            super::play_flow_launch_preload::rival_arrange_options(&score);
        let target = crate::screens::play_start::BattleTarget {
            provider: crate::ir::provider_key::primary_provider_config(
                &self.boot.profile_config.ir,
            )
            .and_then(crate::ir::provider_key::configured_provider_key)
            .unwrap_or_default()
            .to_string(),
            score_id: String::new(),
            player_id: String::new(),
            player_name: name,
            rank: 0,
            ex_score: score.ex_score,
            gauge: None,
            playback: crate::screens::play_start::BattleTargetPlayback::Seed {
                arrange,
                arrange_2p,
                double_option,
                packed_seed: score.play_seed,
                seed_scheme: crate::screens::play_start::SeedScheme::Beatoraja24,
            },
        };
        self.launch_battle_target(chart_id, target);
        true
    }

    fn launch_battle_target(
        &mut self,
        chart_id: i64,
        target: crate::screens::play_start::BattleTarget,
    ) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        let mut options = self.play_start_options();
        options.battle_target = Some(target);
        if !self.prepare_session_mode_or_show_error(chart_id, &mut options) {
            return;
        }
        self.close_select_ir_battle_for_start();
        if options.session_mode.is_practice() {
            self.enter_practice_with_battle_target(
                chart_id,
                crate::screens::practice::PracticeCliOverrides::default(),
                options.battle_target,
            );
        } else {
            self.begin_decide_for_chart(chart_id, options);
        }
    }

    pub(super) fn poll_select_ir_battle_replay(&mut self) {
        // Starts a play without any input: entering a room cancels what was being fetched.
        if self.arena_blocks_ordinary_play() {
            return;
        }
        let result = match self.select.ir_battle.pending.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => result,
            Some(Err(TryRecvError::Empty)) | None => return,
            Some(Err(TryRecvError::Disconnected)) => {
                self.select.ir_battle.pending = None;
                self.select.ir_battle.loading = false;
                self.show_ir_battle_error("IR battle worker stopped unexpectedly");
                return;
            }
        };
        self.select.ir_battle.pending = None;
        self.select.ir_battle.loading = false;
        if result.generation != self.select.ir_battle.generation
            || !self.select.ir_battle.active
            || Some(result.chart_id) != self.select.ir_battle.source_chart_id
            || !self.select_ir_battle_source_matches()
        {
            return;
        }
        let target = match result.target {
            Ok(target) => target,
            Err(error) => {
                tracing::warn!(%error, "failed to prepare IR battle opponent");
                self.show_ir_battle_error(&error);
                return;
            }
        };
        self.launch_battle_target(result.chart_id, target);
    }

    pub(super) fn show_ir_battle_error(&mut self, error: &str) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let mut args = FluentArgs::new();
        args.set("error", error.to_string());
        self.show_left_overlay_toast(text.format("toast-ir-battle-failed", &args));
    }
}

impl SelectBattleChoice {
    pub(in crate::app) fn title(&self) -> String {
        match self {
            Self::Off => "BATTLE OFF".to_string(),
            Self::MyBest { .. } => "MYBEST".to_string(),
            Self::Replay { slot, .. } => format!("REPLAY {}", slot + 1),
            Self::Rival { name, .. } => format!("RIVAL ({name})"),
            Self::Ranking(entry) => entry.player_name.clone(),
        }
    }
}

pub(in crate::app) fn select_ir_battle_snapshot_rows(
    choices: &[SelectBattleChoice],
    selected_index: usize,
    visible_limit: usize,
    source_row: Option<&SelectRowSnapshot>,
) -> Vec<SelectRowSnapshot> {
    select_visible_item_indices(choices.len(), selected_index, visible_limit)
        .into_iter()
        .map(|index| {
            let mut row = source_row.cloned().unwrap_or_default();
            row.level_display_override = None;
            row.bar_text.clear();
            row.index = index as u32;
            match &choices[index] {
                SelectBattleChoice::Ranking(entry) => {
                    row.title = entry.player_name.clone();
                    row.subtitle = entry.player_id.clone();
                    row.artist = format!("EX {} / BP {}", entry.ex_score, entry.bp);
                    row.genre = "G-BATTLE".to_string();
                    let ranking_level = format!("#{}", entry.rank);
                    row.play_level = ranking_level.clone();
                    row.table_level = ranking_level.clone();
                    row.table_text_secondary = ranking_level;
                    row.show_level = true;
                    row.clear_type = entry.clear.clone();
                    row.ex_score = Some(entry.ex_score);
                    row.max_combo = Some(entry.max_combo);
                    row.bp = Some(entry.bp);
                }
                choice => {
                    let available = match choice {
                        SelectBattleChoice::Off => true,
                        SelectBattleChoice::MyBest { available }
                        | SelectBattleChoice::Replay { available, .. }
                        | SelectBattleChoice::Rival { available, .. } => *available,
                        SelectBattleChoice::Ranking(_) => unreachable!(),
                    };
                    row.title = choice.title();
                    row.subtitle =
                        if available { String::new() } else { "UNAVAILABLE".to_string() };
                    row.artist.clear();
                    row.genre = "G-BATTLE".to_string();
                    row.play_level.clear();
                    row.table_level.clear();
                    row.table_text_secondary.clear();
                    row.show_level = false;
                }
            }
            row
        })
        .collect()
}

fn select_ir_battle_close_sound(
    was_open: bool,
    play_close_sound: bool,
) -> Option<crate::system_sound::SoundType> {
    (was_open && play_close_sound).then_some(crate::system_sound::SoundType::FolderClose)
}

async fn download_ir_battle_target(
    profile_root: &Path,
    base_url: &str,
    provider: &str,
    score_id: &str,
    chart_sha256: [u8; 32],
    ln_policy: crate::ln_policy::LnScorePolicy,
    replay_dir: &Path,
    entry: crate::screens::select_ir::SelectIrBattleEntry,
) -> Result<crate::screens::play_start::BattleTarget> {
    let client = crate::ir::bmz_official::BmzOfficialIrClient::anonymous(base_url)?;
    let chart_hash = crate::storage::common::hash_to_hex(&chart_sha256);
    let (bytes, metadata) = client
        .download_replay_checked(score_id, || {
            crate::ir::folder_privacy::check_chart(profile_root, None, Some(&chart_hash), None)
        })
        .await?;
    if metadata.status.as_deref() != Some("verified") {
        anyhow::bail!("IR replay is not verified");
    }
    let replay = crate::ir::bmz_official::decode_download(&bytes, &metadata)?;
    if replay.chart_sha256_bytes()? != chart_sha256 {
        anyhow::bail!("IR replay chart hash does not match the selected chart");
    }
    if !replay.ln_policy.is_empty()
        && crate::ln_policy::LnScorePolicy::from_str_opt(&replay.ln_policy) != Some(ln_policy)
    {
        anyhow::bail!("IR replay long note policy does not match the selected chart");
    }
    if replay.events.len() > IR_BATTLE_REPLAY_MAX_EVENTS {
        anyhow::bail!("IR replay has an invalid event count");
    }
    // Whether the replay can be the opponent is checked when the battle is launched
    // (`prepare_battle_replay`): an `openlr2_v1` record is judged by the key mode LR2 plays,
    // which needs the chart file.

    let provider_cache = hash_to_hex(&Sha256::digest(provider.as_bytes()));
    let score_cache = hash_to_hex(&Sha256::digest(score_id.as_bytes()));
    let cache_path =
        replay_dir.join("ir").join(provider_cache).join(format!("{score_cache}.bmzreplay"));
    crate::storage::replay::cache_download(&cache_path, &bytes)
        .with_context(|| format!("failed to cache IR replay: {}", cache_path.display()))?;

    Ok(crate::screens::play_start::BattleTarget {
        provider: provider.to_string(),
        score_id: score_id.to_string(),
        player_id: entry.player_id,
        player_name: entry.player_name,
        rank: entry.rank,
        ex_score: entry.ex_score,
        gauge: entry.gauge.as_deref().and_then(gauge_type_from_ir),
        playback: crate::screens::play_start::BattleTargetPlayback::Replay(Box::new(replay)),
    })
}

/// Resolve the EX attempt before adding its optional judgement stream.
pub(super) fn mybest_seed_playback(
    record: crate::storage::score_db::BestBattleGhost,
) -> Option<BattleTargetPlayback> {
    use crate::storage::replay::{SEED_SCHEME_BEATORAJA_24BIT_V1, SEED_SCHEME_LEGACY_SHARED_V3};
    use crate::storage::score_db::Lr2HistoryLayout;

    let seed = BattleTargetPlayback::Seed {
        arrange: record.arrange,
        arrange_2p: record.arrange_2p,
        double_option: record.double_option,
        packed_seed: record.random_seed,
        seed_scheme: SeedScheme::from_ir_value(Some(&record.seed_scheme), SeedScheme::Unknown),
    };
    let fallback = || {
        if record.local_lr2
            && crate::screens::play_session::is_fixed_lr2_flip(
                record.double_option,
                record.arrange,
                record.arrange_2p,
            )
        {
            BattleTargetPlayback::RecordedSeed(seed.arrangement().with_lr2_flip_history())
        } else {
            seed.clone()
        }
    };
    let Some(layout) = record.lr2_layout else { return Some(fallback()) };
    let mut arrangement = seed.arrangement();
    match layout {
        Lr2HistoryLayout::Pms(layout) => {
            if layout.seed > bmz_chart::lr2_random::LR2_SEED_MAX {
                return None;
            }
            arrangement.packed_seed = None;
            arrangement.lr2_seed = Some(layout.seed);
            arrangement.arrange_pattern = layout.pattern;
            if arrangement.arrange == crate::select_options::ArrangeOption::SRandom {
                // Only a successful LR2 placement has a PMS history row.
                arrangement.s_random_scheme =
                    crate::screens::play_session::SRandomScheme::OpenLr2V1;
            } else {
                crate::screens::play_session::preview_arrange_pattern(
                    SourceKeyMode::K9,
                    &arrangement,
                )?;
            }
        }
        Lr2HistoryLayout::Placement(layout) => {
            let legacy = match record.seed_scheme.as_str() {
                SEED_SCHEME_BEATORAJA_24BIT_V1 => false,
                SEED_SCHEME_LEGACY_SHARED_V3 => true,
                _ => return Some(fallback()),
            };
            let Some(recorded) = arrangement.with_lr2_layout(layout, legacy) else {
                tracing::warn!("ignoring incomplete LR2 history layout");
                return Some(fallback());
            };
            arrangement = recorded;
        }
    }
    Some(BattleTargetPlayback::RecordedSeed(arrangement))
}

pub(super) fn mybest_ghost_target(
    record: crate::storage::score_db::BestBattleGhost,
) -> Option<BattleTarget> {
    let judges = crate::storage::score_db::decode_battle_ghost(&record.encoded).ok()?;
    if judges.len() != record.total_notes as usize {
        return None;
    }
    let ex_score = record.ex_score;
    let gauge = gauge_type_from_ir(&record.gauge);
    let playback = mybest_seed_playback(record)?.with_ghost(judges, ex_score)?;
    Some(BattleTarget {
        provider: "local".into(),
        score_id: String::new(),
        player_id: String::new(),
        player_name: "MYBEST".into(),
        rank: 0,
        ex_score,
        gauge,
        playback,
    })
}

fn bms_ir_battle_target(
    provider: String,
    entry: crate::screens::select_ir::SelectIrBattleEntry,
    key_mode: SourceKeyMode,
    ghost: Result<Option<Vec<bmz_core::judge::Judge>>>,
) -> Result<BattleTarget> {
    let mut target = seed_battle_target(provider, entry, key_mode);
    match ghost {
        Ok(Some(judges)) => {
            if let Some(playback) = target.playback.clone().with_ghost(judges, target.ex_score) {
                target.playback = playback;
                return Ok(target);
            }
            tracing::warn!("BMS-IR battle ghost disagrees with the selected EX score");
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "BMS-IR battle ghost unavailable"),
    }
    anyhow::ensure!(
        matches!(target.playback, BattleTargetPlayback::Seed { packed_seed: Some(_), .. }),
        "ranking entry has neither a usable ghost nor arrangement seed"
    );
    Ok(target)
}

fn seed_battle_target(
    provider: String,
    entry: crate::screens::select_ir::SelectIrBattleEntry,
    key_mode: SourceKeyMode,
) -> crate::screens::play_start::BattleTarget {
    let packed_seed = entry.seed_for(key_mode);
    let double_option = entry.known_double_option().unwrap_or_default();
    crate::screens::play_start::BattleTarget {
        provider,
        score_id: entry.score_id.unwrap_or_default(),
        player_id: entry.player_id,
        player_name: entry.player_name,
        rank: entry.rank,
        ex_score: entry.ex_score,
        gauge: entry.gauge.as_deref().and_then(gauge_type_from_ir),
        playback: crate::screens::play_start::BattleTargetPlayback::Seed {
            arrange: entry
                .arrange_1p
                .as_deref()
                .map(super::play_flow_launch_preload::arrange_option_from_rian)
                .unwrap_or_default(),
            arrange_2p: entry
                .arrange_2p
                .as_deref()
                .map(super::play_flow_launch_preload::arrange_option_from_rian)
                .unwrap_or_default(),
            double_option,
            packed_seed,
            seed_scheme: entry.seed_scheme,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IrRankingBattleRoute {
    Replay,
    Ghost,
    Seed,
    Missing,
}

/// IRランキング行からG-BATTLEの相手を作る経路を選ぶ。
/// BMS-IR uses score_id for judgement histories, never for a full replay.
fn ir_ranking_battle_route(
    is_bms_ir: bool,
    has_score_id: bool,
    ghost_available: bool,
    has_seed: bool,
) -> IrRankingBattleRoute {
    match (is_bms_ir, has_score_id, ghost_available, has_seed) {
        (true, true, true, _) => IrRankingBattleRoute::Ghost,
        (false, true, _, _) => IrRankingBattleRoute::Replay,
        (_, _, _, true) => IrRankingBattleRoute::Seed,
        _ => IrRankingBattleRoute::Missing,
    }
}

fn gauge_type_from_ir(value: &str) -> Option<GaugeType> {
    let normalized: String = value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    match normalized.as_str() {
        "assisteasy" | "aeasy" => Some(GaugeType::AssistEasy),
        "easy" => Some(GaugeType::Easy),
        "normal" | "groove" | "clear" => Some(GaugeType::Normal),
        "hard" => Some(GaugeType::Hard),
        "exhard" => Some(GaugeType::ExHard),
        "hazard" => Some(GaugeType::Hazard),
        "class" => Some(GaugeType::Class),
        "exclass" => Some(GaugeType::ExClass),
        "exhardclass" => Some(GaugeType::ExHardClass),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mybest_ghost_checks_length_and_ex_and_retains_lr2_layout() {
        use crate::storage::score_db::{BestBattleGhost, encode_beatoraja_ghost};
        let record = |ex_score, total_notes| BestBattleGhost {
            ex_score,
            total_notes,
            gauge: "Hard".to_string(),
            arrange: ArrangeOption::Random,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOption::Off,
            random_seed: Some(42),
            seed_scheme: "lr2".into(),
            encoded: encode_beatoraja_ghost(&[0, 1, 2, 3, 4]).unwrap(),
            local_lr2: false,
            lr2_layout: None,
        };
        let target = mybest_ghost_target(record(3, 5)).unwrap();
        assert_eq!(target.playback.arrangement().lr2_seed, Some(42));
        assert_eq!(target.gauge, Some(GaugeType::Hard));
        assert!(matches!(target.playback, BattleTargetPlayback::Ghost { .. }));
        assert!(mybest_ghost_target(record(4, 5)).is_none());
        assert!(mybest_ghost_target(record(3, 6)).is_none());
        assert!(mybest_ghost_target(record(3, 4)).is_none());
    }

    #[test]
    fn bms_ir_ghost_preserves_seed_and_falls_back_only_with_an_arrangement() {
        use bmz_core::judge::Judge;
        let entry = |random_seed| crate::screens::select_ir::SelectIrBattleEntry {
            rank: 1,
            player_id: "id".to_string(),
            player_name: "RIVAL".to_string(),
            score_id: Some("score-id".into()),
            ghost_available: true,
            ex_score: 3,
            clear: "Hard".into(),
            bp: 2,
            max_combo: 2,
            gauge: Some("Hard".into()),
            verification: None,
            arrange_1p: Some("RANDOM".into()),
            arrange_2p: None,
            random_seed,
            seed_scheme: SeedScheme::Beatoraja24,
            double_option: None,
        };
        // An LR2-format seed controls static branches and fixed RANDOM. It
        // carries no claim that S-RANDOM was placed by the OpenLR2 loader.
        for judges in [None, Some(vec![Judge::PGreat, Judge::Great])] {
            let mut row = entry(Some(0));
            row.arrange_1p = Some("S-RANDOM".into());
            row.arrange_2p = Some("RANDOM".into());
            row.seed_scheme = SeedScheme::Lr2;
            let target =
                bms_ir_battle_target("bms-ir".into(), row, SourceKeyMode::K7, Ok(judges)).unwrap();
            let arrangement = target.playback.arrangement();
            assert_eq!(arrangement.lr2_seed, Some(0));
            assert_eq!(arrangement.arrange, ArrangeOption::SRandom);
            assert_eq!(
                arrangement.s_random_scheme,
                crate::screens::play_session::SRandomScheme::default()
            );
            assert!(arrangement.chart.is_none());
        }
        for (mode, double_option, seed, usable) in [
            (SourceKeyMode::K7, None, None, false),
            (SourceKeyMode::K7, None, Some(-1), false),
            (SourceKeyMode::K7, None, Some(0), true),
            (SourceKeyMode::K7, None, Some(0xff_ffff), true),
            (SourceKeyMode::K7, None, Some(1 << 24), false),
            (SourceKeyMode::K7, None, Some((1 << 48) - 1), false),
            (SourceKeyMode::K14, None, Some(1 << 24), true),
            (SourceKeyMode::K14, Some("flip"), Some((1 << 48) - 1), true),
            (SourceKeyMode::K14, None, Some(1 << 48), false),
            (SourceKeyMode::K7, Some("battle"), Some(1 << 24), true),
            (SourceKeyMode::K7, Some("battle_auto_scratch"), Some((1 << 48) - 1), true),
            (SourceKeyMode::K7, Some("battle_assist"), Some(1 << 48), false),
        ] {
            let mut row = entry(seed);
            row.double_option = double_option.map(str::to_owned);
            let validated = seed.filter(|_| usable);
            assert_eq!(row.seed_for(mode), validated);
            assert_eq!(
                ir_ranking_battle_route(true, true, false, row.seed_for(mode).is_some()),
                if usable { IrRankingBattleRoute::Seed } else { IrRankingBattleRoute::Missing }
            );
            let record = vec![Judge::PGreat, Judge::Great, Judge::EmptyPoor, Judge::Poor];
            let target =
                bms_ir_battle_target("bms-ir".into(), row.clone(), mode, Ok(Some(record.clone())))
                    .unwrap();
            let arrangement = target.playback.arrangement();
            if row.known_double_option().is_some_and(|option| option.is_battle()) {
                assert_eq!(arrangement.arrange_seed, validated.map(|value| value & 0xff_ffff));
                assert_eq!(arrangement.packed_seed, None);
            } else {
                assert_eq!(arrangement.packed_seed, validated);
            }
            let BattleTargetPlayback::Ghost { judges, .. } = target.playback else { panic!() };
            assert_eq!(&*judges, &record);
            for failed in [Ok(None), Ok(Some(vec![Judge::PGreat])), Err(anyhow::anyhow!("offline"))]
            {
                let result = bms_ir_battle_target("bms-ir".into(), row.clone(), mode, failed);
                if usable {
                    assert!(matches!(result.unwrap().playback, BattleTargetPlayback::Seed { .. }));
                } else {
                    assert!(result.is_err());
                }
            }
        }
    }

    #[test]
    fn ranking_rows_keep_source_chart_data_and_target_score_identity() {
        let source = SelectRowSnapshot {
            title: "SOURCE TITLE".to_string(),
            bar_text: "SOURCE TITLE SOURCE SUBTITLE".to_string(),
            subtitle: "SOURCE SUBTITLE".to_string(),
            artist: "SOURCE ARTIST".to_string(),
            genre: "SOURCE GENRE".to_string(),
            difficulty_name: "ANOTHER".to_string(),
            play_level: "12".to_string(),
            level_display_override: Some("22".into()),
            total_notes: 2253,
            initial_bpm: 155.0,
            min_bpm: 130.0,
            max_bpm: 180.0,
            length_ms: 123_456,
            chart_total_gauge: 400.0,
            chart_peak_density: 42.5,
            ..SelectRowSnapshot::default()
        };
        let rows = select_ir_battle_snapshot_rows(
            &[SelectBattleChoice::Ranking(Box::new(
                crate::screens::select_ir::SelectIrBattleEntry {
                    rank: 2,
                    player_id: "rival-id".to_string(),
                    player_name: "RIVAL".to_string(),
                    score_id: Some("score-id".to_string()),
                    ghost_available: true,
                    ex_score: 1234,
                    clear: "Hard".to_string(),
                    bp: 7,
                    max_combo: 400,
                    gauge: Some("Hard".to_string()),
                    verification: Some("verified_play".to_string()),
                    arrange_1p: None,
                    arrange_2p: None,
                    random_seed: None,
                    seed_scheme: crate::screens::play_start::SeedScheme::Beatoraja24,
                    double_option: None,
                },
            ))],
            0,
            25,
            Some(&source),
        );
        assert_eq!(rows[0].title, "RIVAL");
        assert_eq!(rows[0].display_bar_text(), "RIVAL");
        assert_eq!(rows[0].subtitle, "rival-id");
        assert_eq!(rows[0].artist, "EX 1234 / BP 7");
        assert_eq!(rows[0].genre, "G-BATTLE");
        assert_eq!(rows[0].ex_score, Some(1234));
        assert_eq!(rows[0].max_combo, Some(400));
        assert_eq!(rows[0].bp, Some(7));
        assert_eq!(rows[0].difficulty_name, "ANOTHER");
        assert_eq!(rows[0].play_level, "#2");
        assert_eq!(rows[0].level_display_override, None);
        assert_eq!(rows[0].table_level, "#2");
        assert_eq!(rows[0].table_text_secondary, "#2");
        assert!(rows[0].show_level);
        assert_eq!(rows[0].total_notes, 2253);
        assert_eq!(rows[0].initial_bpm, 155.0);
        assert_eq!(rows[0].min_bpm, 130.0);
        assert_eq!(rows[0].max_bpm, 180.0);
        assert_eq!(rows[0].length_ms, 123_456);
        assert_eq!(rows[0].chart_total_gauge, 400.0);
        assert_eq!(rows[0].chart_peak_density, 42.5);
    }

    #[test]
    fn starting_battle_suppresses_close_se() {
        assert_eq!(select_ir_battle_close_sound(true, false), None);
        assert_eq!(
            select_ir_battle_close_sound(true, true),
            Some(crate::system_sound::SoundType::FolderClose)
        );
        assert_eq!(select_ir_battle_close_sound(false, true), None);
    }

    #[test]
    fn ir_gauge_names_are_normalized() {
        assert_eq!(gauge_type_from_ir("EX-HARD"), Some(GaugeType::ExHard));
        assert_eq!(gauge_type_from_ir("groove"), Some(GaugeType::Normal));
    }

    #[test]
    fn only_bms_ir_uses_the_score_id_for_a_ghost() {
        use IrRankingBattleRoute::{Ghost, Missing, Replay, Seed};

        for (is_bms_ir, has_score_id, has_seed, expected) in [
            (true, true, true, Ghost),
            (true, false, true, Seed),
            (true, true, false, Ghost),
            (true, false, false, Missing),
            (false, true, true, Replay),
            (false, true, false, Replay),
            (false, false, true, Seed),
            (false, false, false, Missing),
        ] {
            assert_eq!(
                ir_ranking_battle_route(is_bms_ir, has_score_id, true, has_seed),
                expected,
                "bms_ir={is_bms_ir} score_id={has_score_id} seed={has_seed}"
            );
        }
        assert_eq!(ir_ranking_battle_route(true, true, false, true), Seed);
        assert_eq!(ir_ranking_battle_route(true, true, false, false), Missing);
        assert_eq!(ir_ranking_battle_route(false, true, false, false), Replay);
    }

    #[test]
    fn fixed_choices_precede_ir_ranking_and_default_to_battle_off() {
        let choices = [
            SelectBattleChoice::Off,
            SelectBattleChoice::MyBest { available: false },
            SelectBattleChoice::Replay { slot: 0, available: false },
            SelectBattleChoice::Replay { slot: 1, available: false },
            SelectBattleChoice::Replay { slot: 2, available: false },
            SelectBattleChoice::Replay { slot: 3, available: false },
            SelectBattleChoice::Rival { name: "R".to_string(), available: true },
        ];

        assert_eq!(choices[0].title(), "BATTLE OFF");
        assert_eq!(choices[1].title(), "MYBEST");
        assert_eq!(choices[5].title(), "REPLAY 4");
        assert_eq!(choices[6].title(), "RIVAL (R)");

        let source = SelectRowSnapshot {
            play_level: "12".to_string(),
            table_level: "★12".to_string(),
            table_text_secondary: "★12".to_string(),
            ..SelectRowSnapshot::default()
        };
        let rows = select_ir_battle_snapshot_rows(&choices, 0, choices.len(), Some(&source));
        assert!(rows.iter().all(|row| row.play_level.is_empty()));
        assert!(rows.iter().all(|row| row.table_level.is_empty()));
        assert!(rows.iter().all(|row| row.table_text_secondary.is_empty()));
        assert!(rows.iter().all(|row| !row.show_level));
    }
}
