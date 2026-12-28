//! Read-only observations of ordinary single-chart plays. No work is added
//! to the gameplay or audio thread. Only the socket task builds JSON.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bmz_arena_proto::{PlayEndReason, PlayId, PlayResult, Tick};
use bmz_gameplay::rule::RuleMode;
use bmz_gameplay::session::PlayState;
use tokio::sync::{mpsc, oneshot};

use super::WinitApp;
use super::chart_query::{Query, QueryError};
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
}

struct Attempt {
    chart: Chart,
    phase: Phase,
}

enum Phase {
    Checking(oneshot::Receiver<()>),
    Ready,
    Playing { next: Instant, latest: Arc<Mutex<Option<Tick>>> },
}

impl WinitApp {
    /// Start the check at READY. Skin loading and held controls can delay it
    /// indefinitely after installation, while folder settings may still change.
    pub(super) fn prepare_playback_events(&mut self) {
        let Some(events) = &mut self.integrations.playback else { return };
        let Some(active) = &self.play.active_play else { return };
        let running = &active.running;
        let Some(session) = running.gameplay.prepared_session() else { return };
        if !events.connected()
            || self.viewer_mode
            || self.result.last_play_session_mode != SessionMode::Normal
            || self.play.active_course.is_some()
            || self.play.practice_session.is_some()
            || self.select.autoplay_folder.is_some()
            || running.practice_mode
            || running.score_save_disabled
            || running.ir_privacy.disabled
            || session.replay_player.is_some()
            || session.autoplay.as_ref().is_some_and(|auto| auto.is_full())
        {
            return;
        }
        let chart = Chart {
            sha256: session.chart.identity.file_sha256,
            length_ms: session.chart.end_time.0 / 1_000,
            rule: session.rule_mode,
        };
        // The play's own IR flag only covers its source. Query::Lookup also
        // checks every registered copy, including disabled song roots.
        let (allow, permission) = oneshot::channel();
        events.attempt = Some(Attempt { chart, phase: Phase::Checking(permission) });
        let proxy = self.event_proxy.clone();
        tokio::spawn(async move {
            check_permission(allow, PRIVACY_TIMEOUT, || async {
                Query::Lookup(chart.sha256).execute(&proxy).await.map(|_| ())
            })
            .await;
        });
    }

    pub(super) fn publish_playback_events(&mut self) {
        let Some(events) = &mut self.integrations.playback else { return };
        if events.attempt.is_none() {
            return;
        }
        let Some(active) = &self.play.active_play else {
            events.cancel();
            return;
        };
        let running = &active.running;
        if running.ir_privacy.disabled || self.viewer_mode || !events.connected() {
            events.cancel();
            return;
        }
        let game = &running.gameplay;
        let state = game.session.state;
        let terminal = matches!(state, PlayState::Finished | PlayState::Failed);
        if self.play.play_ending.is_some() && !terminal {
            events.cancel();
            return;
        }
        let frame = game.published_snapshot();
        events.observe(frame.is_some_and(|snapshot| snapshot.time.0 >= 0), Instant::now(), |id| {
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
        });
        // Scores can settle during the outro, before the play really ends.
        if terminal {
            events.finish(state, game.result.as_ref().map(|result| &result.snapshot));
        }
    }
}

// Drop a pending lookup on a retry or a policy change. Retry only contention
// with other users of the shared worker, never a privacy denial or I/O error.
async fn check_permission<F: Future<Output = Result<(), QueryError>>>(
    mut allow: oneshot::Sender<()>,
    limit: Duration,
    mut lookup: impl FnMut() -> F,
) {
    let check = async {
        let mut delay = INTERVAL;
        loop {
            match lookup().await {
                Ok(()) => return true,
                Err(QueryError::Missing) => return false,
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
        checked = tokio::time::timeout(limit, check) => {
            if matches!(checked, Ok(true)) {
                let _ = allow.send(());
            }
        }
    }
}

impl Publisher {
    fn connected(&self) -> bool {
        self.tx.as_ref().is_some_and(|tx| !tx.is_closed())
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
    ) {
        let Some(attempt) = &mut self.attempt else { return };
        if let Phase::Checking(permission) = &mut attempt.phase {
            match permission.try_recv() {
                Ok(()) => {}
                Err(oneshot::error::TryRecvError::Empty) => return,
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.attempt = None;
                    return;
                }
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
            return;
        };
        if now < *next {
            return;
        }
        *next = now + INTERVAL;
        // One queue entry per outstanding sample. Updating it cannot overtake
        // the terminal event or overwrite a different play's sample.
        let Ok(mut slot) = latest.try_lock() else { return };
        let Some(tick) = sample(self.last_id) else { return };
        if slot.replace(tick).is_some() {
            return;
        }
        // Reserve without waiting, then release the sample before waking the
        // reader. A full queue must not leave an unqueued sample in the slot.
        let Some(permit) = self.tx.as_ref().and_then(|tx| tx.try_reserve().ok()) else {
            *slot = None;
            return;
        };
        drop(slot);
        permit.send(Event::Progress(Arc::clone(latest)));
    }

    fn finish(&mut self, state: PlayState, snapshot: Option<&FinishSessionSnapshot>) {
        let Some(snapshot) = snapshot else { return self.cancel() };
        if snapshot.manually_stopped()
            || !matches!(self.attempt, Some(Attempt { phase: Phase::Playing { .. }, .. }))
        {
            return self.cancel();
        }
        self.attempt = None;
        let reason = if state == PlayState::Failed {
            PlayEndReason::Failed
        } else {
            PlayEndReason::Finished
        };
        let result = result_for_play(self.last_id, snapshot.helper_result());
        self.send(Event::Finished(result, reason, snapshot.rule_mode()));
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
