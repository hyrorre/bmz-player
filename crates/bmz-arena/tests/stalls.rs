//! Review: waits that never end, and results the two devices disagree on.
//!
//! Every test asserts what the design (PR #321 sections 8 and 9) asks for. A failing test is a
//! finding; the comment above it says what happens instead.

mod common;

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent, CloseReason, Input};
use bmz_arena_proto::{
    AttemptBody, ErrorCode, Outcome, Phase, PlayId, Scene, SeatLink, StartStage,
};
use common::*;

fn link(net: &Net, seat: u8) -> SeatLink {
    net.snapshot(HOST).room.seats.iter().find(|s| s.seat == seat).expect("seat").link
}

fn outcome(net: &Net, seat: u8) -> Option<Outcome> {
    net.snapshot(seat).room.attempt.and_then(|a| a.outcome)
}

fn round_outcomes(net: &Net, seat: u8) -> Vec<Outcome> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn playing(host: Play, guest: Play) -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = host;
    net.sim(GUEST).play = guest;
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net
}

/// Finishes round 1 so that the guest is the picker.
fn guest_picks(net: &mut Net) {
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
}

// ---------------------------------------------------------------------------------------------
// P1: the State that carries the outcome is lost
// ---------------------------------------------------------------------------------------------

/// Found by `review_fuzz` (seed 436). The host decides the round, but the one `State` that
/// carries the outcome does not reach the guest. The guest keeps resending its `Result`; the host
/// ignores the duplicates without answering, so the guest stays in `Playing` for good: no
/// `RoundFinished`, `locked`, `Leave` refused with `decided`. This is the section 4 symptom
/// ("the healthy side finished but the round never ends") on the member side.
#[test]
fn lost_outcome_state_leaves_the_member_playing_forever() {
    let mut net = playing(Play::Finish { ex: 300 }, Play::Finish { ex: 200 });
    net.hold_between(GUEST, HOST, "result");
    net.advance_secs(10);
    net.drop_next(HOST, GUEST, "state");
    net.release_held();
    assert_eq!(net.phase(), Phase::Finished, "the host decided");
    net.advance_secs(120);
    let guest = net.snapshot(GUEST);
    assert_eq!(guest.room.phase, Phase::Finished, "the guest still shows {:?}", guest.room.phase);
    assert_eq!(net.round_finished(GUEST), 1, "no RoundFinished on the guest");
    assert!(!guest.locked, "the guest stays locked");
    assert_eq!(guest.allowed.leave, Ok(()), "the guest cannot leave");
}

// ---------------------------------------------------------------------------------------------
// P1: a seat stays `Unconfirmed` for good
// ---------------------------------------------------------------------------------------------

/// Found by `review_fuzz` (seeds 265, 476). The guest drops during `Loading` and comes back
/// within the 5 s abort window. Its `Aborted` was produced while the link was down (lost), and
/// it is not sent again after the resumption. The host, still in `Aborting`, answers the guest's
/// `Hello`/`Sync`/resumption with a `State` only: the running abort is not resent, because only
/// seats already in `unconfirmed` get one. At 5 s the host marks the seat `Unconfirmed`, and no
/// message is left that would clear it: every proposal is refused with `peer_unconfirmed` until
/// the guest happens to send a `Sync` by hand.
#[test]
fn resume_inside_the_abort_window_leaves_the_seat_unconfirmed() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Never;
    net.start_round();
    net.advance_ms(500);
    assert_eq!(net.snapshot(HOST).room.attempt.and_then(|a| a.stage), Some(StartStage::Loading));
    net.disconnect(GUEST);
    net.advance_ms(4_000);
    net.resume(GUEST);
    net.advance_secs(60);
    assert_eq!(link(&net, GUEST), SeatLink::Connected, "seat 2 stays Unconfirmed");
    assert_eq!(net.propose(HOST, true), Ok(()));
}

/// A member that reported a failure (`Failed`, the player still holds the reservation) has no
/// deadline of its own: it waits for the host's `Abort`. When the `Abort` (with its 4 resends) and
/// the following `State` are lost, nothing ever moves again: the host marks the seat
/// `Unconfirmed` and waits for a `Sync`; the member waits for an `Abort` and never sends one.
/// The player keeps its reservation, `Leave` is refused, and the room refuses every proposal.
/// Design section 9: "各BMZも期限切れなら自力で予約を破棄".
#[test]
fn failed_member_waits_for_an_abort_forever() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Never;
    net.start_round();
    net.advance_ms(500);
    let attempt_id = net.attempt_id().expect("attempt");
    // A 10 s outage from the host to the guest, the guest's player fails meanwhile.
    net.block(HOST, GUEST);
    net.input(
        GUEST,
        Input::Command(ArenaCommand::StartFailed { attempt_id, error: ErrorCode::LoadFailed }),
    );
    net.settle();
    net.advance_secs(10);
    net.clear_drops();
    net.advance_secs(300);
    assert!(net.node(GUEST).sim.is_clear(), "the guest's player still holds the reservation");
    assert_eq!(net.snapshot(GUEST).allowed.leave, Ok(()), "the guest cannot leave");
    assert_eq!(link(&net, GUEST), SeatLink::Connected, "seat 2 stays Unconfirmed");
    assert_eq!(net.node(GUEST).session.next_deadline(), None);
}

// ---------------------------------------------------------------------------------------------
// P2: lost `Status`, lost `State` — never repaired
// ---------------------------------------------------------------------------------------------

/// Found by `review_fuzz` (40 of 500 seeds). `Status` is sent only when it changes and is never
/// sent again, not even after a resumption. A screen change made while the link was down leaves
/// the host with the old scene for good: every proposal is `peer_busy` although the guest is on
/// SELECT, until the guest changes screens again.
#[test]
fn status_changed_while_disconnected_is_never_sent() {
    let mut net = Net::duel();
    net.set_scene(GUEST, Scene::Play);
    net.disconnect(GUEST);
    net.set_scene(GUEST, Scene::Select);
    net.resume(GUEST);
    net.advance_secs(30);
    let seen = net.snapshot(HOST).room.seats.iter().find(|s| s.seat == GUEST).unwrap().scene;
    assert_eq!(seen, Scene::Select, "the host still sees the guest on {seen:?}");
    assert_eq!(net.propose(HOST, true), Ok(()));
}

/// Found by `review_fuzz` (seeds 244, 308, 356). The `State` that moves the proposal to
/// `Confirm` is lost. The guest still shows `Proposed`, so its own session refuses its acceptance
/// (`wrong_phase`), while the host waits in `Confirm` (which has no deadline). Neither side can
/// make progress until the picker cancels.
#[test]
fn lost_confirm_state_blocks_the_acceptance() {
    let mut net = Net::duel();
    net.hold_between(GUEST, HOST, "have");
    net.propose(HOST, true).expect("propose");
    net.drop_next(HOST, GUEST, "state");
    net.release_held();
    assert_eq!(net.phase(), Phase::Confirm);
    net.advance_secs(60);
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Confirm, "the guest still shows Proposed");
    assert_eq!(net.decide(GUEST), Ok(()));
}

/// The guest proposes; the `State` that shows the proposal is lost, the `ActionResult ok` arrives,
/// and the proposal is withdrawn right away (the host does not own the chart). The guest's
/// `locked_attempt` was never learnt, so the next `State` (Idle) does not unlock it: the guest is
/// `locked` with nothing to cancel, and `Leave` is refused (`decided`) for good.
#[test]
fn lost_proposed_state_keeps_the_picker_locked() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.sim(HOST).owns_chart = false;
    net.drop_next(HOST, GUEST, "state");
    let result = net.propose(GUEST, true);
    assert_eq!(result, Ok(()));
    net.advance_secs(60);
    assert_eq!(net.phase(), Phase::Idle);
    let guest = net.snapshot(GUEST);
    assert_eq!(guest.room.phase, Phase::Idle);
    assert!(!guest.locked, "the guest stays locked with no attempt");
    assert_eq!(guest.allowed.leave, Ok(()), "the guest cannot leave");
}

// ---------------------------------------------------------------------------------------------
// P2: the outcome depends on one lost message, or differs between the devices
// ---------------------------------------------------------------------------------------------

/// A manual quit after both started is a forfeit (design section 9). The forfeit is carried by
/// one `PlayEnd(Aborted)`, which is not resent (only `Abort` and `Result` are). When it is lost
/// the round becomes `Void { result_missing }` instead of a win for the host.
#[test]
fn lost_play_end_turns_a_forfeit_into_a_void() {
    let mut net = playing(Play::Finish { ex: 300 }, Play::Quit { notes: 50 });
    net.drop_next(GUEST, HOST, "play_end");
    net.advance_secs(60);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![GUEST] })
    );
}

/// The host drops during the play and is back at 29.9 s; the relay tells the guest
/// (`MemberResumed`). The guest still closes the room at 30.0 s because its 30 s limit is only
/// cleared when the next `State` arrives (here 0.3 s later). Result: the guest shows
/// `Void { host_lost }` and `Closed`, the host shows its own forfeit (`winner: guest`).
#[test]
fn guest_closes_although_the_relay_reported_the_host_back() {
    let mut net = playing(Play::Finish { ex: 300 }, Play::Finish { ex: 200 });
    net.disconnect(HOST);
    net.advance(Duration::from_millis(29_800));
    net.delay(HOST, GUEST, "state", Duration::from_millis(300));
    net.resume(HOST);
    net.advance_secs(5);
    let closed = net.count_events(GUEST, |e| matches!(e, ArenaEvent::Closed { .. }));
    assert_eq!(
        closed,
        0,
        "the guest closed the room; guest {:?} / host {:?}",
        round_outcomes(&net, GUEST),
        round_outcomes(&net, HOST)
    );
    assert_eq!(round_outcomes(&net, GUEST), round_outcomes(&net, HOST));
}

/// The guest's own link drops during the play and does not come back. The host decides a
/// forfeit of the guest (section 9). The guest, after 30 s, closes with `HostLost` and reports
/// `Void { host_lost }` for the same round: the two devices disagree, and the reason names the
/// host although it was the guest's own link.
#[test]
fn member_that_lost_its_own_link_reports_a_different_outcome() {
    let mut net = playing(Play::Finish { ex: 300 }, Play::Finish { ex: 200 });
    net.disconnect(GUEST);
    net.advance_secs(40);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![GUEST] })
    );
    let guest = round_outcomes(&net, GUEST);
    let closed: Vec<CloseReason> = net
        .events(GUEST)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::Closed { reason } => Some(*reason),
            _ => None,
        })
        .collect();
    assert!(
        guest.iter().all(|o| !matches!(o, Outcome::Void { .. })),
        "the guest reports {guest:?} and closes with {closed:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// P3: order of delivery is assumed
// ---------------------------------------------------------------------------------------------

/// `PlayStart` (to everyone) and `StartReady` (to the host) are two sends. When `StartReady`
/// arrives first it is ignored (nothing is held back, nothing is aborted). The relay keeps the
/// order of a connection, so this is outside its guarantee: the next `Beat` shows the guest
/// that the host still has it loading, and the guest sends its report again.
#[test]
fn start_ready_before_play_start_is_ignored_and_the_beat_repairs_it() {
    let mut net = Net::duel();
    net.delay(GUEST, HOST, "play_start", Duration::from_millis(50));
    net.start_round();
    net.advance_secs(1);
    let failed = net.aborts().into_iter().find(|(_, _, r)| r.code == ErrorCode::Failed);
    assert_eq!(failed, None, "aborted by reordering");
    assert_eq!(net.phase(), Phase::Starting, "the early StartReady was not counted");
    net.advance_secs(6);
    assert_eq!(net.phase(), Phase::Playing, "the guest's report was sent again");
}

/// The `Prepare` overtakes the `State` that shows the guest ready: the guest refuses with
/// `StartFailed { wrong_attempt }` and the attempt is aborted.
#[test]
fn prepare_before_its_state_aborts_the_attempt() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.delay(HOST, GUEST, "state", Duration::from_millis(50));
    let attempt_id =
        net.snapshot(GUEST).room.attempt.as_ref().map(|a| a.attempt_id).expect("attempt");
    let options = net.node(GUEST).sim.options.clone();
    net.act_nowait(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options) });
    net.settle();
    net.advance_secs(1);
    net.clear_delays();
    let wrong = net.aborts().into_iter().find(|(_, _, r)| r.code == ErrorCode::WrongAttempt);
    assert_eq!(wrong, None, "aborted by reordering");
}

// ---------------------------------------------------------------------------------------------
// P3: limits exactly at the boundary
// ---------------------------------------------------------------------------------------------

/// The 15 s resumption limit is `>` for the host (`saturating_duration_since(lost_at) >
/// play_resume`) and `>=` for a member (`now >= resume_dl`). A guest back at exactly 15.000 s
/// forfeits; a host back at exactly 15.000 s does not.
#[test]
fn resumption_at_exactly_15s_is_treated_alike() {
    let mut guest = playing(Play::Finish { ex: 300 }, Play::Finish { ex: 200 });
    guest.disconnect(GUEST);
    guest.advance(Duration::from_secs(15));
    guest.resume(GUEST);
    guest.advance_secs(30);
    let guest_forfeits = matches!(
        outcome(&guest, HOST),
        Some(Outcome::Decided { ref forfeits, .. }) if forfeits.contains(&GUEST)
    );

    let mut host = playing(Play::Finish { ex: 300 }, Play::Finish { ex: 200 });
    host.disconnect(HOST);
    host.advance(Duration::from_secs(15));
    host.resume(HOST);
    host.advance_secs(30);
    let host_forfeits = matches!(
        outcome(&host, HOST),
        Some(Outcome::Decided { ref forfeits, .. }) if forfeits.contains(&HOST)
    );
    assert_eq!(
        guest_forfeits, host_forfeits,
        "guest forfeits: {guest_forfeits}, host: {host_forfeits}"
    );
}

/// Q4: "接続中の参加者全員が SELECT に戻ったら自動で次の選曲へ". The host only checks this when a
/// `Status` changes to SELECT while in `Finished`. When both are already on SELECT as the round
/// ends (here: the guest's result never comes, decided by its judge track 15 s after the chart
/// end), the room stays in
/// `Finished` until `NextRound` or the next picker's `Propose`.
#[test]
fn everyone_already_on_select_goes_on_to_the_next_selection() {
    let mut net = Net::duel();
    net.sim(GUEST).play = Play::NoResult { ex: 200 };
    net.start_round();
    net.set_scene(HOST, Scene::Play);
    net.set_scene(GUEST, Scene::Play);
    net.advance_secs(8);
    net.set_scene(HOST, Scene::Select);
    net.set_scene(GUEST, Scene::Select);
    net.advance_secs(30);
    assert_eq!(net.snapshot(HOST).room.history.len(), 1);
    assert_eq!(net.phase(), Phase::Idle, "both are on SELECT");
}

// ---------------------------------------------------------------------------------------------
// Holds (no finding): kept as regression checks of what was tried
// ---------------------------------------------------------------------------------------------

/// Duplicated `Release`, `Load`, `Prepare` and `Abort` change nothing.
#[test]
fn duplicated_start_messages_are_harmless() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(1);
    let attempt_id = net.attempt_id().unwrap();
    for message in [
        att(attempt_id, AttemptBody::Load),
        att(attempt_id, AttemptBody::Release { lead_ms: 2000 }),
        att(
            attempt_id,
            AttemptBody::Prepare {
                sha256: chart().sha256,
                rules_revision: 1,
                players: vec![1, 2],
                seed: 1,
                bms_random_seed: 1,
            },
        ),
    ] {
        net.inject(GUEST, HOST, message);
    }
    assert_eq!(net.start_charts(GUEST), 1);
    assert_eq!(net.release_starts(GUEST), 1);
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    net.assert_quiescent_in(Phase::Finished);
}

/// A `Result` for a play id that is not registered, and the old attempt's messages after the
/// next attempt started, are ignored.
#[test]
fn stale_play_messages_are_ignored() {
    let mut net = playing(Play::Finish { ex: 300 }, Play::Finish { ex: 200 });
    let attempt_id = net.attempt_id().unwrap();
    net.inject(
        HOST,
        GUEST,
        att(
            attempt_id,
            AttemptBody::PlayEnd {
                play_id: PlayId(999_999),
                reason: bmz_arena_proto::PlayEndReason::Aborted,
            },
        ),
    );
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
    let _ = Action::NextRound;
}
