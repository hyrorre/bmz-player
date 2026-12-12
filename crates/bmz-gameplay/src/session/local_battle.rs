//! A local battle has two independent SP score timelines, one device drain
//! and one audio clock. Only the primary session owns the output and BGM.
use super::*;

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
    pub fn local_player(&self) -> Option<&GameSession> {
        self.opponent.local.as_ref().map(|other| &other.session)
    }

    pub fn local_player_mut(&mut self) -> Option<&mut GameSession> {
        self.opponent.local.as_mut().map(|other| &mut other.session)
    }

    /// The individual state remains authoritative for each player's lamp.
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
        // An eliminated player no longer holds up the survivor's natural
        // settlement. A manual cutoff on either side never starts timer 19075.
        if self.play_state() == PlayState::Failed {
            return None;
        }
        let settled = |side: &Self| match side.state {
            PlayState::Failed if !side.manually_stopped => side.scoring_closed_at,
            _ => side.natural_result_settled_at,
        };
        Some(settled(self)?.max(settled(other)?))
    }
}

pub(super) fn single_lane(lane: Lane) -> Option<Lane> {
    match lane {
        Lane::Scratch2 => Some(Lane::Scratch),
        lane if lane.index() >= Lane::Key8.index() => Some(Lane::ALL[lane.index() - 7]),
        _ => None,
    }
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

/// The remaining player can play through the outro. Close the failed side's
/// visual holds once, including the Lua key-off edge, without scoring a release.
fn release_failed_inputs(player: &mut GameSession, now: TimeUs) {
    if player.state != PlayState::Failed {
        return;
    }
    for lane in Lane::ALL {
        let index = lane.index();
        if player.lane_keyon_started_at[index].take().is_some() {
            let direction = player.lane_key_hold[index].direction;
            super::judgement::push_skin_runtime_event(
                player,
                SkinRuntimeEventKind::Input(InputEvent {
                    lane,
                    kind: InputKind::Release,
                    time: now,
                    source: InputSource::Auto,
                    device_kind: Default::default(),
                    scratch_direction: direction,
                }),
            );
            player.lane_keyoff_started_at[index] = Some(now);
        }
        player.lane_key_hold[index] = Default::default();
        player.lane_auto_release_at[index] = None;
        player.lane_hcn_timer[index] = None;
    }
}

/// Missed HCN heads are normally muted on the next scoring update. A failed
/// player will not get one. Finish a deferred mute from an earlier tick even
/// if e.g. a lethal mine interrupted this update, then discard fresh attacks.
pub(super) fn finish_failed_hcn_audio(session: &mut GameSession) {
    if !session.play_keysound_on_miss || session.audio_mix.auto_keysound {
        return;
    }
    if let Some(at) = session.last_hcn_gauge_at {
        super::hcn::update_hcn_lane_timers(session, at);
    }
    let chart = &session.chart;
    if !session.judge.has_hcn(chart) {
        return;
    }
    // Only on failure, match the missed head by ID. Even the head time
    // is outside the passing interval if both ends round to the same µs.
    session.pending_keysounds.retain(|event| {
        if event.trigger != KeySoundTrigger::Miss {
            return true;
        }
        let Some(note) = session.judge.note_by_id(chart, event.note_id) else { return true };
        note.kind != NoteKind::LongStart
            || !chart.long_notes.iter().any(|pair| {
                pair.start_note_id == note.id
                    && pair.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hcn
            })
    });
}

pub(super) fn advance_local_battle(
    session: &mut GameSession,
    audio: &mut dyn AudioScheduler,
    times: FrameTimes,
) -> SessionFrame {
    session.apply_play_end_request(false);
    let other = &mut session.opponent.local.as_mut().unwrap().session;
    other.audio_clock.clone_from(&session.audio_clock);
    other.audio_mix = session.audio_mix;
    other.missed_note_fall = session.missed_note_fall;
    if session.state == PlayState::Ready && times.audio_now.0 < 0 {
        // The primary READY drain touches both players. Rebase 2P before
        // it replaces the last wall-clock time or applies a scratch edge.
        rebase_pre_ready_visual_times(other, times.audio_now);
        update_scratch_angle_phase(other, times.audio_now);
    }

    // When 1P has already dropped out, its normal frame no longer reads
    // devices or schedules the music. Retain both until the match ends.
    if matches!(session.state, PlayState::Failed | PlayState::Finished)
        && matches!(other.state, PlayState::Playing | PlayState::Ready)
    {
        super::frame::sync_input_timestamp_anchor(session);
        super::input::collect_player_inputs(session);
        super::frame::schedule_chart_audio(session, times.audio_schedule_until, audio);
    }
    let mut frame = super::frame::advance_player::<true>(session, audio, times, Some(true));
    // The second SP chart omits common BGM. Even if 1P has failed, wait
    // for that scheduler before allowing a natural finish on the other side.
    let shared_bgm_done = session.bgm_scheduler.is_done(&session.chart);
    let other = session.opponent.local.as_mut().unwrap();
    let mut output = SecondAudio { output: audio, auto_keysound: session.audio_mix.auto_keysound };
    if matches!(other.session.state, PlayState::Failed | PlayState::Finished)
        && matches!(session.state, PlayState::Playing | PlayState::Ready)
    {
        super::frame::schedule_chart_audio(
            &mut other.session,
            times.audio_schedule_until,
            &mut output,
        );
    }
    let mut second = super::frame::advance_player::<false>(
        &mut other.session,
        &mut output,
        times,
        Some(shared_bgm_done),
    );
    // The last update can still contain a mine or an empty POOR, even
    // when both players have exhausted their scoring notes.
    if session.apply_play_end_request(true) {
        session.scoring_closed_at.get_or_insert(times.audio_now);
        session.local_player_mut().unwrap().scoring_closed_at.get_or_insert(times.audio_now);
    }
    release_failed_inputs(session, times.audio_now);
    let other = session.opponent.local.as_mut().unwrap();
    release_failed_inputs(&mut other.session, times.audio_now);
    second.skin_events.append(&mut other.session.pending_skin_events);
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
        *lane = super::frame::second_player_lane(*lane);
        super::judgement::push_skin_runtime_event(session, kind);
    }
    frame.skin_events.append(&mut session.pending_skin_events);
    frame.state = session.play_state();
    frame
}
