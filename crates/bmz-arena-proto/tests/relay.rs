//! Round trips and tolerance of the messages between a device and the relay.

use bmz_arena_proto::*;
use serde_json::json;

fn welcome() -> Welcome {
    Welcome {
        seat: 2,
        conn: Conn(5),
        token: "tok".into(),
        host: 1,
        capacity: 2,
        resumed: true,
        membership_id: MembershipId(4),
        seats: vec![SeatInfo {
            seat: 1,
            name: "host".into(),
            conn: Conn(3),
            membership_id: MembershipId(7),
            down_ms: Some(1200),
            lapsed_conn: Some(Conn(2)),
        }],
    }
}

#[test]
fn to_relay_round_trips() {
    let all = vec![
        ToRelay::Join {
            room: RoomId("r".into()),
            name: "n".into(),
            protocol: PROTOCOL,
            ticket: None,
        },
        ToRelay::Resume { room: RoomId("r".into()), seat: 2, token: "t".into() },
        ToRelay::Send { to: Recipient::All, body: PeerMessage::Sync { id: 0, request_id: None } },
        ToRelay::Send { to: Recipient::Seat(1), body: PeerMessage::Beat { host_seq: 2 } },
        ToRelay::Leave,
    ];
    for message in all {
        let text = serde_json::to_string(&message).expect("serialize");
        let back: ToRelay = serde_json::from_str(&text).expect("deserialize");
        assert_eq!(back, message, "{text}");
    }
}

#[test]
fn from_relay_round_trips() {
    let all = vec![
        FromRelay::Welcome(welcome()),
        FromRelay::Joined {
            seat: 2,
            name: "n".into(),
            conn: Conn(4),
            membership_id: MembershipId(7),
        },
        FromRelay::Left { seat: 2 },
        FromRelay::Down { seat: 2 },
        FromRelay::Up { seat: 2, conn: Conn(6) },
        FromRelay::Msg {
            from: 1,
            conn: Conn(3),
            body: PeerMessage::Sync { id: 0, request_id: None },
        },
        FromRelay::Closed { reason: CloseReason::HostLost },
    ];
    for message in all {
        let text = serde_json::to_string(&message).expect("serialize");
        let back: FromRelay = serde_json::from_str(&text).expect("deserialize");
        assert_eq!(back, message, "{text}");
    }
}

#[test]
fn shape_of_a_relayed_message() {
    let value = serde_json::to_value(FromRelay::Msg {
        from: 1,
        conn: Conn(3),
        body: PeerMessage::Beat { host_seq: 9 },
    })
    .expect("value");
    assert_eq!(value, json!({"type":"msg","from":1,"conn":3,"body":{"type":"beat","host_seq":9}}));
}

#[test]
fn unknown_types_and_reasons_are_tolerated() {
    let to: ToRelay = serde_json::from_str(r#"{"type":"future"}"#).expect("unknown to");
    assert_eq!(to, ToRelay::Unknown);
    let from: FromRelay = serde_json::from_str(r#"{"type":"future","a":1}"#).expect("unknown from");
    assert_eq!(from, FromRelay::Unknown);
    let closed: FromRelay =
        serde_json::from_str(r#"{"type":"closed","reason":"something_new"}"#).expect("reason");
    assert_eq!(closed, FromRelay::Closed { reason: CloseReason::Unknown });
    let msg: FromRelay =
        serde_json::from_str(r#"{"type":"msg","from":1,"conn":2,"body":{"type":"zzz"}}"#)
            .expect("unknown body");
    assert!(matches!(msg, FromRelay::Msg { body: PeerMessage::Unknown, .. }));
}

#[test]
fn joined_has_its_documented_shape() {
    let value = serde_json::to_value(FromRelay::Joined {
        seat: 2,
        name: "n".into(),
        conn: Conn(4),
        membership_id: MembershipId(7),
    })
    .expect("value");
    assert_eq!(value, json!({"type":"joined","seat":2,"name":"n","conn":4,"membership_id":7}));
}

#[test]
fn a_relay_that_sends_no_membership_or_lapsed_conn_is_read_as_zero_and_none() {
    let joined: FromRelay =
        serde_json::from_str(r#"{"type":"joined","seat":2,"name":"n","conn":4}"#).expect("joined");
    assert_eq!(
        joined,
        FromRelay::Joined {
            seat: 2,
            name: "n".into(),
            conn: Conn(4),
            membership_id: MembershipId(0)
        }
    );
    let welcome: FromRelay = serde_json::from_str(
        r#"{"type":"welcome","seat":2,"conn":5,"token":"t","host":1,"capacity":2,"resumed":true,
            "seats":[{"seat":1,"name":"h","conn":3}]}"#,
    )
    .expect("welcome");
    let FromRelay::Welcome(welcome) = welcome else { panic!("welcome") };
    assert_eq!(welcome.seats[0].membership_id, MembershipId(0));
    assert_eq!(welcome.seats[0].lapsed_conn, None);
    assert_eq!(welcome.seats[0].down_ms, None);
}

#[test]
fn a_missing_lapsed_conn_is_not_written_and_a_filled_one_round_trips() {
    let mut info = SeatInfo {
        seat: 1,
        name: "h".into(),
        conn: Conn(3),
        membership_id: MembershipId(2),
        down_ms: None,
        lapsed_conn: None,
    };
    let value = serde_json::to_value(&info).expect("value");
    assert!(value.get("lapsed_conn").is_none());
    info.lapsed_conn = Some(Conn(2));
    let value = serde_json::to_value(&info).expect("value");
    assert_eq!(value["lapsed_conn"], json!(2));
    let back: SeatInfo = serde_json::from_value(value).expect("read");
    assert_eq!(back, info);
}

/// The `outages` of an older relay are not read: the seat has no `lapsed_conn`.
#[test]
fn an_outages_field_of_an_older_relay_is_ignored() {
    let welcome: FromRelay = serde_json::from_str(
        r#"{"type":"welcome","seat":2,"conn":5,"token":"t","host":1,"capacity":2,"resumed":true,
            "seats":[{"seat":1,"name":"h","conn":3,"outages":[{"conn":2,"ms":16000}]}]}"#,
    )
    .expect("welcome");
    let FromRelay::Welcome(welcome) = welcome else { panic!("welcome") };
    assert_eq!(welcome.seats[0].lapsed_conn, None);
}

/// Review 5, point M: the `Welcome` carries the device's own entry, and it is written.
#[test]
fn a_welcome_carries_the_devices_own_membership() {
    let welcome: FromRelay = serde_json::from_str(
        r#"{"type":"welcome","seat":2,"conn":9,"membership_id":7,"token":"t","host":1,
            "capacity":2,"resumed":false,"seats":[]}"#,
    )
    .expect("welcome");
    let FromRelay::Welcome(welcome) = welcome else { panic!("welcome") };
    assert_eq!(welcome.membership_id, MembershipId(7));
    let value = serde_json::to_value(FromRelay::Welcome(welcome)).expect("value");
    assert_eq!(value["membership_id"], json!(7));
}

/// Review 5, point M: a relay that does not send the device's own entry is read as 0.
#[test]
fn a_welcome_without_the_own_membership_reads_as_zero() {
    let welcome: FromRelay = serde_json::from_str(
        r#"{"type":"welcome","seat":2,"conn":9,"token":"t","host":1,"capacity":2,
            "resumed":false,"seats":[]}"#,
    )
    .expect("welcome");
    let FromRelay::Welcome(welcome) = welcome else { panic!("welcome") };
    assert_eq!(welcome.membership_id, MembershipId(0));
}
