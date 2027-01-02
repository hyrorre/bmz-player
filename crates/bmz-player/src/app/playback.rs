//! Read-only observations of ordinary single-chart plays. No work is added
//! to the gameplay or audio thread. Only the socket task builds JSON.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bmz_arena_proto::{AttemptId, PlayEndReason, PlayId, PlayResult, Tick};
use bmz_gameplay::rule::RuleMode;
use bmz_gameplay::session::{GameSession, PlayState};
use bmz_render::snapshot::RenderSnapshot;
use tokio::sync::{mpsc, oneshot};

use super::WinitApp;
use super::chart_query::{Query, QueryError};
use super::start_control::CancelReason;
use crate::gameplay_runtime::PlaySessionObservation;
use crate::screens::play_finish::FinishSessionSnapshot;
use crate::select_options::SessionMode;

mod event;
pub(super) use event::Event;
#[cfg(test)]
mod tests;

const INTERVAL: Duration = Duration::from_millis(50);
const PRIVACY_TIMEOUT: Duration = Duration::from_secs(3);
const CAPACITY: usize = 16;
pub(super) type Receiver = mpsc::Receiver<Event>;
type Permission = Result<(), CancelReason>;

pub(super) fn channel() -> (Publisher, Receiver) {
    let (tx, rx) = mpsc::channel(CAPACITY);
    (Publisher { tx: Some(tx), last_id: PlayId(0), attempt: None }, rx)
}

pub(super) struct Publisher {
    tx: Option<mpsc::Sender<Event>>,
    last_id: PlayId,
    attempt: Option<Attempt>,
}

#[derive(Clone, Copy)]
pub(super) struct Chart {
    sha256: [u8; 32],
    length_ms: i64,
    rule: RuleMode,
    start: Option<(AttemptId, u64)>,
}

struct Attempt {
    chart: Chart,
    phase: Phase,
}

enum Phase {
    Checking(oneshot::Receiver<Permission>),
    Ready,
    Playing {
        next: Instant,
        latest: Arc<Mutex<Option<Tick>>>,
    },
    Finishing {
        permission: oneshot::Receiver<Permission>,
        result: PlayResult,
        reason: PlayEndReason,
        rule: RuleMode,
    },
}

impl WinitApp {
    /// Start the check at READY. Skin loading and held controls can delay it
    /// indefinitely after installation, while folder settings may still change.
    pub(super) fn prepare_playback_events(
        &mut self,
        start: Option<(AttemptId, u64)>,
    ) -> Permission {
        let events = self.integrations.playback.as_mut().ok_or(CancelReason::Unavailable)?;
        let active = self.play.active_play.as_ref().ok_or(CancelReason::LoadFailed)?;
        let running = &active.running;
        let session = running.gameplay.prepared_session().ok_or(CancelReason::LoadFailed)?;
        if !events.connected() || running.ir_privacy.disabled {
            return Err(CancelReason::Unavailable);
        }
        // Without the actual source, a different copy could authorize this play.
        let source = running.ir_privacy.source.as_deref().ok_or(CancelReason::Unavailable)?;
        if self.viewer_mode
            || self.result.last_play_session_mode != SessionMode::Normal
            || self.play.active_course.is_some()
            || self.play.practice_session.is_some()
            || self.select.autoplay_folder.is_some()
            || running.practice_mode
            || running.score_save_disabled
        {
            return Err(CancelReason::Settings);
        }
        let (chart, allow) = events.begin_check(session, start).ok_or(CancelReason::Settings)?;
        let source = Arc::<std::path::Path>::from(source);
        let proxy = self.event_proxy.clone();
        let deadline = tokio::time::Instant::now() + PRIVACY_TIMEOUT;
        tokio::spawn(async move {
            check_permission(allow, deadline, || async {
                Query::Playback { sha256: chart.sha256, source: Arc::clone(&source) }
                    .execute(&proxy)
                    .await
                    .map(|_| ())
            })
            .await;
        });
        Ok(())
    }

    pub(super) fn publish_playback_events(&mut self) {
        let Some(attempt) = self.integrations.playback.as_ref().and_then(|p| p.attempt.as_ref())
        else {
            return;
        };
        let finishing = matches!(attempt.phase, Phase::Finishing { .. });
        let start = attempt.chart.start;
        // Library settings are editable on the result screen, before a debounced save.
        let policy_changed = finishing && self.ir_folder_policy_changed();
        let Some(events) = &mut self.integrations.playback else { return };
        let active = self.play.active_play.as_ref();
        if policy_changed
            || self.viewer_mode
            || !events.connected()
            || active.is_some_and(|p| p.running.ir_privacy.disabled)
        {
            events.cancel();
            return;
        }
        // The result screen may have already released the active play.
        if finishing {
            events.poll_finished();
            return;
        }
        let Some(active) = active else { return events.cancel() };
        let game = &active.running.gameplay;
        let rejected = events.publish_frame(
            &game.session,
            self.play.play_ending.is_some(),
            || game.end_request_active(),
            game.published_snapshot(),
            game.result.as_ref().map(|result| &result.snapshot),
        );
        if let (Some((id, _)), Some(reason)) = (start, rejected) {
            self.reject_controlled_start(id, reason);
            return;
        }
        self.notice_control_ready();
    }
}

impl Publisher {
    fn begin_check(
        &mut self,
        session: &GameSession,
        start: Option<(AttemptId, u64)>,
    ) -> Option<(Chart, oneshot::Sender<Permission>)> {
        // Clear-only plays can still save the lamp and play count. Use the same
        // effective assist level as score history before publishing any events.
        if !session.result_assist().score_update_enabled()
            || session.replay_player.is_some()
            || session.autoplay.as_ref().is_some_and(|auto| auto.is_full())
        {
            return None;
        }
        let chart = Chart {
            sha256: session.chart.identity.file_sha256,
            length_ms: session.chart.end_time.0 / 1_000,
            rule: session.rule_mode,
            start,
        };
        let (allow, permission) = oneshot::channel();
        self.attempt = Some(Attempt { chart, phase: Phase::Checking(permission) });
        Some((chart, allow))
    }

    fn publish_frame(
        &mut self,
        session: &PlaySessionObservation,
        ending: bool,
        end_request_active: impl FnOnce() -> bool,
        frame: Option<&RenderSnapshot>,
        result: Option<&FinishSessionSnapshot>,
    ) -> Option<CancelReason> {
        // LR2 CONSTANT and a chosen AUTO SCRATCH branch can change eligibility
        // after READY. Check before consuming permission or sampling this frame.
        if !session.result_assist.score_update_enabled()
            || result.is_some_and(|snapshot| !snapshot.score_update_enabled())
        {
            self.cancel();
            return Some(CancelReason::Settings);
        }
        let state = session.state;
        let terminal = matches!(state, PlayState::Finished | PlayState::Failed);
        if ending && !terminal {
            self.cancel();
            return None;
        }
        if matches!(self.attempt, Some(Attempt { phase: Phase::Checking(_), .. })) {
            // Resolve the end before observe() can publish a score during shutdown.
            if terminal {
                self.finish(state, result);
                return None;
            }
            // The window may still see Playing after Esc. Keep the original check
            // and deadline in case the gameplay thread refuses the request.
            if end_request_active() {
                return None;
            }
        }
        let rejected = self.observe(
            frame.is_some_and(|snapshot| snapshot.time.0 >= 0),
            Instant::now(),
            |id| {
                frame.map(|snapshot| Tick {
                    play_id: id,
                    time_us: snapshot.time.0,
                    ex: snapshot.ex_score,
                    combo: snapshot.combo,
                    max_combo: snapshot.max_combo,
                    past_notes: snapshot.past_notes,
                    gauge: snapshot.gauge,
                    keys: 0,
                    gauge_type: None,
                })
            },
        );
        // Scores can settle during the outro, before the play really ends.
        if terminal {
            self.finish(state, result);
        }
        rejected
    }
}

// Drop a pending lookup on a retry or a policy change. Retry only contention
// with other users of the shared worker, never a privacy denial or I/O error.
async fn check_permission<F: Future<Output = Result<(), QueryError>>>(
    mut allow: oneshot::Sender<Permission>,
    deadline: tokio::time::Instant,
    mut lookup: impl FnMut() -> F,
) {
    let check = async {
        let mut delay = INTERVAL;
        loop {
            match lookup().await {
                Ok(()) => return Ok(()),
                Err(QueryError::Missing) => return Err(CancelReason::Unavailable),
                Err(QueryError::Busy) => {
                    // Avoid repeatedly waking the window while a drive is stalled.
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_millis(400));
                }
            }
        }
    };
    tokio::select! {
        _ = allow.closed() => {}
        checked = tokio::time::timeout_at(deadline, check) => {
            // A delayed task can see both the reply and the timer ready together.
            let result = match checked {
                Ok(result) if tokio::time::Instant::now() < deadline => result,
                _ => Err(CancelReason::Timeout),
            };
            let _ = allow.send(result);
        }
    }
}

fn poll_permission(permission: &mut oneshot::Receiver<Permission>) -> Option<Permission> {
    match permission.try_recv() {
        Ok(result) => Some(result),
        Err(oneshot::error::TryRecvError::Empty) => None,
        Err(oneshot::error::TryRecvError::Closed) => Some(Err(CancelReason::Unavailable)),
    }
}

impl Publisher {
    pub(super) fn connected(&self) -> bool {
        self.tx.as_ref().is_some_and(|tx| !tx.is_closed())
    }

    pub(super) fn ready_for(&self, id: AttemptId) -> Option<bool> {
        let attempt = self.attempt.as_ref()?;
        if attempt.chart.start?.0 != id {
            return None;
        }
        match attempt.phase {
            Phase::Checking(_) => Some(false),
            Phase::Ready => Some(true),
            Phase::Playing { .. } | Phase::Finishing { .. } => None,
        }
    }

    /// A cancelled load may still be accompanied by an unrelated result
    /// check. Withdraw only the observation prepared by this reservation.
    pub(super) fn withdraw_start(&mut self, id: AttemptId) {
        if self.ready_for(id).is_some() {
            self.cancel();
        }
    }

    pub(super) fn cancel_start(&mut self, id: AttemptId, reason: CancelReason) {
        self.withdraw_start(id);
        self.send(Event::Cancelled(id, reason));
    }

    fn send(&mut self, event: Event) {
        if let Some(tx) = &self.tx
            && tx.try_send(event).is_err()
        {
            // Never silently skip a lifecycle event and then send a later one.
            self.tx = None;
        }
    }

    pub(super) fn cancel(&mut self) {
        if let Some(Attempt { phase: Phase::Ready | Phase::Playing { .. }, .. }) =
            self.attempt.take()
        {
            self.send(Event::Aborted(self.last_id));
        }
    }

    fn observe(
        &mut self,
        started: bool,
        now: Instant,
        sample: impl FnOnce(PlayId) -> Option<Tick>,
    ) -> Option<CancelReason> {
        let attempt = self.attempt.as_mut()?;
        if let Phase::Checking(permission) = &mut attempt.phase {
            if let Err(reason) = poll_permission(permission)? {
                self.attempt = None;
                return Some(reason);
            }
            self.last_id.0 += 1;
            attempt.phase = Phase::Ready;
            let chart = attempt.chart;
            self.send(Event::Ready(self.last_id, chart));
        }
        if started
            && let Some(Attempt { phase, .. }) = &mut self.attempt
            && matches!(phase, Phase::Ready)
        {
            *phase = Phase::Playing { next: now, latest: Arc::default() };
            self.send(Event::Started(self.last_id));
        }
        let Some(Attempt { phase: Phase::Playing { next, latest }, .. }) = &mut self.attempt else {
            return None;
        };
        if now < *next {
            return None;
        }
        *next = now + INTERVAL;
        // One queue entry per outstanding sample. Updating it cannot overtake
        // the terminal event or overwrite a different play's sample.
        let mut slot = latest.try_lock().ok()?;
        let tick = sample(self.last_id)?;
        if slot.replace(tick).is_some() {
            return None;
        }
        // Reserve without waiting, then release the sample before waking the
        // reader. A full queue must not leave an unqueued sample in the slot.
        let Some(permit) = self.tx.as_ref().and_then(|tx| tx.try_reserve().ok()) else {
            *slot = None;
            return None;
        };
        drop(slot);
        permit.send(Event::Progress(Arc::clone(latest)));
        None
    }

    fn finish(&mut self, state: PlayState, snapshot: Option<&FinishSessionSnapshot>) {
        let Some(snapshot) = snapshot else { return self.cancel() };
        if snapshot.manually_stopped() {
            return self.cancel();
        }
        let reason = if state == PlayState::Failed {
            PlayEndReason::Failed
        } else {
            PlayEndReason::Finished
        };
        match self.attempt.take() {
            Some(Attempt { chart, phase: Phase::Checking(permission) }) => {
                // Keep the original check and deadline, not the session or its chart data.
                // Commit the next id only after permission is granted.
                let result = result_for_play(PlayId(self.last_id.0 + 1), snapshot.helper_result());
                self.attempt = Some(Attempt {
                    chart,
                    phase: Phase::Finishing {
                        permission,
                        result,
                        reason,
                        rule: snapshot.rule_mode(),
                    },
                });
            }
            Some(Attempt { phase: Phase::Playing { .. }, .. }) => {
                let result = result_for_play(self.last_id, snapshot.helper_result());
                self.send(Event::Finished(result, reason, snapshot.rule_mode()));
            }
            Some(Attempt { phase: Phase::Ready, .. }) => self.send(Event::Aborted(self.last_id)),
            other => self.attempt = other,
        }
    }

    fn poll_finished(&mut self) {
        let Some(Attempt { chart, phase: Phase::Finishing { permission, result, reason, rule } }) =
            &mut self.attempt
        else {
            return;
        };
        match poll_permission(permission) {
            None => return,
            Some(Err(_)) => {}
            Some(Ok(())) => {
                // Reserve the whole sequence before making this short play visible.
                if let Some(permits) = self.tx.as_ref().and_then(|tx| tx.try_reserve_many(3).ok()) {
                    self.last_id = result.play_id;
                    let events = [
                        Event::Ready(self.last_id, *chart),
                        Event::Started(self.last_id),
                        Event::Finished(result.clone(), *reason, *rule),
                    ];
                    for (permit, event) in permits.zip(events) {
                        permit.send(event);
                    }
                } else {
                    self.tx = None;
                }
            }
        }
        self.attempt = None;
    }
}

fn result_for_play(play_id: PlayId, result: &bmz_gameplay::result::PlayResult) -> PlayResult {
    let score = &result.score;
    let j = &score.judges;
    PlayResult {
        play_id,
        ex: score.ex_score(),
        max_combo: score.max_combo,
        bp: result.record_bp(),
        counts: [
            j.fast_pgreat + j.slow_pgreat,
            j.fast_great + j.slow_great,
            j.fast_good + j.slow_good,
            j.fast_bad + j.slow_bad,
            j.fast_poor + j.slow_poor,
            j.fast_empty_poor + j.slow_empty_poor,
        ],
        clear: result.clear_type as u8,
        gauge: result.gauge_value,
        score_rate: score.ex_score_rate(result.total_notes) * 100.0,
    }
}
