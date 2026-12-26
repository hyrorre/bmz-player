//! Round-trip measurement and the staggered release of a synchronised start,
//! and whose turn it is to pick.

use std::time::{Duration, Instant};

use bmz_arena_proto::{PickMode, RoomSettings, Seat, SeatLink};

/// When each player gets its release so that all of them start together: the seat with the
/// longest one-way time first, the others after "longest - own".
#[derive(Debug, PartialEq, Eq)]
pub struct ReleasePlan {
    /// `(seat, wait before sending)` for the other players.
    pub to: Vec<(Seat, Duration)>,
    /// Wait before the host's own release: the longest one-way time.
    pub own: Duration,
}

/// `one_way` holds the other players' one-way times (half the measured round trip).
pub fn release_plan(one_way: &[(Seat, Duration)]) -> ReleasePlan {
    let longest = one_way.iter().map(|&(_, d)| d).max().unwrap_or(Duration::ZERO);
    ReleasePlan {
        to: one_way.iter().map(|&(seat, d)| (seat, longest.saturating_sub(d))).collect(),
        own: longest,
    }
}

/// Whether a match with the limit `rounds` (0: none) has used all of it, from the number of the
/// round the room shows: a `decided` round on its result screen is used, while the number of an
/// idle room or of a void round is still to be played. The history cannot tell (it is cut to the
/// latest rounds without a limit). The room and the device's `allowed` both go by this.
pub(crate) fn rounds_reached(rounds: u32, round: u32, decided: bool) -> bool {
    let consumed = if decided { round } else { round.saturating_sub(1) };
    rounds > 0 && consumed >= rounds
}

/// How the attempt the room shows stands, as far as the next selection goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shown {
    /// No attempt, or one that is not settled: a proposal made now is for the current round.
    Open,
    /// `Finished` with `Outcome::Decided` (a draw too): the round is consumed.
    Decided,
    /// `Finished` with `Outcome::Void`: the round is not consumed.
    Void,
}

/// The round and the picker a proposal made now has.
pub(crate) struct RoundPlan {
    pub round: u32,
    pub picker: Seat,
    pub new_match: bool,
}

/// What decides whose turn it is to pick. The host fills it from its `Match`, its totals and
/// its seat table; a device from the `RoomState` it shows. Both go by `plan`, so
/// `allowed.propose` and the host's answer to a `Propose` agree (Review 8).
pub(crate) struct Turn {
    pub shown: Shown,
    pub settings: RoomSettings,
    pub round: u32,
    /// `RoomState.picker`: who holds the pick now.
    pub picker: Seat,
    /// `AttemptView.picker`: the seat that picked the attempt shown.
    pub attempt_picker: Option<Seat>,
    pub host: Seat,
    /// The seats the rotation goes through (`rotation`), ascending.
    pub seats: Vec<Seat>,
}

/// The seats the rotation of the picker goes through, from every seat held in the room (a seat
/// whose device is cut is still held until it leaves or its time runs out), in the given order.
///
/// Among three or more a seat that is cut is passed over, so that the others can play on. With
/// two nobody could start without it anyway: it keeps its turn, and a short cut does not let the
/// other one pick twice in a row (Review 9). When it is gone, the pick goes to the host.
pub(crate) fn rotation(held: impl IntoIterator<Item = (Seat, SeatLink)>) -> Vec<Seat> {
    let held: Vec<_> = held.into_iter().collect();
    let duel = held.len() <= 2;
    held.into_iter()
        .filter(|&(_, link)| duel || matches!(link, SeatLink::Connected | SeatLink::Unconfirmed))
        .map(|(seat, _)| seat)
        .collect()
}

impl Turn {
    /// The seat the rotation goes on to after the round shown: one step from the seat that
    /// picked it, whoever sits in that seat now and whether or not it is still taken. The host
    /// always has its turn: the room can go on (its own return to the selection) while the
    /// host's connection is lost.
    pub(crate) fn next_in_rotation(&self) -> Seat {
        let from = self.attempt_picker.unwrap_or(self.picker);
        let mut seats = self.seats.clone();
        if let Err(at) = seats.binary_search(&self.host) {
            seats.insert(at, self.host);
        }
        next_after(from, &seats).unwrap_or(self.host)
    }

    pub(crate) fn plan(&self) -> RoundPlan {
        let same = RoundPlan { round: self.round, picker: self.picker, new_match: false };
        if self.shown == Shown::Open {
            return same;
        }
        // The round limit applies to a void round too: `rounds` can be lowered while it is shown
        // (Review 6, N2). Without a change it is never reached by a void round.
        if rounds_reached(self.settings.rounds, self.round, self.shown == Shown::Decided) {
            return RoundPlan { round: 1, picker: self.host, new_match: true };
        }
        if self.shown == Shown::Void {
            return same;
        }
        let picker = match self.settings.pick {
            PickMode::Host => self.host,
            PickMode::Alternate | PickMode::Rotate | PickMode::Unknown => self.next_in_rotation(),
        };
        RoundPlan { round: self.round.saturating_add(1), picker, new_match: false }
    }
}

/// The seat after `prev` in seat order, wrapping around: the rotation of the picker.
/// `seats` ascending; `None` when there are no seats.
pub fn next_after(prev: Seat, seats: &[Seat]) -> Option<Seat> {
    seats.iter().copied().find(|&seat| seat > prev).or_else(|| seats.first().copied())
}

/// Pings sent from the moment `Starting` is entered.
#[derive(Debug, Default)]
pub struct Pings {
    next_id: u32,
    sent_count: u32,
    pub next_at: Option<Instant>,
    pending: Vec<(u32, Seat, Instant)>,
    rtt: Vec<(Seat, Duration)>,
}

impl Pings {
    pub fn start(&mut self, now: Instant) {
        *self = Self { next_at: Some(now), next_id: self.next_id, ..Self::default() };
    }

    pub fn stop(&mut self) {
        self.next_at = None;
        self.pending.clear();
    }

    /// The id of the next ping round when one is due; records the send time for every target.
    pub fn due(
        &mut self,
        now: Instant,
        targets: &[Seat],
        interval: Duration,
        count: u32,
    ) -> Option<u32> {
        let at = self.next_at?;
        if now < at {
            return None;
        }
        self.sent_count += 1;
        self.next_id += 1;
        let id = self.next_id;
        for &seat in targets {
            self.pending.push((id, seat, now));
        }
        self.next_at = (self.sent_count < count).then_some(now + interval);
        Some(id)
    }

    pub fn pong(&mut self, now: Instant, seat: Seat, id: u32) {
        let Some(index) = self.pending.iter().position(|&(i, s, _)| i == id && s == seat) else {
            return;
        };
        let (_, _, sent) = self.pending.remove(index);
        let rtt = now
            .saturating_duration_since(sent)
            .min(Duration::from_millis(crate::clean::MAX_ROUND_TRIP_MS));
        match self.rtt.iter_mut().find(|(s, _)| *s == seat) {
            Some((_, best)) => *best = (*best).min(rtt),
            None => self.rtt.push((seat, rtt)),
        }
    }

    /// Half the shortest measured round trip; zero when nothing was measured.
    pub fn one_way(&self, seat: Seat) -> Duration {
        self.rtt.iter().find(|(s, _)| *s == seat).map(|&(_, d)| d / 2).unwrap_or(Duration::ZERO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(shown: Shown) -> Turn {
        Turn {
            shown,
            settings: RoomSettings { pick: PickMode::Alternate, rounds: 0 },
            round: 2,
            picker: 1,
            attempt_picker: Some(2),
            host: 1,
            seats: vec![1, 2],
        }
    }

    fn of(t: Turn) -> (u32, Seat, bool) {
        let plan = t.plan();
        (plan.round, plan.picker, plan.new_match)
    }

    #[test]
    fn the_plan_of_a_turn() {
        assert_eq!(of(turn(Shown::Open)), (2, 1, false));
        assert_eq!(of(turn(Shown::Void)), (2, 1, false));
        assert_eq!(of(turn(Shown::Decided)), (3, 1, false));
        // Without the attempt's picker the rotation goes on from the room's.
        let t = Turn { attempt_picker: None, ..turn(Shown::Decided) };
        assert_eq!(of(t), (3, 2, false));
        let mut t = Turn { picker: 2, ..turn(Shown::Decided) };
        t.settings.pick = PickMode::Host;
        assert_eq!(of(t), (3, 1, false));
        for shown in [Shown::Decided, Shown::Void] {
            let mut t = Turn { picker: 2, ..turn(shown) };
            t.settings.rounds = 1;
            assert_eq!(of(t), (1, 1, true), "{shown:?}");
        }
        let t = Turn { seats: vec![], ..turn(Shown::Decided) };
        assert_eq!(of(t), (3, 1, false));
        // Past the last seat: back to the first.
        let t = Turn { attempt_picker: Some(3), ..turn(Shown::Decided) };
        assert_eq!(of(t), (3, 1, false));
        // The seat that picked is not in the rotation.
        let t = Turn { seats: vec![1, 3], ..turn(Shown::Decided) };
        assert_eq!(of(t), (3, 3, false));
    }

    #[test]
    fn seats_in_the_rotation() {
        use SeatLink::{Connected, Disconnected, Unconfirmed, Unknown};
        // Three or more: a seat that is cut is passed over.
        assert_eq!(rotation([(1, Connected), (2, Unconfirmed), (3, Connected)]), [1, 2, 3]);
        assert_eq!(rotation([(1, Connected), (2, Disconnected), (3, Connected)]), [1, 3]);
        assert_eq!(rotation([(1, Connected), (2, Unknown), (3, Disconnected)]), [1]);
        // Two: it keeps its turn.
        for link in [Connected, Unconfirmed, Disconnected, Unknown] {
            assert_eq!(rotation([(1, Connected), (2, link)]), [1, 2], "{link:?}");
        }
        assert_eq!(rotation([(1, Connected)]), [1]);
    }
}
