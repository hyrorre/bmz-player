//! Practice-mode chart transforms (section masking).

use bmz_core::time::TimeUs;

use crate::model::{NoteKind, PlayableChart};

/// Margin after the practice section end when computing chart `end_time` (µs).
pub const PRACTICE_END_MARGIN_US: i64 = 500_000;

/// Hides judgeable notes outside `[start_us, end_us)` by converting them to
/// [`NoteKind::Invisible`], then recomputes `total_notes` and `end_time`.
///
/// Long-note pairs are removed as a unit when either endpoint lies outside the
/// section (beatoraja `PracticeModifier` behaviour).
pub fn apply_practice_section(chart: &mut PlayableChart, start_us: TimeUs, end_us: TimeUs) {
    let start = start_us.0;
    let end = end_us.0.max(start);
    let notes_before = chart.total_notes;

    let range = start..end;
    let mut hidden_ids = std::collections::HashSet::new();
    // A zone is one judgement. A partial zone must not turn its inner
    // scratch notes (including both ends of a touching LN) into scored notes.
    chart.metadata.free_zones.retain(|zone| {
        if range.contains(&zone.start_time.0) && range.contains(&zone.end_time.0) {
            return true;
        }
        hidden_ids.insert(zone.note_id);
        hidden_ids.extend(&zone.inner_notes);
        false
    });
    for pair in &chart.long_notes {
        if !range.contains(&pair.start_time.0) || !range.contains(&pair.end_time.0) {
            hidden_ids.insert(pair.start_note_id);
            hidden_ids.insert(pair.end_note_id);
        }
    }

    for lane_notes in &mut chart.lane_notes {
        for note in lane_notes.iter_mut() {
            if hidden_ids.contains(&note.id) {
                note.kind = NoteKind::Invisible;
                continue;
            }
            if !is_judgeable_kind(note.kind) {
                continue;
            }
            if note.time.0 < start || note.time.0 >= end {
                note.kind = NoteKind::Invisible;
            }
        }
    }

    chart.long_notes.retain(|pair| {
        !hidden_ids.contains(&pair.start_note_id) && !hidden_ids.contains(&pair.end_note_id)
    });

    let mut inner = std::collections::HashSet::new();
    for zone in &mut chart.metadata.free_zones {
        zone.inner_notes.retain(|id| !hidden_ids.contains(id));
        inner.extend(zone.inner_notes.iter().copied());
    }
    chart.total_notes = chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|note| note.kind.is_scored_head() && !inner.contains(&note.id))
        .count() as u32;
    if let Some(total) = chart.metadata.total
        && notes_before > 0
    {
        chart.metadata.total = Some(total * f64::from(chart.total_notes) / f64::from(notes_before));
    }

    let lane_end = chart
        .lane_notes
        .iter()
        .flat_map(|notes| notes.iter().filter(|n| is_judgeable_kind(n.kind)).map(|n| n.time.0))
        .max()
        .unwrap_or(start);
    let bgm_end = chart.bgm_events.iter().map(|event| event.time.0).max().unwrap_or(0);
    chart.end_time = TimeUs(lane_end.max(bgm_end).max(end) + PRACTICE_END_MARGIN_US);
}

fn is_judgeable_kind(kind: NoteKind) -> bool {
    kind.is_scored_head() || matches!(kind, NoteKind::LongEnd | NoteKind::Mine)
}

#[cfg(test)]
mod tests {
    use bmz_core::chart::ChartIdentity;
    use bmz_core::ids::NoteId;
    use bmz_core::lane::Lane;
    use bmz_core::time::{ChartTick, TimeUs};

    use super::*;
    use crate::model::{ChartMetadata, NoteEvent, NoteKind, PlayableChart};

    fn tap(id: u32, time_ms: i64) -> NoteEvent {
        NoteEvent {
            id: NoteId(id),
            lane: Lane::Key1,
            kind: NoteKind::Tap,
            tick: ChartTick(0),
            sub_tick: 0,
            time: TimeUs(time_ms * 1000),
            sound: None,
            layered_sounds: Vec::new(),
            damage: None,
        }
    }

    #[test]
    fn practice_keeps_only_whole_free_zones_and_counts_each_once() {
        let chart = crate::import::import_chart_bytes_with_random_source(
            std::path::Path::new("section.bms"),
            b"#BPM 120\n#LNMODE 2\n#WAV01 k.wav\n#001SF:01\n#00116:0101000000000000\n\
              #00156:00010001\n#00211:01\n#003SF:01\n",
            crate::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        assert_eq!(chart.metadata.free_zones.len(), 2);
        assert_eq!(chart.metadata.free_zones[0].inner_notes.len(), 4);
        assert_eq!(chart.total_notes, 3);
        let section = |start_ms: i64, end_ms: i64| {
            let mut cut = chart.clone();
            apply_practice_section(&mut cut, TimeUs(start_ms * 1000), TimeUs(end_ms * 1000));
            cut
        };
        // Two inner taps and a touching CN together represent just one zone.
        let kept = section(2000, 4000);
        assert_eq!(kept.total_notes, 1);
        assert_eq!(kept.metadata.free_zones.len(), 1);
        assert_eq!(kept.long_notes.len(), 1);

        // The zone survives, but the CN tail is past the cut.
        let short = section(2000, 3000);
        assert_eq!(short.total_notes, 1);
        assert!(short.long_notes.is_empty());
        assert_eq!(short.metadata.free_zones[0].inner_notes.len(), 2);

        // Neither boundary may promote a partial zone's contents to real notes.
        for (start, end, total) in [(2250, 4500, 1), (0, 2500, 0)] {
            let cut = section(start, end);
            assert_eq!(cut.total_notes, total);
            assert!(cut.metadata.free_zones.is_empty());
            assert!(cut.long_notes.is_empty());
            assert!(
                cut.notes_for_lane(Lane::Scratch).iter().all(|n| n.kind == NoteKind::Invisible)
            );
        }
    }

    #[test]
    fn apply_practice_section_masks_out_of_range_notes() {
        let mut chart = PlayableChart {
            identity: ChartIdentity { file_md5: [0; 16], file_sha256: [0; 32] },
            metadata: ChartMetadata { total: Some(300.0), ..Default::default() },
            lane_notes: {
                let mut lanes = std::array::from_fn(|_| Vec::new());
                lanes[Lane::Key1.index()] = vec![tap(1, 500), tap(2, 1500), tap(3, 2500)];
                lanes
            },
            long_notes: Vec::new(),
            bgm_events: Vec::new(),
            bga_events: Vec::new(),
            timing_events: Vec::new(),
            scroll_events: Vec::new(),
            speed_events: Vec::new(),
            judge_rank_events: Vec::new(),
            bgm_volume_events: Vec::new(),
            key_volume_events: Vec::new(),
            text_events: vec![
                crate::model::ChartTextEvent {
                    tick: ChartTick(0),
                    time: TimeUs(500_000),
                    text: "Before".into(),
                },
                crate::model::ChartTextEvent {
                    tick: ChartTick(0),
                    time: TimeUs(1_500_000),
                    text: "Inside".into(),
                },
            ],
            bga_opacity_events: Vec::new(),
            bga_argb_events: Vec::new(),
            swbga_definitions: Vec::new(),
            bga_keybound_events: Vec::new(),
            bga_asset_by_bmp_key: Default::default(),
            bar_lines: Vec::new(),
            sounds: Vec::new(),
            bga_assets: Vec::new(),
            total_notes: 3,
            end_time: TimeUs(3_000_000),
        };

        apply_practice_section(&mut chart, TimeUs(1_000_000), TimeUs(2_000_000));

        assert_eq!(chart.total_notes, 1);
        assert!(matches!(chart.lane_notes[Lane::Key1.index()][0].kind, NoteKind::Invisible));
        assert!(matches!(chart.lane_notes[Lane::Key1.index()][1].kind, NoteKind::Tap));
        assert!(matches!(chart.lane_notes[Lane::Key1.index()][2].kind, NoteKind::Invisible));
        assert_eq!(chart.metadata.total, Some(100.0));
        // `#TEXT` events stay so a section start shows the latest earlier text.
        assert_eq!(
            crate::text::chart_text_at_time(&chart.text_events, TimeUs(1_000_000)),
            "Before"
        );
        assert_eq!(
            crate::text::chart_text_at_time(&chart.text_events, TimeUs(1_500_000)),
            "Inside"
        );
    }
}
