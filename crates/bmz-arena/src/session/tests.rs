//! Unit tests of the pieces that need no network: the room state generated from a `Match`, the
//! transitions that leave a stage with a deadline, and the one check every message goes through.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bmz_arena_proto::{
    AbortReason, AttemptBody, AttemptId, ChartInfo, Conn, ErrorCode, Outcome, PeerMessage, Phase,
    PickMode, PlayId, RoomRules, RoomSettings, Scene, Seat, SeatLink, SeatStart, SessionId,
    StartStage, Welcome,
};

use super::actions::proposal_plan;
use super::decide::{CheckedPlay, End, Facts, SeatFacts};
use super::match_::{Agg, Attempt, Cx, Ev, HostReturn, Match, Proposal, Req};
use super::release::Pings;
use super::seats::{Admit, Presence, SeatEntry, Seats};
use super::{Session, view};
use crate::api::{PlayerStatus, SessionConfig, Timeouts};

const HOST: Seat = 1;
const GUEST: Seat = 2;

fn seats() -> Seats {
    let mut seats = Seats::new();
    for seat in [HOST, GUEST] {
        let mut entry = SeatEntry::new(
            &format!("p{seat}"),
            Presence::Up { conn: Conn(u64::from(seat)) },
            true,
            Default::default(),
        );
        entry.status = PlayerStatus {
            scene: Scene::Select,
            can_start: true,
            reason: None,
            extras: Default::default(),
        };
        seats.insert(seat, entry);
    }
    seats
}

fn agg() -> Agg {
    Agg {
        session_id: SessionId::from_u64(1),
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
        round: 1,
        picker: HOST,
        attempt_picker: HOST,
        scores: vec![],
        draws: 0,
        history: vec![],
        last_settled: None,
        notice: None,
        next_attempt: 2,
        pending_rules: None,
        host: HOST,
        taken_over: Default::default(),
        retry_picker: None,
        decided_pick: None,
    }
}

fn chart() -> ChartInfo {
    ChartInfo { sha256: "a".repeat(64), ..ChartInfo::default() }
}

fn attempt() -> Attempt {
    Attempt {
        id: AttemptId(1),
        chart: chart(),
        rules_revision: 1,
        players: vec![HOST, GUEST],
        participants: Vec::new(),
        planned: BTreeMap::new(),
        seed: 1,
        bms_random_seed: 1,
        pings: Pings::default(),
    }
}

fn play(seat: Seat) -> CheckedPlay {
    CheckedPlay {
        played_ln: Default::default(),
        play_id: PlayId(u64::from(seat)),
        total_notes: 10,
        end_time_us: 1_000_000,
        rule_mode: "beatoraja".into(),
        ln_policy: "auto".into(),
        lane_hash: None,
        branch_hash: String::new(),
        extras: Default::default(),
    }
}

fn proposal() -> Proposal {
    Proposal {
        attempt_id: AttemptId(1),
        chart: chart(),
        picker: HOST,
        rules_revision: 1,
        invited: Default::default(),
        ready: BTreeMap::new(),
    }
}

fn facts(started: bool) -> Facts {
    let mut facts = Facts::default();
    for seat in [HOST, GUEST] {
        let mut f = SeatFacts::new(play(seat));
        f.started = started;
        facts.seats.insert(seat, f);
    }
    facts
}

fn reason() -> AbortReason {
    AbortReason { code: ErrorCode::Timeout, seat: None, stage: None }
}

// -------------------------------------------------------------------------------------------
// view: the phase, the stage and the seats' marks come from the `Match` and the seat table
// -------------------------------------------------------------------------------------------

fn room(m: &Match, seats: &Seats) -> bmz_arena_proto::RoomState {
    view::room_state(m, &agg(), seats, 7)
}

fn start_of(room: &bmz_arena_proto::RoomState, seat: Seat) -> Option<SeatStart> {
    room.seats.iter().find(|v| v.seat == seat).and_then(|v| v.start)
}

#[test]
fn view_phase_and_stage_follow_the_match() {
    let now = Instant::now();
    let s = seats();
    let cases: Vec<(Match, Phase, Option<StartStage>)> = vec![
        (Match::Idle, Phase::Idle, None),
        (
            Match::Proposed { proposal: proposal(), have: BTreeMap::new(), deadline: now },
            Phase::Proposed,
            None,
        ),
        (Match::Confirming { proposal: proposal() }, Phase::Confirm, None),
        (
            Match::Preparing { attempt: attempt(), prepared: Default::default(), deadline: now },
            Phase::Starting,
            Some(StartStage::Preparing),
        ),
        (
            Match::Loading {
                attempt: attempt(),
                plays: BTreeMap::new(),
                held: Default::default(),
                deadline: now,
            },
            Phase::Starting,
            Some(StartStage::Loading),
        ),
        (
            Match::Released {
                attempt: attempt(),
                plan: BTreeMap::new(),
                facts: facts(false),
                at: now,
                deadline: now,
            },
            Phase::Starting,
            Some(StartStage::Released),
        ),
        (
            Match::Playing { attempt: attempt(), facts: facts(true), at: now, deadline: now },
            Phase::Playing,
            None,
        ),
        (
            Match::Aborting {
                attempt_id: AttemptId(1),
                chart: chart(),
                reason: reason(),
                waiting: Default::default(),
                deadline: now,
                participants: Vec::new(),
            },
            Phase::Aborting,
            None,
        ),
        (
            Match::Finished {
                attempt_id: AttemptId(1),
                chart: chart(),
                players: vec![HOST, GUEST],
                participants: Vec::new(),
                outcome: Outcome::Void { reason: reason() },
                results: vec![],
                away: [HOST].into_iter().collect(),
            },
            Phase::Finished,
            None,
        ),
    ];
    for (m, phase, stage) in cases {
        let room = room(&m, &s);
        assert_eq!(room.phase, phase);
        assert_eq!(room.attempt.as_ref().and_then(|a| a.stage), stage);
        assert_eq!(room.host_seq, 7);
        assert_eq!(room.attempt.is_some(), !matches!(m, Match::Idle));
    }
}

#[test]
fn view_seat_marks_follow_the_stage() {
    let now = Instant::now();
    let s = seats();
    let m = Match::Preparing {
        attempt: attempt(),
        prepared: [HOST].into_iter().collect(),
        deadline: now,
    };
    let r = room(&m, &s);
    assert_eq!(start_of(&r, HOST), Some(SeatStart::Prepared));
    assert_eq!(start_of(&r, GUEST), Some(SeatStart::PrepareWait));
    let m = Match::Loading {
        attempt: attempt(),
        plays: BTreeMap::new(),
        held: [GUEST].into_iter().collect(),
        deadline: now,
    };
    let r = room(&m, &s);
    assert_eq!(start_of(&r, HOST), Some(SeatStart::Loading));
    assert_eq!(start_of(&r, GUEST), Some(SeatStart::Held));
    let mut f = facts(false);
    f.seats.get_mut(&HOST).expect("host").started = true;
    let m = Match::Released {
        attempt: attempt(),
        plan: [(GUEST, now)].into_iter().collect(),
        facts: f,
        at: now,
        deadline: now,
    };
    let r = room(&m, &s);
    assert_eq!(start_of(&r, HOST), Some(SeatStart::Started));
    assert_eq!(start_of(&r, GUEST), Some(SeatStart::Held));
    let m = Match::Idle;
    assert_eq!(start_of(&room(&m, &s), HOST), None);
}

#[test]
fn view_link_is_derived_from_the_table() {
    let now = Instant::now();
    let mut s = seats();
    let link_of =
        |s: &Seats| room(&Match::Idle, s).seats.iter().find(|v| v.seat == GUEST).map(|v| v.link);
    assert_eq!(link_of(&s), Some(SeatLink::Connected));
    s.get_mut(&GUEST).expect("guest").owes = Some((AttemptId(1), reason()));
    assert_eq!(link_of(&s), Some(SeatLink::Unconfirmed));
    s.get_mut(&GUEST).expect("guest").presence = Presence::Down { since: now, last: Conn(2) };
    // An unconfirmed abort is shown before the disconnection.
    assert_eq!(link_of(&s), Some(SeatLink::Unconfirmed));
    s.get_mut(&GUEST).expect("guest").owes = None;
    assert_eq!(link_of(&s), Some(SeatLink::Disconnected));
}

#[test]
fn view_ready_marks_come_from_the_proposal() {
    let s = seats();
    let mut p = proposal();
    p.ready.insert(HOST, Default::default());
    let r = room(&Match::Confirming { proposal: p }, &s);
    let ready: Vec<(Seat, bool)> = r.seats.iter().map(|v| (v.seat, v.ready)).collect();
    assert_eq!(ready, vec![(HOST, true), (GUEST, false)]);
    let r = room(&Match::Idle, &s);
    assert!(r.seats.iter().all(|v| !v.ready));
}

// -------------------------------------------------------------------------------------------
// Transitions: what leaves a stage takes its deadline with it
// -------------------------------------------------------------------------------------------

struct Rig {
    seats: Seats,
    agg: Agg,
    ids: crate::api::IdSource,
    t: Timeouts,
    now: Instant,
}

impl Rig {
    fn new() -> Self {
        let mut n = 100u64;
        Self {
            seats: seats(),
            agg: agg(),
            ids: Box::new(move || {
                n += 1;
                n
            }),
            t: Timeouts::default(),
            now: Instant::now(),
        }
    }

    fn run<T>(&mut self, f: impl FnOnce(&mut Cx) -> T) -> T {
        let mut cx = Cx {
            now: self.now,
            t: &self.t,
            seats: &mut self.seats,
            agg: &mut self.agg,
            ids: &mut self.ids,
            acts: Vec::new(),
        };
        f(&mut cx)
    }

    fn deadlines(&self, m: &Match) -> Vec<Instant> {
        m.deadlines(&self.seats, &self.t, HOST)
    }
}

#[test]
fn leaving_a_stage_leaves_no_old_deadline() {
    let mut rig = Rig::new();
    let now = rig.now;
    let old = now + Duration::from_secs(3);

    // Proposed -> Idle (the picker cancels).
    let m = Match::Proposed { proposal: proposal(), have: BTreeMap::new(), deadline: old };
    assert_eq!(rig.deadlines(&m), vec![old]);
    let (m, result) = rig.run(|cx| m.request(cx, HOST, Req::Cancel { attempt_id: AttemptId(1) }));
    assert_eq!(result, Ok(()));
    assert!(matches!(m, Match::Idle));
    assert!(rig.deadlines(&m).is_empty());

    // Preparing -> Aborting (a start failure): only the abort wait remains.
    let m = Match::Preparing { attempt: attempt(), prepared: Default::default(), deadline: old };
    let m = rig.run(|cx| m.on(cx, Ev::StartFailed { from: GUEST, error: ErrorCode::Failed }));
    assert!(matches!(m, Match::Aborting { .. }));
    assert_eq!(rig.deadlines(&m), vec![now + rig.t.abort_confirm]);

    // Aborting -> Idle when everyone answered: nothing remains.
    let m = rig.run(|cx| m.on(cx, Ev::Aborted { from: HOST }));
    let m = rig.run(|cx| m.on(cx, Ev::Aborted { from: GUEST }));
    assert!(matches!(m, Match::Idle), "the abort was confirmed by everyone");
    assert!(rig.deadlines(&m).is_empty());

    // Loading -> Aborting (a player leaves).
    let m = Match::Loading {
        attempt: attempt(),
        plays: BTreeMap::new(),
        held: Default::default(),
        deadline: old,
    };
    let m = rig.run(|cx| m.on(cx, Ev::Left { seat: GUEST }));
    assert!(matches!(m, Match::Aborting { .. }));
    assert_eq!(rig.deadlines(&m), vec![now + rig.t.abort_confirm]);
}

#[test]
fn a_decided_attempt_is_finished_without_deadlines() {
    let mut rig = Rig::new();
    let now = rig.now;
    let mut f = facts(true);
    for seat in [HOST, GUEST] {
        f.seats.get_mut(&seat).expect("seat").end = Some(End::Quit);
    }
    let m = Match::Playing {
        attempt: attempt(),
        facts: f,
        at: now,
        deadline: now + Duration::from_secs(30),
    };
    let m = rig.run(|cx| m.on_time(cx));
    assert!(matches!(m, Match::Finished { .. }), "settled when both ended");
    assert!(rig.deadlines(&m).is_empty());
    // A second time changes nothing.
    let again = rig.run(|cx| m.on_time(cx));
    assert!(matches!(again, Match::Finished { .. }));
}

#[test]
fn time_without_a_due_deadline_changes_nothing() {
    let mut rig = Rig::new();
    let now = rig.now;
    let m = Match::Preparing {
        attempt: attempt(),
        prepared: Default::default(),
        deadline: now + Duration::from_secs(5),
    };
    let (m, acts) = {
        let mut cx = Cx {
            now,
            t: &rig.t,
            seats: &mut rig.seats,
            agg: &mut rig.agg,
            ids: &mut rig.ids,
            acts: Vec::new(),
        };
        let m = m.on_time(&mut cx);
        (m, cx.acts.len())
    };
    assert!(matches!(m, Match::Preparing { .. }));
    // Only the first ping goes out at the entry; the second call at the same time sends nothing.
    let again = {
        let mut cx = Cx {
            now,
            t: &rig.t,
            seats: &mut rig.seats,
            agg: &mut rig.agg,
            ids: &mut rig.ids,
            acts: Vec::new(),
        };
        let _ = m.on_time(&mut cx);
        cx.acts.len()
    };
    assert!(acts <= 1);
    assert_eq!(again, 0, "polling again at the same time gives nothing");
}

// -------------------------------------------------------------------------------------------
// admit: the one check of section 5.2
// -------------------------------------------------------------------------------------------

fn session(seat: Seat) -> Session {
    session_with_membership(seat, Default::default())
}

fn session_with_membership(seat: Seat, membership_id: bmz_arena_proto::MembershipId) -> Session {
    let others: Vec<bmz_arena_proto::SeatInfo> = [HOST, GUEST]
        .into_iter()
        .filter(|s| *s != seat)
        .map(|s| bmz_arena_proto::SeatInfo {
            seat: s,
            name: format!("p{s}"),
            conn: Conn(u64::from(s)),
            membership_id: Default::default(),
            down_ms: None,
            lapsed_conn: None,
        })
        .collect();
    let config = SessionConfig {
        room_id: bmz_arena_proto::RoomId("r".into()),
        my_name: format!("p{seat}"),
        version: "t".into(),
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
        timeouts: Timeouts::default(),
        welcome: Welcome {
            seat,
            conn: Conn(u64::from(seat)),
            token: "t".into(),
            host: HOST,
            capacity: 2,
            resumed: false,
            membership_id,
            seats: others,
        },
    };
    let now = Instant::now();
    let mut s = Session::new(config, Box::new(|| 5), now);
    s.poll(now);
    s
}

fn attempt_msg(id: u64, body: AttemptBody) -> PeerMessage {
    PeerMessage::Attempt { attempt_id: AttemptId(id), body }
}

#[test]
fn admit_rows_1_and_2_reject_by_origin_and_kind() {
    let host = session(HOST);
    let guest = session(GUEST);
    let status = PeerMessage::Status {
        scene: Scene::Select,
        can_start: true,
        reason: None,
        extras: Default::default(),
    };
    // 1: not in the table, or another `conn`.
    assert_eq!(host.admit(9, Conn(9), &status), Admit::Reject);
    assert_eq!(host.admit(GUEST, Conn(77), &status), Admit::Reject);
    assert_eq!(host.admit(GUEST, Conn(2), &status), Admit::Room);
    // 2: kinds only the host sends, and kinds addressed to the host.
    let beat = PeerMessage::Beat { host_seq: 1 };
    assert_eq!(guest.admit(HOST, Conn(1), &beat), Admit::Room);
    assert_eq!(host.admit(GUEST, Conn(2), &beat), Admit::Reject);
    assert_eq!(guest.admit(HOST, Conn(1), &status), Admit::Reject, "a member is not addressed");
    let prepared = attempt_msg(1, AttemptBody::Prepared);
    assert_eq!(guest.admit(HOST, Conn(1), &prepared), Admit::Reject);
    let load = attempt_msg(1, AttemptBody::Load);
    assert_eq!(host.admit(GUEST, Conn(2), &load), Admit::Reject, "Load only from the host");
    // From itself.
    assert_eq!(host.admit(HOST, Conn(1), &status), Admit::Reject);
}

#[test]
fn admit_row_3_messages_outside_attempts_are_room_messages() {
    let guest = session(GUEST);
    assert_eq!(guest.admit(HOST, Conn(1), &PeerMessage::Ping { id: 1 }), Admit::Room);
    let settled_ack = PeerMessage::SettledAck { attempt_id: AttemptId(1) };
    let host = session(HOST);
    assert_eq!(host.admit(GUEST, Conn(2), &settled_ack), Admit::Room);
}

#[test]
fn admit_rows_6_to_8_for_the_local_play() {
    let guest = session(GUEST);
    let prepare = |id| {
        attempt_msg(
            id,
            AttemptBody::Prepare {
                sha256: "a".repeat(64),
                rules_revision: 1,
                players: vec![HOST, GUEST],
                seed: 1,
                bms_random_seed: 1,
            },
        )
    };
    // 7: an idle local play takes a `Prepare`.
    assert_eq!(guest.admit(HOST, Conn(1), &prepare(1)), Admit::Current);
    // 8: an order of the middle of an attempt the device does not hold.
    assert_eq!(guest.admit(HOST, Conn(1), &attempt_msg(1, AttemptBody::Load)), Admit::Reject);
    assert_eq!(
        guest.admit(HOST, Conn(1), &attempt_msg(1, AttemptBody::Release { lead_ms: 1 })),
        Admit::Reject
    );
    // An `Abort` is always taken (it is answered even when nothing is held).
    let abort = attempt_msg(1, AttemptBody::Abort { reason: reason() });
    assert_eq!(guest.admit(HOST, Conn(1), &abort), Admit::Current);
}

#[test]
fn admit_row_6_orders_at_or_below_the_floor_are_past() {
    let mut guest = session(GUEST);
    guest.raise_floor(AttemptId(3));
    let load = |id| attempt_msg(id, AttemptBody::Load);
    assert_eq!(guest.admit(HOST, Conn(1), &load(3)), Admit::Past);
    assert_eq!(guest.admit(HOST, Conn(1), &load(2)), Admit::Past);
    assert_eq!(guest.admit(HOST, Conn(1), &load(4)), Admit::Reject);
}

#[test]
fn admit_rows_4_and_5_for_the_match() {
    let host = session(HOST);
    // No attempt yet: the first attempt id is 1, so an id below it is past and one that was
    // never issued is unknown.
    let started = |id| attempt_msg(id, AttemptBody::Started { play_id: PlayId(1) });
    assert_eq!(host.admit(GUEST, Conn(2), &started(0)), Admit::Past);
    assert_eq!(host.admit(GUEST, Conn(2), &started(1)), Admit::Reject);
    assert_eq!(host.admit(GUEST, Conn(2), &started(5)), Admit::Reject);
}

// -------------------------------------------------------------------------------------------
// The host's return: a release that fell due while it was away
// -------------------------------------------------------------------------------------------

#[test]
fn a_member_release_that_fell_due_while_the_host_was_away_is_a_start_failure() {
    let mut rig = Rig::new();
    let now = rig.now;
    let m = Match::Released {
        attempt: attempt(),
        plan: [(GUEST, now - Duration::from_secs(1)), (HOST, now - Duration::from_secs(1))]
            .into_iter()
            .collect(),
        facts: facts(false),
        at: now - Duration::from_secs(3),
        deadline: now + Duration::from_secs(10),
    };
    let back = HostReturn {
        lapsed: false,
        alone: false,
        left: Vec::new(),
        outage_lapsed: Default::default(),
        own: Vec::new(),
    };
    let m = rig.run(|cx| m.on_host_back(cx, back));
    // The release that fell due cannot start on time: the decision is made on the way back, once,
    // and it is void (the seat that came first is named).
    let Match::Finished { outcome: Outcome::Void { reason }, .. } = &m else {
        panic!("not settled as void");
    };
    assert_eq!(reason.code, ErrorCode::Disconnected);
    assert_eq!(reason.stage, Some(StartStage::Released));
}

#[test]
fn an_unstarted_host_whose_release_fell_due_while_it_was_away_is_void() {
    let mut rig = Rig::new();
    let now = rig.now;
    let mut one = facts(false);
    one.seats.get_mut(&GUEST).expect("guest").started = true;
    let m = Match::Released {
        attempt: attempt(),
        plan: [(HOST, now - Duration::from_secs(1))].into_iter().collect(),
        facts: one,
        at: now - Duration::from_secs(3),
        deadline: now + Duration::from_secs(10),
    };
    let back = HostReturn {
        lapsed: false,
        alone: false,
        left: Vec::new(),
        outage_lapsed: Default::default(),
        own: Vec::new(),
    };
    let m = rig.run(|cx| m.on_host_back(cx, back));
    // The host did not start: void at once, and the late release is not sent.
    assert!(matches!(m, Match::Finished { outcome: Outcome::Void { .. }, .. }));
}

/// Design 4.1: every fact of the return is added before the one decision. The host's own start
/// (reported by its player while the link was down) is in before its lapse is judged.
#[test]
fn host_back_decides_once_after_every_fact() {
    let mut rig = Rig::new();
    let now = rig.now;
    let mut f = facts(false);
    f.seats.get_mut(&GUEST).expect("guest").started = true;
    let m = Match::Released {
        attempt: attempt(),
        plan: BTreeMap::new(),
        facts: f,
        at: now - Duration::from_secs(3),
        deadline: now + Duration::from_secs(10),
    };
    let back = HostReturn {
        lapsed: true,
        alone: false,
        left: Vec::new(),
        outage_lapsed: Default::default(),
        own: vec![AttemptBody::Started { play_id: PlayId(u64::from(HOST)) }],
    };
    let (m, acts) = rig.run(|cx| {
        let m = m.on_host_back(cx, back);
        (m, std::mem::take(&mut cx.acts))
    });
    let Match::Playing { facts, .. } = &m else { panic!("not playing") };
    assert!(facts.seats[&HOST].started, "the start of the host is in");
    assert_eq!(facts.seats[&HOST].end, Some(End::Lapsed));
    assert!(!acts.iter().any(|a| matches!(a, super::match_::Act::Settle { .. })));
}

// -------------------------------------------------------------------------------------------
// A seat that came in while a proposal waited is not one of its players
// -------------------------------------------------------------------------------------------

#[test]
fn a_seat_that_joined_during_the_confirmation_does_not_hold_the_start() {
    let mut rig = Rig::new();
    let mut late = SeatEntry::new("p3", Presence::Up { conn: Conn(3) }, true, Default::default());
    late.status = PlayerStatus {
        scene: Scene::Select,
        can_start: true,
        reason: None,
        extras: Default::default(),
    };
    rig.seats.insert(3, late);
    let mut p = proposal();
    p.invited = [HOST, GUEST].into_iter().collect();
    p.ready.insert(HOST, Default::default());
    let m = Match::Confirming { proposal: p };
    let (m, result) = rig.run(|cx| {
        m.request(
            cx,
            GUEST,
            Req::Ready { attempt_id: AttemptId(1), ready: true, options: Some(Default::default()) },
        )
    });
    assert_eq!(result, Ok(()));
    match m {
        Match::Preparing { attempt, .. } => assert_eq!(attempt.players, vec![HOST, GUEST]),
        _ => panic!("the start did not begin"),
    }
}

// -------------------------------------------------------------------------------------------
// A status given while the link was down
// -------------------------------------------------------------------------------------------

#[test]
fn a_status_given_while_the_link_was_down_is_sent_when_it_is_back() {
    use bmz_arena_proto::{FromRelay, PeerMessage, ToRelay};

    use crate::api::{ArenaCommand, Input, Output};

    let mut guest = session(GUEST);
    let now = Instant::now();
    guest.handle(now, Input::LinkDown);
    let status = PlayerStatus {
        scene: Scene::Select,
        can_start: true,
        reason: None,
        extras: Default::default(),
    };
    guest.handle(now, Input::Command(ArenaCommand::Status(status)));
    let welcome = Welcome {
        seat: GUEST,
        conn: Conn(9),
        token: "t2".into(),
        host: HOST,
        capacity: 2,
        resumed: true,
        membership_id: Default::default(),
        seats: vec![bmz_arena_proto::SeatInfo {
            seat: HOST,
            name: "p1".into(),
            conn: Conn(1),
            membership_id: Default::default(),
            down_ms: None,
            lapsed_conn: None,
        }],
    };
    let outs = guest.handle(now, Input::Relay(FromRelay::Welcome(welcome)));
    let sent = outs.iter().any(|o| {
        matches!(
            o,
            Output::Relay(r) if matches!(
                &**r,
                ToRelay::Send { body: PeerMessage::Status { .. }, .. }
            )
        )
    });
    assert!(sent, "the status was not sent after the link came back");
}

// -------------------------------------------------------------------------------------------
// Seats beyond the room's capacity (the same check for `Joined`, `Welcome` and `Session::new`)
// -------------------------------------------------------------------------------------------

fn seats_shown(s: &Session) -> Vec<Seat> {
    s.snapshot().room.seats.iter().map(|v| v.seat).collect()
}

fn welcome_with_stray_seats(resumed: bool) -> Welcome {
    let info = |seat: Seat| bmz_arena_proto::SeatInfo {
        seat,
        name: format!("p{seat}"),
        conn: Conn(u64::from(seat)),
        membership_id: Default::default(),
        down_ms: None,
        lapsed_conn: None,
    };
    Welcome {
        seat: HOST,
        conn: Conn(1),
        token: "t".into(),
        host: HOST,
        capacity: 2,
        resumed,
        membership_id: Default::default(),
        seats: vec![info(GUEST), info(0), info(9)],
    }
}

#[test]
fn seats_beyond_the_capacity_are_not_taken_at_the_start() {
    let config = SessionConfig {
        room_id: bmz_arena_proto::RoomId("r".into()),
        my_name: "p1".into(),
        version: "t".into(),
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
        timeouts: Timeouts::default(),
        welcome: welcome_with_stray_seats(false),
    };
    let now = Instant::now();
    let mut s = Session::new(config, Box::new(|| 5), now);
    s.poll(now);
    assert_eq!(seats_shown(&s), vec![HOST, GUEST]);
}

#[test]
fn seats_beyond_the_capacity_are_not_taken_when_resuming() {
    use bmz_arena_proto::FromRelay;

    use crate::api::Input;

    let mut s = session(HOST);
    let now = Instant::now();
    s.handle(now, Input::LinkDown);
    s.handle(now, Input::Relay(FromRelay::Welcome(welcome_with_stray_seats(true))));
    assert_eq!(seats_shown(&s), vec![HOST, GUEST]);
}

/// A guest that knows its own entry (6) is shown, by a `State` of the host, an attempt in the
/// stage `Released` with `participants` as given, and then the host is lost. Returns how many
/// `RoundFinished` it was given.
fn rounds_given_after_the_host_is_lost(
    participants: Vec<bmz_arena_proto::Participant>,
    played: bool,
) -> usize {
    use bmz_arena_proto::{AttemptView, FromRelay, MembershipId};

    use crate::api::{ArenaEvent, Input, Output};

    let mut guest = session_with_membership(GUEST, MembershipId(6));
    if played {
        guest.played.insert(AttemptId(1));
    }
    let now = Instant::now();
    let mut room = session(HOST).snapshot().room;
    room.host_seq = 50;
    room.phase = Phase::Starting;
    room.attempt = Some(AttemptView {
        attempt_id: AttemptId(1),
        chart: chart(),
        rules_revision: 1,
        stage: Some(StartStage::Released),
        players: vec![HOST, GUEST],
        outcome: None,
        participants,
        picker: None,
    });
    let state = PeerMessage::State(room);
    let mut out = guest.handle(
        now,
        Input::Relay(FromRelay::Msg { from: HOST, conn: Conn(u64::from(HOST)), body: state }),
    );
    assert!(guest.snapshot().room.attempt.is_some(), "precondition: the State was adopted");
    out.extend(guest.handle(
        now,
        Input::Relay(FromRelay::Closed { reason: bmz_arena_proto::CloseReason::HostLost }),
    ));
    out.iter().filter(|o| matches!(o, Output::Event(ArenaEvent::RoundFinished { .. }))).count()
}

/// Review 5 (follow-up, changed by Review 6): the host recorded 0 as this device's entry (the
/// relay had not told it), so the exact match cannot say; whether this `Session` was given the
/// attempt (`played`) does, and the attempt is kept and given when the room closes. A session that
/// never played it is not given it, and an entry that is known and another one is not this device.
#[test]
fn a_participant_entry_of_0_for_my_seat_falls_back_to_the_seat_number() {
    use bmz_arena_proto::{MembershipId, Participant};
    let who = |seat, m| Participant { seat, membership_id: MembershipId(m) };
    assert_eq!(rounds_given_after_the_host_is_lost(vec![who(HOST, 0), who(GUEST, 0)], true), 1);
    assert_eq!(rounds_given_after_the_host_is_lost(vec![who(HOST, 0), who(GUEST, 0)], false), 0);
    assert_eq!(rounds_given_after_the_host_is_lost(vec![who(HOST, 3), who(GUEST, 6)], false), 1);
    assert_eq!(rounds_given_after_the_host_is_lost(vec![who(HOST, 3), who(GUEST, 9)], true), 0);
}

/// Review 5 (follow-up): the picker whose acceptance waits for the host's answer cannot queue a
/// `Ready(false)` (it is `NotAllowed`, as without a waiting request); another seat still can.
#[test]
fn a_picker_cannot_queue_an_unready_behind_its_waiting_ready() {
    use super::mirror::{PKind, Pending};
    use crate::api::Action;

    let ready_false = Action::Ready { attempt_id: AttemptId(1), ready: false, options: None };
    for (picker, expected) in [(GUEST, Err(ErrorCode::NotAllowed)), (HOST, Ok(()))] {
        let mut guest = session(GUEST);
        guest.mirror.room.picker = picker;
        let now = Instant::now();
        guest.mirror.pending = Some(Pending {
            bmz_req: 1,
            req: 1,
            kind: PKind::Ready { attempt: AttemptId(1) },
            message: PeerMessage::Beat { host_seq: 0 },
            deadline: Some(now),
            then: None,
            gone_is_ok: false,
        });
        let room = guest.mirror.room.clone();
        let got = guest.precheck(&room, true, false, &ready_false).map(|_| ());
        assert_eq!(got, expected, "picker {picker}");
    }
}

/// Review 5, point M: a relay that sends no `Welcome.membership_id` leaves it 0 (unknown), and
/// the session works as before. A `Resume` that brings one fills in the missing value once, and
/// does not change it afterwards.
#[test]
fn the_own_membership_of_a_relay_that_sends_none_is_zero() {
    use bmz_arena_proto::{FromRelay, MembershipId};

    use crate::api::Input;

    let mut s = session(HOST);
    assert_eq!(s.snapshot().my_membership_id, MembershipId(0));
    assert_eq!(s.membership_id(), MembershipId(0));
    let now = Instant::now();
    s.handle(now, Input::LinkDown);
    s.handle(now, Input::Relay(FromRelay::Welcome(welcome_with_stray_seats(true))));
    assert_eq!(s.snapshot().my_membership_id, MembershipId(0), "a resume without one");
    let mut known = welcome_with_stray_seats(true);
    known.membership_id = MembershipId(6);
    s.handle(now, Input::LinkDown);
    s.handle(now, Input::Relay(FromRelay::Welcome(known)));
    assert_eq!(s.snapshot().my_membership_id, MembershipId(6), "taken once when it was unknown");
    let mut other = welcome_with_stray_seats(true);
    other.membership_id = MembershipId(8);
    s.handle(now, Input::LinkDown);
    s.handle(now, Input::Relay(FromRelay::Welcome(other)));
    assert_eq!(s.snapshot().my_membership_id, MembershipId(6), "a resume does not change it");
}

// -------------------------------------------------------------------------------------------
// The member's request: only the host's answer settles it
// -------------------------------------------------------------------------------------------

mod answers {
    use bmz_arena_proto::{FromRelay, PeerMessage, PlayOptions, ToRelay};

    use super::*;
    use crate::api::{Action, ArenaCommand, ArenaEvent, Input, Output};

    fn host_says(s: &mut Session, now: Instant, body: PeerMessage) -> Vec<Output> {
        s.handle(
            now,
            Input::Relay(FromRelay::Msg { from: HOST, conn: Conn(u64::from(HOST)), body }),
        )
    }

    /// A guest that is the picker and has proposed (request 1 is the first it made).
    fn proposing() -> (Session, Instant, u64) {
        let mut s = session(GUEST);
        let now = Instant::now();
        s.mirror.room.picker = GUEST;
        s.mirror.room.host_seq = 1;
        s.handle(
            now,
            Input::Command(ArenaCommand::Status(PlayerStatus {
                scene: Scene::Select,
                can_start: true,
                reason: None,
                extras: Default::default(),
            })),
        );
        s.commit_view();
        let request_id = 77;
        let outs = s.handle(
            now,
            Input::Command(ArenaCommand::Action {
                request_id,
                expected_revision: s.revision(),
                action: Action::Propose {
                    chart: chart(),
                    options: PlayOptions::default(),
                    ready: false,
                },
            }),
        );
        assert!(
            !outs.iter().any(|o| matches!(o, Output::Event(ArenaEvent::ActionResult { .. }))),
            "precondition: the request waits: {outs:?}"
        );
        assert!(s.mirror.pending.is_some());
        (s, now, request_id)
    }

    fn answered(outs: &[Output]) -> usize {
        outs.iter().filter(|o| matches!(o, Output::Event(ArenaEvent::ActionResult { .. }))).count()
    }

    fn newer_state(s: &Session) -> PeerMessage {
        let mut room = s.mirror.room.clone();
        room.host_seq += 1;
        PeerMessage::State(room)
    }

    #[test]
    fn a_state_never_answers_a_pending_request() {
        let (mut s, now, _) = proposing();
        let state = newer_state(&s);
        let outs = host_says(&mut s, now, state);
        assert_eq!(answered(&outs), 0);
        assert!(s.mirror.pending.is_some(), "the request still waits for the host's answer");
    }

    #[test]
    fn a_sync_done_of_an_older_sync_is_ignored() {
        let (mut s, now, _) = proposing();
        s.handle(now, Input::Command(ArenaCommand::Sync));
        let wait = s.mirror.sync.expect("a sync is out");
        let outs = host_says(&mut s, now, PeerMessage::SyncDone { id: wait.id + 5, host_seq: 1 });
        assert_eq!(answered(&outs), 0);
        assert!(s.mirror.pending.is_some());
        assert_eq!(s.mirror.sync.map(|w| w.id), Some(wait.id), "the wait goes on");
    }

    #[test]
    fn a_sync_done_ahead_of_its_state_asks_again() {
        let (mut s, now, _) = proposing();
        s.handle(now, Input::Command(ArenaCommand::Sync));
        let wait = s.mirror.sync.expect("a sync is out");
        let outs = host_says(&mut s, now, PeerMessage::SyncDone { id: wait.id, host_seq: 9 });
        let asked = outs
            .iter()
            .filter(|o| {
                matches!(o, Output::Relay(r) if matches!(
                    &**r,
                    ToRelay::Send { body: PeerMessage::Sync { .. }, .. }
                ))
            })
            .count();
        assert_eq!(asked, 1, "the state of the answer is missing: ask again");
        assert_eq!(answered(&outs), 0);
        assert!(s.mirror.pending.is_some());
    }
}

// -------------------------------------------------------------------------------------------
// Ticks are not kept for the host's return
// -------------------------------------------------------------------------------------------

/// The host's player quits while the link is cut, after a thousand ticks. The quit is not pushed
/// out by the ticks: when the link is back the host seat has quit in the `Match`.
#[test]
fn ticks_while_the_host_is_cut_are_not_kept() {
    use bmz_arena_proto::{FromRelay, PlayEndReason, Tick};

    use crate::api::{ArenaCommand, Input};
    use crate::session::local::{Job, LocalPlay};

    let mut s = session(HOST);
    let now = Instant::now();
    let play_id = play(HOST).play_id;
    s.local = LocalPlay::Playing {
        job: Job {
            attempt_id: AttemptId(1),
            sha256: chart().sha256.clone(),
            md5: None,
            seed: 1,
            bms_random_seed: 1,
        },
        play: play_id,
        batch: 0,
        ended: None,
        total_notes: 10,
    };
    s.host.as_mut().expect("host").m = Match::Playing {
        attempt: attempt(),
        facts: facts(true),
        at: now,
        deadline: now + Duration::from_secs(60),
    };
    s.handle(now, Input::LinkDown);
    for i in 0..1000 {
        let tick = Tick {
            play_id,
            time_us: i64::from(i) * 1000,
            ex: 0,
            combo: 0,
            max_combo: 0,
            past_notes: 0,
            gauge: 0.0,
            keys: 0,
            gauge_type: None,
        };
        s.handle(now, Input::Command(ArenaCommand::Tick(tick)));
    }
    s.handle(
        now,
        Input::Command(ArenaCommand::PlayEnd { play_id, reason: PlayEndReason::Aborted }),
    );
    let later = now + Duration::from_secs(2);
    let welcome = Welcome {
        seat: HOST,
        conn: Conn(9),
        token: "t2".into(),
        host: HOST,
        capacity: 2,
        resumed: true,
        membership_id: Default::default(),
        seats: vec![bmz_arena_proto::SeatInfo {
            seat: GUEST,
            name: "p2".into(),
            conn: Conn(u64::from(GUEST)),
            membership_id: Default::default(),
            down_ms: None,
            lapsed_conn: None,
        }],
    };
    s.handle(later, Input::Relay(FromRelay::Welcome(welcome)));
    let Match::Playing { facts, .. } = &s.host.as_ref().expect("host").m else {
        panic!("the match is not playing")
    };
    assert_eq!(facts.seats[&HOST].end, Some(End::Quit), "the host's quit is in the facts");
    assert!(facts.seats[&GUEST].end.is_none(), "the guest still plays");
}

// -------------------------------------------------------------------------------------------
// whose turn it is: the host and a device plan the same round (Review 8)
// -------------------------------------------------------------------------------------------

fn finished(outcome: Outcome) -> Match {
    Match::Finished {
        attempt_id: AttemptId(1),
        chart: chart(),
        players: vec![HOST, GUEST],
        participants: Vec::new(),
        outcome,
        results: Vec::new(),
        away: Default::default(),
    }
}

#[test]
fn the_room_and_a_device_plan_the_same_round() {
    let now = Instant::now();
    let timeouts = Timeouts::default();
    let decided = || finished(Outcome::Decided { winner: None, forfeits: vec![] });
    let void = || finished(Outcome::Void { reason: reason() });
    // The guest's seat: connected, cut, or empty.
    let guests = [
        Some(Presence::Up { conn: Conn(2) }),
        Some(Presence::Down { since: now, last: Conn(2) }),
        None,
    ];
    for m in [decided(), void(), Match::Idle] {
        for picker in [HOST, GUEST] {
            for attempt_picker in [HOST, GUEST] {
                for pick in [PickMode::Host, PickMode::Alternate, PickMode::Rotate] {
                    for guest in guests {
                        let mut s = seats();
                        match guest {
                            Some(presence) => s.get_mut(&GUEST).unwrap().presence = presence,
                            None => {
                                s.remove(&GUEST);
                            }
                        }
                        let mut agg = agg();
                        agg.picker = picker;
                        agg.attempt_picker = attempt_picker;
                        agg.settings.pick = pick;
                        let shown = view::room_state(&m, &agg, &s, 0);
                        let mut ids: crate::api::IdSource = Box::new(|| 1);
                        let cx = Cx {
                            now,
                            t: &timeouts,
                            seats: &mut s,
                            agg: &mut agg,
                            ids: &mut ids,
                            acts: Vec::new(),
                        };
                        let plan = cx.next_round_plan(&m);
                        assert_eq!(
                            proposal_plan(&shown),
                            (plan.picker, plan.round),
                            "{picker} {attempt_picker} {pick:?} {}",
                            shown.seats.len()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_state_without_the_attempts_picker_goes_by_the_rooms_picker() {
    let m = finished(Outcome::Decided { winner: None, forfeits: vec![] });
    let mut shown = room(&m, &seats());
    shown.attempt.as_mut().unwrap().picker = None;
    for (picker, next) in [(GUEST, HOST), (HOST, GUEST)] {
        shown.picker = picker;
        assert_eq!(proposal_plan(&shown), (next, shown.round + 1));
    }
}
