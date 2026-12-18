//! A viewer seek into or past a FREE ZONE.
//!
//! The seek scores the notes before it as PGREAT without playing them, and leaves the FREE ZONE
//! inner notes out (the zone's own note carries their score). The zone settles from the grades its
//! inner notes got, though (`settle_free_zones`), and the notes before the seek are skipped by the
//! lane's cursor, so a zone with an inner note before the seek would wait for it forever (#285).
//! The play from the start also settles a zone later than its end (an LN across it), or GOOD when
//! AUTO misses an inner note stored out of order, so the zone cannot simply be scored PGREAT at
//! its end. That storage order only comes from the LR2 re-read of the chart, which only the LR2
//! rule's play start does: a chart a non-LR2 rule loads in the ordinary way stores the inner notes
//! in order and ends PGREAT (EX 4 for #291's chart); the GOOD needs the LR2-read chart judged by
//! another rule's windows, which a test builds on purpose.
//!
//! A zone whose lanes AUTO plays (the zone's lane and the lane of every inner note: an arrangement
//! option such as S-RANDOM moves inner notes to other lanes) is therefore taken from the play from
//! the start itself: AUTO's presses of those lanes are run through a scratch copy of the judge, in
//! the order the session delivers them, with the misses and the zone ends falling due between
//! them. The inner notes before the seek then get the grade the scratch judge gave them, and a
//! zone that settled before the seek is scored with the grade and the time of that settlement.
//! The scratch plays only those lanes, from the earliest zone on.
//!
//! A zone with a lane AUTO does not play (a seek without autoplay, or autoplay of some lanes) has
//! its inner notes before the seek judged PGREAT, as the seek judges every other note: nobody
//! presses them, and the player plays the rest. LR2 judges the inner notes before the seek PGREAT
//! for every zone (its own play from the start does).
use bmz_chart::model::FreeZone;

use super::*;

/// What the seek restored for the FREE ZONEs.
#[derive(Debug, Default)]
pub(super) struct FreeZoneRestore {
    /// Zone notes the play from the start has settled before the seek, with their grade and the time.
    settled: HashMap<NoteId, (Judge, TimeUs)>,
    /// Zone notes before the seek the play from the start settles only after it.
    pending: HashSet<NoteId>,
}

impl FreeZoneRestore {
    /// Gives the zone notes in `events` the grade and time the play from the start settled them
    /// with, and drops those it settles after the seek (the judge settles them then).
    pub(super) fn apply(&self, events: &mut Vec<JudgementEvent>) {
        if self.settled.is_empty() && self.pending.is_empty() {
            return;
        }
        events.retain(|event| !event.note_id.is_some_and(|id| self.pending.contains(&id)));
        for event in events.iter_mut() {
            if let Some(&(judge, time)) = event.note_id.and_then(|id| self.settled.get(&id)) {
                event.judge = judge;
                event.time = time;
            }
        }
        events.sort_by_key(|event| (event.time, event.lane.index(), event.note_id));
    }
}

/// The zone's lane and the lanes of its inner notes.
fn zone_lanes(judge: &JudgeEngine, chart: &PlayableChart, zone: &FreeZone) -> Vec<Lane> {
    let inner =
        zone.inner_notes.iter().filter_map(|&id| judge.note_by_id(chart, id)).map(|n| n.lane);
    let mut lanes: Vec<Lane> = std::iter::once(zone.lane).chain(inner).collect();
    lanes.sort_by_key(|lane| lane.index());
    lanes.dedup();
    lanes
}

/// Restores the FREE ZONE state a seek to `start_time` leaves out. LR2 judges the inner notes
/// before the seek as PGREAT instead (its own play from the start does).
pub(super) fn restore_free_zones(
    judge: &mut JudgeEngine,
    chart: &PlayableChart,
    autoplay: Option<&AutoplayController>,
    start_time: TimeUs,
) -> FreeZoneRestore {
    if judge.is_legacy() {
        for note_id in super::frame::chart_free_zone_inner_notes(chart, start_time, |_| true) {
            judge.core.judged_notes.insert(note_id, Judge::PGreat);
        }
        return FreeZoneRestore::default();
    }
    // The zones with an inner note before the seek, or ended before it.
    let zones: Vec<&FreeZone> = chart
        .metadata
        .free_zones
        .iter()
        .filter(|zone| {
            zone.end_time < start_time
                || zone
                    .inner_notes
                    .iter()
                    .any(|&id| judge.note_by_id(chart, id).is_some_and(|n| n.time < start_time))
        })
        .collect();
    if zones.is_empty() {
        return FreeZoneRestore::default();
    }
    let (played, unplayed): (Vec<&FreeZone>, Vec<&FreeZone>) =
        zones.into_iter().partition(|zone| {
            autoplay.is_some_and(|autoplay| {
                zone_lanes(judge, chart, zone)
                    .into_iter()
                    .all(|lane| autoplay.is_lane_enabled(lane))
            })
        });
    judge_inner_notes_pgreat(judge, chart, &unplayed, start_time);
    match autoplay {
        Some(autoplay) if !played.is_empty() => {
            simulate_zones(judge, chart, autoplay, &played, start_time)
        }
        _ => FreeZoneRestore::default(),
    }
}

/// The inner notes of `zones` before the seek, judged PGREAT.
fn judge_inner_notes_pgreat(
    judge: &mut JudgeEngine,
    chart: &PlayableChart,
    zones: &[&FreeZone],
    start_time: TimeUs,
) {
    if zones.is_empty() {
        return;
    }
    let inner: HashSet<NoteId> =
        zones.iter().flat_map(|zone| zone.inner_notes.iter().copied()).collect();
    for note_id in super::frame::chart_free_zone_inner_notes(chart, start_time, |_| true) {
        if inner.contains(&note_id) {
            judge.core.judged_notes.insert(note_id, Judge::PGreat);
        }
    }
}

/// The play from the start up to the seek on the lanes of `zones`, which AUTO plays.
struct Simulation<'a> {
    chart: &'a PlayableChart,
    scratch: JudgeEngine,
    lanes: Vec<Lane>,
    zones: &'a [&'a FreeZone],
    zone_ends: Vec<TimeUs>,
    /// The judgement time reached.
    now: TimeUs,
    settled: HashMap<NoteId, (Judge, TimeUs)>,
}

impl Simulation<'_> {
    fn record(&mut self, outcome: JudgeOutcome) {
        for event in outcome.events {
            if let Some(id) = event.note_id
                && self.zones.iter().any(|zone| zone.note_id == id)
            {
                self.settled.entry(id).or_insert((event.judge, event.time));
            }
        }
    }

    fn miss_at(&mut self, now: TimeUs) {
        let outcome = self.scratch.process_misses_in_lanes(self.chart, now, &self.lanes);
        self.record(outcome);
        self.now = self.now.max(now);
    }

    /// The misses and the zone ends that fall due up to `until`, at the times they fall due.
    fn run_due(&mut self, until: TimeUs) {
        loop {
            let next = self
                .scratch
                .next_miss_due_in(self.chart, &self.lanes)
                .into_iter()
                .chain(self.zone_ends.iter().copied())
                .filter(|&due| due > self.now && due <= until)
                .min();
            let Some(due) = next else { break };
            self.miss_at(due);
        }
    }
}

fn simulate_zones(
    judge: &mut JudgeEngine,
    chart: &PlayableChart,
    autoplay: &AutoplayController,
    zones: &[&FreeZone],
    start_time: TimeUs,
) -> FreeZoneRestore {
    let mut lanes: Vec<Lane> =
        zones.iter().flat_map(|zone| zone_lanes(judge, chart, zone)).collect();
    lanes.sort_by_key(|lane| lane.index());
    lanes.dedup();
    // The play begins where the earliest zone does (an inner LN may start before its zone).
    let from = zones
        .iter()
        .flat_map(|zone| {
            zone.inner_notes
                .iter()
                .filter_map(|&id| judge.note_by_id(chart, id))
                .map(|note| note.time)
                .chain([zone.start_time])
        })
        .min()
        .unwrap_or(start_time);
    let before = TimeUs(start_time.0.saturating_sub(1));
    let mut scratch = judge.clone();
    scratch.skip_before(chart, from);
    scratch.mark_free_zone_lanes_passed(chart, &lanes, from);
    scratch.core.auto_lanes = autoplay.lane_mask();
    // AUTO's inputs come from the start of the song (the direction of a scratch alternates).
    let mut edges = AutoplayController::for_lanes(&lanes).poll_until(chart, before);
    edges.retain(|input| input.time >= from);
    edges.sort_by_key(|input| input.time);
    let mut sim = Simulation {
        chart,
        scratch,
        lanes,
        zones,
        zone_ends: zones.iter().map(|zone| zone.end_time).collect(),
        now: TimeUs(from.0.saturating_sub(1)),
        settled: HashMap::new(),
    };
    for input in edges {
        // The session misses what is due before an input, then judges the input. A zone that ends
        // before the input settles at its end, not at the input.
        let due = TimeUs(input.time.0.saturating_sub(1));
        sim.run_due(due);
        sim.miss_at(due);
        let outcome = sim.scratch.process_input_at(chart, input, input.time, false);
        sim.record(outcome);
        sim.miss_at(input.time);
    }
    sim.run_due(before);
    sim.miss_at(before);

    // The play goes on from the state of the zones at the seek, so a note still waiting there is
    // judged as in the play from the start, and the zone settles when it does.
    judge.restore_free_zone_lanes_from(&sim.scratch, &sim.lanes, zones);
    let mut restore = FreeZoneRestore::default();
    for zone in zones {
        match sim.settled.get(&zone.note_id) {
            Some(&settlement) => {
                restore.settled.insert(zone.note_id, settlement);
            }
            None => {
                restore.pending.insert(zone.note_id);
            }
        }
    }
    restore
}
