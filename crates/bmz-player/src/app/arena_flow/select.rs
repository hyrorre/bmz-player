//! The song select in a room: deciding proposes or accepts, back takes it back, the cursor
//! follows a proposal, and everything else is locked while something is decided.

use bmz_arena::ArenaCommand;
use bmz_arena::{Action, ArenaEvent};
use bmz_arena_proto::{AttemptId, ChartInfo, ErrorCode};

use super::battle::{
    Back, Decision, Pending, Reservation, back, decide, open_attempt, refusal_key, select_locked,
};
use super::convert::{chart_info, sha256_bytes};
use super::*;
use crate::app::play_preload::play_preload_session_options;
use crate::screens::play_session::arena_options::{configured_extras, planned_arrange};
use crate::storage::library_db::ChartListItem;
use bmz_core::key_mode::SourceKeyMode;

/// Where the cursor was before it moved to a proposed chart.
#[derive(Debug, Clone)]
pub(in crate::app) struct CursorPlace {
    pub folder_stack: Vec<String>,
    pub selected_index_stack: Vec<usize>,
    pub selected_index: usize,
    pub selected_key: Option<SelectItemKey>,
    pub titles: Vec<Option<String>>,
}

/// The cursor move of one proposal.
#[derive(Debug, Clone)]
pub(in crate::app) struct ProposalCursor {
    /// The room entry of the proposal: every room numbers its attempts from the start.
    pub link_generation: u64,
    pub attempt_id: AttemptId,
    pub sha256: [u8; 32],
    pub folder_path: String,
    pub moved: bool,
    /// Where to go back to; `None` when the cursor was not moved.
    pub from: Option<CursorPlace>,
    /// The list load asked for and not answered yet. One that is no longer under way and was not
    /// answered was dropped, and is asked for again.
    pub loading: Option<CursorLoad>,
    pub failed_restores: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum CursorLoad {
    Show,
    Restore,
}

/// A way back that keeps failing to load is given up.
const RESTORE_ATTEMPTS: u8 = 3;

/// What a play with some start options is read as, without the chart.
pub(super) struct PlannedPlay {
    pub session: crate::screens::play_session::PlaySessionOptions,
    pub ln: LnPolicySetting,
    pub source: SourceKeyMode,
    pub constant: bool,
}

impl WinitApp {
    /// Whether the song select is locked: something was decided in the room.
    pub(in crate::app) fn arena_select_locked(&self) -> bool {
        self.arena
            .session
            .as_ref()
            .is_some_and(|session| select_locked(session.snapshot.as_deref(), &session.battle))
    }

    /// Whether the decided options may not change: from the decision until the attempt ends.
    pub(in crate::app) fn arena_options_fixed(&self) -> bool {
        self.arena.session.as_ref().is_some_and(|session| {
            select_locked(session.snapshot.as_deref(), &session.battle)
                || session.battle.start.is_some()
                || session.battle.play.is_some()
        })
    }

    /// Deciding on an owned chart while in a room.
    pub(in crate::app) fn arena_decide_chart(&mut self, chart: &ChartListItem) {
        let Some(session) = self.arena.session.as_ref() else { return };
        let snapshot = session.snapshot.clone().filter(|_| session.phase == ArenaPhase::Joined);
        let info = chart_info(chart);
        let decision = decide(snapshot.as_deref(), &session.battle, &info.sha256);
        let accept = match decision {
            Decision::Ignore => return,
            Decision::Refuse(key) => return self.show_arena_toast(key),
            Decision::Propose => None,
            Decision::Accept(attempt_id) => Some(attempt_id),
        };
        // Autoplay, practice and the battle modes are not a play of the room.
        if self.select.session_mode != SessionMode::Normal {
            return self.show_arena_toast("arena-error-session-mode");
        }
        let options = self.play_start_options();
        if options.freq_semitones < 0 {
            return self.show_arena_freq_toast(options.freq_semitones);
        }
        let planned = self.arena_planned_play(chart.chart_id, &options);
        let values = planned_arrange(
            planned.source,
            self.arena_lr2_source(chart.chart_id),
            &planned.session,
        );
        let extras =
            configured_extras(options.assist, options.freq_semitones, values.key_mode_conversion);
        let play_options =
            values.play_options(planned.session.chart_rule(), planned.ln, planned.constant, extras);
        let action = match accept {
            None => {
                Action::Propose { chart: info.clone(), options: play_options.clone(), ready: true }
            }
            Some(attempt_id) => {
                Action::Ready { attempt_id, ready: true, options: Some(play_options.clone()) }
            }
        };
        if let Some(session) = self.arena.session.as_mut() {
            session.battle.reservation = Some(Reservation {
                chart_id: chart.chart_id,
                sha256: info.sha256,
                options: Box::new(options),
                planned: play_options,
                attempt_id: None,
            });
        }
        self.arena_send_action(action, false);
    }

    /// The same steps the preload takes from the start options, without reading the chart.
    pub(super) fn arena_planned_play(
        &self,
        chart_id: i64,
        options: &PlayStartOptions,
    ) -> PlannedPlay {
        let mut options = options.clone();
        self.normalize_key_mode_conversion_options(chart_id, &mut options);
        let modes = self.planned_key_modes_for_chart(chart_id, &options);
        let (ln, rule) = self.play_scoring_settings(&options, modes.source());
        let profile = &self.boot.profile_config;
        let mut session = play_preload_session_options(
            &self.play_session_app_config(),
            profile,
            modes.input(),
            options,
        );
        (session.ln_policy_setting, session.rule_mode) = (ln, rule);
        let constant = profile.play_mode_config(modes.input()).constant_enabled;
        PlannedPlay { session, ln, source: modes.source(), constant }
    }

    /// Whether the LR2 rule can place S-RANDOM in the chart's file format.
    fn arena_lr2_source(&self, chart_id: i64) -> bool {
        self.boot.library_db.available_chart_source(chart_id).ok().flatten().is_none_or(|source| {
            !source.path.extension().is_some_and(|extension| {
                extension.eq_ignore_ascii_case("bmson") || extension.eq_ignore_ascii_case("osu")
            })
        })
    }

    pub(super) fn arena_send(&mut self, command: ArenaCommand) {
        let mut effects = Vec::new();
        let mut exit = ExitPress {
            escape_held: self.input.keyboard_key_held("Escape"),
            requested: &mut self.select.select_exit_requested,
            started_at: &mut self.select.select_exit_hold_started_at,
        };
        self.arena.send(command, &mut exit, &mut effects);
        self.apply_arena_effects(effects);
    }

    /// Sends an action and locks the song select until it is answered.
    fn arena_send_action(&mut self, action: Action, retried: bool) {
        let Some(session) = self.arena.session.as_mut() else { return };
        let Some(snapshot) = session.port.snapshot() else { return };
        let request_id = session.next_request_id;
        session.next_request_id += 1;
        session.battle.pending = Some(Pending { request_id, action: action.clone(), retried });
        // A panel that is open would otherwise stay over the locked select.
        self.close_select_option_panel();
        self.clear_select_hold();
        self.arena_send(ArenaCommand::Action {
            request_id,
            expected_revision: snapshot.revision,
            action,
        });
    }

    pub(super) fn arena_on_action_result(&mut self, event: &ArenaEvent) {
        let ArenaEvent::ActionResult { request_id, ok, error, .. } = *event else { return };
        let Some(session) = self.arena.session.as_mut() else { return };
        let Some(pending) =
            session.battle.pending.take_if(|pending| pending.request_id == request_id)
        else {
            return;
        };
        let decides =
            matches!(pending.action, Action::Propose { .. } | Action::Ready { ready: true, .. });
        if ok {
            if !decides {
                session.battle.reservation = None;
            }
            return;
        }
        if error == Some(ErrorCode::StaleState) && !pending.retried {
            return self.arena_send_action(pending.action, true);
        }
        if decides {
            session.battle.reservation = None;
        }
        self.show_arena_toast(refusal_key(error));
    }

    /// Back while something is decided takes it back. Returns whether the press was used.
    pub(in crate::app) fn arena_take_back(&mut self) -> bool {
        let Some(session) = self.arena.session.as_ref() else { return false };
        let what = back(session.snapshot.as_deref(), &session.battle);
        if what == Back::Passthrough {
            return false;
        }
        // The same press must not count towards leaving the room.
        if self.input.keyboard_key_held("Escape") {
            self.arena.escape_guard = true;
            self.select.select_exit_requested = false;
            self.select.select_exit_hold_started_at = None;
        }
        match what {
            Back::Passthrough | Back::Ignore => {}
            Back::Say(key) => self.show_arena_toast(key),
            Back::Cancel(attempt_id) => {
                self.arena_send_action(Action::Cancel { attempt_id }, false);
            }
            Back::Unready(attempt_id) => self.arena_send_action(
                Action::Ready { attempt_id, ready: false, options: None },
                false,
            ),
        }
        true
    }

    /// The input of the locked song select: only back does something. What is held is still
    /// followed by the callers.
    pub(in crate::app) fn arena_route_locked_input(&mut self, input: &ResolvedInput) {
        let control = input.scene();
        if !input.pressed() {
            if let Some(source) = input.source() {
                self.clear_select_hold_control(source);
            }
        } else if !input.repeat()
            && (matches!(control.standard(), Some(StandardKey::Escape | StandardKey::ArrowLeft))
                // With E1 or E2 held a key works the options, as before the decision: not back.
                || (control.is_back() && !self.input.start_held && !self.input.select_held))
        {
            self.arena_take_back();
        }
    }

    fn arena_decide_held(&self) -> bool {
        self.pressed_scene_controls().any(|control| {
            control.is_enter()
                || matches!(
                    control.standard(),
                    Some(StandardKey::Enter | StandardKey::Space | StandardKey::ArrowRight)
                )
        })
    }

    pub(super) fn arena_on_query_chart(&mut self, attempt_id: AttemptId, chart: &ChartInfo) {
        let sha256 = sha256_bytes(&chart.sha256);
        let owned = sha256.and_then(|sha256| {
            let chart_id = self.boot.library_db.available_chart_id_by_sha256(sha256);
            let chart_id = chart_id.unwrap_or_else(|error| {
                tracing::warn!(%error, "failed to look up the proposed chart");
                None
            })?;
            let chart = self.boot.library_db.list_charts_by_ids(&[chart_id]).ok()?.pop()?;
            Some((sha256, chart.folder_path))
        });
        self.arena_send(ArenaCommand::ChartStatus {
            attempt_id,
            available: owned.is_some(),
            reason: owned.is_none().then_some(ErrorCode::ChartNotFound),
        });
        let Some((sha256, folder_path)) = owned else {
            return self.show_arena_toast("arena-error-chart-missing-here");
        };
        let Some(link_generation) =
            self.arena.session.as_ref().map(|session| session.link_generation)
        else {
            return;
        };
        if self.arena.cursor.as_ref().is_some_and(|cursor| {
            (cursor.link_generation, cursor.attempt_id) == (link_generation, attempt_id)
        }) {
            return;
        }
        // A new proposal before the cursor went back keeps the place from before the first.
        let from = self.arena.cursor.take().and_then(|cursor| cursor.from);
        self.arena.cursor = Some(ProposalCursor {
            link_generation,
            attempt_id,
            sha256,
            folder_path,
            moved: false,
            from,
            loading: None,
            failed_restores: 0,
        });
    }

    /// Run every frame: arms the decide key, drops what the room withdrew and moves the cursor.
    pub(super) fn arena_follow_selection(&mut self) {
        let decide_held = self.arena_decide_held();
        let proposal = self.arena.session.as_mut().and_then(|session| {
            let proposal = session
                .snapshot
                .as_deref()
                .and_then(open_attempt)
                .map(|attempt| attempt.attempt_id);
            let generation = session.link_generation;
            session.battle.observe_decide_key(proposal, decide_held);
            // Nothing decided and no start under way: the reservation is gone with it.
            if session.battle.start.is_none()
                && !select_locked(session.snapshot.as_deref(), &session.battle)
            {
                session.battle.reservation = None;
            }
            proposal.map(|attempt_id| (generation, attempt_id))
        });
        self.arena_follow_cursor(proposal);
    }

    fn arena_follow_cursor(&mut self, proposal: Option<(u64, AttemptId)>) {
        if self.arena.cursor.is_none()
            || self.view_state() != AppViewState::Select
            || self.current_scene_kind() != AppSceneKind::Select
            || self.select_navigation_pending()
            // Joining a room closes the tool picker. Wait for its parent
            // before saving the place to restore when this proposal ends.
            || (external_folders::in_tool_folder(&self.select.folder_stack)
                && self.select.list_loader.loading())
            // A load asked for now would be put off and forgotten.
            || self.jobs.profile_change.is_some()
            || self.ui.egui.as_ref().is_some_and(|ui| ui.blocks_game_input(false))
            || self.select.search.is_active()
            || self.select.settings_edit.is_some()
            || self.select.key_config_edit.is_some()
            || self.select.course_builder.is_some()
        {
            return;
        }
        let Some(mut cursor) = self.arena.cursor.take() else { return };
        cursor.loading = None;
        if proposal != Some((cursor.link_generation, cursor.attempt_id)) {
            // The place is kept until the way back has loaded.
            let Some(place) = cursor.from.clone() else { return };
            if self.change_select_list(SelectListAction::Restore(Box::new(place))) {
                cursor.loading = Some(CursorLoad::Restore);
            }
        } else if !cursor.moved {
            let target = ChartJumpTarget::Hash(cursor.sha256);
            if self.chart_jump_complete(target) {
                cursor.moved = true;
            } else {
                if cursor.from.is_none() {
                    cursor.from = Some(self.arena_cursor_place());
                }
                let action = SelectListAction::ShowChart {
                    path: same_folder_path(&cursor.folder_path),
                    target,
                };
                if self.change_select_list(action) {
                    cursor.loading = Some(CursorLoad::Show);
                }
            }
        }
        self.arena.cursor = Some(cursor);
    }

    /// A song list load finished, or failed.
    pub(in crate::app) fn arena_on_list_loaded(&mut self, action: &SelectListAction, ok: bool) {
        let Some(cursor) = &mut self.arena.cursor else { return };
        match (cursor.loading, action) {
            (
                Some(CursorLoad::Show),
                SelectListAction::ShowChart { target: ChartJumpTarget::Hash(sha256), .. },
            ) if *sha256 == cursor.sha256 => {
                // A failed load is not repeated: the list is as before.
                (cursor.loading, cursor.moved) = (None, true);
            }
            (Some(CursorLoad::Restore), SelectListAction::Restore(_)) => {
                cursor.loading = None;
                cursor.failed_restores += u8::from(!ok);
                if ok || cursor.failed_restores >= RESTORE_ATTEMPTS {
                    self.arena.cursor = None;
                }
            }
            _ => {}
        }
    }

    fn arena_cursor_place(&self) -> CursorPlace {
        CursorPlace {
            folder_stack: self.select.folder_stack.clone(),
            selected_index_stack: self.select.selected_index_stack.clone(),
            selected_index: self.select.selected_index,
            selected_key: self
                .select
                .select_items
                .get(self.select.selected_index)
                .map(select_item_key),
            titles: self.select.entered_folder_titles.clone(),
        }
    }
}
