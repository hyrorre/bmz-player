//! `layout_hash` is lowercase hex SHA-256 over the documented byte layout,
//! independent of the order of the input and of the note `id`.

use bmz_arena_proto::{LayoutNote, layout_hash};
use sha2::{Digest, Sha256};

const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn note(id: u32, time_us: i64, lane: u8, kind: u8, end_time_us: i64) -> LayoutNote {
    LayoutNote { id, time_us, lane, kind, end_time_us }
}

fn sample() -> Vec<LayoutNote> {
    vec![
        note(0, 1_000_000, 1, 0, 0),
        note(1, 1_000_000, 2, 0, 0),
        note(2, 1_250_000, 0, 1, 1_500_000),
        note(3, 2_000_000, 7, 0, 0),
    ]
}

#[test]
fn empty_input_is_sha256_of_nothing() {
    assert_eq!(layout_hash(&[]), EMPTY_SHA256);
}

#[test]
fn output_is_64_lowercase_hex_digits() {
    let hash = layout_hash(&sample());
    assert_eq!(hash.len(), 64);
    assert!(hash.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
}

#[test]
fn matches_documented_byte_layout() {
    // time_us (i64 LE), lane (u8), kind (u8), end_time_us (i64 LE), per note, sorted by
    // (time_us, lane, kind, end_time_us).
    let notes = sample();
    let mut sorted: Vec<(i64, u8, u8, i64)> =
        notes.iter().map(|n| (n.time_us, n.lane, n.kind, n.end_time_us)).collect();
    sorted.sort_unstable();
    let mut hasher = Sha256::new();
    for (time_us, lane, kind, end) in sorted {
        hasher.update(time_us.to_le_bytes());
        hasher.update([lane, kind]);
        hasher.update(end.to_le_bytes());
    }
    let expected: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(layout_hash(&notes), expected);
}

#[test]
fn single_note_bytes_are_18_per_note() {
    // One note: 8 + 1 + 1 + 8 = 18 bytes fed into SHA-256.
    let one = [note(9, 1, 2, 0, 0)];
    let mut hasher = Sha256::new();
    hasher.update(1_i64.to_le_bytes());
    hasher.update([2_u8, 0]);
    hasher.update(0_i64.to_le_bytes());
    let expected: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(layout_hash(&one), expected);
}

#[test]
fn deterministic() {
    assert_eq!(layout_hash(&sample()), layout_hash(&sample()));
}

#[test]
fn independent_of_input_order() {
    let forward = sample();
    let mut reversed = sample();
    reversed.reverse();
    let mut rotated = sample();
    rotated.rotate_left(2);
    assert_eq!(layout_hash(&forward), layout_hash(&reversed));
    assert_eq!(layout_hash(&forward), layout_hash(&rotated));
}

#[test]
fn independent_of_note_id() {
    let mut renumbered = sample();
    for (i, n) in renumbered.iter_mut().enumerate() {
        n.id = 100 + (i as u32) * 7;
    }
    assert_eq!(layout_hash(&sample()), layout_hash(&renumbered));
}

#[test]
fn changes_when_any_hashed_field_changes() {
    let base = layout_hash(&sample());
    let mut changes = Vec::new();
    let mut t = sample();
    t[0].time_us += 1;
    changes.push(t);
    let mut t = sample();
    t[1].lane = 3;
    changes.push(t);
    let mut t = sample();
    t[0].kind = 1;
    t[0].end_time_us = 1_100_000;
    changes.push(t);
    let mut t = sample();
    t[2].end_time_us += 1;
    changes.push(t);
    for changed in changes {
        assert_ne!(layout_hash(&changed), base);
    }
}

#[test]
fn removing_a_note_changes_hash() {
    let mut fewer = sample();
    fewer.pop();
    assert_ne!(layout_hash(&fewer), layout_hash(&sample()));
}
