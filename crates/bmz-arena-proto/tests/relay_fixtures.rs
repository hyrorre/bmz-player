//! The JSON fixtures shared with the relay (`bmz-arena-relay/tests/fixtures.test.ts`). Each holds
//! one frame as `serde_json` writes it, so that the relay, which reads and writes the frames
//! without these types, can be compared with them byte for byte.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use bmz_arena_proto::*;
use serde_json::Value;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/relay")
}

fn read(path: PathBuf) -> Value {
    let text = fs::read_to_string(&path).expect("read a fixture");
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The name, direction and frame of every case.
fn cases() -> Vec<(String, String, String)> {
    let mut cases = Vec::new();
    for entry in fs::read_dir(dir()).expect("fixtures") {
        let path = entry.expect("fixture").path();
        if path.file_stem().is_some_and(|stem| stem == "constants") {
            continue;
        }
        let value = read(path);
        let field = |key: &str| value[key].as_str().expect(key).to_owned();
        cases.push((field("name"), field("direction"), field("text")));
    }
    assert!(!cases.is_empty());
    cases
}

#[test]
fn every_frame_reads_and_writes_back_the_same_bytes() {
    for (name, direction, text) in cases() {
        let written = match direction.as_str() {
            "to_relay" => {
                let message: ToRelay = serde_json::from_str(&text).expect(&name);
                assert_ne!(message, ToRelay::Unknown, "{name}");
                if let ToRelay::Send { body, .. } = &message {
                    assert_ne!(*body, PeerMessage::Unknown, "{name}");
                }
                serde_json::to_string(&message).expect(&name)
            }
            "from_relay" => {
                let message: FromRelay = serde_json::from_str(&text).expect(&name);
                assert_ne!(message, FromRelay::Unknown, "{name}");
                if let FromRelay::Msg { body, .. } = &message {
                    assert_ne!(*body, PeerMessage::Unknown, "{name}");
                }
                serde_json::to_string(&message).expect(&name)
            }
            other => panic!("{name}: direction {other}"),
        };
        assert_eq!(written, text, "{name}");
    }
}

/// The relay does not parse a `send`: it looks for these exact beginnings and takes the rest of
/// the frame, without the last `}`, as the body. A change of the serde attributes of `ToRelay` or
/// `Recipient` has to be followed by the relay (`bmz-arena-relay/src/wire.ts`).
#[test]
fn a_send_starts_as_the_relay_expects() {
    let body = PeerMessage::Beat { host_seq: u64::MAX };
    let inner = serde_json::to_string(&body).expect("body");
    for (to, recipient) in [(Recipient::All, r#""all""#), (Recipient::Seat(8), r#"{"seat":8}"#)] {
        let text = serde_json::to_string(&ToRelay::Send { to, body: body.clone() }).expect("send");
        assert_eq!(text, format!(r#"{{"type":"send","to":{recipient},"body":{inner}}}"#));
    }
}

#[test]
fn the_constants_are_the_ones_of_this_crate() {
    let constants = read(dir().join("constants.json"));
    assert_eq!(constants["PROTOCOL"].as_u64(), Some(u64::from(PROTOCOL)));
    assert_eq!(constants["PLAY_RESUME_MS"].as_u64(), Some(PLAY_RESUME_MS));
    // `MAX_PEER_PLAY_START_BYTES` belongs to `bmz-arena`, which this crate does not depend on, so
    // its source is compared instead.
    let bytes = constants["MAX_PEER_PLAY_START_BYTES"].as_u64().expect("bytes");
    let declared = include_str!("../../bmz-arena/src/clean.rs")
        .lines()
        .find_map(|line| line.strip_prefix("pub const MAX_PEER_PLAY_START_BYTES: usize = "))
        .and_then(|value| value.strip_suffix(';'))
        .and_then(|value| value.replace('_', "").parse::<u64>().ok());
    assert_eq!(declared, Some(bytes));
}

/// The kind of a frame, named by a `match` with no wildcard: a new variant does not compile until
/// it is named here, and then it needs a fixture (`every_kind_has_a_fixture` lists the names).
/// `Unknown` has none: the relay never writes a frame of a type it does not know, and a fixture
/// would need an invented `type` that `fixtures.test.ts` cannot write back.
fn to_relay_kind(message: &ToRelay) -> &'static str {
    match message {
        ToRelay::Join { .. } => "join",
        ToRelay::Resume { .. } => "resume",
        ToRelay::Send { .. } => "send",
        ToRelay::Leave => "leave",
        ToRelay::Unknown => "unknown",
    }
}

/// See `to_relay_kind`.
fn from_relay_kind(message: &FromRelay) -> &'static str {
    match message {
        FromRelay::Welcome(_) => "welcome",
        FromRelay::Joined { .. } => "joined",
        FromRelay::Left { .. } => "left",
        FromRelay::Down { .. } => "down",
        FromRelay::Up { .. } => "up",
        FromRelay::Msg { .. } => "msg",
        FromRelay::Closed { .. } => "closed",
        FromRelay::Unknown => "unknown",
    }
}

/// See `to_relay_kind`. The reasons of `Closed` frames.
fn close_reason_kind(reason: &CloseReason) -> &'static str {
    match reason {
        CloseReason::Left => "left",
        CloseReason::HostLeft => "host_left",
        CloseReason::HostLost => "host_lost",
        CloseReason::Kicked => "kicked",
        CloseReason::ResumeRefused => "resume_refused",
        CloseReason::Full => "full",
        CloseReason::NotFound => "not_found",
        CloseReason::VersionMismatch => "version_mismatch",
        CloseReason::RelayError => "relay_error",
        CloseReason::Unknown => "unknown",
    }
}

/// Every kind of `ToRelay`, `FromRelay` and `CloseReason` has a fixture, and no other kind has one.
/// The sets are the names of the `match`es above: a new kind goes into its set with a fixture.
#[test]
fn every_kind_has_a_fixture() {
    let mut to_relay = BTreeSet::new();
    let mut from_relay = BTreeSet::new();
    let mut reasons = BTreeSet::new();
    for (name, direction, text) in cases() {
        match direction.as_str() {
            "to_relay" => {
                let message: ToRelay = serde_json::from_str(&text).expect(&name);
                to_relay.insert(to_relay_kind(&message));
            }
            "from_relay" => {
                let message: FromRelay = serde_json::from_str(&text).expect(&name);
                from_relay.insert(from_relay_kind(&message));
                if let FromRelay::Closed { reason } = &message {
                    reasons.insert(close_reason_kind(reason));
                }
            }
            other => panic!("{name}: direction {other}"),
        }
    }
    assert_eq!(to_relay, BTreeSet::from(["join", "resume", "send", "leave"]));
    assert_eq!(
        from_relay,
        BTreeSet::from(["welcome", "joined", "left", "down", "up", "msg", "closed"])
    );
    assert_eq!(
        reasons,
        BTreeSet::from([
            "left",
            "host_left",
            "host_lost",
            "kicked",
            "resume_refused",
            "full",
            "not_found",
            "version_mismatch",
            "relay_error",
        ])
    );
}
