use super::{Arc, Chart, Mutex, PlayEndReason, PlayId, PlayResult, RuleMode, Tick};
use crate::storage::common::hash_to_hex;
use serde_json::{Value, json};

pub(in crate::app) enum Event {
    Ready(PlayId, Chart),
    Started(PlayId),
    Progress(Arc<Mutex<Option<Tick>>>),
    Finished(PlayResult, PlayEndReason, RuleMode),
    Aborted(PlayId),
}

impl Event {
    // Keep the local API an explicit allow-list. In particular, Arena's Tick
    // includes the pressed lanes and must never be serialized wholesale.
    pub(in crate::app) fn into_json(self) -> Value {
        match self {
            Self::Ready(id, chart) => json!({
                "event":"ready", "play_id":id, "sha256":hash_to_hex(&chart.sha256),
                "length_ms":chart.length_ms, "rule_mode":chart.rule.as_str(),
            }),
            Self::Started(id) => json!({"event":"started","play_id":id}),
            Self::Progress(latest) => {
                let tick = latest
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .expect("one queued event per occupied progress slot");
                json!({
                    "event":"progress","play_id":tick.play_id, "time_ms":tick.time_us / 1_000,
                    "ex_score":tick.ex, "combo":tick.combo,
                })
            }
            Self::Finished(result, reason, rule) => json!({
                "event":"finished","play_id":result.play_id, "rule_mode":rule.as_str(),
                "reason":reason, "ex_score":result.ex, "max_combo":result.max_combo,
                "bp":result.bp, "counts":result.counts, "clear":result.clear,
            }),
            Self::Aborted(id) => json!({"event":"aborted","play_id":id}),
        }
    }
}
