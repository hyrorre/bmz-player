use super::{
    frame::{advance_viewer_seek_prefix, prepare_viewer_seek_inner},
    idle_ticks::IdleTicks,
    *,
};

const DEFAULT_LAYOUT: (i64, usize) = (5_000_000, 3);

/// Recent silent scoring checkpoints for nearby seeks within a loaded replay.
#[derive(Default)]
pub struct ReplaySeekCache {
    replay: Option<Box<CachedReplay>>,
    #[cfg(test)]
    layout: Option<(i64, usize)>,
    #[cfg(test)]
    pub(super) disable_hcn_batch: bool,
}

impl ReplaySeekCache {
    #[cfg(test)]
    pub(super) fn with_layout(interval_us: i64, capacity: usize) -> Self {
        Self { replay: None, layout: Some((interval_us, capacity)), disable_hcn_batch: true }
    }

    #[cfg(test)]
    pub(super) fn checkpoint_count(&self) -> usize {
        self.replay.as_ref().map_or(0, |replay| replay.checkpoints.len())
    }

    /// Prepare a freshly built session at the requested chart time.
    pub fn prepare(&mut self, session: &mut GameSession, target: TimeUs) {
        prepare_viewer_seek_inner(session, target, Some(self));
    }

    pub(super) fn restore_prefix(
        &mut self,
        session: &mut GameSession,
        target: TimeUs,
        idle: Option<&IdleTicks>,
    ) {
        #[cfg(test)]
        let (interval_us, capacity) = self.layout.unwrap_or(DEFAULT_LAYOUT);
        #[cfg(not(test))]
        let (interval_us, capacity) = DEFAULT_LAYOUT;
        let anchor = TimeUs(target.0 / interval_us * interval_us);
        if anchor.0 <= 0
            || session.chart.metadata.conditional.is_some()
            || idle.is_none()
            || session.opponent.independent.is_some()
            || session.display_only_lane_mask.iter().any(|&display_only| display_only)
            || session.replay_lane_projection.is_some()
            || session.recorded_replay_end().is_some()
            || session.conditional.processed_time.is_some()
            || !session.recent_inputs.is_empty()
        {
            return;
        }
        let Some(rules) = Rules::from_session(session) else { return };
        let player = session.replay_player.as_ref().unwrap();
        if !self.replay.as_ref().is_some_and(|replay| {
            Arc::ptr_eq(&replay.chart, &session.chart)
                && replay.rules == rules
                && replay.events == player.events
                && replay.late_batch_starts == player.late_batch_starts
                && replay.input_grace == player.input_grace
        }) {
            self.replay = Some(Box::new(CachedReplay {
                chart: Arc::clone(&session.chart),
                events: player.events.clone(),
                late_batch_starts: player.late_batch_starts.clone(),
                input_grace: player.input_grace.clone(),
                rules,
                checkpoints: Vec::new(),
            }));
        }
        let replay = self.replay.as_mut().unwrap();
        if let Some((index, _)) = replay
            .checkpoints
            .iter()
            .enumerate()
            .filter(|(_, (at, _))| *at <= anchor)
            .max_by_key(|(_, (at, _))| *at)
        {
            let (at, state) = replay.checkpoints.remove(index);
            state.restore(session);
            replay.checkpoints.push((at, state));
            if at == anchor || session.state != PlayState::Playing {
                return;
            }
        }
        advance_viewer_seek_prefix(session, anchor, idle);
        if Arc::ptr_eq(&replay.chart, &session.chart) {
            if replay.checkpoints.len() == capacity {
                replay.checkpoints.remove(0);
            }
            replay.checkpoints.push((anchor, Box::new(ScoringState::capture(session))));
        }
    }
}

struct CachedReplay {
    chart: Arc<PlayableChart>,
    events: Vec<bmz_core::replay::ReplayEvent>,
    late_batch_starts: Vec<usize>,
    input_grace: Vec<bmz_core::replay::ReplayScorePosition>,
    rules: Rules,
    checkpoints: Vec<(TimeUs, Box<ScoringState>)>,
}

#[derive(PartialEq)]
struct Rules {
    comparisons: Vec<Rules>,
    ready_holds: Vec<bmz_core::replay::ReplayReadyHold>,
    base_windows: JudgeWindows,
    rates: crate::judge::window::JudgeWindowRates,
    algorithm: crate::judge::model::JudgeAlgorithm,
    rule_mode: RuleMode,
    key_modes: bmz_core::key_mode::PlayKeyModes,
    judge_rate: u16,
    legacy_bmson_rank: bool,
    legacy_rank_headers: bool,
    gauge: GaugeState,
    course_combo: (bool, u32, u32),
    empty_poor_breaks_combo: bool,
    play_keysound_on_miss: bool,
    auto_keysound: bool,
}

impl Rules {
    fn from_session(session: &GameSession) -> Option<Self> {
        let replay = session.replay_player.as_ref()?;
        Some(Self {
            comparisons: session
                .comparisons
                .iter()
                .map(|c| Self::from_session(&c.session))
                .collect::<Option<_>>()?,
            ready_holds: replay.ready_holds.clone(),
            base_windows: session.base_judge_windows,
            rates: session.judge.core.window_rates,
            algorithm: session.judge.core.algorithm,
            rule_mode: session.rule_mode,
            key_modes: session.key_modes(),
            judge_rate: session.replay_judge_rate_percent,
            legacy_bmson_rank: replay.legacy_bmson_rank,
            legacy_rank_headers: replay.legacy_rank_headers,
            gauge: session.gauge.clone(),
            course_combo: (
                session.course_combo_carry_active,
                session.course_combo_carry,
                session.course_max_combo,
            ),
            empty_poor_breaks_combo: session.score.empty_poor_breaks_combo,
            play_keysound_on_miss: session.play_keysound_on_miss,
            auto_keysound: session.audio_mix.auto_keysound,
        })
    }
}

// Keep capture and restore symmetric. The device input, audio clock, schedulers
// and play-end signal belong to the new live session.
macro_rules! scoring_state {
    ($($field:ident: $ty:ty),+ $(,)?) => {
        struct ScoringState {
            comparisons: Vec<ScoringState>,
            replay_cursor: (usize, Option<TimeUs>),
            processed_time: Option<TimeUs>,
            $($field: $ty,)+
        }

        impl ScoringState {
            fn capture(session: &GameSession) -> Self {
                let replay = session.replay_player.as_ref().unwrap();
                Self {
                    comparisons: session.comparisons.iter().map(|c| Self::capture(&c.session)).collect(),
                    replay_cursor: (replay.next_index, replay.next_scoring_time),
                    processed_time: session.conditional.processed_time,
                    $($field: Clone::clone(&session.$field),)+
                }
            }

            fn restore(&self, session: &mut GameSession) {
                for (state, comparison) in self.comparisons.iter().zip(&mut session.comparisons) {
                    state.restore(&mut comparison.session);
                }
                let replay = session.replay_player.as_mut().unwrap();
                (replay.next_index, replay.next_scoring_time) = self.replay_cursor;
                session.conditional.processed_time = self.processed_time;
                $(session.$field.clone_from(&self.$field);)+
            }
        }
    };
}

scoring_state! {
    judge: JudgeEngine,
    score: ScoreState,
    gauge: GaugeState,
    course_combo_carry_active: bool,
    course_max_combo: u32,
    recent_inputs: Vec<InputEvent>,
    lane_keyon_started_at: [Option<TimeUs>; LANE_COUNT],
    lane_keyoff_started_at: [Option<TimeUs>; LANE_COUNT],
    lane_key_hold: [LaneKeyHold; LANE_COUNT],
    recent_display_judgements: Vec<DisplayJudgementEvent>,
    next_skin_event_sequence: u64,
    result_judgements: HashMap<NoteId, ResultJudgementDetail>,
    gauge_increase_started_at: Option<TimeUs>,
    lane_hcn_timer: [Option<HcnLaneTimer>; LANE_COUNT],
    lane_hcn_keysound_muted: [Option<bool>; LANE_COUNT],
    pending_keysounds: Vec<KeySoundEvent>,
    state: PlayState,
    scoring_closed_at: Option<TimeUs>,
    last_hcn_gauge_at: Option<TimeUs>,
    lane_hcn_gauge_at: [Option<TimeUs>; LANE_COUNT],
}
