//! Two tasks against the real relay, with the simulated player of `bmz-arena`'s tests in the
//! place of the application. Ignored by default: start the relay (`bun run relay:dev`), then
//!
//! ```sh
//! BMZ_ARENA_RELAY_URL=http://127.0.0.1:8787 cargo test -p bmz-arena-client --locked \
//!     --test relay_e2e -- --ignored
//! ```
//!
//! Every test makes its own room, so they run side by side. The relay's times are the real ones:
//! the longest tests take about 40 seconds. A connection is cut by a forwarder in between.

#[path = "../../bmz-arena/tests/common/sim.rs"]
#[allow(dead_code)]
mod sim;

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent, IdSource, PlayerStatus};
use bmz_arena_client::{
    ArenaHandle, ArenaOptions, EndReason, EntryError, LinkStatus, RelayUrl, RoomTarget,
};
use bmz_arena_proto::{
    AttemptId, CloseReason, ErrorCode, LayoutNote, Outcome, Phase, RoomId, RoomRules, RoomSettings,
    Scene, Seat, SeatLink,
};
use sim::{Play, SimPlayer};
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::{Instant, sleep};

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn relay_text() -> String {
    std::env::var("BMZ_ARENA_RELAY_URL").expect("BMZ_ARENA_RELAY_URL names the running relay")
}

fn relay() -> RelayUrl {
    RelayUrl::parse(&relay_text()).expect("a relay on this computer")
}

/// Forwards to the relay until it is told to cut.
struct Forwarder {
    url: RelayUrl,
    open: watch::Sender<bool>,
}

impl Forwarder {
    async fn new() -> Self {
        let upstream =
            relay_text().trim().trim_start_matches("http://").trim_end_matches('/').to_string();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = RelayUrl::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let (open, watched) = watch::channel(true);
        tokio::spawn(async move {
            while let Ok((mut down, _)) = listener.accept().await {
                if !*watched.borrow() {
                    continue;
                }
                let (upstream, mut watched) = (upstream.clone(), watched.clone());
                tokio::spawn(async move {
                    let Ok(mut up) = TcpStream::connect(upstream).await else { return };
                    tokio::select! {
                        _ = copy_bidirectional(&mut down, &mut up) => {}
                        _ = watched.wait_for(|open| !*open) => {}
                    }
                });
            }
        });
        Self { url, open }
    }

    /// Cuts what is connected and refuses what comes.
    fn cut(&self) {
        self.open.send_replace(false);
    }

    fn mend(&self) {
        self.open.send_replace(true);
    }
}

struct Player {
    handle: ArenaHandle,
    sim: SimPlayer,
    /// Every event of the progress, in order.
    events: Vec<ArenaEvent>,
    display: Vec<ArenaEvent>,
    links: Vec<LinkStatus>,
    sent: Option<PlayerStatus>,
    next_request: u64,
    /// Puts this many notes in the `PlayStart`.
    notes: Option<u32>,
    /// The size of the `PlayStart` sent, in bytes of JSON.
    play_start_bytes: usize,
}

impl Player {
    fn new(seat: Seat, relay: &RelayUrl, room: RoomTarget, ids: Option<IdSource>) -> Self {
        let options = ArenaOptions {
            relay: relay.clone(),
            room,
            name: format!("e2e{seat}"),
            version: "e2e".into(),
            settings: RoomSettings::default(),
            rules: RoomRules::default(),
        };
        let handle = match ids {
            Some(ids) => ArenaHandle::spawn_with_ids(u64::from(seat), options, ids),
            None => ArenaHandle::spawn(u64::from(seat), options),
        };
        Self {
            handle,
            sim: SimPlayer::new(seat),
            events: Vec::new(),
            display: Vec::new(),
            links: Vec::new(),
            sent: None,
            next_request: 0,
            notes: None,
            play_start_bytes: 0,
        }
    }

    fn pump(&mut self) {
        let link = self.handle.status().link;
        if self.links.last() != Some(&link) {
            self.links.push(link);
        }
        while let Some(event) = self.handle.try_event() {
            let event = event.event;
            match event {
                ArenaEvent::ReleaseStart { .. } => self.sim.scene = Scene::Play,
                ArenaEvent::RoundFinished { .. } | ArenaEvent::AbortStart { .. } => {
                    self.sim.scene = Scene::Select;
                }
                _ => {}
            }
            self.events.push(event.clone());
            self.sim.push_event(event);
        }
        self.display.extend(self.handle.take_display_events().into_iter().map(|e| e.event));
        let mut commands = self.sim.step(std::time::Instant::now());
        if self.sent != Some(self.sim.status()) && link == LinkStatus::Connected {
            self.sent = Some(self.sim.status());
            commands.insert(0, self.sim.status_command());
        }
        for mut command in commands {
            if let (ArenaCommand::PlayStart { start, .. }, Some(notes)) = (&mut command, self.notes)
            {
                start.notes = (0..notes)
                    .map(|id| LayoutNote {
                        id,
                        time_us: 10_000_000 + i64::from(id) * 1_000,
                        lane: (id % 7 + 1) as u8,
                        kind: 0,
                        end_time_us: 0,
                    })
                    .collect();
                self.play_start_bytes = serde_json::to_string(start).unwrap().len();
            }
            // Refused only when the task has ended.
            let _ = self.handle.command(command);
        }
    }

    fn finished(&self) -> Vec<&ArenaEvent> {
        self.events.iter().filter(|e| matches!(e, ArenaEvent::RoundFinished { .. })).collect()
    }

    fn outcome(&self) -> Outcome {
        match self.finished().as_slice() {
            [ArenaEvent::RoundFinished { outcome, .. }] => outcome.clone(),
            other => panic!("not one finished round: {other:?}"),
        }
    }

    fn closed(&self) -> Option<CloseReason> {
        self.events.iter().find_map(|e| match e {
            ArenaEvent::Closed { reason } => Some(*reason),
            _ => None,
        })
    }

    fn reconnected(&self) -> bool {
        self.links.contains(&LinkStatus::Reconnecting)
    }

    /// The link of `seat` as this player's room shows it.
    fn seat_link(&self, seat: Seat) -> Option<SeatLink> {
        let snapshot = self.handle.snapshot()?;
        snapshot.room.seats.iter().find(|s| s.seat == seat).map(|s| s.link)
    }
}

/// Pumps every player until `done`, or for `limit`.
async fn pump_until(
    players: &mut [Player],
    limit: Duration,
    mut done: impl FnMut(&[Player]) -> bool,
) -> bool {
    let end = Instant::now() + limit;
    loop {
        players.iter_mut().for_each(Player::pump);
        if done(players) {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        sleep(Duration::from_millis(5)).await;
    }
}

async fn expect(
    players: &mut [Player],
    what: &str,
    limit: Duration,
    done: impl FnMut(&[Player]) -> bool,
) {
    if !pump_until(players, limit, done).await {
        for (i, p) in players.iter().enumerate() {
            eprintln!("player {i}: {:?}\n  links {:?}", p.handle.status(), p.links);
            eprintln!("  events {:?}", p.events);
            eprintln!("  room {:?}", p.handle.snapshot().map(|s| s.room.clone()));
        }
        panic!("timed out: {what}");
    }
}

async fn pump_for(players: &mut [Player], time: Duration) {
    pump_until(players, time, |_| false).await;
}

/// Does `action` as the player `who`; again when the room changed meanwhile.
async fn act(players: &mut [Player], who: usize, action: Action) {
    loop {
        players[who].next_request += 1;
        let request_id = players[who].next_request;
        let expected_revision = players[who].handle.snapshot().unwrap().revision;
        players[who]
            .handle
            .command(ArenaCommand::Action { request_id, expected_revision, action: action.clone() })
            .unwrap();
        let mut answer = None;
        expect(players, "the answer to an action", secs(20), |players| {
            answer = players[who].events.iter().find_map(|e| match e {
                ArenaEvent::ActionResult { request_id: id, ok, error, .. } if *id == request_id => {
                    Some((*ok, *error))
                }
                _ => None,
            });
            answer.is_some()
        })
        .await;
        match answer.unwrap() {
            (true, _) => return,
            (false, Some(ErrorCode::StaleState)) => {}
            (false, error) => panic!("{action:?} was refused: {error:?}"),
        }
    }
}

/// A host and a guest, entered and seeing each other.
async fn room(host_relay: &RelayUrl, guest_relay: &RelayUrl, ids: Option<IdSource>) -> Vec<Player> {
    let host = Player::new(1, host_relay, RoomTarget::Create { capacity: 2 }, ids);
    let mut players = vec![host];
    expect(&mut players, "the room", secs(20), |p| p[0].handle.snapshot().is_some()).await;
    let id = players[0].handle.status().room_id.unwrap();
    players.push(Player::new(2, guest_relay, RoomTarget::Join { room: id }, None));
    expect(&mut players, "both sides of the room", secs(20), |p| {
        let (Some(host), Some(guest)) = (p[0].handle.snapshot(), p[1].handle.snapshot()) else {
            return false;
        };
        // The host has the guest's `Hello` and status: a proposal is not refused.
        host.room.seats.len() == 2
            && host.room.seats.iter().all(|s| s.caps_ok && s.can_start)
            && host.room == guest.room
            && host.allowed.propose.is_ok()
    })
    .await;
    players
}

/// Proposes and accepts: the start procedure runs on its own from here.
async fn agree(players: &mut [Player]) {
    let propose = Action::Propose { chart: sim::chart(), options: sim::options(), ready: true };
    act(players, 0, propose).await;
    expect(players, "the proposal at the guest", secs(20), |p| {
        p[1].handle.snapshot().unwrap().allowed.ready.is_ok()
    })
    .await;
    let attempt_id =
        players[1].handle.snapshot().unwrap().room.attempt.as_ref().unwrap().attempt_id;
    let ready = Action::Ready { attempt_id, ready: true, options: Some(sim::options()) };
    act(players, 1, ready).await;
}

async fn playing(players: &mut [Player]) {
    expect(players, "both playing", secs(20), |p| {
        p.iter().all(|p| p.sim.started)
            && p[0].handle.snapshot().unwrap().room.phase == Phase::Playing
    })
    .await;
}

fn set_play(players: &mut [Player], song: Duration) {
    for (player, ex) in players.iter_mut().zip([300, 200]) {
        player.sim.song = song;
        player.sim.play = Play::Finish { ex };
    }
}

/// Both got the one finished round, with the same contents.
async fn settled(players: &mut [Player], limit: Duration) -> Outcome {
    expect(players, "the finished round", limit, |p| p.iter().all(|p| !p.finished().is_empty()))
        .await;
    pump_for(players, secs(2)).await;
    assert_eq!(players[0].finished().len(), 1);
    assert_eq!(players[0].finished(), players[1].finished());
    players[0].outcome()
}

fn winner(outcome: &Outcome) -> (Option<Seat>, Vec<Seat>) {
    match outcome {
        Outcome::Decided { winner, forfeits, .. } => (*winner, forfeits.clone()),
        other => panic!("not decided: {other:?}"),
    }
}

/// Numbers above 2^63.
fn high_ids() -> IdSource {
    let mut next = 0xF000_0000_0000_0001_u64;
    Box::new(move || {
        next += 2;
        next
    })
}

fn bms_random_seed(player: &Player) -> u64 {
    player
        .events
        .iter()
        .find_map(|e| match e {
            ArenaEvent::StartChart { bms_random_seed, .. } => Some(*bms_random_seed),
            _ => None,
        })
        .expect("a `StartChart`")
}

/// 1, 2 and 3.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_round_is_played_with_the_hosts_numbers_intact() {
    let url = relay();
    let mut players = room(&url, &url, Some(high_ids())).await;
    assert_eq!(players[0].handle.snapshot().unwrap().my_seat, 1);
    assert_eq!(players[1].handle.snapshot().unwrap().my_seat, 2);
    set_play(&mut players, secs(3));
    agree(&mut players).await;
    let outcome = settled(&mut players, secs(30)).await;
    assert_eq!(winner(&outcome), (Some(1), vec![]));
    let seed = bms_random_seed(&players[0]);
    assert!(seed > 1 << 63, "{seed}");
    assert_eq!(bms_random_seed(&players[1]), seed);
    for player in &players {
        for kind in ["PrepareStart", "StartChart", "ReleaseStart", "QueryChart"] {
            let count = player.events.iter().filter(|e| format!("{e:?}").starts_with(kind)).count();
            assert_eq!(count, 1, "{kind}");
        }
        assert!(player.display.iter().any(|e| matches!(e, ArenaEvent::OpponentEvents { .. })));
        assert!(player.display.iter().any(|e| matches!(e, ArenaEvent::OpponentResult { .. })));
        assert!(!player.reconnected());
    }
    // The next selection: the guest picks.
    expect(&mut players, "the next selection", secs(20), |p| {
        p.iter().all(|p| {
            let room = &p.handle.snapshot().unwrap().room;
            room.phase == Phase::Idle && room.picker == 2
        })
    })
    .await;
}

/// 4.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_play_start_of_900_kb_passes() {
    let url = relay();
    let mut players = room(&url, &url, None).await;
    set_play(&mut players, secs(3));
    for player in &mut players {
        player.notes = Some(39_000);
    }
    agree(&mut players).await;
    settled(&mut players, secs(30)).await;
    for player in &players {
        let size = player.play_start_bytes;
        assert!((850_000..=900_000).contains(&size), "{size}");
        assert!(player.display.iter().any(|e| matches!(e, ArenaEvent::OpponentBegin { .. })));
        assert!(!player.reconnected());
    }
}

/// Starts a play and cuts the connection of `who` (0 the host) for `away`.
async fn cut_in_play(who: usize, song: Duration, away: Duration) -> Vec<Player> {
    let forwarder = Forwarder::new().await;
    let url = relay();
    let (host, guest) = if who == 0 { (&forwarder.url, &url) } else { (&url, &forwarder.url) };
    let mut players = room(host, guest, None).await;
    set_play(&mut players, song);
    agree(&mut players).await;
    playing(&mut players).await;
    pump_for(&mut players, secs(1)).await;
    forwarder.cut();
    pump_for(&mut players, away).await;
    forwarder.mend();
    assert!(players[who].reconnected());
    // The forwarder lives as long as the players use it.
    std::mem::forget(forwarder);
    players
}

/// 5: the guest is away for about 5 seconds.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_guest_back_after_5_seconds_plays_on() {
    let mut players = cut_in_play(1, secs(15), secs(4)).await;
    let outcome = settled(&mut players, secs(40)).await;
    assert_eq!(winner(&outcome), (Some(1), vec![]));
    assert_eq!(players[1].handle.status().link, LinkStatus::Connected);
}

/// 5: the guest is away for 16 seconds.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_guest_back_after_16_seconds_forfeits_and_stays() {
    let mut players = cut_in_play(1, secs(24), secs(16)).await;
    let outcome = settled(&mut players, secs(40)).await;
    assert_eq!(winner(&outcome), (Some(1), vec![2]));
    assert_eq!(players[0].seat_link(2), Some(SeatLink::Connected));
    assert_eq!(players[1].handle.status().link, LinkStatus::Connected);
    assert_eq!(players[1].closed(), None);
}

/// 5: the guest is away for 31 seconds.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_guest_back_after_31_seconds_has_lost_the_seat() {
    let mut players = cut_in_play(1, secs(20), secs(31)).await;
    expect(&mut players, "the refusal", secs(20), |p| p[1].closed().is_some()).await;
    assert_eq!(players[1].closed(), Some(CloseReason::ResumeRefused));
    expect(&mut players, "the host's round", secs(20), |p| !p[0].finished().is_empty()).await;
    assert_eq!(winner(&players[0].outcome()), (Some(1), vec![2]));
    assert_eq!(players[0].seat_link(2), None);
    assert!(players[0].closed().is_none());
}

/// 6: the host is away for 16 seconds.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_host_back_after_16_seconds_forfeits() {
    let mut players = cut_in_play(0, secs(24), secs(16)).await;
    let outcome = settled(&mut players, secs(40)).await;
    assert_eq!(winner(&outcome), (Some(2), vec![1]));
    assert_eq!(players[0].handle.status().link, LinkStatus::Connected);
}

/// 6: the host is away for 31 seconds.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_host_back_after_31_seconds_has_lost_the_room() {
    let mut players = cut_in_play(0, secs(45), secs(31)).await;
    expect(&mut players, "the closing on both sides", secs(20), |p| {
        p.iter().all(|p| p.closed().is_some())
    })
    .await;
    for player in &players {
        assert_eq!(player.closed(), Some(CloseReason::HostLost));
        assert!(matches!(player.outcome(), Outcome::Void { .. }));
        let at = |f: fn(&ArenaEvent) -> bool| player.events.iter().position(f).unwrap();
        assert!(
            at(|e| matches!(e, ArenaEvent::RoundFinished { .. }))
                < at(|e| matches!(e, ArenaEvent::Closed { .. }))
        );
    }
    assert_eq!(players[0].finished(), players[1].finished());
}

/// 7: while the host is away the guest is cut for 16 seconds and comes back; the host learns of
/// it from `lapsed_conn`. Both forfeited, so the round is void: had the host not learned it, the
/// guest would win.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_host_learns_of_a_forfeit_it_did_not_see() {
    let (host, guest) = (Forwarder::new().await, Forwarder::new().await);
    let mut players = room(&host.url, &guest.url, None).await;
    set_play(&mut players, secs(40));
    agree(&mut players).await;
    playing(&mut players).await;
    pump_for(&mut players, secs(1)).await;
    host.cut();
    pump_for(&mut players, secs(1)).await;
    guest.cut();
    pump_for(&mut players, secs(16)).await;
    guest.mend();
    expect(&mut players, "the guest back", secs(4), |p| {
        p[1].handle.status().link == LinkStatus::Connected
    })
    .await;
    pump_for(&mut players, secs(1)).await;
    host.mend();
    let outcome = settled(&mut players, secs(20)).await;
    assert!(matches!(outcome, Outcome::Void { .. }), "{outcome:?}");
}

/// 8.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_restarted_guest_enters_again() {
    let forwarder = Forwarder::new().await;
    let url = relay();
    let mut players = room(&url, &forwarder.url, None).await;
    let before = players[1].handle.snapshot().unwrap().my_membership_id;
    let id: RoomId = players[0].handle.status().room_id.unwrap();
    // The application ends without a word.
    forwarder.cut();
    drop(players.pop());
    let cut = Instant::now();
    // The seat is still kept.
    players.push(Player::new(2, &url, RoomTarget::Join { room: id.clone() }, None));
    expect(&mut players, "a full room", secs(20), |p| {
        p[1].handle.status().link
            == LinkStatus::Ended(EndReason::Entry(EntryError::Refused(CloseReason::Full)))
    })
    .await;
    players.pop();
    pump_for(&mut players, (cut + secs(31)).saturating_duration_since(Instant::now())).await;
    players.push(Player::new(2, &url, RoomTarget::Join { room: id }, None));
    expect(&mut players, "the new entry", secs(20), |p| {
        p[1].handle.snapshot().is_some() && p[0].seat_link(2) == Some(SeatLink::Connected)
    })
    .await;
    let after = players[1].handle.snapshot().unwrap().my_membership_id;
    assert_ne!(before, after);
}

/// 9.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_host_that_leaves_closes_the_room() {
    let url = relay();
    let mut players = room(&url, &url, None).await;
    act(&mut players, 0, Action::Leave).await;
    expect(&mut players, "both closed", secs(20), |p| p.iter().all(|p| p.closed().is_some())).await;
    assert_eq!(players[0].closed(), Some(CloseReason::Left));
    assert_eq!(players[1].closed(), Some(CloseReason::HostLeft));
}

/// 10: the guest sends more than the relay takes. Only its connection is cut, it resumes and
/// catches up.
#[tokio::test]
#[ignore = "needs a running relay"]
async fn a_guest_over_the_rate_limit_is_cut_alone_and_catches_up() {
    let url = relay();
    let mut players = room(&url, &url, None).await;
    // Reports of an attempt that does not exist: the host drops them without an answer. (Status
    // changes would do too, but the host answers each with a `State` and goes over the limit
    // with the guest.)
    for i in 0..400 {
        let report =
            ArenaCommand::ChartStatus { attempt_id: AttemptId(999), available: true, reason: None };
        players[1].handle.command(report).unwrap();
        if i % 100 == 99 {
            sleep(Duration::from_millis(20)).await;
        }
    }
    expect(&mut players, "the cut", secs(10), |p| p[1].reconnected()).await;
    // Changed while the guest is away: it learns of it from the `Sync` after the resume.
    let settings = RoomSettings { rounds: 3, ..RoomSettings::default() };
    act(&mut players, 0, Action::SetSettings { settings }).await;
    expect(&mut players, "the guest caught up", secs(20), |p| {
        let guest = p[1].handle.snapshot().unwrap();
        p[1].handle.status().link == LinkStatus::Connected
            && guest.room.settings.rounds == 3
            && guest.room == p[0].handle.snapshot().unwrap().room
    })
    .await;
    assert!(!players[0].reconnected());
    assert_eq!(players[1].closed(), None);
}
