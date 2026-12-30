//! The renderer-independent owner of one chart's mutable gameplay state.
//! Audio callbacks consume commands only; all judgement stays on this owner.
use bmz_audio_contract::PlaybackAudioSink;
use bmz_audio_contract::queue::{AudioScheduler, ScheduledSoundQueue};
use bmz_core::ids::NoteId;

use crate::session::{GameSession, PlayState, SessionFrame, advance_session_frame};

pub struct GameplayRuntime {
    pub session: GameSession,
    pub pending_audio: ScheduledSoundQueue,
    pub pending_keysound_volumes: Vec<(NoteId, f32)>,
}

impl GameplayRuntime {
    /// Bound the sleep by chart events in addition to the safety wake. Input
    /// arrivals wake the owner separately through InputBackend::set_waker.
    pub fn next_wake_after(&self, safety: std::time::Duration) -> std::time::Duration {
        let session = &self.session;
        if !session.audio_clock.running {
            return safety;
        }
        let now = session.audio_clock.now().0;
        let mut next_us = safety.as_micros().min(i64::MAX as u128) as i64;
        let rate = i64::from(session.audio_clock.playback_rate_percent().max(1));
        let ahead = crate::session::schedule_ahead_us(&session.audio_clock);
        let mut consider = |deadline: i64| {
            if deadline > now {
                next_us = next_us.min(deadline.saturating_sub(now).saturating_mul(100) / rate);
            }
        };
        consider(0);
        let delay = session.input_scoring_delay_us();
        let score_now = now.saturating_sub(delay);
        let reflections = session.timing_map.bpm_reflections();
        if let Some(point) =
            reflections.get(reflections.partition_point(|point| point.time.0 <= score_now))
        {
            consider(point.time.0.saturating_add(delay));
        }
        if let Some(time) = crate::session::conditional::next_evaluation(session) {
            consider(time.0);
        }
        for &lane in session.chart.layout_key_mode().active_lanes() {
            let state = &session.judge.core.lanes[lane.index()];
            if let Some(note) = session.chart.notes_for_lane(lane).get(state.next_note_index) {
                consider(note.time.0.saturating_add(delay));
                consider(
                    note.time
                        .0
                        .saturating_add(session.judge.core.windows.bad_slow_us)
                        .saturating_add(1)
                        .saturating_add(delay),
                );
            }
            for long in session.judge.core.active_longs(lane) {
                consider(
                    session.chart.long_notes[long.pair_index].end_time.0.saturating_add(delay),
                );
            }
            if let Some(release) = session.lane_auto_release_at[lane.index()] {
                consider(release.0.saturating_add(delay));
            }
        }
        if let Some(replay) = &session.replay_player
            && let Some(event) = replay.events.get(replay.next_index)
        {
            consider(event.delivery_time().0.saturating_add(delay));
        }
        // Human inputs wait for their offset-adjusted judgement time before scoring.
        if session.state == PlayState::Playing
            && (session.replay_player.is_none() || session.replay_lane_mask.is_some())
            && !session.autoplay.as_ref().is_some_and(crate::autoplay::AutoplayController::is_full)
            && let Some(input) =
                session.conditional.pending_inputs.iter().min_by_key(|input| input.time)
        {
            if input.time.0 <= now {
                return std::time::Duration::ZERO;
            }
            consider(input.time.0);
        }
        if let Some(bgm) = session.chart.bgm_events.get(session.bgm_scheduler.next_index) {
            consider(bgm.time.0.saturating_sub(ahead));
        }
        if let Some(lanes) = crate::session::scheduled_keysound_lanes(session) {
            // Judgement can already be past a note whose auto keysound is still due.
            for &lane in session.chart.layout_key_mode().active_lanes() {
                let next = session.auto_keysound_scheduler.next_note_index[lane.index()];
                if lanes[lane.index()]
                    && let Some(note) = session.chart.notes_for_lane(lane).get(next)
                {
                    consider(note.time.0.saturating_sub(ahead));
                }
            }
        }
        std::time::Duration::from_micros(next_us.max(100) as u64).min(safety)
    }
    pub fn new(session: GameSession) -> Self {
        Self {
            session,
            pending_audio: ScheduledSoundQueue::new(),
            pending_keysound_volumes: Vec::new(),
        }
    }

    pub fn advance(&mut self, audio: &impl PlaybackAudioSink) -> SessionFrame {
        self.session.apply_play_end_request(!self.session.audio_clock.running);
        if self.session.state == PlayState::Failed {
            // Manual abort may also pause the clock (Practice). Stop chart
            // audio before the paused-clock early return, independently of SE.
            self.flush_audio(audio);
        }
        if !self.session.audio_clock.running {
            // Viewer pause consumes no gameplay input and advances no deadlines.
            self.session.input_system.backend.drain_events();
            self.session.input_system.reset_device_state();
            return SessionFrame {
                times: crate::session::compute_frame_times(&self.session),
                judgements: Vec::new(),
                mine_hits: Vec::new(),
                keysound_volumes: Vec::new(),
                skin_events: Vec::new(),
                state: self.session.state,
            };
        }
        if matches!(
            self.session.state,
            crate::session::PlayState::Finished | crate::session::PlayState::Failed
        ) {
            let now = self.session.audio_clock.now();
            crate::session::apply_auto_key_release(&mut self.session, now);
            crate::session::update_recent_inputs(&mut self.session, &[], now);
            crate::session::update_recent_judgements(&mut self.session, &[], now);
        }
        let frame = advance_session_frame(&mut self.session, &mut self.pending_audio);
        for &(id, volume) in &frame.keysound_volumes {
            if let Some((_, pending)) =
                self.pending_keysound_volumes.iter_mut().find(|(pending_id, _)| *pending_id == id)
            {
                *pending = volume;
            } else {
                self.pending_keysound_volumes.push((id, volume));
            }
        }
        self.flush_audio(audio);
        frame
    }

    pub fn flush_audio(&mut self, audio: &impl PlaybackAudioSink) {
        if self.session.state == PlayState::Failed {
            // Includes sounds generated before gauge failure in this advance,
            // plus sounds/HCN volume changes retained after queue saturation.
            // Finished (even with a FAILED clear lamp) keeps its normal tails.
            self.pending_audio.clear();
            self.pending_keysound_volumes.clear();
            audio.stop_playback();
            return;
        }
        if !self.pending_audio.is_empty() {
            // One ScheduleAll keeps the command-queue lock free for the WASAPI
            // callback. Per-sound Schedule on dense charts contended the queue
            // long enough to miss periods and punch silence holes.
            let sounds = self.pending_audio.drain_in_request_order().collect::<Vec<_>>();
            let count = sounds.len() as u64;
            match audio.try_schedule_all(sounds) {
                Ok(()) => {
                    for _ in 0..count {
                        crate::session::latency::audio_enqueued();
                    }
                }
                Err(sounds) => {
                    for sound in sounds {
                        self.pending_audio.schedule(sound);
                    }
                    // The volume update must not overtake the voice it controls.
                    return;
                }
            }
        }
        self.pending_keysound_volumes.retain(|&(id, volume)| !audio.set_note_volume(id, volume));
    }
}
