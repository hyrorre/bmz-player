use super::*;
use super::seven_to_six::{MovableUnit, push_note_sounds_as_bgm};
use std::collections::HashMap;

// Return (DP side, one-based key). Scratches never compete for keys.
fn side_key(lane: Lane) -> Option<(usize, usize)> {
    match lane {
        Lane::Scratch | Lane::Scratch2 => None,
        Lane::Key8 | Lane::Key9 | Lane::Key10 | Lane::Key11
        | Lane::Key12 | Lane::Key13 | Lane::Key14 => {
            Some((1, lane.index() - Lane::Key8.index() + 1))
        }
        _ => Some((0, lane.index() - Lane::Key1.index() + 1)),
    }
}

// Translate whole runs rather than stretching individual intervals.
// Prefer even shifts (same key colour) and leave single-side passages alone.
fn phrase_shifts(units: &[MovableUnit], width: usize) -> [isize; 2] {
    let mut low = [width + 1; 2];
    let mut high = [0; 2];
    for unit in units {
        if let Some((side, key)) = side_key(unit.notes[0].lane) {
            low[side] = low[side].min(key);
            high[side] = high[side].max(key);
        }
    }
    if high.contains(&0) {
        return [0, 0];
    }
    let mid = width / 2 + 1;
    let left = high[0].saturating_sub(mid - 1).min(low[0] - 1);
    let right = (mid + 1).saturating_sub(low[1]).min(width - high[1]);
    let shift = |amount: usize, room: usize| {
        if amount % 2 == 1 && amount < room { amount + 1 } else { amount }
    };
    [-(shift(left, low[0] - 1) as isize), shift(right, width - high[1]) as isize]
}

/// Reject unsupported objects atomically.
pub(super) fn apply_dp_to_sp(chart: &mut PlayableChart) -> bool {
    let target = match chart.metadata.key_mode {
        KeyMode::K10 => KeyMode::K5,
        KeyMode::K14 => KeyMode::K7,
        _ => return false,
    };
    let lanes = target.active_lanes();
    let mut notes = HashMap::new();
    for n in chart.lane_notes.iter().flatten() {
        if !chart.metadata.key_mode.active_lanes().contains(&n.lane)
            || !matches!(n.kind, NoteKind::Tap | NoteKind::LongStart | NoteKind::LongEnd)
            || notes.insert(n.id, n.clone()).is_some()
        {
            return false;
        }
    }
    let mut units = Vec::new();
    for pair in &chart.long_notes {
        let Some(a) = notes.remove(&pair.start_note_id) else { return false };
        let Some(b) = notes.remove(&pair.end_note_id) else { return false };
        if a.kind != NoteKind::LongStart || b.kind != NoteKind::LongEnd
            || a.lane != pair.lane || b.lane != pair.lane || a.time >= b.time
        {
            return false;
        }
        units.push(MovableUnit { notes: vec![a, b], long_note: Some(pair.clone()) });
    }
    for n in notes.into_values() {
        if n.kind != NoteKind::Tap { return false; }
        units.push(MovableUnit { notes: vec![n], long_note: None });
    }
    units.sort_by_key(|u| {
        let n = &u.notes[0];
        (n.time, u.long_note.is_none(), n.lane.index(), n.id)
    });

    // Look ahead up to 1.2 seconds, splitting at rests. Keep chords together.
    let mut plan = Vec::with_capacity(units.len());
    while plan.len() < units.len() {
        let start = plan.len();
        let at = |i: usize| units[i].notes[0].time.0;
        let mut end = start + 1;
        while end < units.len()
            && at(end).abs_diff(at(start)) < 1_200_000
            && at(end).abs_diff(at(end - 1)) < 400_000
        {
            end += 1;
        }
        plan.resize(end, phrase_shifts(&units[start..end], lanes.len() - 1));
    }

    let mut busy = vec![None; lanes.len()];
    let mut last_source = vec![None; lanes.len()];
    let mut used = vec![0usize; lanes.len()];
    chart.lane_notes = std::array::from_fn(|_| Vec::new());
    chart.long_notes.clear();
    chart.total_notes = 0;
    for (mut unit, shifts) in units.into_iter().zip(plan) {
        let n = &unit.notes[0];
        let source = n.lane;
        let preferred = side_key(source)
            .map(|(side, key)| (key as isize + shifts[side]) as usize)
            .unwrap_or(0);
        let time = n.time;
        let dest = (0..lanes.len())
            .filter(|&i| (i == 0) == (preferred == 0) && busy[i].is_none_or(|t| t < time))
            .min_by_key(|&i| {
                let age = busy[i].map(|t: TimeUs| time.0.abs_diff(t.0));
                let same = last_source[i] == Some(source);
                let jack = !same && age.is_some_and(|dt| dt < 180_000);
                // Keep a recent binding across phrase boundaries and after conflicts.
                let repeat = same && age.is_some_and(|dt| dt < 400_000);
                (jack, !repeat, i.abs_diff(preferred), used[i], i)
            });
        let Some(i) = dest else {
            for note in &unit.notes {
                push_note_sounds_as_bgm(&mut chart.bgm_events, note);
            }
            continue;
        };
        busy[i] = Some(unit.notes.last().unwrap().time);
        last_source[i] = Some(source);
        used[i] += 1;
        let lane = lanes[i];
        for mut note in unit.notes {
            note.lane = lane;
            chart.lane_notes[lane.index()].push(note);
        }
        if let Some(mut pair) = unit.long_note.take() {
            pair.lane = lane;
            chart.long_notes.push(pair);
        }
        chart.total_notes += 1;
    }
    chart.bgm_events.sort_by_key(|e| (e.time, e.tick, e.sub_tick, e.sound));
    chart.metadata.key_mode = target;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_chart::hash::compute_chart_identity;
    use bmz_chart::model::{ChartMetadata, SoundAssetRef};
    use bmz_core::ids::{NoteId, SoundId};
    use bmz_core::time::ChartTick;

    fn chart(mode: KeyMode) -> PlayableChart {
        PlayableChart {
            identity: compute_chart_identity(b"dp-to-sp"),
            metadata: ChartMetadata { key_mode: mode, ..Default::default() },
            lane_notes: std::array::from_fn(|_| Vec::new()),
            long_notes: Vec::new(),
            bgm_events: Vec::new(),
            bga_events: Vec::new(),
            timing_events: Vec::new(),
            scroll_events: Vec::new(),
            speed_events: Vec::new(),
            judge_rank_events: Vec::new(),
            bgm_volume_events: Vec::new(),
            key_volume_events: Vec::new(),
            text_events: Vec::new(),
            bga_opacity_events: Vec::new(),
            bga_argb_events: Vec::new(),
            swbga_definitions: Vec::new(),
            bga_keybound_events: Vec::new(),
            bga_asset_by_bmp_key: HashMap::new(),
            bar_lines: Vec::new(),
            sounds: Vec::<SoundAssetRef>::new(),
            bga_assets: Vec::new(),
            total_notes: 0,
            end_time: TimeUs(2_000_000),
        }
    }

    fn note(id: u32, lane: Lane, time_us: i64, sound: u32) -> NoteEvent {
        NoteEvent {
            id: NoteId(id),
            lane,
            kind: NoteKind::Tap,
            tick: ChartTick(time_us as u64),
            sub_tick: 0,
            time: TimeUs(time_us),
            sound: Some(SoundId(sound)),
            layered_sounds: Vec::new(),
            damage: None,
        }
    }

    fn add(c: &mut PlayableChart, n: NoteEvent) {
        c.lane_notes[n.lane.index()].push(n);
    }

    #[test]
    fn folds_second_side_stairs_in_both_modes() {
        for (from, to) in [(KeyMode::K14, KeyMode::K7), (KeyMode::K10, KeyMode::K5)] {
            let mut c = chart(from);
            let keys = [Lane::Key8, Lane::Key9, Lane::Key10, Lane::Key11,
                        Lane::Key12, Lane::Key13, Lane::Key14];
            for (i, &lane) in keys.iter().take(to.active_lanes().len()-1).enumerate() {
                add(&mut c, note(i as u32, lane, i as i64 * 100_000, 1));
            }
            assert!(apply_dp_to_sp(&mut c));
            assert_eq!(c.metadata.key_mode, to);
            for (i, lane) in to.active_lanes()[1..].iter().enumerate() {
                assert_eq!(c.lane_notes[lane.index()][0].id, NoteId(i as u32));
            }
        }
    }

    #[test]
    fn both_scratches_and_full_chord_preserve_all_sounds() {
        let mut c = chart(KeyMode::K14);
        for (i, &lane) in KeyMode::K14.active_lanes().iter().enumerate() {
            add(&mut c, note(i as u32, lane, 123000, i as u32));
        }
        let mut other = c.clone();
        for x in [&mut c, &mut other] {
            assert!(apply_dp_to_sp(x));
            assert_eq!(x.total_notes, 8);
            assert_eq!(x.bgm_events.len(), 8);
            assert!(x.bgm_events.iter().all(|e| e.time == TimeUs(123000)));
            let mut sounds = x.lane_notes.iter().flatten().flat_map(|n| n.sounds())
                .chain(x.bgm_events.iter().map(|e| e.sound)).collect::<Vec<_>>();
            sounds.sort();
            assert_eq!(sounds, (0..16).map(SoundId).collect::<Vec<_>>());
        }
        let layout = |x: &PlayableChart| x.lane_notes.iter().flatten()
            .map(|n| (n.id,n.lane)).collect::<Vec<_>>();
        assert_eq!(layout(&c), layout(&other));
    }

    fn held_chart(end: i64) -> PlayableChart {
        let mut c = chart(KeyMode::K14);
        let mut a = note(1, Lane::Key8, 100000, 1);
        let mut b = note(2, Lane::Key8, end, 2);
        a.kind = NoteKind::LongStart;
        b.kind = NoteKind::LongEnd;
        c.long_notes.push(LongNotePair {
            lane: a.lane, style: bmz_chart::model::LongNoteStyle::ChannelPair, mode: None,
            start_note_id: a.id, end_note_id: b.id, start_tick: a.tick, end_tick: b.tick,
            start_sub_tick: 0, end_sub_tick: 0, start_time: a.time, end_time: b.time,
            sound: a.sound,
        });
        add(&mut c, a);
        add(&mut c, b);
        add(&mut c, note(3, Lane::Key1, 200000, 3));
        c
    }

    fn check_hold(c: &PlayableChart) {
        assert_eq!(c.long_notes.len(), 1);
        let lane = c.long_notes[0].lane;
        let held = &c.lane_notes[lane.index()];
        assert!(held.len() >= 2);
        assert_eq!(held[0].id, NoteId(1));
        assert_eq!(held[1].id, NoteId(2));
        assert_eq!(held[0].lane, lane);
        assert_eq!(held[1].lane, lane);
        let tap = c.lane_notes.iter().flatten().find(|n| n.id == NoteId(3)).unwrap();
        assert_ne!(tap.lane, lane);
        assert!(c.bgm_events.is_empty());
    }

    #[test]
    fn held_lane_is_reserved_until_release() {
        let mut c = held_chart(300_000);
        assert!(apply_dp_to_sp(&mut c));
        check_hold(&c);
        assert_eq!(c.total_notes, 2);
    }

    #[test]
    fn forced_conflict_blocks_tap_and_releases_lane() {
        let mut c = held_chart(600_000);
        // Span all seven 2P keys so the hold cannot shift. The tap is
        // 400 ms before release, outside the artificial jack guard.
        add(&mut c, note(4, Lane::Key14, 350_000, 4));
        add(&mut c, note(5, Lane::Key8, 800_000, 5));
        assert!(apply_dp_to_sp(&mut c));
        check_hold(&c);
        assert_eq!(c.long_notes[0].lane, Lane::Key1);
        assert_eq!(c.lane_notes[Lane::Key1.index()][2].id, NoteId(5));
        assert_eq!(c.total_notes, 4);
    }

    fn converted_keys(input: &[Lane], spacing: i64) -> Vec<Lane> {
        let mut c = chart(KeyMode::K14);
        for (i, &lane) in input.iter().enumerate() {
            add(&mut c, note(i as u32, lane, i as i64 * spacing, 1));
        }
        assert!(apply_dp_to_sp(&mut c));
        assert!(c.bgm_events.is_empty());
        let mut taps = c.lane_notes.iter().flatten().collect::<Vec<_>>();
        taps.sort_by_key(|n| n.time);
        assert_eq!(taps.len(), input.len());
        taps.into_iter().map(|n| n.lane).collect()
    }

    #[test]
    fn alternating_thirds_stay_a_trill_across_windows() {
        let input = [Lane::Key3, Lane::Key10].repeat(8);
        let keys = converted_keys(&input, 100_000);
        assert!(keys[0].index() < Lane::Key4.index());
        assert!(keys[1].index() > Lane::Key4.index());
        assert_eq!(keys, keys[..2].repeat(8));
        assert_eq!(keys, converted_keys(&input, 100_000));
    }

    #[test]
    fn two_left_heavy_runs_spread_without_breaking_stairs() {
        use super::Lane::*;
        let input = [Key1, Key8, Key2, Key9, Key3, Key10];
        assert_eq!(converted_keys(&input, 100_000), vec![Key1, Key5, Key2, Key6, Key3, Key7]);
    }

    #[test]
    fn original_jacks_and_same_colour_stairs_survive() {
        use super::Lane::*;
        let input = [Key1, Key3, Key5, Key7, Key7, Key7];
        assert_eq!(converted_keys(&input, 50_000), input.to_vec());
    }

    #[test]
    fn wide_runs_cannot_shift_but_still_avoid_new_jacks() {
        use super::Lane::*;
        let input = [Key1, Key8, Key7, Key14];
        let keys = converted_keys(&input, 100_000);
        assert!(keys.windows(2).all(|pair| pair[0] != pair[1]));
    }
}
