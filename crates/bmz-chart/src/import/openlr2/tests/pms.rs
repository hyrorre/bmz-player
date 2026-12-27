use super::*;

const HEADER: &str = "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n";

fn pms(body: &str) -> PlayableChart {
    load_at("nine.pms", &format!("{HEADER}{body}"))
}

fn heads(chart: &PlayableChart) -> Vec<(TimeUs, Lane)> {
    let mut result: Vec<_> = chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|note| matches!(note.kind, NoteKind::Tap | NoteKind::LongStart))
        .map(|note| (note.time, note.lane))
        .collect();
    result.sort_by_key(|&(time, lane)| (time, lane.index()));
    result
}

#[test]
fn standard_bme_and_mixed_pms_convert_each_data_line() {
    for channels in [
        [11, 12, 13, 14, 15, 22, 23, 24, 25],
        [11, 12, 13, 14, 15, 18, 19, 16, 17],
        [11, 12, 13, 14, 15, 22, 19, 24, 17],
    ] {
        let chart = pms(&channels.iter().map(|c| format!("#001{c}:01\n")).collect::<String>());
        assert_eq!(chart.metadata.source_format, ChartSourceFormat::Pms);
        assert_eq!(chart.source_key_mode().raw(), KeyMode::K9);
        assert_eq!(chart.total_notes, 9);
        assert_eq!(
            heads(&chart),
            (1..=9)
                .map(|k| (TimeUs(2_000_000), Lane::from_pms_key(k).unwrap()))
                .collect::<Vec<_>>()
        );
    }
    let mixed = pms("#00122:01\n#00218:01\n#00324:01\n#00417:01\n");
    assert_eq!(mixed.bar_lines.last().unwrap().time, TimeUs(8_000_000));
    assert_eq!(
        heads(&mixed).iter().map(|h| h.1).collect::<Vec<_>>(),
        [Lane::Key6, Lane::Key6, Lane::Key8, Lane::Key9]
    );
}

#[test]
fn pms_out_of_range_channels_cannot_fold_onto_keys_eight_and_nine() {
    // Extra 2P objects have no playable key on a PMS layout.
    let chart = pms("#00121:01\n#00126:01\n#00124:02\n#00125:02\n");
    assert_eq!(chart.total_notes, 2);
    assert_eq!(heads(&chart), [(TimeUs(2_000_000), Lane::Key8), (TimeUs(2_000_000), Lane::Key9)]);
}

#[test]
fn pms_pairs_across_channel_formats_and_preserves_mines_and_hidden_keysounds() {
    let chart = pms(concat!(
        "#LNOBJ ZZ\n#00124:01\n#00216:ZZ\n#00157:01\n#00265:01\n",
        "#003E4:05\n#004D7:0A\n#00544:01\n#00637:02\n",
        "#00716:01\n#00724:01\n#00825:01\n#00857:0101\n"
    ));
    assert_eq!(chart.total_notes, 5);
    assert_eq!(chart.long_notes.len(), 2);
    for lane in [Lane::Key8, Lane::Key9] {
        let notes = chart.notes_for_lane(lane);
        assert_eq!(notes[0].kind, NoteKind::LongStart);
        assert_eq!(notes[1].kind, NoteKind::LongEnd);
        assert_eq!(notes[1].time, TimeUs(4_000_000));
        assert_eq!(notes[2].kind, NoteKind::Mine);
        assert_eq!(notes[2].damage, Some(if lane == Lane::Key8 { 5.0 } else { 10.0 }));
        assert_eq!(notes[3].kind, NoteKind::Invisible);
        let id = notes[3].sound.unwrap();
        assert_eq!(chart.sounds[id.0 as usize].id, id);
        assert!(chart.sounds[id.0 as usize].path.ends_with(if lane == Lane::Key8 {
            "a.wav"
        } else {
            "b.wav"
        }));
    }
    assert_eq!(chart.notes_for_lane(Lane::Key8)[4].kind, NoteKind::Tap);
    // The channel closes the coincident regular note at its own start.
    // LR2 plays both the zero-length pair and the remaining object as taps.
    let last = &chart.notes_for_lane(Lane::Key9)[4..];
    assert_eq!(
        last.iter().map(|n| (n.kind, n.time)).collect::<Vec<_>>(),
        [(NoteKind::Tap, TimeUs(16_000_000)), (NoteKind::Tap, TimeUs(17_000_000))]
    );
}

#[test]
fn dsc_simultaneous_typed_and_untyped_pairs_do_not_exchange_their_kind() {
    use crate::model::LongNoteMode;
    for (line, expected) in [("", None), ("#LNMODE 3\n", Some(LongNoteMode::Hcn))] {
        let chart = load(&format!("{HEADER}#FP/DSC\n{line}#CNOBJ ZZ\n#00151:0101\n#00112:01ZZ\n"));
        assert_eq!(
            chart.long_notes.iter().map(|p| (p.lane, p.mode)).collect::<Vec<_>>(),
            [(Lane::Key2, expected), (Lane::Key3, Some(LongNoteMode::Cn))]
        );
        assert_eq!(chart.total_notes, 2);
    }
}

#[test]
fn pms_clock_keeps_bgm_bga_stops_and_submillisecond_note_times_together() {
    let chart = pms(concat!(
        "#BMP01 image.bmp\n#BPM01 180\n#STOP01 96\n#00011:01\n",
        "#00102:0.5\n#00108:01\n#00109:01\n",
        "#00125:000100\n#00101:000100\n#00104:000100\n"
    ));
    let note = &chart.notes_for_lane(Lane::Key9)[0];
    assert_eq!(chart.bgm_events[0].time, note.time);
    assert!(chart.bga_events.iter().any(|e| e.time == note.time));
    let ms = chart.metadata.legacy_note_ms.as_ref().unwrap()[&note.id];
    assert_eq!(note.time, TimeUs((ms * 1000.0).floor() as i64));
    assert!(ms.fract() != 0.0);
    assert_eq!(chart.notes_for_lane(Lane::Key1)[0].time, TimeUs(2_000_000));
    let beat = load_at(
        "beat.bms",
        &format!(
            "{HEADER}#BMP01 image.bmp\n#BPM01 180\n#STOP01 96\n#00011:01\n#00102:0.5\n#00108:01\n#00109:01\n#00112:000100\n#00101:000100\n#00104:000100\n"
        ),
    );
    assert_eq!(beat.notes_for_lane(Lane::Key2)[0].time, note.time);
}

#[test]
fn dsc_scan_keeps_nine_keys_when_the_played_branch_omits_the_marker() {
    let text = format!(
        "{HEADER}#RANDOM 2\n#IF 1\n#FP/DSC\n#ENDIF\n#ENDRANDOM\n#00116:01\n#00211:01\n#00319:01\n#00436:02\n"
    );
    let path = Path::new("branch.bms");
    for (seed, lanes) in
        [(1, [Lane::Key9, Lane::Key1, Lane::Key7]), (2, [Lane::Key1, Lane::Key2, Lane::Key8])]
    {
        let source = BmsRandomSource::Lr2Seed(seed);
        let mut chart = import_chart_bytes_with_assets(
            path,
            text.as_bytes(),
            source.clone(),
            AssetLookup::Declared,
        )
        .unwrap()
        .chart;
        assert!(chart.metadata.lr2_dsc);
        apply_from_bytes(&mut chart, path, text.as_bytes(), &source, None).unwrap();
        assert_eq!(chart.source_key_mode().raw(), KeyMode::K9);
        assert_eq!(heads(&chart).iter().map(|h| h.1).collect::<Vec<_>>(), lanes);
        assert_eq!(chart.notes_for_lane(lanes[0])[1].kind, NoteKind::Invisible);
        assert_eq!(chart.total_notes, 3);
    }
}

#[test]
fn dsc_scan_and_loader_have_distinct_first_row_rules() {
    assert_eq!(lr2_scan_key_mode(b"#IF 2\n#FP/DSC\n#ENDIF\n#00129:01"), KeyMode::K14);
    assert_eq!(lr2_scan_key_mode(b"#IF 1\n#FP/DSC\n#ENDIF\n#00129:01"), KeyMode::K9);
    assert_eq!(lr2_scan_key_mode(b" #FP/DSC\n#fp/dsc\n#00112:01"), KeyMode::K5);
    let chart =
        load(&format!("{HEADER}#FP/DSC\n#00117:01\n#00217:01\n#00322:01\n#00436:01\n#00546:02\n"));
    assert_eq!(heads(&chart), [(TimeUs(4_000_000), Lane::Key9), (TimeUs(6_000_000), Lane::Key6)]);
    assert_eq!(chart.notes_for_lane(Lane::Key1)[0].kind, NoteKind::Invisible);
    assert_eq!(chart.notes_for_lane(Lane::Key9)[1].kind, NoteKind::Invisible);
    assert!(chart.metadata.free_zones.is_empty());
}
