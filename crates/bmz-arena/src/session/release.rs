//! Round-trip measurement and the staggered release of a synchronised start.

use std::time::{Duration, Instant};

use bmz_arena_proto::Seat;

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
