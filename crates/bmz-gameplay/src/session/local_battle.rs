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
    let mut frame = super::frame::advance_player::<true>(session, audio, times, Some(true));
    let shared_bgm_done = session.bgm_scheduler.is_done(&session.chart);
    let other = session.opponent.local.as_mut().unwrap();
    let mut output = SecondAudio { output: audio, auto_keysound: session.audio_mix.auto_keysound };
    let mut second = super::frame::advance_player::<false>(
        &mut other.session,
        &mut output,
        times,
        Some(shared_bgm_done),
    );
    // Check once, after both judges (including the last LR2 poll). Never
    // freeze a single side's EX, LN holds, or keysounds when its lamp fails.
    if session.gauge.current_closes_play_on_zero()
        && other.session.gauge.current_closes_play_on_zero()
    {
        session.state = PlayState::Failed;
        other.session.state = PlayState::Failed;
        session.scoring_closed_at.get_or_insert(times.audio_now);
        other.session.scoring_closed_at.get_or_insert(times.audio_now);
    } else if session.apply_play_end_request(true) {
        session.scoring_closed_at.get_or_insert(times.audio_now);
        session.local_player_mut().unwrap().scoring_closed_at.get_or_insert(times.audio_now);
    }
    let other = session.opponent.local.as_mut().unwrap();
    other.frame_judgements = second.judgements;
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
        super::judgement::push_skin_runtime_event(session, kind);
    }
    frame.skin_events.append(&mut session.pending_skin_events);
    frame.state = session.play_state();
    frame
}
