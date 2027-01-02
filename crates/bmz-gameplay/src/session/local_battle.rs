//! A local battle has two independent SP score timelines, one device drain
//! and one audio clock. Only the primary session owns the output and BGM.
use super::*;
use bmz_core::lane::KeyMode;

pub struct LocalBattlePlayer {
    pub name: String,
    pub guest: bool,
    pub hispeed_transition_ms: u32,
    /// Set only by accepted lane controls, never by automatic HS recalculation.
    pub lane_edited: bool,
    pub session: GameSession,
    pub frame_judgements: Vec<JudgementEvent>,
}

impl GameSession {
    pub fn display_scratch_motion(&self) -> ScratchMotion {
        let mut motion = self.scratch_motion;
        if let Some(other) = self.local_player() {
            motion.copy_side_from(1, &other.scratch_motion, 0);
        }
        motion
    }

    pub fn local_player(&self) -> Option<&GameSession> {
        self.opponent.local.as_ref().map(|other| &other.session)
    }

    pub fn local_player_mut(&mut self) -> Option<&mut GameSession> {
        self.opponent.local.as_mut().map(|other| &mut other.session)
    }

    /// The shared playback state is distinct from the individual lamps.
    pub fn play_state(&self) -> PlayState {
        let Some(other) = self.local_player() else { return self.state };
        use PlayState::*;
        match (self.state, other.state) {
            (Playing, _) | (_, Playing) => Playing,
            (Ready, _) | (_, Ready) => Ready,
            (Failed, Failed) => Failed,
            _ if self.manually_stopped || other.manually_stopped => Failed,
            _ => Finished,
        }
    }

    pub fn all_notes_processed(&self) -> bool {
        let exhausted = |s: &Self| {
            s.judge.is_exhausted(&s.chart) && super::conditional::next_evaluation(s).is_none()
        };
        match self.local_player() {
            None => exhausted(self),
            Some(other) => [self, other].iter().all(|s| {
                matches!(s.state, PlayState::Failed | PlayState::Finished) || exhausted(s)
            }),
        }
    }

    pub fn battle_settled_at(&self) -> Option<TimeUs> {
        let at = self.result_settled_at()?;
        match self.local_player() {
            Some(other) => Some(at.max(other.result_settled_at()?)),
            None => Some(at),
        }
    }

    pub fn settled_timer(&self) -> Option<TimeUs> {
        let Some(other) = self.local_player() else { return self.natural_result_settled_at };
        if self.play_state() == PlayState::Failed {
            return None;
        }
        Some(self.natural_result_settled_at?.max(other.natural_result_settled_at?))
    }
}

pub(super) fn single_lane(lane: Lane) -> Option<Lane> {
    KeyMode::K14.is_second_player(lane).then(|| KeyMode::K14.flipped_lane(lane))
}

/// Both 5K and 7K use the standard DP lane numbering for the right side.
pub fn second_player_lane(lane: Lane) -> Lane {
    KeyMode::K14.flipped_lane(lane)
}

// Chart and note IDs are dense, assigned from zero or one. Only the audio
// commands carry a side bit. Never tag chart lookups or the PCM bank index.
const PLAYER2_AUDIO_BIT: u32 = 1 << 31;

fn second_note(note: NoteId) -> NoteId {
    NoteId(note.0 | PLAYER2_AUDIO_BIT)
}

struct SecondAudio<'a> {
    output: &'a mut dyn AudioScheduler,
    auto_keysound: bool,
}

impl AudioScheduler for SecondAudio<'_> {
    fn schedule(&mut self, mut sound: ScheduledSound) {
        sound.restart_policy =
            RestartPolicy::StopSameVoice(SoundId(sound.sound_id.0 | PLAYER2_AUDIO_BIT));
        sound.note_id = sound.note_id.map(second_note);
        self.output.schedule(sound);
    }

    fn schedule_from_chart(&mut self, sound: ScheduledSound) {
        // The primary track covers every note when auto keysounds are on.
        // In manual mode only the extra sounds moved to BGM by 2P remain.
        if !self.auto_keysound {
            self.schedule(sound);
        }
    }
}

// A device wake can span multiple polls. An LR2 poll includes all edges in
// its millisecond. Other rules must settle passage *before* a later press,
// even when the two events are less than one millisecond apart.
fn next_boundary(player: &GameSession, after: TimeUs, limit: TimeUs) -> TimeUs {
    if player.judge.is_legacy() {
        let next = after.0.saturating_add(1).max(0);
        return limit.min(TimeUs(next.saturating_add(999 - next % 1000)));
    }
    // Plain tap charts can jump straight to a press, a miss or a held mine.
    // Other timelines also have automatic edges or hold ticks between inputs.
    let mut until = if player.chart.long_notes.is_empty()
        && player.chart.judge_rank_events.is_empty()
        && !super::input::uses_ordered_inputs(player)
        && player.autoplay.is_none()
    {
        limit
    } else {
        limit.min(TimeUs(after.0.saturating_add(1_000)))
    };
    for input in player.conditional.pending_inputs.iter() {
        if input.time > after && input.time <= until {
            until = TimeUs(input.time.0.saturating_sub(1).max(after.0.saturating_add(1)));
        }
    }
    for due in [
        player.judge.next_miss_due(&player.chart),
        player.judge.next_hold_end_due(&player.chart),
        player.judge.next_held_mine_due(&player.chart, &player.lane_keyon_started_at),
    ]
    .into_iter()
    .flatten()
    {
        if due > after {
            until = until.min(due);
        }
    }
    for zone in &player.chart.metadata.free_zones {
        if zone.end_time > after {
            until = until.min(zone.end_time);
        }
    }
    if !player.chart.long_notes.is_empty() {
        let tick = super::hcn::next_battle_hold_boundary(player, until);
        if tick > after {
            return tick;
        }
    }
    until
}

#[derive(Clone, Copy)]
struct BattleStep {
    audio_at: TimeUs,
    score_through: TimeUs,
}

impl BattleStep {
    fn next(player: &GameSession, after: TimeUs, end: TimeUs, now: TimeUs) -> Self {
        let score_through = next_boundary(player, after, end);
        let tick = if player.judge.is_legacy() {
            score_through.0.saturating_sub(score_through.0.rem_euclid(1_000))
        } else {
            score_through.0
        };
        // A negative offset delays passive passage until the delivery grace
        // expires. An edge can advance the judge through its adjusted time, but
        // only at the physical stroke, never retroactively over the whole wake.
        let delay = player.input_scoring_delay_us();
        let mut audio_at = tick.saturating_add(delay).min(now.0);
        if delay > 0 {
            for input in player.conditional.pending_inputs.iter() {
                if input.time.0 >= tick && input.time <= end {
                    audio_at =
                        audio_at.min(input.time.0.saturating_sub(player.offsets.input_offset_us));
                }
            }
        }
        Self { audio_at: TimeUs(audio_at), score_through }
    }

    fn first(player: &GameSession, end: TimeUs, now: TimeUs) -> Option<Self> {
        (player.state == PlayState::Playing && player.scoring_closed_at.is_none()).then(|| {
            Self::next(player, player.conditional.processed_time.unwrap_or(TimeUs(-1)), end, now)
        })
    }

    fn advance(
        self,
        player: &mut GameSession,
        audio: &mut dyn AudioScheduler,
        update: &mut super::frame::PlayerUpdate,
        now: TimeUs,
    ) -> Option<Self> {
        update.score_through(player, audio, self.audio_at, self.score_through);
        (self.score_through < update.score_now)
            .then(|| Self::next(player, self.score_through, update.score_now, now))
    }
}

fn score_both(
    session: &mut GameSession,
    output: &mut SecondAudio<'_>,
    first: &mut super::frame::PlayerUpdate,
    second: &mut super::frame::PlayerUpdate,
    now: TimeUs,
) {
    let other = session.local_player().unwrap();
    // Most battles cannot end early. Keep their normal one-pass scoring.
    if !session.gauge.can_close_play_on_zero()
        || !other.gauge.can_close_play_on_zero()
        || session.play_state() != PlayState::Playing
    {
        first.score_through(session, output.output, now, first.score_now);
        second.score_through(session.local_player_mut().unwrap(), output, now, second.score_now);
        return;
    }

    let mut left = BattleStep::first(session, first.score_now, now);
    let mut right = BattleStep::first(other, second.score_now, now);
    while let Some(at) = left.into_iter().chain(right).map(|step| step.audio_at).min() {
        if let Some(step) = left.filter(|step| step.audio_at == at) {
            left = step.advance(session, output.output, first, now);
        }
        if let Some(step) = right.filter(|step| step.audio_at == at) {
            right = step.advance(session.local_player_mut().unwrap(), output, second, now);
        }
        if session.gauge.current_closes_play_on_zero()
            && session.local_player().unwrap().gauge.current_closes_play_on_zero()
        {
            session.state = PlayState::Failed;
            session.scoring_closed_at.get_or_insert(at);
            let other = session.local_player_mut().unwrap();
            other.state = PlayState::Failed;
            other.scoring_closed_at.get_or_insert(at);
            break;
        }
    }
}

pub(super) fn advance_local_battle(
    session: &mut GameSession,
    audio: &mut dyn AudioScheduler,
    times: FrameTimes,
) -> SessionFrame {
    session.apply_play_end_request(false);
    let other = &mut session.opponent.local.as_mut().unwrap().session;
    other.opponent.local_secondary = true;
    other.audio_clock.clone_from(&session.audio_clock);
    other.audio_mix = session.audio_mix;
    other.missed_note_fall = session.missed_note_fall;
    if session.state == PlayState::Ready && times.audio_now.0 < 0 {
        // The primary READY drain touches both players. Rebase 2P before
        // it replaces the last wall-clock time or applies a scratch edge.
        rebase_pre_ready_visual_times(other, times.audio_now);
        update_scratch_angle_phase(other, times.audio_now);
    }

    // A shorter chart can reach its playback deadline first.
    if matches!(session.state, PlayState::Failed | PlayState::Finished)
        && matches!(other.state, PlayState::Playing | PlayState::Ready)
    {
        super::frame::sync_input_timestamp_anchor(session);
        super::input::collect_player_inputs(session);
    }
    let mut first = super::frame::begin_player::<true>(session, audio, times);
    let mut output = SecondAudio { output: audio, auto_keysound: session.audio_mix.auto_keysound };
    let mut second = super::frame::begin_player::<false>(
        session.local_player_mut().unwrap(),
        &mut output,
        times,
    );
    score_both(session, &mut output, &mut first, &mut second, times.audio_now);
    let mut frame = super::frame::finish_player(session, output.output, times, first, true);
    let shared_bgm_done = session.bgm_scheduler.is_done(&session.chart);
    let mut second = super::frame::finish_player(
        session.local_player_mut().unwrap(),
        &mut output,
        times,
        second,
        shared_bgm_done,
    );
    if session.apply_play_end_request(true) {
        session.scoring_closed_at.get_or_insert(times.audio_now);
        session.local_player_mut().unwrap().scoring_closed_at.get_or_insert(times.audio_now);
    }
    let other = session.opponent.local.as_mut().unwrap();
    other.frame_judgements = second.judgements;
    for hit in &mut second.mine_hits {
        hit.lane = second_player_lane(hit.lane);
    }
    frame.mine_hits.append(&mut second.mine_hits);
    frame
        .keysound_volumes
        .extend(second.keysound_volumes.into_iter().map(|(id, v)| (second_note(id), v)));
    for event in second.skin_events {
        let mut kind = event.kind;
        let lane = match &mut kind {
            SkinRuntimeEventKind::Input(input) => &mut input.lane,
            SkinRuntimeEventKind::Judgement(judgement) => &mut judgement.lane,
        };
        *lane = second_player_lane(*lane);
        super::judgement::enqueue_skin_event(session, kind, event.press_judgement);
    }
    frame.skin_events.append(&mut session.pending_skin_events);
    frame.state = session.play_state();
    frame
}
