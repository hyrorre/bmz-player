//! The start procedure of a battle and the play itself: what the room asks, and what this
//! device tells it.

use bmz_arena::ArenaCommand;
use bmz_arena::ArenaEvent;
use bmz_arena_proto::{
    AbortReason, AttemptId, ErrorCode, PlayEndReason, PlayId, PlayStart, RoomRules, branch_hash,
    lane_hash, layout_hash,
};
use bmz_render::snapshot::RenderSnapshot;

use super::battle::{
    LastRound, LivePlay, StartRun, arrange_seeds, play_end_reason, real_duration_us, refusal_key,
    start_seed,
};
use super::convert::{chart_info, judge_events, lanes, layout_notes, play_result, played_ln, tick};
use super::*;
use crate::ln_policy::played_ln_mode;
use crate::screens::play_session::arena_options::{ArrangeValues, applied_extras};
use crate::screens::play_start::ArenaPlayTag;

impl WinitApp {
    pub(super) fn apply_arena_event(&mut self, event: ArenaEvent) {
        match event {
            ArenaEvent::ActionResult { .. } => self.arena_on_action_result(&event),
            ArenaEvent::QueryChart { attempt_id, chart } => {
                self.arena_on_query_chart(attempt_id, &chart);
            }
            ArenaEvent::PrepareStart { attempt_id, sha256, rules } => {
                self.arena_prepare(attempt_id, &sha256, &rules);
            }
            ArenaEvent::StartChart {
                attempt_id, start_id, sha256, seed, bms_random_seed, ..
            } => self.arena_start_chart(attempt_id, start_id, &sha256, seed, bms_random_seed),
            ArenaEvent::ReleaseStart { attempt_id, start_id, lead_ms } => {
                if let Some(start) = self.arena_start_run()
                    && start.attempt_id == attempt_id
                    && start.start_id == start_id
                {
                    start.release(Instant::now(), lead_ms);
                }
            }
            ArenaEvent::AbortStart { attempt_id, reason } => {
                self.arena_abort_start(attempt_id, reason);
            }
            ArenaEvent::RoundFinished { attempt_id, outcome, results, participants } => {
                if let Some(session) = self.arena.session.as_mut() {
                    session.battle.last_round = Some(LastRound::new(
                        session.snapshot.as_deref(),
                        attempt_id,
                        outcome,
                        results,
                        participants,
                    ));
                }
            }
            // Taken care of before, or not shown.
            _ => {}
        }
    }

    fn arena_start_run(&mut self) -> Option<&mut StartRun> {
        self.arena.session.as_mut()?.battle.start.as_mut()
    }

    /// Whether something else is being loaded or played.
    fn arena_busy_for_start(&self) -> bool {
        self.play.pending_decide.is_some()
            || self.play.pending_play_start.is_some()
            || self.play.pending_play_preload.is_some()
            || self.play.active_play.is_some()
            || self.play.play_ending.is_some()
            || self.play.active_course.is_some()
    }

    fn arena_in_select(&self) -> bool {
        self.view_state() == AppViewState::Select
            && self.current_scene_kind() == AppSceneKind::Select
    }

    fn arena_prepare(&mut self, attempt_id: AttemptId, sha256: &str, rules: &RoomRules) {
        let in_select = self.arena_in_select();
        let busy = self.arena_busy_for_start();
        let Some(session) = self.arena.session.as_mut() else { return };
        let reservation = session
            .battle
            .reservation
            .as_mut()
            .filter(|reservation| reservation.sha256.eq_ignore_ascii_case(sha256));
        let error = if !in_select {
            Some(ErrorCode::NotInSelect)
        } else if busy || session.battle.start.is_some() {
            Some(ErrorCode::Busy)
        } else {
            match reservation {
                None => Some(ErrorCode::ChartMismatch),
                Some(reservation) if rules.check(&reservation.planned).is_err() => {
                    Some(ErrorCode::RulesViolation)
                }
                Some(reservation) => {
                    reservation.attempt_id = Some(attempt_id);
                    None
                }
            }
        };
        self.arena_send(ArenaCommand::PrepareResult { attempt_id, ok: error.is_none(), error });
        if let Some(code) = error {
            self.show_arena_toast(refusal_key(Some(code)));
        }
    }

    fn arena_start_chart(
        &mut self,
        attempt_id: AttemptId,
        start_id: u64,
        sha256: &str,
        seed: u64,
        bms_random_seed: u64,
    ) {
        let error =
            self.arena_begin_start(attempt_id, start_id, sha256, seed, bms_random_seed).err();
        if error.is_some()
            && let Some(session) = self.arena.session.as_mut()
        {
            session.battle.start = None;
        }
        self.arena_send(ArenaCommand::StartResult {
            attempt_id,
            start_id,
            ok: error.is_none(),
            error,
        });
        if let Some(code) = error {
            self.show_arena_toast(refusal_key(Some(code)));
        }
    }

    fn arena_begin_start(
        &mut self,
        attempt_id: AttemptId,
        start_id: u64,
        sha256: &str,
        seed: u64,
        bms_random_seed: u64,
    ) -> std::result::Result<(), ErrorCode> {
        if !self.arena_in_select() {
            return Err(ErrorCode::NotInSelect);
        }
        if self.arena_busy_for_start() {
            return Err(ErrorCode::Busy);
        }
        let session = self.arena.session.as_ref().ok_or(ErrorCode::Interrupted)?;
        if session.battle.start.is_some() {
            return Err(ErrorCode::Busy);
        }
        let reservation = session
            .battle
            .reservation
            .as_ref()
            .filter(|reservation| {
                reservation.attempt_id == Some(attempt_id)
                    && reservation.sha256.eq_ignore_ascii_case(sha256)
            })
            .ok_or(ErrorCode::ChartMismatch)?;
        let same_layout = session
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.room.rules.require_same_layout);
        // Deciding refuses it; this is the last gate before the start.
        if reservation.options.freq_semitones < 0 {
            return Err(ErrorCode::RulesViolation);
        }
        let mut options = (*reservation.options).clone();
        let chart_id = reservation.chart_id;
        // Everyone takes the same `#RANDOM` branches.
        options.bms_random_seed = Some(bms_random_seed);
        if same_layout {
            let (p1, p2) = arrange_seeds(seed);
            (options.arrange_seed, options.arrange_seed_2p) = (Some(p1), Some(p2));
            options.random_trainer_seed = None;
        }
        options.arena = Some(ArenaPlayTag {
            link_generation: session.link_generation,
            attempt_id: attempt_id.0,
            start_id,
        });
        let resolved = self.resolve_play_chart(chart_id).ok_or(ErrorCode::LoadFailed)?;
        self.close_select_ir_battle();
        if let Some(session) = self.arena.session.as_mut() {
            session.battle.start = Some(StartRun::new(attempt_id, start_id, resolved.chart_id));
        }
        self.begin_decide_for_resolved_chart_with_bytes(
            resolved.chart_id,
            options,
            resolved.verified_bytes,
        );
        if self.play.pending_decide.is_none()
            && self.play.pending_play_start.is_none()
            && self.play.active_play.is_none()
        {
            return Err(ErrorCode::LoadFailed);
        }
        Ok(())
    }

    /// The last check, where a play is loaded or installed. Returns whether it may: in a room
    /// only the play of the current start procedure, outside none of a room's.
    pub(in crate::app) fn arena_admits_play(&self, tag: Option<ArenaPlayTag>) -> bool {
        match (&self.arena.session, tag) {
            (None, None) => true,
            (Some(session), Some(tag)) => {
                tag.link_generation == session.link_generation
                    && session.battle.start.as_ref().is_some_and(|start| {
                        start.attempt_id.0 == tag.attempt_id && start.start_id == tag.start_id
                    })
            }
            _ => false,
        }
    }

    /// Called when a play was installed: tells the room what will be played.
    pub(in crate::app) fn arena_announce_play(&mut self) {
        let Some((attempt_id, chart_id)) = self
            .arena_start_run()
            .filter(|start| start.play_id.is_none())
            .map(|start| (start.attempt_id, start.chart_id))
        else {
            return;
        };
        self.arena.last_play_id += 1;
        let play_id = PlayId(self.arena.last_play_id);
        let Some(start) = self.arena_play_start(play_id, chart_id) else {
            // The start deadline of the room ends the attempt.
            tracing::error!(chart_id, "no PlayStart for the installed arena play");
            return;
        };
        if let Some(run) = self.arena_start_run() {
            run.play_id = Some(play_id);
        }
        self.arena_send(ArenaCommand::PlayStart { attempt_id, start });
    }

    fn arena_play_start(&self, play_id: PlayId, chart_id: i64) -> Option<PlayStart> {
        let reservation = self.arena.session.as_ref()?.battle.reservation.as_ref()?;
        let active = self.play.active_play.as_ref()?;
        let running = &active.running;
        let row = self.boot.library_db.list_charts_by_ids(&[chart_id]).ok()?.pop()?;
        let chart = &running.gameplay.session.chart;
        let applied = &running.applied_arrange;
        let planned = self.arena_planned_play(chart_id, &reservation.options);
        let constant = self
            .boot
            .profile_config
            .play_mode_config(chart.metadata.key_modes.input())
            .constant_enabled;
        let values = ArrangeValues::applied(
            applied,
            chart.metadata.key_modes.arrangement_layout().raw().is_double(),
        );
        let extras = applied_extras(
            running.gameplay.session.assist,
            applied.auto_scratch_applied,
            planned.session.chart_rule(),
            applied.freq_semitones,
            values.key_mode_conversion,
        );
        let options =
            values.play_options(planned.session.chart_rule(), planned.ln, constant, extras);
        let notes = layout_notes(chart);
        let (lane_count, scratch_lanes) = lanes(chart);
        let seed = start_seed(applied.seed, applied.seed_2p);
        let gauge = planned.session.gauge_override.unwrap_or_else(|| {
            crate::config::play::gauge_type_from_config(self.boot.profile_config.play.gauge)
        });
        Some(PlayStart {
            extras: options.extras,
            sides: options.sides,
            played_ln: played_ln(played_ln_mode(
                running.source_ln_profile,
                running.score_key.ln_policy,
            )),
            play_id,
            chart: chart_info(&row),
            total_notes: running.gameplay.session.scored_total_notes,
            arrange: options.arrange,
            arrange_2p: options.arrange_2p,
            double_option: options.double_option,
            seed,
            ln_policy: options.ln_mode,
            rule_mode: options.rule_mode,
            gauge: gauge.as_str().to_string(),
            srandom_algorithm: options.srandom_algorithm,
            constant: options.constant,
            end_time_us: real_duration_us(chart.end_time.0, running.playback_rate_percent),
            lane_count,
            scratch_lanes,
            layout_hash: layout_hash(&notes),
            lane_hash: Some(lane_hash(&notes)),
            branch_hash: branch_hash(&applied.bms_random_choices, &applied.bms_switch_choices),
            notes,
        })
    }

    /// The gate before READY. `ready_length` is from the start of READY to the chart's time 0.
    /// An arena play waits here for the release of the room.
    pub(in crate::app) fn arena_ready_may_begin(&mut self, ready_length: Duration) -> bool {
        let Some(start) = self.arena_start_run() else { return true };
        let Some(play_id) = start.play_id else { return false };
        if start.ready_may_begin(Instant::now(), ready_length) {
            return true;
        }
        if !start.ready_sent {
            start.ready_sent = true;
            let attempt_id = start.attempt_id;
            self.arena_send(ArenaCommand::StartReady { attempt_id, play_id });
        }
        false
    }

    /// Whether this play has told the room that it is at READY. From then on nothing of this
    /// machine may hold READY back.
    pub(in crate::app) fn arena_start_ready_sent(&mut self) -> bool {
        self.arena_start_run().is_some_and(|start| start.ready_sent)
    }

    /// The longest READY of an arena play: the lead of the release, at the end of which every
    /// side starts. `None` outside a start procedure.
    pub(in crate::app) fn arena_ready_limit(&mut self) -> Option<Duration> {
        let (_, lead_ms) = self.arena_start_run()?.release?;
        Some(Duration::from_millis(u64::from(lead_ms)))
    }

    /// The audio and the gameplay of the play have started.
    pub(in crate::app) fn arena_play_started(&mut self) {
        let Some(session) = self.arena.session.as_mut() else { return };
        let Some((attempt_id, play_id)) = session
            .battle
            .start
            .take_if(|start| start.play_id.is_some())
            .and_then(|start| Some((start.attempt_id, start.play_id?)))
        else {
            return;
        };
        session.battle.play = Some(LivePlay::new(play_id));
        session.battle.last_round = None;
        self.arena_send(ArenaCommand::PlayStarted { attempt_id, play_id });
    }

    pub(in crate::app) fn arena_load_failed(&mut self) {
        if let Some(start) = self.arena_start_run() {
            start.load_failed = true;
        }
    }

    /// The judgements and the state of one frame of the play.
    pub(in crate::app) fn arena_observe_play(&mut self, snapshot: &RenderSnapshot) {
        let now = Instant::now();
        let Some(play) =
            self.arena.session.as_mut().and_then(|session| session.battle.play.as_mut())
        else {
            return;
        };
        let play_id = play.play_id;
        let batches = play.judges(judge_events(&snapshot.skin_events), now);
        let tick = play.tick_due(now).then(|| tick(play_id, snapshot));
        for events in batches {
            self.arena_send(ArenaCommand::Judges { play_id, events });
        }
        if let Some(tick) = tick {
            self.arena_send(ArenaCommand::Tick(tick));
        }
        self.arena_check_play_end();
    }

    /// Sends the end of the play once its result is settled, or as aborted once it is gone.
    pub(in crate::app) fn arena_check_play_end(&mut self) {
        let Some(play) = self.arena.session.as_ref().and_then(|s| s.battle.play.as_ref()) else {
            return;
        };
        let play_id = play.play_id;
        let (reason, result) = match &self.play.active_play {
            None => (PlayEndReason::Aborted, None),
            Some(active) => {
                let Some(result) = &active.running.gameplay.result else { return };
                let failed = active.running.gameplay.session.state
                    == bmz_gameplay::session::PlayState::Failed;
                let reason = play_end_reason(result.snapshot.manually_stopped(), failed);
                let result = (reason != PlayEndReason::Aborted)
                    .then(|| play_result(play_id, result.snapshot.play_result()));
                (reason, result)
            }
        };
        self.arena_end_play(reason, result);
    }

    fn arena_end_play(
        &mut self,
        reason: PlayEndReason,
        result: Option<bmz_arena_proto::PlayResult>,
    ) {
        let Some(mut play) =
            self.arena.session.as_mut().and_then(|session| session.battle.play.take())
        else {
            return;
        };
        let play_id = play.play_id;
        for events in play.flush() {
            self.arena_send(ArenaCommand::Judges { play_id, events });
        }
        self.arena_send(ArenaCommand::PlayEnd { play_id, reason });
        if let Some(result) = result {
            self.arena_send(ArenaCommand::Result(result));
        }
    }

    /// Run every frame: a start procedure whose load or screen is gone has failed.
    pub(super) fn arena_check_start(&mut self) {
        let alive = self.play.play_ending.is_none()
            && match &self.play.pending_decide {
                Some(decide) => !decide.cancel,
                None => self.play.pending_play_start.is_some() || self.play.active_play.is_some(),
            };
        if alive {
            return;
        }
        let Some(session) = self.arena.session.as_mut() else { return };
        let Some(start) = session.battle.start.take() else { return };
        session.battle.reservation = None;
        // A failed load has said why in detail (`show_play_load_error`): that stays on screen.
        session.battle.load_failure_shown = start.load_failed.then_some(start.attempt_id);
        let error = if start.load_failed { ErrorCode::LoadFailed } else { ErrorCode::Interrupted };
        self.arena_send(ArenaCommand::StartFailed { attempt_id: start.attempt_id, error });
        if !start.load_failed {
            self.show_arena_toast(refusal_key(Some(error)));
        }
    }

    fn arena_abort_start(&mut self, attempt_id: AttemptId, reason: AbortReason) {
        let Some(session) = self.arena.session.as_mut() else { return };
        // A play that started is never stopped by the room.
        if session.battle.play.is_some() {
            return;
        }
        let started = session.battle.start.take_if(|start| start.attempt_id == attempt_id);
        let load_failure_shown =
            session.battle.load_failure_shown.take_if(|shown| *shown == attempt_id).is_some()
                || started.as_ref().is_some_and(|start| start.load_failed);
        session
            .battle
            .reservation
            .take_if(|reservation| reservation.attempt_id == Some(attempt_id));
        if started.is_some() {
            self.arena_drop_start();
        }
        self.arena_send(ArenaCommand::StartCancelled { attempt_id });
        let mine = self
            .arena
            .session
            .as_ref()
            .and_then(|session| session.snapshot.as_ref())
            .is_some_and(|snapshot| reason.seat == Some(snapshot.my_seat));
        // The reasons about a player are worded for the other one.
        let key = match reason.code {
            ErrorCode::ChartNotFound if mine => "arena-error-chart-missing-here",
            code => refusal_key(Some(code)),
        };
        if !load_failure_shown {
            self.show_arena_toast(key);
        }
    }

    /// Drops the load of a start procedure that will not happen and returns to the song select.
    pub(super) fn arena_drop_start(&mut self) {
        if let Some(decide) = &mut self.play.pending_decide {
            // A fadeout that already runs would not take the cancel.
            if decide.fadeout_started_at.is_some() {
                decide.cancel = true;
                return;
            }
            return self.begin_decide_fadeout(true);
        }
        if self.play.pending_play_start.is_none() && self.play.active_play.is_none() {
            return;
        }
        self.play.play_ending = None;
        self.play.active_play = None;
        self.invalidate_play_preload();
        self.stop_system_sound(crate::system_sound::SoundType::PlayReady);
        self.abort_pending_play_start();
    }
}
