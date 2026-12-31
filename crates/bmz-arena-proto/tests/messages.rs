//! Round trips and tolerance of the peer messages.

use bmz_arena_proto::*;
use serde_json::{Value, json};

fn chart() -> ChartInfo {
    ChartInfo {
        sha256: "a".repeat(64),
        md5: "b".repeat(32),
        title: "title".into(),
        subtitle: "sub".into(),
        artist: "artist".into(),
        key_mode: "7k".into(),
        level: Some(12),
    }
}

fn options() -> PlayOptions {
    PlayOptions {
        arrange: "random".into(),
        arrange_2p: String::new(),
        double_option: "off".into(),
        rule_mode: "beatoraja".into(),
        ln_mode: "auto".into(),
        srandom_algorithm: Some("normal".into()),
        constant: false,
        extras: Default::default(),
        sides: 1,
    }
}

fn start() -> PlayStart {
    PlayStart {
        played_ln: Default::default(),
        sides: 1,
        play_id: PlayId(7),
        chart: chart(),
        total_notes: 2,
        arrange: "random".into(),
        arrange_2p: String::new(),
        double_option: "off".into(),
        seed: 123,
        ln_policy: "auto".into(),
        rule_mode: "beatoraja".into(),
        gauge: "hard".into(),
        srandom_algorithm: Some("normal".into()),
        constant: true,
        extras: Default::default(),
        end_time_us: 5_000_000,
        lane_count: 8,
        scratch_lanes: vec![0],
        layout_hash: "c".repeat(64),
        lane_hash: Some("d".repeat(64)),
        branch_hash: branch_hash(&[], &[]),
        notes: vec![
            LayoutNote { id: 0, time_us: 1_000_000, lane: 1, kind: 0, end_time_us: 0 },
            LayoutNote { id: 1, time_us: 2_000_000, lane: 2, kind: 1, end_time_us: 2_500_000 },
        ],
    }
}

fn seat_result() -> SeatResult {
    SeatResult {
        play_id: PlayId(7),
        ex: 10,
        max_ex: 20,
        rule_mode: "beatoraja".into(),
        ln_policy: "auto".into(),
        clear: Some(5),
        forfeited: false,
        play: Default::default(),
    }
}

/// The two seats of a duel with the entries the relay gave them.
fn participants() -> Vec<Participant> {
    vec![
        Participant { seat: 1, membership_id: MembershipId(3) },
        Participant { seat: 2, membership_id: MembershipId(4) },
    ]
}

fn tally() -> Vec<Score> {
    vec![Score { seat: 1, wins: 2 }, Score { seat: 2, wins: 0 }]
}

fn state() -> RoomState {
    RoomState {
        session_id: SessionId::from_u64(0xabc),
        host_seq: 3,
        host: 1,
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
        round: 1,
        picker: 1,
        phase: Phase::Starting,
        attempt: Some(AttemptView {
            attempt_id: AttemptId(2),
            chart: chart(),
            rules_revision: 1,
            stage: Some(StartStage::Loading),
            players: vec![1, 2],
            outcome: Some(Outcome::Void {
                reason: AbortReason {
                    code: ErrorCode::Timeout,
                    seat: Some(2),
                    stage: Some(StartStage::Released),
                },
            }),
            participants: participants(),
            picker: Some(1),
        }),
        seats: vec![SeatView {
            seat: 1,
            name: "host".into(),
            link: SeatLink::Connected,
            caps_ok: true,
            scene: Scene::Select,
            can_start: true,
            busy: None,
            extras: PlayExtras { freq: 2, ..Default::default() },
            play: Some(SeatPlay { branch: 1, ..Default::default() }),
            have: Some(true),
            ready: true,
            start: Some(SeatStart::Held),
            result: Some(seat_result()),
        }],
        scores: vec![Score { seat: 1, wins: 1 }],
        draws: 0,
        history: vec![RoundRecord {
            attempt_id: AttemptId(2),
            round: 1,
            chart: chart(),
            outcome: Outcome::Decided { winner: Some(1), forfeits: vec![2] },
            results: vec![(1, seat_result())],
            participants: participants(),
            scores: Some(tally()),
        }],
        last_settled: Some(SettledRecord {
            attempt_id: AttemptId(3),
            outcome: Outcome::Void {
                reason: AbortReason { code: ErrorCode::Interrupted, seat: None, stage: None },
            },
            results: vec![(1, seat_result())],
            participants: participants(),
            standing: Some(Standing { round: 2, scores: tally() }),
        }),
        notice: None,
    }
}

fn all_messages() -> Vec<PeerMessage> {
    let a = AttemptId(2);
    let p = PlayId(7);
    let reason = AbortReason { code: ErrorCode::NotInSelect, seat: Some(1), stage: None };
    let record = RoundRecord {
        attempt_id: a,
        round: 1,
        chart: chart(),
        outcome: Outcome::Decided { winner: Some(1), forfeits: vec![] },
        results: vec![(1, seat_result())],
        participants: participants(),
        scores: Some(tally()),
    };
    let at = |body| PeerMessage::Attempt { attempt_id: a, body };
    vec![
        PeerMessage::Hello {
            protocol: PROTOCOL,
            version: "1.0".into(),
            name: "n".into(),
            caps: vec![cap::START_TRANSACTION.into(), cap::ROOM_OPTIONS.into()],
        },
        PeerMessage::Status {
            scene: Scene::Play,
            can_start: false,
            reason: Some(ErrorCode::Busy),
            extras: PlayExtras {
                freq: 3,
                assists: assist::EXTRA_NOTE,
                key_mode_conversion: KeyConversion::SevenToNine,
            },
        },
        PeerMessage::State(state()),
        PeerMessage::Sync { id: 3, request_id: Some(11) },
        PeerMessage::SyncDone { id: 3, host_seq: 9 },
        PeerMessage::Beat { host_seq: 9 },
        PeerMessage::Propose {
            request_id: 1,
            session_id: SessionId::from_u64(5),
            round: 1,
            chart: chart(),
            options: options(),
            ready: true,
        },
        PeerMessage::ActionResult {
            request_id: 3,
            ok: false,
            error: Some(ErrorCode::StaleState),
            host_seq: 9,
            attempt_id: None,
        },
        at(AttemptBody::Cancel { request_id: 2 }),
        at(AttemptBody::Ready { request_id: 3, ready: true, options: Some(options()) }),
        at(AttemptBody::Have { available: false, reason: Some(ErrorCode::ChartNotFound) }),
        at(AttemptBody::Prepare {
            sha256: "a".repeat(64),
            rules_revision: 3,
            players: vec![1, 2],
            seed: 99,
            bms_random_seed: 1 << 40,
        }),
        at(AttemptBody::Prepared),
        at(AttemptBody::StartFailed { stage: StartStage::Loading, error: ErrorCode::LoadFailed }),
        at(AttemptBody::Load),
        at(AttemptBody::StartReady { play_id: p }),
        at(AttemptBody::Release { lead_ms: 2000 }),
        at(AttemptBody::Started { play_id: p }),
        at(AttemptBody::Abort { reason }),
        at(AttemptBody::Aborted),
        at(AttemptBody::PlayStart(start())),
        at(AttemptBody::Judges {
            play_id: p,
            batch: 0,
            events: vec![JudgeEvent {
                seq: 1,
                time_us: 1_000_000,
                lane: 1,
                judge: 0,
                side: 0,
                delta_us: -3,
                advances: true,
                note_id: Some(0),
            }],
        }),
        at(AttemptBody::Tick(Tick {
            play_id: p,
            time_us: 5,
            ex: 4,
            combo: 2,
            max_combo: 2,
            past_notes: 2,
            gauge: 55.5,
            keys: 3,
            gauge_type: Some("hard".into()),
        })),
        at(AttemptBody::PlayEnd { play_id: p, reason: PlayEndReason::Failed }),
        at(AttemptBody::Result(PlayResult {
            play_id: p,
            ex: 4,
            max_combo: 2,
            bp: 0,
            counts: [2, 0, 0, 0, 0, 0],
            clear: 5,
            gauge: 80.0,
            score_rate: 100.0,
        })),
        PeerMessage::Settled { attempt_id: a, record },
        PeerMessage::SettledAck { attempt_id: a },
        PeerMessage::Ping { id: 1 },
        PeerMessage::Pong { id: 1 },
    ]
}

#[test]
fn peer_messages_round_trip() {
    let all = all_messages();
    assert_eq!(all.len(), 29, "every message and body type is covered once");
    let mut types = std::collections::BTreeSet::new();
    for message in all {
        let text = serde_json::to_string(&message).expect("serialize");
        let value: Value = serde_json::from_str(&text).expect("json");
        let ty = value["type"].as_str().expect("type tag").to_string();
        assert!(ty.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "type is snake_case: {ty}");
        let key = match value.get("body") {
            Some(body) => format!("{ty}/{}", body["type"].as_str().expect("body tag")),
            None => ty,
        };
        types.insert(key);
        let back: PeerMessage = serde_json::from_str(&text).expect("deserialize");
        assert_eq!(back, message, "{text}");
    }
    assert_eq!(types.len(), 29);
}

#[test]
fn attempt_messages_carry_their_body_in_one_envelope() {
    let value = serde_json::to_value(PeerMessage::Attempt {
        attempt_id: AttemptId(3),
        body: AttemptBody::Release { lead_ms: 2000 },
    })
    .expect("value");
    assert_eq!(
        value,
        json!({"type":"attempt","attempt_id":3,"body":{"type":"release","lead_ms":2000}})
    );
    let play = serde_json::to_value(PeerMessage::Attempt {
        attempt_id: AttemptId(2),
        body: AttemptBody::PlayStart(start()),
    })
    .expect("value");
    assert_eq!(play["body"]["play_id"], 7);
    assert_eq!(play["body"]["notes"][1], json!([1, 2_000_000, 2, 1, 2_500_000]));
    assert!(play.get("session_id").is_none(), "an attempt message carries no session id");
}

#[test]
fn unknown_body_is_read_as_unknown() {
    let message: PeerMessage =
        serde_json::from_str(r#"{"type":"attempt","attempt_id":3,"body":{"type":"future","x":1}}"#)
            .expect("unknown body");
    assert_eq!(
        message,
        PeerMessage::Attempt { attempt_id: AttemptId(3), body: AttemptBody::Unknown }
    );
}

#[test]
fn settled_and_beat_have_their_documented_shape() {
    let beat = serde_json::to_value(PeerMessage::Beat { host_seq: 4 }).expect("value");
    assert_eq!(beat, json!({"type":"beat","host_seq":4}));
    let ack =
        serde_json::to_value(PeerMessage::SettledAck { attempt_id: AttemptId(5) }).expect("value");
    assert_eq!(ack, json!({"type":"settled_ack","attempt_id":5}));
}

#[test]
fn unknown_message_and_fields_are_tolerated() {
    let unknown: PeerMessage =
        serde_json::from_str(r#"{"type":"future_thing","x":1}"#).expect("unknown type");
    assert_eq!(unknown, PeerMessage::Unknown);
    let hello: PeerMessage = serde_json::from_str(
        r#"{"type":"hello","protocol":1,"version":"v","name":"n","caps":[],"future":{"a":1}}"#,
    )
    .expect("unknown field");
    assert!(matches!(hello, PeerMessage::Hello { protocol: 1, .. }));
}

#[test]
fn error_code_unknown_falls_back() {
    let message: PeerMessage = serde_json::from_str(
        r#"{"type":"action_result","request_id":1,"ok":false,"error":"future_code","host_seq":1}"#,
    )
    .expect("unknown code");
    assert!(matches!(message, PeerMessage::ActionResult { error: Some(ErrorCode::Unknown), .. }));
    let end: PlayEndReason = serde_json::from_str(r#""something_new""#).expect("unknown reason");
    assert_eq!(end, PlayEndReason::Unknown);
}

#[test]
fn session_id_is_sixteen_lowercase_hex_digits() {
    let id = SessionId::from_u64(0x1f);
    assert_eq!(id.0, "000000000000001f");
    assert!(id.is_valid());
    assert!(!SessionId("ABCDEF0123456789".into()).is_valid());
    assert!(!SessionId("123".into()).is_valid());
    assert_eq!(serde_json::to_string(&id).expect("json"), "\"000000000000001f\"");
    assert_eq!(serde_json::to_string(&AttemptId(4)).expect("json"), "4");
}

#[test]
fn applied_options_come_from_the_play_start() {
    let applied = start().applied_options();
    assert_eq!(applied.ln_mode, "auto");
    assert_eq!(applied.srandom_algorithm.as_deref(), Some("normal"));
    assert!(applied.constant);
}

#[test]
fn old_play_start_without_new_fields_still_reads() {
    let mut value = serde_json::to_value(start()).expect("value");
    let object = value.as_object_mut().expect("object");
    object.remove("srandom_algorithm");
    object.remove("constant");
    object.remove("branch_hash");
    let back: PlayStart = serde_json::from_value(value).expect("read");
    assert_eq!(back.srandom_algorithm, None);
    assert!(!back.constant);
    assert_eq!(back.branch_hash, "");
}

#[test]
fn sync_carries_its_id_and_the_request_it_names() {
    let value =
        serde_json::to_value(PeerMessage::Sync { id: 2, request_id: Some(7) }).expect("value");
    assert_eq!(value, json!({"type":"sync","id":2,"request_id":7}));
    let done = serde_json::to_value(PeerMessage::SyncDone { id: 2, host_seq: 5 }).expect("value");
    assert_eq!(done, json!({"type":"sync_done","id":2,"host_seq":5}));
    let back: PeerMessage = serde_json::from_value(value).expect("read");
    assert_eq!(back, PeerMessage::Sync { id: 2, request_id: Some(7) });
}

#[test]
fn a_bare_sync_still_reads() {
    let message: PeerMessage = serde_json::from_str(r#"{"type":"sync"}"#).expect("bare sync");
    assert_eq!(message, PeerMessage::Sync { id: 0, request_id: None });
}

#[test]
fn an_action_result_carries_the_attempt_it_made() {
    let made = PeerMessage::ActionResult {
        request_id: 4,
        ok: true,
        error: None,
        host_seq: 8,
        attempt_id: Some(AttemptId(6)),
    };
    let value = serde_json::to_value(&made).expect("value");
    assert_eq!(value["attempt_id"], 6);
    let back: PeerMessage = serde_json::from_value(value).expect("read");
    assert_eq!(back, made);
    let none = serde_json::to_value(PeerMessage::ActionResult {
        request_id: 4,
        ok: true,
        error: None,
        host_seq: 8,
        attempt_id: None,
    })
    .expect("value");
    assert!(none.get("attempt_id").is_none(), "an absent attempt id is not written");
    let old: PeerMessage =
        serde_json::from_str(r#"{"type":"action_result","request_id":1,"ok":true,"host_seq":1}"#)
            .expect("old form");
    assert!(matches!(old, PeerMessage::ActionResult { attempt_id: None, .. }));
}

/// Review 4: `RoundRecord.attempt_id` and `RoomState.last_settled` were added without a new
/// `PROTOCOL` (2 is unreleased). A state without them still reads (0 and `None`), and a filled
/// one carries `last_settled` as documented and round-trips.
#[test]
fn a_state_without_the_settlement_fields_still_reads() {
    let mut value = serde_json::to_value(state()).unwrap();
    let object = value.as_object_mut().unwrap();
    assert!(object.remove("last_settled").is_some(), "the filled state writes it");
    for record in object.get_mut("history").unwrap().as_array_mut().unwrap() {
        assert!(record.as_object_mut().unwrap().remove("attempt_id").is_some());
    }
    let read: RoomState = serde_json::from_value(value).unwrap();
    assert_eq!(read.last_settled, None);
    assert_eq!(read.history[0].attempt_id, AttemptId(0));
}

#[test]
fn last_settled_has_its_documented_shape_and_is_not_written_when_empty() {
    let json = serde_json::to_value(state()).unwrap();
    let last = &json["last_settled"];
    assert_eq!(last["attempt_id"], 3);
    assert_eq!(last["outcome"]["type"], "void");
    assert_eq!(json["history"][0]["attempt_id"], 2);
    let mut empty = state();
    empty.last_settled = None;
    assert!(serde_json::to_value(empty).unwrap().get("last_settled").is_none());
}

/// Review 5, point M: the attempt, the record of a round and `last_settled` all carry
/// `participants`, as `{"seat":1,"membership_id":3}` entries, and read back the same.
#[test]
fn participants_round_trip_in_the_attempt_the_record_and_last_settled() {
    let shown = state();
    let json = serde_json::to_value(&shown).unwrap();
    let expected = json!([{"seat":1,"membership_id":3},{"seat":2,"membership_id":4}]);
    assert_eq!(json["attempt"]["participants"], expected);
    assert_eq!(json["history"][0]["participants"], expected);
    assert_eq!(json["last_settled"]["participants"], expected);
    let back: RoomState = serde_json::from_value(json).unwrap();
    assert_eq!(back, shown);
    assert_eq!(back.attempt.unwrap().participants, participants());
}

#[test]
fn the_round_and_the_tally_of_a_settlement_are_optional() {
    let json = serde_json::to_value(state()).unwrap();
    let tally = json!([{"seat":1,"wins":2},{"seat":2,"wins":0}]);
    assert_eq!(json["history"][0]["scores"], tally);
    assert_eq!(json["last_settled"]["standing"], json!({"round":2,"scores":tally}));

    let mut older = json;
    older["history"][0].as_object_mut().unwrap().remove("scores").expect("written");
    older["last_settled"].as_object_mut().unwrap().remove("standing").expect("written");
    let read: RoomState = serde_json::from_value(older.clone()).unwrap();
    assert_eq!(read.history[0].scores, None);
    assert_eq!(read.last_settled.as_ref().unwrap().standing, None);
    assert_eq!(serde_json::to_value(&read).unwrap(), older, "nothing is written for them");
}

/// Review 5, point M: a state of a host that does not know `participants` still reads (empty),
/// and an empty `AttemptView.participants` is not written.
#[test]
fn records_without_participants_read_as_empty() {
    let mut json = serde_json::to_value(state()).unwrap();
    json["attempt"].as_object_mut().unwrap().remove("participants").expect("written");
    json["history"][0].as_object_mut().unwrap().remove("participants").expect("written");
    json["last_settled"].as_object_mut().unwrap().remove("participants").expect("written");
    let read: RoomState = serde_json::from_value(json).unwrap();
    assert!(read.attempt.as_ref().unwrap().participants.is_empty());
    assert!(read.history[0].participants.is_empty());
    assert!(read.last_settled.as_ref().unwrap().participants.is_empty());

    let mut shown = state();
    shown.attempt.as_mut().unwrap().participants.clear();
    let json = serde_json::to_value(&shown).unwrap();
    assert!(json["attempt"].get("participants").is_none(), "an empty list is not written");
    // The same for an entry that has no `membership_id`: it is read as 0.
    let entry: Participant = serde_json::from_str(r#"{"seat":2}"#).unwrap();
    assert_eq!(entry, Participant { seat: 2, membership_id: MembershipId(0) });
}

#[test]
fn the_attempt_names_the_seat_that_picked_it() {
    let mut json = serde_json::to_value(state()).unwrap();
    assert_eq!(json["attempt"]["picker"], 1);
    assert_eq!(serde_json::from_value::<RoomState>(json.clone()).unwrap(), state());
    json["attempt"].as_object_mut().unwrap().remove("picker");
    let read: RoomState = serde_json::from_value(json).unwrap();
    assert_eq!(read.attempt.as_ref().unwrap().picker, None);
    // `None` is not written.
    let json = serde_json::to_value(read).unwrap();
    assert!(json["attempt"].get("picker").is_none());
}

/// The forms written before `PlayExtras` and `SeatPlay` read with their defaults.
#[test]
fn p1_messages_without_extras_and_play_read_as_default() {
    fn old<T: serde::Serialize + serde::de::DeserializeOwned>(value: &T) -> T {
        let mut json = serde_json::to_value(value).expect("value");
        let object = json.as_object_mut().expect("object");
        object.remove("extras");
        object.remove("play");
        serde_json::from_value(json).expect("old form")
    }
    let extras = PlayExtras { freq: 1, ..Default::default() };
    assert_eq!(old(&PlayOptions { extras, ..options() }).extras, PlayExtras::default());
    assert_eq!(old(&PlayStart { extras, ..start() }).extras, PlayExtras::default());
    let status =
        PeerMessage::Status { scene: Scene::Select, can_start: true, reason: None, extras };
    let PeerMessage::Status { extras: read, .. } = old(&status) else { panic!("status") };
    assert_eq!(read, PlayExtras::default());
    let view = old(&state().seats[0]);
    assert_eq!((view.extras, view.play), (PlayExtras::default(), None));
    let play = SeatPlay { extras, branch: 1, ..Default::default() };
    assert_eq!(old(&SeatResult { play, ..seat_result() }).play, SeatPlay::default());
}

#[test]
fn p2_play_extras_round_trip_and_keep_what_is_unknown() {
    let extras = PlayExtras {
        freq: 12,
        assists: 1 << 31,
        key_mode_conversion: KeyConversion::SevenToNineKeys9,
    };
    let json = serde_json::to_value(extras).expect("value");
    assert_eq!(json["key_mode_conversion"], "seven_to_nine_keys9");
    assert_eq!(serde_json::from_value::<PlayExtras>(json).expect("read"), extras);
    let read: PlayExtras =
        serde_json::from_str(r#"{"key_mode_conversion":"seven_to_five"}"#).expect("unknown");
    assert_eq!(read.key_mode_conversion, KeyConversion::Unknown);
    assert!(serde_json::from_str::<PlayExtras>(r#"{"freq":300}"#).is_err());
}

#[test]
fn p6_a_default_seat_play_is_not_written() {
    let json = serde_json::to_value(seat_result()).expect("value");
    assert!(json.get("play").is_none());
    let play = SeatPlay { branch: 1, ..Default::default() };
    let json = serde_json::to_value(SeatResult { play, ..seat_result() }).expect("value");
    assert_eq!(json["play"], json!({"branch": 1}));
}

#[test]
fn a_play_start_passes_its_sides_to_the_applied_options() {
    let start = PlayStart { sides: 2, ..start() };
    assert_eq!(start.applied_options().sides, 2);
    let text = serde_json::to_string(&start).expect("text");
    assert_eq!(serde_json::from_str::<PlayStart>(&text).expect("back"), start);
    let mut value = serde_json::to_value(&start).expect("value");
    value.as_object_mut().expect("object").remove("sides");
    assert_eq!(serde_json::from_value::<PlayStart>(value).expect("old form").sides, 0);
}
