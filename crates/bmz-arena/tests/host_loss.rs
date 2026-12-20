//! The host's absence and this device's own link together (section 9), and whether the two
//! devices can end a round differently.

mod common;

use std::time::Duration;

use bmz_arena::{ArenaEvent, CloseReason};
use bmz_arena_proto::{Outcome, Phase, Seat};
use common::*;

fn closed(net: &Net, seat: Seat) -> bool {
    net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. })) > 0
}

fn outcomes(net: &Net, seat: Seat) -> Vec<Outcome> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn playing() -> Net {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net
}

/// The host drops during a play and comes back after 20 s (it forfeits by section 9). The relay
/// reports the return to the guest, but the host's messages to the guest are lost for 30 s
/// more (the guest's messages to the host arrive).
///
/// Expected: the guest never announces an outcome other than the host's. After the host was
/// reported back, the host is the one that decides; the guest may close (`HostLost`) but does
/// not void.
/// Without the fix: `host_notified` stays set after `MemberResumed` (it is cleared only when a state is
/// taken), so the guest closes 30 s after the return with `Void { disconnected }`, while the host
/// decided `Decided { winner: 2, forfeits: [1] }`.
#[test]
fn the_guest_does_not_void_a_round_the_host_decided_after_its_return() {
    let mut net = playing();
    net.disconnect(HOST);
    net.advance_secs(20);
    net.block(HOST, GUEST);
    net.resume(HOST);
    net.advance_secs(40);
    let host = outcomes(&net, HOST);
    let guest = outcomes(&net, GUEST);
    assert!(matches!(host.last(), Some(Outcome::Decided { .. })), "host: {host:?}");
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    for outcome in &guest {
        assert_eq!(Some(outcome), host.last(), "host {host:?} / guest {guest:?}");
    }
}

/// Both links drop: the host's (reported), then the guest's own for 5 s while the host is still
/// away; the host never comes back.
///
/// Design section 9: "中継全体の障害、両者の切断、結果を確定できない通信障害 → 未確定の試合は無効".
/// The host closes at 30 s with `Void { disconnected }`.
/// Without the fix: the guest's own drop sets `own_dropped`, so the guest restarts its 30 s from its own
/// return and then closes without an outcome (its player is not told the round is void). Not a
/// contradiction (nothing is announced), but not what the design's row says; see the report.
#[test]
fn both_links_dropped_and_no_host_ends_as_void_on_the_guest() {
    let mut net = Net::duel();
    net.sim(HOST).song = Duration::from_secs(90);
    net.sim(GUEST).song = Duration::from_secs(90);
    net.start_round();
    net.advance_secs(1);
    net.disconnect(HOST);
    net.advance_secs(5);
    net.disconnect(GUEST);
    net.advance_secs(5);
    net.resume(GUEST);
    net.advance_secs(60);
    assert!(closed(&net, GUEST) && closed(&net, HOST), "precondition: both closed");
    let host = outcomes(&net, HOST);
    let guest = outcomes(&net, GUEST);
    assert!(matches!(host.last(), Some(Outcome::Void { .. })), "host: {host:?}");
    assert_eq!(guest, host, "guest {guest:?}");
}

/// Holds: the host's link drops for good while the guest's link holds: both end the round as
/// void with the same reason.
#[test]
fn holds_host_gone_for_good_both_void_with_the_same_reason() {
    let mut net = Net::duel();
    net.sim(HOST).song = Duration::from_secs(90);
    net.sim(GUEST).song = Duration::from_secs(90);
    net.start_round();
    net.advance_secs(1);
    net.disconnect(HOST);
    net.advance_secs(45);
    let host = outcomes(&net, HOST);
    let guest = outcomes(&net, GUEST);
    assert!(matches!(host.last(), Some(Outcome::Void { .. })));
    assert_eq!(guest, host);
}

/// Holds: the host comes back after 20 s with working links: both show the host's forfeit.
#[test]
fn holds_host_back_after_20_s_forfeits_on_both() {
    let mut net = playing();
    net.disconnect(HOST);
    net.advance_secs(20);
    net.resume(HOST);
    net.advance_secs(40);
    let host = outcomes(&net, HOST);
    assert_eq!(host.last(), Some(&Outcome::Decided { winner: Some(GUEST), forfeits: vec![HOST] }));
    assert_eq!(outcomes(&net, GUEST), host);
}

/// The host drops (reported); 5 s later the guest's own link drops; the host is back at 20 s,
/// which the guest cannot hear; the guest's link is back at 33 s. While its own link is down the
/// guest cannot know whether the host came back, so the wait for the host does not run: it does
/// not close at the host's 30 s, finds the host at 33 s and the room goes on.
#[test]
fn own_link_down_does_not_close_at_the_hosts_30_s() {
    let mut net = Net::duel();
    net.disconnect(HOST);
    net.advance_secs(5);
    net.disconnect(GUEST);
    net.advance_secs(15);
    net.resume(HOST);
    net.advance_secs(13);
    net.resume(GUEST);
    net.advance_secs(10);
    assert!(!closed(&net, GUEST), "the guest closed while its own link was down");
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
}

/// The own link has a limit of its own (`Timeouts::own_link`, 60 s): past it the guest closes
/// with `OwnLinkLost`, not `HostLost`, and without deciding the round.
#[test]
fn own_link_down_for_good_closes_with_its_own_reason() {
    let mut net = Net::duel();
    net.disconnect(GUEST);
    net.advance_secs(59);
    assert!(!closed(&net, GUEST));
    net.advance_secs(2);
    let reasons: Vec<CloseReason> = net
        .events(GUEST)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::Closed { reason } => Some(*reason),
            _ => None,
        })
        .collect();
    assert_eq!(reasons, vec![CloseReason::OwnLinkLost]);
}
