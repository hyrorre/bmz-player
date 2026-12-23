use super::*;
use bmz_gameplay::session::ReplayLaneProjection;
use std::collections::HashMap;

/// Converts a 7K beat chart to PMS 9K using beatoraja's six placement
/// patterns and three scratch-distribution modes.
///
/// The normal 7K arrange is applied before this function. Source Key1..7 are
/// copied to the selected consecutive PMS keys; Scratch is placed on the
/// configured scratch key or its remaining companion key. Scratch long-note
/// pairs remain on one destination lane.
pub fn apply_seven_to_nine(
    chart: &mut PlayableChart,
    pattern: SevenToNinePattern,
    conversion_type: SevenToNineType,
    no_mashing_threshold_ms: u32,
) -> bool {
    convert(
        chart,
        pattern,
        conversion_type,
        ScratchTiming::Native(no_mashing_threshold_ms),
        SevenToNineRuleMode::Keys7,
    )
}

/// A .brd can put the same scratch on a different key at a sub-ms or LN
/// boundary. Do not change the projection of existing BMZ recordings.
#[derive(Clone, Copy)]
pub(super) enum ScratchTiming {
    Native(u32),
    Beatoraja(u32),
}

pub(super) fn convert(
    chart: &mut PlayableChart,
    pattern: SevenToNinePattern,
    conversion_type: SevenToNineType,
    timing: ScratchTiming,
    rule: SevenToNineRuleMode,
) -> bool {
    let Some(modes) = prepare_key_transformation(
        chart,
        KeyTransformation::SevenToNine {
            keep_seven_key_rules: matches!(rule, SevenToNineRuleMode::Keys7),
        },
    ) else {
        return false;
    };

    let (key_start, scratch_key, rest_key) = placement(pattern);
    let key_destinations: [Lane; 7] = std::array::from_fn(|index| {
        Lane::from_pms_key(key_start + index as u8).expect("7-to-9 key placement")
    });
    let scratch_lane = Lane::from_pms_key(scratch_key).expect("7-to-9 scratch placement");
    let rest_lane = Lane::from_pms_key(rest_key).expect("7-to-9 rest placement");

    let mut source_notes = Vec::new();
    for lane in Lane::ALL {
        source_notes.extend(std::mem::take(&mut chart.lane_notes[lane.index()]));
    }
    source_notes.sort_by_key(|note| (note.time, note.tick, note.id));

    let mut destination_notes: [Vec<NoteEvent>; LANE_COUNT] = std::array::from_fn(|_| Vec::new());
    let mut destination_by_note_id = HashMap::new();
    let (initial_time, threshold, beatoraja) = match timing {
        ScratchTiming::Native(ms) => (i64::MIN / 4, i64::from(ms) * 1_000, false),
        ScratchTiming::Beatoraja(ms) => (-100, i64::from(ms), true),
    };
    let mut last_note_time = [initial_time; 9];
    let mut active_scratch_long_note = None;
    let mut last_scratch_placement = None;

    for mut note in source_notes {
        // beatoraja adds its start margin in whole milliseconds. Subtract
        // BMZ's potentially fractional margin before rounding each timestamp.
        let time = if beatoraja {
            note.time.0.saturating_sub(chart.metadata.start_note_margin.0) / 1_000
        } else {
            note.time.0
        };
        let destination = match note.lane {
            Lane::Key1 => key_destinations[0],
            Lane::Key2 => key_destinations[1],
            Lane::Key3 => key_destinations[2],
            Lane::Key4 => key_destinations[3],
            Lane::Key5 => key_destinations[4],
            Lane::Key6 => key_destinations[5],
            Lane::Key7 => key_destinations[6],
            Lane::Scratch => {
                // ModeModifier assigns one mapping per timeline for visible
                // and hidden notes, and keeps it while an LN is active.
                let timeline = (note.tick, note.sub_tick, note.time);
                let fixed = if beatoraja {
                    active_scratch_long_note.or_else(|| {
                        last_scratch_placement
                            .filter(|&(previous, _)| previous == timeline)
                            .map(|(_, lane)| lane)
                    })
                } else {
                    active_scratch_long_note.filter(|_| note.kind == NoteKind::LongEnd)
                };
                let selected = fixed.unwrap_or_else(|| {
                    choose_scratch_destination(
                        scratch_lane,
                        rest_lane,
                        conversion_type,
                        time,
                        threshold,
                        &last_note_time,
                    )
                });
                last_scratch_placement = Some((timeline, selected));
                if note.kind == NoteKind::LongStart {
                    active_scratch_long_note = Some(selected);
                }
                selected
            }
            _ => continue,
        };

        if note.kind != NoteKind::Invisible && !(beatoraja && note.kind == NoteKind::LongEnd) {
            last_note_time[pms_index(destination)] = time;
        }
        if note.lane == Lane::Scratch && note.kind == NoteKind::LongEnd {
            active_scratch_long_note = None;
        }
        note.lane = destination;
        destination_by_note_id.insert(note.id, destination);
        destination_notes[destination.index()].push(note);
    }

    for pair in &mut chart.long_notes {
        if let Some(&destination) = destination_by_note_id.get(&pair.start_note_id) {
            pair.lane = destination;
        }
    }
    chart.long_notes.retain(|pair| destination_by_note_id.contains_key(&pair.start_note_id));
    for notes in &mut destination_notes {
        notes.sort_by_key(|note| (note.time, note.tick, note.id));
    }
    chart.lane_notes = destination_notes;
    chart.metadata.key_modes = modes;
    chart.total_notes = chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|note| matches!(note.kind, NoteKind::Tap | NoteKind::LongStart))
        .count() as u32;
    tracing::info!(
        pattern = pattern.value(),
        conversion_type = conversion_type.value(),
        total_notes = chart.total_notes,
        "converted 7K chart to 9K"
    );
    true
}

pub fn seven_to_nine_replay_lane_projection(
    pattern: SevenToNinePattern,
    conversion_type: SevenToNineType,
) -> ReplayLaneProjection {
    let (key_start, scratch_key, rest_key) = placement(pattern);
    let key_destinations: [Lane; 7] = std::array::from_fn(|index| {
        Lane::from_pms_key(key_start + index as u8).expect("7-to-9 key placement")
    });
    let scratch_lane = Lane::from_pms_key(scratch_key).expect("7-to-9 scratch placement");
    let rest_lane = Lane::from_pms_key(rest_key).expect("7-to-9 rest placement");
    let mut record_to_source = [None; LANE_COUNT];
    let mut playback_to_chart = std::array::from_fn(|index| Lane::ALL[index]);
    for (source, destination) in
        [Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4, Lane::Key5, Lane::Key6, Lane::Key7]
            .into_iter()
            .zip(key_destinations)
    {
        record_to_source[destination.index()] = Some(source);
        playback_to_chart[source.index()] = destination;
    }
    record_to_source[scratch_lane.index()] = Some(Lane::Scratch);
    playback_to_chart[Lane::Scratch.index()] = scratch_lane;
    let mut playback_scratch_lane_mask = [false; LANE_COUNT];
    playback_scratch_lane_mask[scratch_lane.index()] = true;
    if conversion_type != SevenToNineType::Fixed {
        record_to_source[rest_lane.index()] = Some(Lane::Scratch);
        playback_scratch_lane_mask[rest_lane.index()] = true;
    }
    ReplayLaneProjection {
        record_to_source,
        playback_to_chart,
        playback_scratch_lane_mask,
        active_playback_scratch_lane: None,
    }
}

fn placement(pattern: SevenToNinePattern) -> (u8, u8, u8) {
    match pattern {
        SevenToNinePattern::Sc1Key2To8 => (2, 1, 9),
        SevenToNinePattern::Sc1Key3To9 => (3, 1, 2),
        SevenToNinePattern::Sc2Key3To9 => (3, 2, 1),
        SevenToNinePattern::Sc8Key1To7 => (1, 8, 9),
        SevenToNinePattern::Sc9Key1To7 => (1, 9, 8),
        SevenToNinePattern::Sc9Key2To8 => (2, 9, 1),
    }
}

fn choose_scratch_destination(
    scratch_lane: Lane,
    rest_lane: Lane,
    conversion_type: SevenToNineType,
    now: i64,
    threshold: i64,
    last_note_time: &[i64; 9],
) -> Lane {
    let scratch_elapsed = now.saturating_sub(last_note_time[pms_index(scratch_lane)]);
    let rest_elapsed = now.saturating_sub(last_note_time[pms_index(rest_lane)]);
    match conversion_type {
        SevenToNineType::Fixed => scratch_lane,
        SevenToNineType::NoMashing => {
            if scratch_elapsed > threshold || scratch_elapsed >= rest_elapsed {
                scratch_lane
            } else {
                rest_lane
            }
        }
        SevenToNineType::Alternation => {
            if scratch_elapsed >= rest_elapsed {
                scratch_lane
            } else {
                rest_lane
            }
        }
    }
}

fn pms_index(lane: Lane) -> usize {
    lane.index() - Lane::Key1.index()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_chart::hash::compute_chart_identity;
    use bmz_chart::model::{ChartMetadata, LongNoteStyle, SoundAssetRef};
    use bmz_core::ids::NoteId;
    use bmz_core::time::ChartTick;

    fn chart() -> PlayableChart {
        PlayableChart {
            identity: compute_chart_identity(b"seven-to-nine"),
            metadata: ChartMetadata {
                key_modes: PlayKeyModes::from_import(KeyMode::K7),
                ..Default::default()
            },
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

    fn note(id: u32, lane: Lane, kind: NoteKind, time_us: i64) -> NoteEvent {
        NoteEvent {
            id: NoteId(id),
            lane,
            kind,
            tick: ChartTick(time_us as u64),
            sub_tick: 0,
            time: TimeUs(time_us),
            sound: None,
            layered_sounds: Vec::new(),
            damage: None,
        }
    }

    #[test]
    fn beatoraja_scratch_threshold_uses_whole_milliseconds_and_one_choice_per_timeline() {
        let mut imported = chart();
        imported.lane_notes[Lane::Scratch.index()] = vec![
            note(1, Lane::Scratch, NoteKind::Tap, 1_000_100),
            note(2, Lane::Scratch, NoteKind::Tap, 1_125_900),
            note(3, Lane::Scratch, NoteKind::Invisible, 1_125_900),
        ];
        let mut native = imported.clone();
        // A fractional start margin must not split the 125 ms boundary.
        bmz_chart::start_margin::apply_fixed_start_margin(&mut imported, TimeUs(200));
        let convert_with = |chart: &mut PlayableChart, timing| {
            convert(
                chart,
                SevenToNinePattern::Sc9Key1To7,
                SevenToNineType::NoMashing,
                timing,
                SevenToNineRuleMode::Keys7,
            );
        };
        convert_with(&mut imported, ScratchTiming::Beatoraja(125));
        convert_with(&mut native, ScratchTiming::Native(125));
        assert_eq!(imported.lane_notes[Lane::Key9.index()].len(), 1);
        assert_eq!(imported.lane_notes[Lane::Key8.index()].len(), 2);
        assert_eq!(native.lane_notes[Lane::Key9.index()].len(), 2);
    }

    #[test]
    fn beatoraja_scratch_long_end_reuses_the_head_lane_without_restarting_the_threshold() {
        let mut imported = chart();
        imported.lane_notes[Lane::Scratch.index()] = vec![
            note(1, Lane::Scratch, NoteKind::LongStart, 1_000_000),
            note(2, Lane::Scratch, NoteKind::Invisible, 1_050_000),
            note(3, Lane::Scratch, NoteKind::LongEnd, 1_500_000),
            note(4, Lane::Scratch, NoteKind::Tap, 1_550_000),
        ];
        convert(
            &mut imported,
            SevenToNinePattern::Sc9Key1To7,
            SevenToNineType::NoMashing,
            ScratchTiming::Beatoraja(125),
            SevenToNineRuleMode::Keys7,
        );
        assert_eq!(imported.lane_notes[Lane::Key9.index()].len(), 4);
        assert!(imported.lane_notes[Lane::Key8.index()].is_empty());
    }

    #[test]
    fn maps_all_six_patterns_like_beatoraja() {
        let expected = [
            (Lane::Key2, Lane::Key8, Lane::Key1),
            (Lane::Key3, Lane::Key9, Lane::Key1),
            (Lane::Key3, Lane::Key9, Lane::Key2),
            (Lane::Key1, Lane::Key7, Lane::Key8),
            (Lane::Key1, Lane::Key7, Lane::Key9),
            (Lane::Key2, Lane::Key8, Lane::Key9),
        ];
        for (pattern, (first_key, last_key, scratch)) in
            SevenToNinePattern::VALUES.into_iter().zip(expected)
        {
            let mut chart = chart();
            chart.lane_notes[Lane::Key1.index()].push(note(1, Lane::Key1, NoteKind::Tap, 1_000));
            chart.lane_notes[Lane::Key7.index()].push(note(2, Lane::Key7, NoteKind::Tap, 2_000));
            chart.lane_notes[Lane::Scratch.index()].push(note(
                3,
                Lane::Scratch,
                NoteKind::Tap,
                3_000,
            ));

            assert!(apply_seven_to_nine(&mut chart, pattern, SevenToNineType::Fixed, 125));
            assert!(chart.lane_notes[first_key.index()].iter().any(|note| note.id == NoteId(1)));
            assert!(chart.lane_notes[last_key.index()].iter().any(|note| note.id == NoteId(2)));
            assert!(chart.lane_notes[scratch.index()].iter().any(|note| note.id == NoteId(3)));
            assert_eq!(chart.layout_key_mode().raw(), KeyMode::K9);
        }
    }

    #[test]
    fn alternation_preserves_scratch_long_note_lane() {
        let mut chart = chart();
        chart.lane_notes[Lane::Scratch.index()].extend([
            note(1, Lane::Scratch, NoteKind::LongStart, 1_000),
            note(2, Lane::Scratch, NoteKind::LongEnd, 500_000),
            note(3, Lane::Scratch, NoteKind::Tap, 600_000),
        ]);
        chart.long_notes.push(LongNotePair {
            lane: Lane::Scratch,
            style: LongNoteStyle::ChannelPair,
            mode: None,
            start_note_id: NoteId(1),
            end_note_id: NoteId(2),
            start_tick: ChartTick(1_000),
            start_sub_tick: 0,
            end_tick: ChartTick(500_000),
            end_sub_tick: 0,
            start_time: TimeUs(1_000),
            end_time: TimeUs(500_000),
            sound: None,
        });

        apply_seven_to_nine(
            &mut chart,
            SevenToNinePattern::Sc9Key1To7,
            SevenToNineType::Alternation,
            125,
        );

        let pair = &chart.long_notes[0];
        assert_eq!(pair.lane, Lane::Key9);
        assert!(chart.lane_notes[Lane::Key9.index()].iter().any(|note| note.id == NoteId(2)));
        assert!(chart.lane_notes[Lane::Key8.index()].iter().any(|note| note.id == NoteId(3)));
    }

    #[test]
    fn replay_projection_uses_normal_7k_lanes() {
        let fixed = seven_to_nine_replay_lane_projection(
            SevenToNinePattern::Sc9Key1To7,
            SevenToNineType::Fixed,
        );
        assert_eq!(fixed.record_to_source[Lane::Key1.index()], Some(Lane::Key1));
        assert_eq!(fixed.record_to_source[Lane::Key7.index()], Some(Lane::Key7));
        assert_eq!(fixed.record_to_source[Lane::Key9.index()], Some(Lane::Scratch));
        assert_eq!(fixed.record_to_source[Lane::Key8.index()], None);
        assert_eq!(fixed.playback_to_chart[Lane::Scratch.index()], Lane::Key9);

        let alternating = seven_to_nine_replay_lane_projection(
            SevenToNinePattern::Sc9Key1To7,
            SevenToNineType::Alternation,
        );
        assert_eq!(alternating.record_to_source[Lane::Key8.index()], Some(Lane::Scratch));
        assert!(alternating.playback_scratch_lane_mask[Lane::Key8.index()]);
        assert!(alternating.playback_scratch_lane_mask[Lane::Key9.index()]);
    }
}
