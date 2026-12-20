//! `PlayTrack` EX score, `ex_score_at` (including out of range), combo, BP and
//! `append_at` (overlap and gap).

use bmz_arena_proto::{JudgeEvent, PlayTrack};

fn event(judge: u8, advances: bool) -> JudgeEvent {
    JudgeEvent { seq: 0, time_us: 0, lane: 0, judge, side: 0, delta_us: 0, advances, note_id: None }
}

fn track_with(total: u32, codes: &[u8]) -> PlayTrack {
    let mut track = PlayTrack::new(total);
    for &code in codes {
        track.push_code(code);
    }
    track
}

#[test]
fn new_track_is_empty() {
    let track = PlayTrack::new(10);
    assert_eq!(track.total_notes(), 10);
    assert_eq!(track.past_notes(), 0);
    assert_eq!(track.ex_score(), 0);
    assert_eq!(track.max_ex_score(), 20);
    assert_eq!(track.combo(), 0);
    assert_eq!(track.max_combo(), 0);
    assert_eq!(track.bp(), 0);
    assert_eq!(track.counts(), [0; 6]);
    assert!(track.codes().is_empty());
}

#[test]
fn ex_score_is_pgreat_twice_plus_great() {
    // PGREAT(0)=2, GREAT(1)=1, GOOD(2)=0, BAD(3)=0, POOR(4)=0
    let track = track_with(6, &[0, 0, 1, 2, 3, 4]);
    assert_eq!(track.ex_score(), 5);
    assert_eq!(track.max_ex_score(), 12);
    assert_eq!(track.past_notes(), 6);
}

#[test]
fn max_ex_score_of_empty_chart_is_zero() {
    assert_eq!(PlayTrack::new(0).max_ex_score(), 0);
}

#[test]
fn ex_score_at_is_prefix_and_clamps_beyond_past_notes() {
    // prefix EX: 0, 2, 3, 5 (codes 0,1,0)
    let track = track_with(5, &[0, 1, 0]);
    assert_eq!(track.ex_score_at(0), 0);
    assert_eq!(track.ex_score_at(1), 2);
    assert_eq!(track.ex_score_at(2), 3);
    assert_eq!(track.ex_score_at(3), 5);
    // beyond past_notes: the value at past_notes
    assert_eq!(track.ex_score_at(4), 5);
    assert_eq!(track.ex_score_at(1_000), 5);
    assert_eq!(track.ex_score_at(u32::MAX), 5);
}

#[test]
fn ex_score_at_on_empty_track_is_zero() {
    let track = PlayTrack::new(3);
    assert_eq!(track.ex_score_at(0), 0);
    assert_eq!(track.ex_score_at(1), 0);
    assert_eq!(track.ex_score_at(u32::MAX), 0);
}

#[test]
fn combo_counts_pg_gr_gd_and_resets_on_bad_and_poor() {
    // codes: PG GR GD BAD PG PG POOR PG
    let mut track = PlayTrack::new(8);
    let expected = [1, 2, 3, 0, 1, 2, 0, 1];
    for (code, want) in [0_u8, 1, 2, 3, 0, 0, 4, 0].into_iter().zip(expected) {
        track.push_code(code);
        assert_eq!(track.combo(), want, "combo after code {code}");
    }
    assert_eq!(track.max_combo(), 3);
}

#[test]
fn empty_poor_does_not_break_combo() {
    let mut track = PlayTrack::new(3);
    track.apply(&event(0, true));
    track.apply(&event(5, false));
    track.apply(&event(0, true));
    assert_eq!(track.combo(), 2);
    assert_eq!(track.max_combo(), 2);
    assert_eq!(track.past_notes(), 2, "empty POOR is not a score-target note");
}

#[test]
fn bp_is_bad_plus_poor_plus_empty_poor() {
    let mut track = PlayTrack::new(10);
    for code in [0_u8, 1, 2, 3, 4] {
        track.apply(&event(code, true));
    }
    track.apply(&event(5, false));
    assert_eq!(track.counts(), [1, 1, 1, 1, 1, 1]);
    assert_eq!(track.bp(), 3);
}

#[test]
fn apply_ignores_non_advancing_judgements_except_empty_poor_count() {
    let mut track = PlayTrack::new(4);
    track.apply(&event(0, false));
    assert_eq!(track.past_notes(), 0);
    assert_eq!(track.ex_score(), 0);
    assert_eq!(track.counts(), [0; 6], "a non-advancing PGREAT is not counted");

    track.apply(&event(5, false));
    track.apply(&event(5, false));
    assert_eq!(track.counts()[5], 2);
    assert_eq!(track.bp(), 2);
    assert_eq!(track.past_notes(), 0);
}

#[test]
fn counts_are_per_code() {
    let track = track_with(10, &[0, 0, 1, 2, 2, 2, 3, 4, 4]);
    assert_eq!(track.counts(), [2, 1, 3, 1, 2, 0]);
    assert_eq!(track.codes(), &[0, 0, 1, 2, 2, 2, 3, 4, 4]);
}

#[test]
fn append_at_contiguous_extends_track() {
    let mut track = PlayTrack::new(5);
    assert!(track.append_at(0, &[0, 1]));
    assert!(track.append_at(2, &[2]));
    assert_eq!(track.codes(), &[0, 1, 2]);
    assert_eq!(track.ex_score(), 3);
}

#[test]
fn append_at_empty_slice_at_end_is_ok() {
    let mut track = track_with(5, &[0]);
    assert!(track.append_at(1, &[]));
    assert_eq!(track.past_notes(), 1);
}

#[test]
fn append_at_overlap_keeps_held_codes_and_appends_the_rest() {
    let mut track = track_with(6, &[0, 1, 2]);
    // Indices 1 and 2 are already held (with different codes): they are not overwritten.
    assert!(track.append_at(1, &[4, 4, 0, 3]));
    assert_eq!(track.codes(), &[0, 1, 2, 0, 3]);
    assert_eq!(track.past_notes(), 5);
    // PG(2) GR(1) PG(2) and the GOOD / BAD codes add nothing: 5
    assert_eq!(track.ex_score(), 5);
}

#[test]
fn append_at_fully_covered_range_changes_nothing() {
    let mut track = track_with(6, &[0, 1, 2]);
    assert!(track.append_at(0, &[4, 4]));
    assert_eq!(track.codes(), &[0, 1, 2]);
    assert_eq!(track.ex_score(), 3);
    assert_eq!(track.counts(), [1, 1, 1, 0, 0, 0]);
}

#[test]
fn append_at_with_gap_returns_false_and_changes_nothing() {
    let mut track = track_with(6, &[0]);
    assert!(!track.append_at(2, &[1, 1]));
    assert_eq!(track.codes(), &[0]);
    assert_eq!(track.ex_score(), 2);
    assert_eq!(track.counts(), [1, 0, 0, 0, 0, 0]);
}

#[test]
fn append_at_gap_on_empty_track_returns_false() {
    let mut track = PlayTrack::new(6);
    assert!(!track.append_at(1, &[0]));
    assert_eq!(track.past_notes(), 0);
}

#[test]
fn append_at_with_invalid_code_returns_false_and_changes_nothing() {
    let mut track = track_with(6, &[0]);
    assert!(!track.append_at(1, &[1, 9]));
    assert_eq!(track.codes(), &[0]);
    assert!(!track.append_at(0, &[5]), "code 5 is not a stored score code");
    assert_eq!(track.codes(), &[0]);
}

#[test]
fn append_at_matches_apply_stream() {
    // The same judge sequence applied in two chunks (with an overlap) gives the same result as
    // applying it once.
    let codes = [0_u8, 1, 2, 3, 4, 0, 0, 1];
    let mut whole = PlayTrack::new(8);
    for &code in &codes {
        whole.push_code(code);
    }
    let mut chunked = PlayTrack::new(8);
    assert!(chunked.append_at(0, &codes[..5]));
    assert!(chunked.append_at(3, &codes[3..]));
    assert_eq!(chunked.codes(), whole.codes());
    assert_eq!(chunked.ex_score(), whole.ex_score());
    assert_eq!(chunked.counts(), whole.counts());
    assert_eq!(chunked.max_combo(), whole.max_combo());
}
