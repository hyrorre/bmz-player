use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use super::GameSession;

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum PlayEndRequest {
    ManualStop = 1,
    PracticeRoundEnd,
    Finish,
}

#[derive(Debug, Default)]
pub struct PlayEndSignal {
    pending: AtomicU8,
    accepted: AtomicBool,
}

impl PlayEndSignal {
    pub fn request(&self, request: PlayEndRequest) {
        self.pending.store(request as u8, Ordering::Release);
    }

    pub(super) fn is_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire) != 0
    }

    /// A refused request leaves the play active once the owner has processed it.
    pub fn is_pending_or_accepted(&self) -> bool {
        self.is_pending() || self.accepted.load(Ordering::Acquire)
    }

    /// A stop or Practice round end not yet applied. Audio batches may stop early on it;
    /// scoring still applies the request only between updates.
    pub(super) fn interrupts_update(&self) -> bool {
        let request = self.pending.load(Ordering::Relaxed);
        request != 0 && request != PlayEndRequest::Finish as u8
    }
}

impl GameSession {
    pub(super) fn play_end_reached(&self) -> bool {
        self.manually_stopped || self.state == super::PlayState::Finished
    }

    /// In a local battle the owner handles requests at the two shared
    /// boundaries. Never stop player two halfway through player one's update.
    pub(super) fn apply_mid_frame_play_end_request(&mut self, allow_finish: bool) -> bool {
        self.opponent.local.is_none() && self.apply_play_end_request(allow_finish)
    }

    /// Consume requests between scoring updates so a saved replay can reproduce their boundary.
    pub(crate) fn apply_play_end_request(&mut self, allow_finish: bool) -> bool {
        // Outside Playing a Finish can never apply. Consume it so it is not left pending.
        let allow_finish = allow_finish || self.play_state() != super::PlayState::Playing;
        let request = self.play_end.pending.load(Ordering::Acquire);
        if request == 0 || (!allow_finish && request == PlayEndRequest::Finish as u8) {
            return false;
        }
        let accepted = match request {
            request if request == PlayEndRequest::ManualStop as u8 => self.request_manual_stop(),
            request if request == PlayEndRequest::PracticeRoundEnd as u8 => {
                self.request_practice_round_end()
            }
            request if request == PlayEndRequest::Finish as u8 => self.request_finish(),
            _ => false,
        };
        // Publish acceptance before clearing the request. The UI cannot see a gap
        // in which a successful stop looks like a refusal.
        if accepted {
            self.play_end.accepted.store(true, Ordering::Release);
        }
        // A newer, different command is still pending for the next update.
        let _ = self.play_end.pending.compare_exchange(
            request,
            0,
            Ordering::Release,
            Ordering::Relaxed,
        );
        accepted
    }
}
