//! What the wire format does with unknown, missing and broken input.

use bmz_arena_proto::{
    AbortReason, AttemptBody, AttemptId, ErrorCode, PeerMessage, PlayEndReason, PlayId, PlayResult,
    RoomRules,
};
use serde_json::{Value, json};

fn result_with(gauge: f32, score_rate: f32) -> PeerMessage {
    PeerMessage::Attempt {
        attempt_id: AttemptId(1),
        body: AttemptBody::Result(PlayResult {
            play_id: PlayId(1),
            ex: 0,
            max_combo: 0,
            bp: 0,
            counts: [0; 6],
            clear: 0,
            gauge,
            score_rate,
        }),
    }
}

type Edit = Box<dyn Fn(&mut Value)>;

fn state_json() -> Value {
    json!({
        "type": "state",
        "session_id": "0000000000000001",
        "host_seq": 5,
        "host": 1,
        "settings": { "pick": "alternate", "rounds": 3 },
        "rules": { "rules_revision": 1 },
        "round": 1,
        "picker": 1,
        "phase": "idle",
        "attempt": null,
        "seats": [{
            "seat": 1, "name": "a", "link": "connected", "caps_ok": true, "scene": "select",
            "can_start": true, "busy": null, "have": null, "ready": false, "start": null,
            "result": null
        }],
        "scores": [],
        "draws": 0,
        "history": [],
        "notice": null
    })
}

#[test]
fn the_baseline_state_reads() {
    let state: PeerMessage = serde_json::from_value(state_json()).expect("baseline");
    assert!(matches!(state, PeerMessage::State(_)));
}

/// Unknown fields anywhere in a `State` are ignored (holds).
#[test]
fn unknown_fields_in_a_state_are_ignored() {
    let mut v = state_json();
    v["future"] = json!(1);
    v["seats"][0]["future"] = json!({"x": 1});
    v["settings"]["future"] = json!(true);
    assert!(serde_json::from_value::<PeerMessage>(v).is_ok());
}

/// A new value of any enum inside `State` except `ErrorCode` makes the whole `State` unreadable,
/// because only `ErrorCode`, `PlayEndReason` and `PeerMessage` have a catch-all. Section 12.4
/// (spectators, multiplayer) is likely to add values to `Phase`, `SeatLink`, `SeatStart` or
/// `PickMode`; an older member then never adopts another `State`.
#[test]
fn a_new_enum_value_in_a_state_does_not_drop_the_whole_state() {
    let cases: Vec<(&str, Edit)> = vec![
        ("phase", Box::new(|v: &mut Value| v["phase"] = json!("spectating"))),
        ("link", Box::new(|v: &mut Value| v["seats"][0]["link"] = json!("spectator"))),
        ("scene", Box::new(|v: &mut Value| v["seats"][0]["scene"] = json!("config"))),
        ("start", Box::new(|v: &mut Value| v["seats"][0]["start"] = json!("rewinding"))),
        ("pick", Box::new(|v: &mut Value| v["settings"]["pick"] = json!("random"))),
        (
            "notice_code (holds)",
            Box::new(|v: &mut Value| {
                v["notice"] = json!({"code": "future_code"});
            }),
        ),
    ];
    let mut broken = Vec::new();
    for (name, edit) in cases {
        let mut v = state_json();
        edit(&mut v);
        if serde_json::from_value::<PeerMessage>(v).is_err() {
            broken.push(name);
        }
    }
    assert!(broken.is_empty(), "a new value of {broken:?} drops the whole State");
}

/// A `Status` with a new scene is unreadable: the host keeps the old scene of that seat.
#[test]
fn a_new_scene_in_a_status_reads() {
    let v = json!({"type": "status", "scene": "config", "can_start": false});
    let back = serde_json::from_value::<PeerMessage>(v);
    assert!(back.is_ok(), "{back:?}");
}

/// Holds: unknown message types, unknown error codes and unknown end reasons fall back.
#[test]
fn catch_alls_hold() {
    let m: PeerMessage = serde_json::from_value(json!({"type": "future", "x": 1})).unwrap();
    assert_eq!(m, PeerMessage::Unknown);
    let m: PeerMessage = serde_json::from_value(json!({"type": "attempt", "attempt_id": 3, "x": 1,
               "body": {"type": "abort", "reason": {"code": "future_code"}, "x": 1}}))
    .unwrap();
    assert_eq!(
        m,
        PeerMessage::Attempt {
            attempt_id: AttemptId(3),
            body: AttemptBody::Abort {
                reason: AbortReason { code: ErrorCode::Unknown, seat: None, stage: None }
            }
        }
    );
    let m: PeerMessage = serde_json::from_value(json!({"type": "attempt", "attempt_id": 3,
        "body": {"type": "play_end", "play_id": 4, "reason": "retired"}}))
    .unwrap();
    assert!(matches!(
        m,
        PeerMessage::Attempt {
            body: AttemptBody::PlayEnd { reason: PlayEndReason::Unknown, .. },
            ..
        }
    ));
    // A body this version does not know is read as `Unknown`, not as an error.
    let m: PeerMessage = serde_json::from_value(
        json!({"type": "attempt", "attempt_id": 3, "body": {"type": "future_body", "x": 1}}),
    )
    .unwrap();
    assert_eq!(m, PeerMessage::Attempt { attempt_id: AttemptId(3), body: AttemptBody::Unknown });
    let rules: RoomRules =
        serde_json::from_value(json!({"rules_revision": 2, "options": {"future": 1}})).unwrap();
    assert_eq!(rules.rules_revision, 2);
}

/// Holds: every prefix of every message, and type confusion, is an error and never a panic.
#[test]
fn truncated_and_mistyped_input_never_panics() {
    let samples = vec![
        state_json().to_string(),
        serde_json::to_string(&result_with(1.0, 2.0)).unwrap(),
        r#"{"type":"attempt","attempt_id":1,"body":{"type":"judges","play_id":2,"batch":0,"events":[[1,2,3,4,5,6,true,null],[1,2,3,4,5,6,true,7,8,9]]}}"#.to_string(),
        r#"{"type":"attempt","attempt_id":1,"body":{"type":"play_start","play_id":1,"chart":{"sha256":"a","title":"t","key_mode":"7k"},"total_notes":1,"arrange":"","arrange_2p":"","double_option":"","seed":1,"ln_policy":"","rule_mode":"","gauge":"","end_time_us":1,"lane_count":8,"scratch_lanes":[],"layout_hash":"","notes":[[1,2,3,4,5,6,7]]}}"#.to_string(),
    ];
    for text in &samples {
        for cut in 0..text.len() {
            if text.is_char_boundary(cut) {
                let _ = serde_json::from_str::<PeerMessage>(&text[..cut]);
            }
        }
    }
    for bad in [
        json!({"type": "state"}),
        json!({"type": "attempt", "attempt_id": -1, "body": {"type": "judges"}}),
        json!({"type": "attempt", "attempt_id": 1,
               "body": {"type": "judges", "play_id": 1, "batch": 0, "events": [[1]]}}),
        json!({"type": "attempt", "attempt_id": 1,
               "body": {"type": "ready", "request_id": "x", "ready": true}}),
        json!({"type": "hello", "protocol": 1e40, "version": "", "name": ""}),
        json!({"type": 5}),
        json!([1, 2, 3]),
    ] {
        let _ = serde_json::from_value::<PeerMessage>(bad);
    }
    // The full PlayStart sample above (with 7-element notes) is accepted: extra elements are skipped.
    assert!(serde_json::from_str::<PeerMessage>(&samples[3]).is_ok());
}
