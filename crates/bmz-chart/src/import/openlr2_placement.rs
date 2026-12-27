//! OpenLR2's note placement loop (`ParseBmsFile`, LR2_bmsload.cpp L3484-L3693),
//! which `openlr2_objects::rebuild` runs over `bmsobj` after the real-time sort.
//!
//! The loop does two things in one pass over the objects, in their real-time
//! order. It picks the lane of an object under S-RANDOM, and it decides, with
//! `intArr` (the last object placed on each lane), whether the object is kept
//! or dropped. The two depend on each other (an object that NORMAL drops for
//! sitting inside a long note may find another lane under S-RANDOM), so S-RANDOM
//! cannot be applied to a rebuilt chart afterwards.
//!
//! Only S-RANDOM is ported. SCATTER and CONVERGE take the same branch in
//! OpenLR2, but BMZ has no option for them.
use bmz_core::lane::KeyMode;

use super::openlr2_objects::LrObject;
use crate::lr2_random::Lr2Mt19937;

/// What the placement loop reads from the play options, as the loop sees the
/// sides: after the DP flip, a side is the side an object is on.
#[derive(Clone, Debug)]
pub struct Lr2Placement {
    /// The LR2 random sequence after the chart's `#RANDOM` and the RANDOM lane
    /// tables of both sides, which OpenLR2 draws before this loop.
    pub rng: Lr2Mt19937,
    /// Whether the 1P / 2P side is S-RANDOM.
    pub s_random: [bool; 2],
    /// `randSC` of each side: S-RANDOM also moves the scratch.
    pub scratch: [bool; 2],
    /// OpenLR2's DP flip (10 / 14 keys): each object changes sides before the lane is chosen.
    pub dp_flip: bool,
    /// PMS source-to-destination table, applied after each valid 1P draw.
    /// A missing table is the identity permutation.
    pub pms_table: Option<[usize; 10]>,
}

/// The loop would never end, as in OpenLR2 (an object whose draws are all refused).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WouldNotTerminate;

/// One object placed on a lane.
#[derive(Clone, Copy, Debug)]
pub(super) struct PlacedObject {
    /// Index into `Loaded.objects`.
    pub index: usize,
    /// The object's `op` before the DP flip and S-RANDOM moved it.
    pub source_op: i32,
}

/// The result of the loop.
pub(super) struct Placed {
    /// Per lane (`op - 10`, 0..20), the objects kept, in placement order.
    pub lanes: Vec<Vec<PlacedObject>>,
    /// `noteCount`: kept objects that are not mines.
    pub note_count: i64,
}

/// The key modes the loop is ported for.
pub(super) fn supports_s_random(key_mode: KeyMode) -> bool {
    matches!(key_mode, KeyMode::K5 | KeyMode::K7 | KeyMode::K9 | KeyMode::K10 | KeyMode::K14)
}

/// Runs the loop. Without `placement` objects keep the lane they are written on
/// (NORMAL, or a side's MIRROR / RANDOM that a later lane table applies).
pub(super) fn place(
    objects: &[LrObject],
    key_mode: KeyMode,
    mut placement: Option<&mut Lr2Placement>,
    reserve_key_nine: bool,
) -> Result<Placed, WouldNotTerminate> {
    let mut pms_table =
        placement.as_ref().and_then(|p| p.pms_table).filter(|_| key_mode == KeyMode::K9);
    if let Some(table) = pms_table.as_mut() {
        let mut sorted = *table;
        sorted[1..].sort_unstable();
        if sorted != [0, 1, 2, 3, 4, 5, 6, 7, 8, 9] {
            return Err(WouldNotTerminate);
        }
        if reserve_key_nine {
            // The selected branch has the scratch on key 9. Free its slot
            // before drawing among the remaining keys.
            let slot = table.iter().position(|&lane| lane == 9).ok_or(WouldNotTerminate)?;
            table.swap(9, slot);
        }
    }
    let mut last: [Option<usize>; 20] = [None; 20];
    let mut lanes: Vec<Vec<PlacedObject>> = vec![Vec::new(); 20];
    let mut note_count: i64 = 0;
    // `mapAdded[side][lane]`: the lane has taken an object at the current time.
    let mut map_added = [[false; 10]; 2];
    let mut last_timing = [0.0f64; 2];
    let double = matches!(key_mode, KeyMode::K10 | KeyMode::K14);
    for (i, o) in objects.iter().enumerate() {
        if !(10..=29).contains(&o.op) {
            continue;
        }
        // Nonstandard 2P and scratch objects have no input on a nine-key layout.
        // Keep them in the clock, but never create a score denominator with unreachable notes.
        if key_mode == KeyMode::K9 && !(11..=19).contains(&o.op) {
            continue;
        }
        let source_op = o.op;
        let mut op = o.op;
        if let Some(p) = placement.as_deref_mut() {
            // (a) A new time clears the side's marks. The side is the one the object was
            // written on, before the flip.
            let written_side = usize::from(op > 19);
            if last_timing[written_side] < o.realtime {
                last_timing[written_side] = o.realtime;
                map_added[written_side] = [false; 10];
            }
            // (b)
            if p.dp_flip && double {
                op = if op <= 19 { op + 10 } else { op - 10 };
            }
            // (c)-(f)
            let side = usize::from(op > 19);
            if p.s_random[side] {
                op = choose_lane(
                    objects,
                    &last,
                    &mut map_added,
                    key_mode,
                    p,
                    side,
                    op,
                    o,
                    reserve_key_nine,
                )?;
                // Marks and occupancy tests use the drawn key. LR2 inserts the
                // object and tracks its LN end on the mapped key instead.
                if let Some(table) = &pms_table {
                    op = 10 + table[(op - 10) as usize] as i32;
                }
            }
            // (g) 14 keys: a scratch takes the keys next to it for this time.
            if key_mode == KeyMode::K14 {
                if op == 10 {
                    map_added[0][4..=7].fill(true);
                } else if op == 20 {
                    map_added[1][1..=4].fill(true);
                }
            }
        }
        // (h)
        let lane = (op - 10) as usize;
        let mine = o.mine > 0.0;
        let placed = PlacedObject { index: i, source_op };
        match last[lane] {
            None => {
                lanes[lane].push(placed);
                last[lane] = Some(i);
                note_count += i64::from(!mine);
            }
            Some(previous) if o.realtime > objects[previous].realtime_ln => {
                if o.realtime != objects[previous].realtime {
                    lanes[lane].push(placed);
                    last[lane] = Some(i);
                    note_count += i64::from(!mine);
                } else if o.realtime < o.realtime_ln {
                    // A long note replaces a single note at the same time; LR2
                    // decrements the count even if the replaced object was a mine.
                    note_count -= 1;
                    lanes[lane].pop();
                    lanes[lane].push(placed);
                    last[lane] = Some(i);
                    note_count += i64::from(!mine);
                }
            }
            Some(_) => {}
        }
    }
    Ok(Placed { lanes, note_count })
}

/// S-RANDOM's draw for one object on `side`: returns the object's new `op`.
#[allow(clippy::too_many_arguments)]
fn choose_lane(
    objects: &[LrObject],
    last: &[Option<usize>; 20],
    map_added: &mut [[bool; 10]; 2],
    key_mode: KeyMode,
    placement: &mut Lr2Placement,
    side: usize,
    op: i32,
    o: &LrObject,
    reserve_key_nine: bool,
) -> Result<i32, WouldNotTerminate> {
    // (e) `randSC` makes the scratch one of the lanes.
    let pms = key_mode == KeyMode::K9;
    let assist = i32::from(!pms && placement.scratch[side]);
    let rand_lanes = match key_mode {
        KeyMode::K5 | KeyMode::K10 => 4 + assist,
        KeyMode::K9 => 9,
        _ => 6 + assist,
    };
    let start = if side == 0 { 1 - assist } else { 11 - assist };
    // The draw includes 10 on PMS, but that value has no mark or target.
    let end = if pms { 9 - i32::from(reserve_key_nine) } else { start + rand_lanes };
    let lane = op - 10;
    if !(start <= lane && lane <= end) {
        // The scratch of a play without `randSC`: it stays, and no number is drawn.
        return Ok(op);
    }
    let offset = side as i32 * 10;
    // (f) The first test, with `intArr`: the lane's last object is not holding the lane.
    let free_of_last = |lane: i32| match last[lane as usize] {
        None => true,
        Some(previous) => {
            let previous = &objects[previous];
            !(o.realtime <= previous.realtime_ln || o.realtime == previous.realtime)
        }
    };
    // OpenLR2 draws forever when no draw can end its loop (see the module's tests).
    // A draw ends it on a lane that passes the first test and is unmarked, or, when
    // every lane is marked, on any lane that passes the first test.
    let mut passes = false;
    let mut passes_and_unmarked = false;
    let mut any_unmarked = false;
    for candidate in start..=end {
        let unmarked = !map_added[side][(candidate - offset) as usize];
        let passes_first = free_of_last(candidate);
        passes |= passes_first;
        any_unmarked |= unmarked;
        passes_and_unmarked |= passes_first && unmarked;
    }
    if !passes || (any_unmarked && !passes_and_unmarked) {
        return Err(WouldNotTerminate);
    }
    let mut draws_left = 8192;
    loop {
        if pms {
            if draws_left == 0 {
                return Err(WouldNotTerminate);
            }
            draws_left -= 1;
        }
        let lane = start + placement.rng.get_rand(i64::from(rand_lanes)) as i32;
        if lane > end || !free_of_last(lane) {
            continue;
        }
        let marked = &mut map_added[side][(lane - offset) as usize];
        if *marked && any_unmarked {
            continue;
        }
        *marked = true;
        return Ok(lane + 10);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::openlr2_objects::Origin;

    fn object(op: i32, realtime: f64, realtime_ln: f64) -> LrObject {
        LrObject {
            position: realtime,
            op,
            val: 1.0,
            origin: Origin::Data,
            tick: None,
            sub_tick: 0,
            wav_key: None,
            realtime,
            realtime_ln,
            ln_end_tick: None,
            ln_end_sub_tick: 0,
            ln_end_source: None,
            source: None,
            source_op: op,
            mine: 0.0,
            lnobj_end: false,
            end_mode: None,
            stop_ms: 0.0,
            bpm: 0.0,
            clock_order: 0,
        }
    }

    fn note(lane: i32, ms: f64) -> LrObject {
        object(10 + lane, ms, -1.0)
    }

    fn long(lane: i32, ms: f64, end: f64) -> LrObject {
        object(10 + lane, ms, end)
    }

    fn mine(lane: i32, ms: f64) -> LrObject {
        LrObject { mine: 10.0, ..object(10 + lane, ms, -1.0) }
    }

    fn s_random(seed: u32, s_random: [bool; 2], scratch: [bool; 2]) -> Lr2Placement {
        Lr2Placement {
            rng: Lr2Mt19937::new(seed),
            s_random,
            scratch,
            dp_flip: false,
            pms_table: None,
        }
    }

    /// The lane (0..20) each object of `objects` was kept on, `None` for a dropped one.
    fn lanes_of(placed: &Placed, count: usize) -> Vec<Option<usize>> {
        let mut result = vec![None; count];
        for (lane, objects) in placed.lanes.iter().enumerate() {
            for object in objects {
                result[object.index] = Some(lane);
            }
        }
        result
    }

    fn run(
        objects: &[LrObject],
        key_mode: KeyMode,
        placement: &mut Lr2Placement,
    ) -> Vec<Option<usize>> {
        let placed = place(objects, key_mode, Some(placement), false).unwrap();
        lanes_of(&placed, objects.len())
    }

    #[test]
    fn pms_rejects_ten_and_checks_the_full_chord_before_a_retry() {
        let mut rng = Lr2Mt19937::new(16);
        assert_eq!(1 + rng.get_rand(9), 10);
        assert_eq!(1 + rng.get_rand(9), 9);
        let mut p = s_random(16, [true, false], [false; 2]);
        let mut chord: Vec<_> = (1..=9).map(|key| note(key, 10.0)).collect();
        let lanes = run(&chord, KeyMode::K9, &mut p);
        assert_eq!(lanes[0], Some(9));
        let mut sorted = lanes;
        sorted.sort_unstable();
        assert_eq!(sorted, (1..=9).map(Some).collect::<Vec<_>>());

        // Only a lane outside the keyboard would be left.
        chord.push(note(1, 10.0));
        let mut p = s_random(16, [true, false], [false; 2]);
        assert_eq!(place(&chord, KeyMode::K9, Some(&mut p), false).err(), Some(WouldNotTerminate));
    }

    #[test]
    fn pms_holds_all_nine_lanes_through_their_ends() {
        for (time, blocked) in [(199.0, true), (200.0, true), (201.0, false)] {
            let mut objects: Vec<_> = (1..=9).map(|key| long(key, 10.0, 200.0)).collect();
            objects.push(mine(1, time));
            let mut p = s_random(313, [true, false], [false; 2]);
            let result = place(&objects, KeyMode::K9, Some(&mut p), false);
            assert_eq!(result.is_err(), blocked, "{time}");
            if let Ok(result) = result {
                assert_eq!(result.note_count, 9);
                assert_eq!(result.lanes.iter().map(Vec::len).sum::<usize>(), 10);
            }
        }
    }

    #[test]
    fn pms_reserves_the_scanned_scratch_and_rejects_invalid_destination_tables() {
        let mut p = s_random(16, [true, false], [false; 2]);
        for last in [0, 8, 10, usize::MAX] {
            p.pms_table = Some([0, 1, 2, 3, 4, 5, 6, 7, 8, last]);
            assert!(place(&[note(1, 1.0)], KeyMode::K9, Some(&mut p), false).is_err());
        }
        p.pms_table = Some([0, 9, 8, 7, 6, 5, 4, 3, 2, 1]);
        let mut chord = vec![long(9, 1.0, 50.0)];
        chord.extend((1..=8).map(|key| note(key, 10.0)));
        // A mirror marks one key and occupies another. A full chord runs
        // out of candidates even though each key was initially available.
        assert_eq!(place(&chord, KeyMode::K9, Some(&mut p), true).err(), Some(WouldNotTerminate));

        // Swapping 1 and 9 back to reserve the scratch gives an identity
        // table, so all eight remaining keys fit. Neither 9 nor 10 can draw.
        let mut p = s_random(16, [true, false], [false; 2]);
        p.pms_table = Some([0, 9, 2, 3, 4, 5, 6, 7, 8, 1]);
        let placed = place(&chord, KeyMode::K9, Some(&mut p), true).unwrap();
        assert_eq!(placed.lanes[9][0].index, 0);
        assert!(placed.lanes[1..=9].iter().all(|lane| lane.len() == 1));
        assert_eq!(placed.note_count, 9);
    }

    #[test]
    fn without_a_placement_the_lanes_stay() {
        let objects = [note(1, 2000.0), note(1, 2000.0), note(2, 2000.0), long(1, 3000.0, 4000.0)];
        let placed = place(&objects, KeyMode::K7, None, false).unwrap();
        assert_eq!(lanes_of(&placed, 4), [Some(1), None, Some(2), Some(1)]);
        assert_eq!(placed.note_count, 3);
    }

    // The expected lanes come from the draws of `Lr2Mt19937` (checked in its tests): seed
    // 2179 gives GetRand(6) = 0, 4, 3, 4, 2, ... and GetRand(7) = 0, 5, 4, 4, 2, ...

    #[test]
    fn t1_separate_notes_take_one_draw_each() {
        let objects: Vec<_> = (0..5).map(|i| note(1, 2000.0 + f64::from(i) * 100.0)).collect();
        let mut placement = s_random(2179, [true, false], [false; 2]);
        let lanes = run(&objects, KeyMode::K7, &mut placement);
        assert_eq!(lanes, [Some(1), Some(5), Some(4), Some(5), Some(3)]);
        // Five draws were consumed.
        let mut reference = Lr2Mt19937::new(2179);
        for _ in 0..5 {
            reference.get_rand(6);
        }
        assert_eq!(placement.rng.next_u32(), reference.next_u32());
    }

    #[test]
    fn t2_a_lane_does_not_take_two_objects_at_one_time() {
        // Seed 391 draws 0 six times: the second object is refused for the same time
        // on lane 1 until a 4 comes up.
        let objects = [note(1, 2000.0), note(2, 2000.0), note(3, 5000.0)];
        let mut placement = s_random(391, [true, false], [false; 2]);
        assert_eq!(run(&objects, KeyMode::K7, &mut placement), [Some(1), Some(5), Some(4)]);
        let mut reference = Lr2Mt19937::new(391);
        for _ in 0..8 {
            reference.get_rand(6);
        }
        assert_eq!(placement.rng.next_u32(), reference.next_u32());
    }

    #[test]
    fn t2_seven_objects_at_one_time_fill_the_seven_lanes() {
        let objects: Vec<_> = (1..=7).map(|lane| note(lane, 2000.0)).collect();
        let mut placement = s_random(2179, [true, false], [false; 2]);
        let mut lanes: Vec<_> =
            run(&objects, KeyMode::K7, &mut placement).into_iter().map(Option::unwrap).collect();
        lanes.sort();
        assert_eq!(lanes, [1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn t3_a_note_in_or_at_the_end_of_a_long_note_takes_another_lane() {
        for tail_at_end in [false, true] {
            let end = 5000.0;
            let last = if tail_at_end { end } else { 4000.0 };
            let objects = [note(1, 1000.0), long(2, 2000.0, end), note(3, 3000.0), note(4, last)];
            let mut placement = s_random(2179, [true, false], [false; 2]);
            // A: lane 1; B (the long note): lane 5; C: lane 4; D draws 5 (the long note's
            // lane) and is refused, then 2 gives lane 3.
            assert_eq!(
                run(&objects, KeyMode::K7, &mut placement),
                [Some(1), Some(5), Some(4), Some(3)]
            );
            let mut reference = Lr2Mt19937::new(2179);
            for _ in 0..5 {
                reference.get_rand(6);
            }
            assert_eq!(placement.rng.next_u32(), reference.next_u32());
        }
    }

    #[test]
    fn t4_a_scratch_assist_moves_the_scratch_and_draws_eight_lanes() {
        // GetRand(7) from seed 2179: 0, 5, 4, 4, 2.
        let objects = [
            note(0, 1000.0),
            note(1, 2000.0),
            long(2, 3000.0, 3500.0),
            note(3, 4000.0),
            note(0, 5000.0),
        ];
        let mut placement = s_random(2179, [true, false], [true, false]);
        assert_eq!(
            run(&objects, KeyMode::K7, &mut placement),
            [Some(0), Some(5), Some(4), Some(4), Some(2)]
        );
    }

    #[test]
    fn t5_a_scratch_stays_without_the_assist_and_draws_nothing() {
        let objects = [note(0, 1000.0), note(1, 2000.0)];
        let mut placement = s_random(2179, [true, false], [false; 2]);
        // The scratch is out of range; the key takes the first draw (GetRand(6) = 0).
        assert_eq!(run(&objects, KeyMode::K7, &mut placement), [Some(0), Some(1)]);
    }

    #[test]
    fn t6_five_keys_draw_among_five_lanes() {
        // GetRand(4) from seed 2179: 0, 3, 2, 3, 1 -> lanes 1, 4, 3, 4, 2.
        let objects: Vec<_> = (0..5).map(|i| note(1, 2000.0 + f64::from(i) * 100.0)).collect();
        let mut placement = s_random(2179, [true, false], [false; 2]);
        assert_eq!(
            run(&objects, KeyMode::K5, &mut placement),
            [Some(1), Some(4), Some(3), Some(4), Some(2)]
        );
    }

    #[test]
    fn t6_the_second_side_of_ten_keys_uses_lanes_11_to_15() {
        let objects = [note(11, 2000.0), note(11, 2100.0), note(11, 2200.0)];
        let mut placement = s_random(2179, [false, true], [false; 2]);
        assert_eq!(run(&objects, KeyMode::K10, &mut placement), [Some(11), Some(14), Some(13)]);
    }

    /// The loop does not look at the key mode: a 2P object a single play keeps takes a draw.
    #[test]
    fn a_second_side_object_of_a_single_play_takes_a_draw() {
        let objects = [note(11, 1000.0), note(1, 2000.0)];
        let mut reference = Lr2Mt19937::new(2179);
        let (a, b) = (reference.get_rand(6) as usize, reference.get_rand(6) as usize);
        let mut placement = s_random(2179, [true, true], [false; 2]);
        assert_eq!(run(&objects, KeyMode::K7, &mut placement), [Some(11 + a), Some(1 + b)]);
        let mut placement = s_random(2179, [true, false], [false; 2]);
        assert_eq!(run(&objects, KeyMode::K7, &mut placement), [Some(11), Some(1 + a)]);
    }

    #[test]
    fn a_second_side_scratch_of_a_single_play_is_drawn_only_with_rand_sc() {
        let objects = [note(10, 1000.0), note(1, 2000.0)];
        let mut placement = s_random(2179, [true, true], [false; 2]);
        let a = Lr2Mt19937::new(2179).get_rand(6) as usize;
        assert_eq!(run(&objects, KeyMode::K7, &mut placement), [Some(10), Some(1 + a)]);
        let mut reference = Lr2Mt19937::new(2179);
        let (scratch, key) = (reference.get_rand(7) as usize, reference.get_rand(6) as usize);
        let mut placement = s_random(2179, [true, true], [false, true]);
        assert_eq!(run(&objects, KeyMode::K7, &mut placement), [Some(10 + scratch), Some(1 + key)]);
    }

    #[test]
    fn a_five_key_second_side_object_takes_a_draw() {
        let objects = [note(11, 1000.0), note(1, 2000.0)];
        let mut reference = Lr2Mt19937::new(2179);
        let (a, b) = (reference.get_rand(4) as usize, reference.get_rand(4) as usize);
        let mut placement = s_random(2179, [true, true], [false; 2]);
        assert_eq!(run(&objects, KeyMode::K5, &mut placement), [Some(11 + a), Some(1 + b)]);
    }

    #[test]
    fn t7_both_sides_draw_from_one_sequence_in_object_order() {
        let objects = [note(1, 1000.0), note(11, 2000.0), note(1, 3000.0), note(11, 4000.0)];
        let mut placement = s_random(2179, [true, true], [false; 2]);
        // GetRand(6): 0, 4, 3, 4 -> 1, 5, 4, 5 (the second side adds 10 to the lane).
        assert_eq!(
            run(&objects, KeyMode::K14, &mut placement),
            [Some(1), Some(15), Some(4), Some(15)]
        );
        // One side only: the other side's objects stay.
        let mut placement = s_random(2179, [false, true], [false; 2]);
        assert_eq!(
            run(&objects, KeyMode::K14, &mut placement),
            [Some(1), Some(11), Some(1), Some(15)]
        );
    }

    #[test]
    fn t9_a_scratch_marks_its_neighbours_on_fourteen_keys_only() {
        // The scratch comes first, then a key at the same time. On 14 keys the scratch
        // marked lanes 4-7, so the key must take 1-3 (seed 1: GetRand(6) = 5, 6, 0).
        let objects = [note(0, 2000.0), note(1, 2000.0)];
        let mut placement = s_random(1, [true, false], [false; 2]);
        assert_eq!(run(&objects, KeyMode::K14, &mut placement), [Some(0), Some(1)]);
        let mut reference = Lr2Mt19937::new(1);
        for _ in 0..3 {
            reference.get_rand(6);
        }
        assert_eq!(placement.rng.next_u32(), reference.next_u32());
        // Ten keys: no such marks, so the key takes the first draw (GetRand(4) = 4, lane 5).
        let mut placement = s_random(1, [true, false], [false; 2]);
        let lanes = run(&objects, KeyMode::K10, &mut placement);
        assert_eq!(lanes[0], Some(0));
        let mut reference = Lr2Mt19937::new(1);
        assert_eq!(1 + reference.get_rand(4), lanes[1].unwrap() as i64);
    }

    #[test]
    fn t12_a_mine_draws_like_a_note_but_is_not_counted() {
        let objects = [mine(1, 1000.0), note(1, 2000.0)];
        let mut placement = s_random(2179, [true, false], [false; 2]);
        let placed = place(&objects, KeyMode::K7, Some(&mut placement), false).unwrap();
        // GetRand(6): 0, 4 -> 1, 5.
        assert_eq!(lanes_of(&placed, 2), [Some(1), Some(5)]);
        assert_eq!(placed.note_count, 1);
    }

    #[test]
    fn t13_an_object_normal_drops_survives_on_another_lane() {
        // Lane 1 holds a long note; NORMAL drops the note inside it.
        let objects = [long(1, 1000.0, 5000.0), note(1, 3000.0)];
        let normal = place(&objects, KeyMode::K7, None, false).unwrap();
        assert_eq!(lanes_of(&normal, 2), [Some(1), None]);
        assert_eq!(normal.note_count, 1);
        let mut placement = s_random(2179, [true, false], [false; 2]);
        let placed = place(&objects, KeyMode::K7, Some(&mut placement), false).unwrap();
        assert_eq!(lanes_of(&placed, 2), [Some(1), Some(5)]);
        assert_eq!(placed.note_count, 2);
    }

    #[test]
    fn t15_an_invisible_object_does_not_move_or_draw() {
        let objects = [object(31, 1000.0, -1.0), note(1, 2000.0)];
        let mut placement = s_random(2179, [true, false], [false; 2]);
        let placed = place(&objects, KeyMode::K7, Some(&mut placement), false).unwrap();
        assert_eq!(lanes_of(&placed, 2), [None, Some(1)]);
        let mut reference = Lr2Mt19937::new(2179);
        reference.get_rand(6);
        assert_eq!(placement.rng.next_u32(), reference.next_u32());
    }

    #[test]
    fn t16_a_loop_that_cannot_end_is_reported() {
        // Condition A: eight objects at one time on seven lanes.
        let objects: Vec<_> = (0..8).map(|i| note(1 + i % 7, 2000.0)).collect();
        let mut placement = s_random(2179, [true, false], [false; 2]);
        assert_eq!(
            place(&objects, KeyMode::K7, Some(&mut placement), false).err(),
            Some(WouldNotTerminate)
        );
        // Condition B (14 keys): a long note holds lane 1, then a scratch and three keys at
        // one time. The scratch marks lanes 4-7, two keys take 2 and 3, the third has only
        // lane 1 (held) unmarked.
        let objects = [
            long(1, 1000.0, 9000.0),
            note(0, 3000.0),
            note(2, 3000.0),
            note(3, 3000.0),
            note(4, 3000.0),
        ];
        // Seed 391 draws lane 1 for the long note, so lane 1 is the held one.
        let mut placement = s_random(391, [true, false], [false; 2]);
        assert_eq!(
            place(&objects, KeyMode::K14, Some(&mut placement), false).err(),
            Some(WouldNotTerminate)
        );
    }

    #[test]
    fn t17_a_long_note_end_moves_with_its_start() {
        // The end object (op 51..) is not an object of the loop: only the start is placed
        // and keeps its end time.
        let objects = [long(1, 1000.0, 2000.0), object(51, 2000.0, -1.0)];
        let mut placement = s_random(2179, [true, false], [false; 2]);
        let placed = place(&objects, KeyMode::K7, Some(&mut placement), false).unwrap();
        assert_eq!(lanes_of(&placed, 2), [Some(1), None]);
    }

    #[test]
    fn the_flip_changes_sides_before_the_lane_is_chosen() {
        let objects = [note(1, 1000.0), note(11, 2000.0)];
        let mut placement = s_random(2179, [true, false], [false; 2]);
        placement.dp_flip = true;
        // 1P's object moves to 2P (not S-RANDOM there) and 2P's object moves to 1P and draws.
        assert_eq!(run(&objects, KeyMode::K14, &mut placement), [Some(11), Some(1)]);
    }
}
