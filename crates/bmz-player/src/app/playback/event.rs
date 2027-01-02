use super::{
    Arc, AttemptId, CancelReason, Chart, Mutex, PlayEndReason, PlayId, PlayResult, RuleMode, Tick,
};
use crate::storage::common::hash_to_hex;
use serde::Serialize;

pub(in crate::app) enum Event {
    Ready(PlayId, Chart),
    Started(PlayId),
    Progress(Arc<Mutex<Option<Tick>>>),
    Finished(PlayResult, PlayEndReason, RuleMode),
    Aborted(PlayId),
    Cancelled(AttemptId, CancelReason),
}

// Serialize only these fields directly into the connection's output buffer.
// Arena's Tick also contains pressed lanes and must never go on the wire here.
#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Message {
    Ready {
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<AttemptId>,
        #[serde(skip_serializing_if = "Option::is_none")]
        lead_ms: Option<u64>,
        play_id: PlayId,
        sha256: String,
        length_ms: i64,
        rule_mode: &'static str,
    },
    Started {
        play_id: PlayId,
    },
    Progress {
        play_id: PlayId,
        time_ms: i64,
        ex_score: u32,
        combo: u32,
    },
    Finished {
        play_id: PlayId,
        rule_mode: &'static str,
        reason: PlayEndReason,
        ex_score: u32,
        max_combo: u32,
        bp: u32,
        counts: [u32; 6],
        clear: u8,
    },
    Aborted {
        play_id: PlayId,
    },
    Cancelled {
        id: AttemptId,
        reason: CancelReason,
    },
}

impl Event {
    pub(in crate::app) fn into_message(self) -> impl Serialize {
        match self {
            Self::Ready(play_id, chart) => Message::Ready {
                request_id: chart.start.map(|(id, _)| id),
                lead_ms: chart.start.map(|(_, lead)| lead),
                play_id,
                sha256: hash_to_hex(&chart.sha256),
                length_ms: chart.length_ms,
                rule_mode: chart.rule.as_str(),
            },
            Self::Started(play_id) => Message::Started { play_id },
            Self::Progress(latest) => {
                let tick = latest
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .expect("one queued event per occupied progress slot");
                Message::Progress {
                    play_id: tick.play_id,
                    time_ms: tick.time_us / 1_000,
                    ex_score: tick.ex,
                    combo: tick.combo,
                }
            }
            Self::Finished(result, reason, rule) => Message::Finished {
                play_id: result.play_id,
                rule_mode: rule.as_str(),
                reason,
                ex_score: result.ex,
                max_combo: result.max_combo,
                bp: result.bp,
                counts: result.counts,
                clear: result.clear,
            },
            Self::Aborted(play_id) => Message::Aborted { play_id },
            Self::Cancelled(id, reason) => Message::Cancelled { id, reason },
        }
    }
}
