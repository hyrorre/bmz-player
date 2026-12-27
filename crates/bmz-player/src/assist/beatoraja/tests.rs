use super::*;
use bmz_core::lane::KeyMode;
use serde_json::{Value, json};

fn fixture(bms: &str) -> PlayableChart {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("chart.bms");
    std::fs::write(&path, bms).unwrap();
    bmz_chart::import::import_chart(&path, None, false).unwrap().chart
}

// Additional cases checked with 0.9.0 BMSModelUtils.setStartNoteTime
// followed by ChartScoringPlan, with seed 123456789.
fn modified(bms: &str, settings: RecordedChartModifiers) -> PlayableChart {
    let chart = fixture(&format!("#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n{bms}"));
    apply(chart, settings)
}

fn bmson(mode: &str, channels: Value, mut source: Value) -> PlayableChart {
    source["version"] = json!("1.0.0");
    source["info"] = json!({
        "title": "t", "artist": "a", "genre": "g", "level": 1, "mode_hint": mode,
        "init_bpm": 120, "resolution": 240, "total": 150,
    });
    source["sound_channels"] = channels;
    bmz_chart::import::import_chart_bytes_with_random_source(
        std::path::Path::new("chart.bmson"),
        source.to_string().as_bytes(),
        bmz_chart::import::BmsRandomSource::Seed(None),
        false,
    )
    .unwrap()
    .chart
}

fn apply(mut chart: PlayableChart, mut settings: RecordedChartModifiers) -> PlayableChart {
    bmz_chart::start_margin::apply_start_note_margin(&mut chart);
    settings.seed = 123456789;
    settings.validate_chart(&chart).unwrap();
    settings.apply(&mut chart, AssistOptionConfig::default());
    chart
}

#[test]
fn total_uses_the_source_scoring_count_and_recovery_uses_the_modified_count() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};
    use bmz_core::clear::GaugeType;
    use bmz_gameplay::gauge::{GaugeState, gauge_total_for_play};
    use bmz_gameplay::score::scored_note_count;
    use std::sync::Arc;

    let add_cn =
        RecordedChartModifiers { longnote_mode: 3, longnote_rate: 1.0, ..Default::default() };
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = RuleMode::Beatoraja;
    profile.play.additional_rules = vec![RuleMode::Lr2Oraja];
    let check = |chart: &PlayableChart, expected_notes, expected_total: f64| {
        let options = PlaySessionOptions {
            gauge_override: Some(GaugeType::Normal),
            compare_rules: true,
            ..Default::default()
        };
        let session = build_game_session(Arc::new(chart.clone()), &profile, options);
        assert_eq!(session.scored_total_notes, expected_notes);
        assert_eq!(
            gauge_total_for_play(&chart.metadata, expected_notes, RuleMode::Beatoraja),
            expected_total
        );
        let expected = GaugeState::new(GaugeType::Normal, expected_total, expected_notes);
        assert_eq!(session.gauge.current().definition.values, expected.current().definition.values);
        let other = &session.comparisons[0].session;
        assert_eq!(other.rule_mode, RuleMode::Lr2Oraja);
        let total = gauge_total_for_play(&chart.metadata, expected_notes, other.rule_mode);
        assert_eq!(
            other.gauge.current().definition.values[0],
            total as f32 / expected_notes as f32
        );
    };
    // 400 alternating taps, with a final BGM row for the last CN end.
    let source =
        format!("#00111:{}\n#00119:{}\n#00201:01\n", "0100".repeat(200), "0001".repeat(200));
    let default = 7.605 * 400.0 / 10.5;
    for (header, expected) in
        [("", default), ("#TOTAL 0", default), ("#TOTAL 300", 300.0), ("#TOTAL 350", 350.0)]
    {
        let chart = modified(&format!("{header}\n{source}"), add_cn);
        check(&chart, 800, expected);
        if header.is_empty() {
            assert_eq!(chart.metadata.total, None);
            assert_eq!(gauge_total_for_play(&chart.metadata, 800, RuleMode::Lr2Oraja), 320.0);
            assert_eq!(
                gauge_total_for_play(&chart.metadata, 800, RuleMode::Dx),
                7.605 * 800.0 / 14.5
            );
        }
    }

    // BMSON TOTAL is a percentage of the default for the original 400 CN endpoints.
    let notes =
        (0..200).map(|i| json!({"x":1,"y":960+i*24,"l":12,"t":2,"c":false})).collect::<Vec<_>>();
    let chart = bmson("beat-7k", json!([{"name":"a.wav","notes":notes}]), json!({}));
    assert_eq!(scored_note_count(&chart), 400);
    let remove =
        RecordedChartModifiers { longnote_mode: 1, longnote_rate: 1.0, ..Default::default() };
    let chart = apply(chart, remove);
    check(&chart, 200, default * 1.5);
    assert_eq!(chart.metadata.bmson_total_percent, Some(150.0));
    assert_eq!(gauge_total_for_play(&chart.metadata, 200, RuleMode::Lr2Oraja), 288.0);
    assert_eq!(gauge_total_for_play(&chart.metadata, 200, RuleMode::Dx), 390.0);
    let notes = (0..400).map(|i| json!({"x":0,"y":960+i*24,"l":0,"c":false})).collect::<Vec<_>>();
    let chart = bmson(
        "beat-7k",
        json!([
            {"name":"a.wav","notes":notes},
            {"name":"b.wav","notes":[{"x":2,"y":720,"l":0,"c":false}]}
        ]),
        json!({}),
    );
    let extra = RecordedChartModifiers { extranote_depth: 1, ..Default::default() };
    check(&apply(chart, extra), 401, 260.0 * 1.5);
}

#[test]
fn bmson_ln_removal_resets_only_the_converted_heads_sound_slice() {
    let remove =
        RecordedChartModifiers { longnote_mode: 1, longnote_rate: 1.0, ..Default::default() };
    for has_whole_sound in [true, false] {
        let mut notes = vec![
            json!({"x":0,"y":0,"l":0,"c":false}),
            json!({"x":1,"y":240,"l":240,"c":true}),
            json!({"x":0,"y":240,"l":0,"c":true}),
            json!({"x":2,"y":720,"l":120,"c":true,"t":4}),
        ];
        if has_whole_sound {
            notes.push(json!({"x":3,"y":960,"l":0,"c":false}));
        }
        let chart = bmson(
            "beat-7k",
            json!([
                {"name":"voice.wav","notes":notes},
                {"name":"voice.wav","notes":[{"x":4,"y":960,"l":0,"c":false}]},
                {"name":"up.wav","notes":[{"x":1,"y":480,"l":0,"c":false,"up":true}]}
            ]),
            json!({}),
        );
        let lane_sound =
            |chart: &PlayableChart, lane: Lane| chart.lane_notes[lane.index()][0].sound.unwrap();
        let original = lane_sound(&chart, Lane::Key1);
        let isolated = lane_sound(&chart, Lane::Key2);
        assert!(chart.metadata.isolated_sound_sources.contains_key(&isolated.0));
        let slice = chart.sounds[original.0 as usize].slice.unwrap();
        assert_eq!(slice.start_us, 500_000);
        assert!(chart.bgm_events.iter().any(|event| event.sound == original));
        let count = chart.sounds.len();
        let chart = apply(chart, remove);
        let whole = lane_sound(&chart, Lane::Key1);
        assert_eq!(chart.lane_notes[Lane::Key1.index()].len(), 1);
        assert_eq!(chart.lane_notes[Lane::Key1.index()][0].kind, NoteKind::Tap);
        assert_eq!(whole, lane_sound(&chart, Lane::Key2));
        assert_ne!(whole, lane_sound(&chart, Lane::Key4));
        assert_eq!(chart.sounds.len(), count + usize::from(!has_whole_sound));
        if has_whole_sound {
            assert_eq!(whole, lane_sound(&chart, Lane::Key3));
        }
        assert!(same_wav(&chart.metadata, whole, original));
        let sound = &chart.sounds[whole.0 as usize];
        assert_eq!(sound.path, chart.sounds[original.0 as usize].path);
        assert!(sound.slice.is_none_or(|s| s.start_us == 0 && s.duration_us.is_none()));
        assert!(chart.bgm_events.iter().any(|event| event.sound == original));
        assert_eq!(chart.sounds[original.0 as usize].slice, Some(slice));
    }
}

#[test]
fn ln_removal_draws_for_both_ends_and_preserves_the_end_time_for_blank_mines() {
    let chart = modified(
        "#00151:01010101\n#00119:01\n",
        RecordedChartModifiers {
            longnote_mode: 1,
            longnote_rate: 0.5,
            mine_mode: 4,
            ..Default::default()
        },
    );
    assert_eq!(chart.long_notes.len(), 1);
    assert_eq!(
        chart.lane_notes[Lane::Key1.index()].iter().map(|n| (n.time.0, n.kind)).collect::<Vec<_>>(),
        [
            (0, NoteKind::Mine),
            (2_000_000, NoteKind::LongStart),
            (2_500_000, NoteKind::LongEnd),
            (3_000_000, NoteKind::Tap),
            (3_500_000, NoteKind::Mine),
        ]
    );
}

#[test]
fn near_mines_follow_the_model_lane_order_across_a_held_dp_scratch() {
    let chart = modified(
        "#00156:01000001\n#00129:01\n#00101:00010000\n",
        RecordedChartModifiers { mine_mode: 3, ..Default::default() },
    );
    assert_eq!(chart.layout_key_mode().raw(), KeyMode::K14);
    let mines_at = |t| {
        chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|n| n.kind == NoteKind::Mine && n.time.0 == t)
            .map(|n| n.lane)
            .collect::<Vec<_>>()
    };
    assert_eq!(mines_at(2_000_000), [Lane::Key7, Lane::Key8, Lane::Key13, Lane::Scratch2]);
    assert_eq!(mines_at(2_500_000), [Lane::Key7, Lane::Key8]);
    assert_eq!(mines_at(3_500_000), [Lane::Key7, Lane::Key8]);
    assert_eq!(chart.bgm_events.len(), 1);
}

#[test]
fn extra_note_obeys_the_scratch_flag_at_full_depth() {
    for scratch in [true, false] {
        let chart = modified(
            "#00111:01\n#00112:01\n#00113:01\n#00114:01\n#00115:01\n#00118:01\n#00119:01\n#00101:02\n",
            RecordedChartModifiers {
                extranote_depth: 100,
                extranote_scratch: scratch,
                ..Default::default()
            },
        );
        assert_eq!(chart.bgm_events.is_empty(), scratch);
        assert_eq!(chart.lane_notes[Lane::Scratch.index()].len(), usize::from(scratch));
        assert_eq!(chart.total_notes, if scratch { 8 } else { 7 });
    }
}

#[test]
fn constant_keeps_the_removed_stop_as_an_hcn_end_and_preserves_note_times() {
    let chart = modified(
        "#STOP01 96\n#00109:0001\n#00111:01\n#00219:01\n",
        RecordedChartModifiers {
            scroll_mode: 1,
            longnote_mode: 4,
            longnote_rate: 1.0,
            ..Default::default()
        },
    );
    assert!(chart.timing_events.is_empty());
    let pair = &chart.long_notes[0];
    assert_eq!(pair.mode, Some(LongNoteMode::Hcn));
    assert_eq!((pair.start_time.0, pair.end_time.0), (2_000_000, 3_000_000));
    assert_eq!(chart.lane_notes[Lane::Key7.index()][0].time.0, 5_000_000);
}

#[test]
fn constant_reads_the_first_timeline_bpm_after_inserting_the_margin() {
    let settings = RecordedChartModifiers { scroll_mode: 1, ..Default::default() };
    let chart = modified("#00003:F0\n#00111:01\n#00219:01\n", settings);
    assert_eq!(chart.metadata.initial_bpm, 240.0);
    assert_eq!(chart.lane_notes[Lane::Key1.index()][0].time.0, 1_000_000);
    let chart = modified("#00003:F0\n#00011:00010000\n#00119:01\n", settings);
    assert_eq!(chart.metadata.initial_bpm, 120.0);
    assert_eq!(chart.lane_notes[Lane::Key7.index()][0].time.0, 1_750_000);
}

#[test]
fn bga_and_invisible_events_create_a_timeline_but_do_not_block_a_new_ln_end() {
    for row in ["#BMP01 a.png\n#00104:0001", "#00131:0001"] {
        let chart = modified(
            &format!("#00111:01\n{row}\n#00219:01\n"),
            RecordedChartModifiers { longnote_mode: 3, longnote_rate: 1.0, ..Default::default() },
        );
        let pair = &chart.long_notes[0];
        assert_eq!(pair.mode, Some(LongNoteMode::Cn));
        assert_eq!((pair.start_time.0, pair.end_time.0), (2_000_000, 3_000_000), "{row}");
    }
}

#[test]
fn bms_poor_animation_and_layer2_do_not_create_modifier_rows() {
    let settings = RecordedChartModifiers {
        longnote_mode: 3,
        longnote_rate: 1.0,
        mine_mode: 2,
        ..Default::default()
    };
    let chart = |row| {
        modified(
            &format!("#BMP01 a.png\n#BMP02 b.png\n#00111:01\n{row}\n#00219:01\n#00312:01\n"),
            settings,
        )
    };
    let mines = |chart: &PlayableChart| {
        chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|note| note.kind == NoteKind::Mine)
            .map(|note| (note.lane, note.time))
            .collect::<Vec<_>>()
    };
    let expected = mines(&chart(""));
    for row in ["#00106:0102", "#0010A:0002", "#00106:0102\n#0010A:0002"] {
        let result = chart(row);
        let pair = &result.long_notes[0];
        assert_eq!((pair.start_time.0, pair.end_time.0), (2_000_000, 4_000_000));
        assert_eq!(mines(&result), expected);
        assert!(result.bga_events.iter().any(|e| e.time.0 == 3_000_000));
    }
    for row in ["#00104:0002", "#00107:0002", "#00106:0102\n#00104:0002"] {
        assert_eq!(chart(row).long_notes[0].end_time.0, 3_000_000);
    }
}

#[test]
fn constant_bmson_without_bars_keeps_notes_on_replay_and_second_lines() {
    use crate::config::profile_config::ProfileConfig;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};
    use crate::screens::play_snapshot::build_render_snapshot;
    use bmz_gameplay::replay::{ReplayPlayer, ReplayPress};
    use std::sync::Arc;

    // The first note is at 10 ms. The 990 ms margin adds 1900 whole ticks
    // before CONSTANT recomputes all positions from their absolute times.
    let source = json!({
        "version": "1.0.0",
        "info": {"title":"t","artist":"a","genre":"g","level":1,"mode_hint":"beat-7k",
                 "init_bpm":120,"resolution":1000,"total":150},
        "sound_channels": [{"name":"a.wav","notes":[{"x":1,"y":20,"l":0,"c":false}]}],
        "lines": []
    });
    let original = bmz_chart::import::import_chart_bytes_with_random_source(
        std::path::Path::new("chart.bmson"),
        source.to_string().as_bytes(),
        bmz_chart::import::BmsRandomSource::Seed(None),
        false,
    )
    .unwrap()
    .chart;
    assert!(original.bar_lines.is_empty());
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let hit = TimeUs(1_000_000);
    for scroll_mode in [0, 1] {
        let chart =
            apply(original.clone(), RecordedChartModifiers { scroll_mode, ..Default::default() });
        assert_eq!(chart.metadata.start_note_margin, TimeUs(990_000));
        let mut session =
            build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
        session.hispeed = 4.0;
        session.show_replay_inputs = true;
        session.replay_player = Some(ReplayPlayer {
            display_presses: Some(Arc::from([ReplayPress {
                lane: Lane::Key2,
                time: hit,
                judgement: None,
            }])),
            ..Default::default()
        });
        for now in [TimeUs(900_000), hit] {
            let frame = build_render_snapshot(&session, now, &[], None);
            let note = frame.visible_notes[Lane::Key1.index()][0].y;
            let press = frame.visible_notes[Lane::Key2.index()][0].y;
            let second = frame.time_lines.iter().find(|line| line.time == hit).unwrap().y;
            assert!((note - press).abs() < 1e-6, "{scroll_mode} {now:?} {note} {press}");
            assert!((note - second).abs() < 1e-6, "{scroll_mode} {now:?} {note} {second}");
        }
    }
}

#[test]
fn bmson_modifiers_use_only_explicit_lines_and_always_visit_the_origin() {
    let channels = json!([{"name":"a.wav","notes":[
        {"x":1,"y":960,"l":0,"c":false},{"x":2,"y":2400,"l":0,"c":false}
    ]}]);
    let settings = RecordedChartModifiers {
        longnote_mode: 3,
        longnote_rate: 1.0,
        mine_mode: 2,
        scroll_mode: 2,
        scroll_section: 1,
        scroll_rate: 0.5,
        ..Default::default()
    };
    for (extra, suppress_bars) in [(json!({}), false), (json!({"lines":[]}), true)] {
        let source = bmson("beat-7k", channels.clone(), extra);
        assert_eq!(source.bar_lines.is_empty(), suppress_bars);
        let chart = apply(source, settings);
        let pair = &chart.long_notes[0];
        assert_eq!((pair.start_time.0, pair.end_time.0), (2_000_000, 5_000_000));
        assert!(chart.scroll_events.is_empty());
        let at_zero = chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|note| note.kind == NoteKind::Mine && note.time.0 == 0)
            .map(|note| note.lane)
            .collect::<Vec<_>>();
        assert_eq!(at_zero, [Lane::Key1, Lane::Key7]);
    }
    // The generated origin and tail bars do not count towards SCROLL.
    let chart = apply(bmson("beat-7k", channels.clone(), json!({"lines":[{"y":1440}]})), settings);
    assert_eq!(chart.long_notes[0].end_time.0, 3_000_000);
    assert_eq!(chart.scroll_events.iter().map(|e| e.time.0).collect::<Vec<_>>(), [3_000_000]);
    // BMSON poor_events do create an individual row, unlike BMS #06 frames.
    let poor = json!({"bga": {
        "bga_header":[{"id":1,"name":"p.png"}], "bga_events":[], "layer_events":[],
        "poor_events":[{"y":1440,"id":1}]
    }});
    let chart = apply(bmson("beat-7k", channels, poor), settings);
    assert_eq!(chart.long_notes[0].end_time.0, 3_000_000);
    assert!(chart.scroll_events.is_empty());
}

#[test]
fn bmson_native_assists_keep_display_bars_and_leave_total_unmodified() {
    let channels = json!([{"name":"a.wav","notes":[
        {"x":1,"y":960,"l":0,"c":false},{"x":2,"y":2400,"l":0,"c":false}
    ]}]);
    let mut native = bmson("beat-7k", channels, json!({}));
    let mut recorded = native.clone();
    apply_chart_assists(
        &mut native,
        AssistOptionConfig {
            long_note_mode: AssistLongNoteMode::AddCn,
            long_note_rate: 1.0,
            ..Default::default()
        },
        123456789,
    );
    assert_eq!(native.long_notes[0].end_time.0, 4_000_000);
    assert_eq!(native.metadata.bmson_total_percent, Some(150.0));
    assert_eq!(native.metadata.beatoraja_modifier_total, None);

    let add_cn =
        RecordedChartModifiers { longnote_mode: 3, longnote_rate: 1.0, ..Default::default() };
    add_cn.apply(&mut recorded, AssistOptionConfig::default());
    assert_eq!(recorded.long_notes[0].end_time.0, 5_000_000);
    assert_eq!(recorded.metadata.bmson_total_percent, Some(150.0));
    assert_eq!(recorded.metadata.beatoraja_modifier_total, Some(390.0));
}

#[test]
fn bmson_random_scroll_keeps_the_initial_rate_until_the_first_explicit_line() {
    let channels = json!([{"name":"a.wav","notes":[{"x":1,"y":960,"l":0,"c":false}]}]);
    let events = |mut source: Value, scroll_section| {
        source["scroll_events"] = json!([{"y":0,"rate":2}]);
        let chart = apply(
            bmson("beat-7k", channels.clone(), source),
            RecordedChartModifiers {
                scroll_mode: 2,
                scroll_section,
                scroll_rate: 0.5,
                ..Default::default()
            },
        );
        chart.scroll_events.iter().map(|e| (e.time.0, e.factor)).collect::<Vec<_>>()
    };
    assert_eq!(events(json!({}), 1), [(0, 2.0)]);
    assert_eq!(events(json!({"lines":[]}), 1), [(0, 2.0)]);
    assert_eq!(
        events(json!({"lines":[{"y":1440}]}), 1),
        [(0, 2.0), (3_000_000, 1.6039125306847177)]
    );
    assert_eq!(
        events(json!({"lines":[{"y":0},{"y":1440}]}), 1),
        [(0, 1.6039125306847177), (3_000_000, 1.2615020068186995)]
    );
    assert_eq!(
        events(json!({"lines":[{"y":0},{"y":1440},{"y":1920},{"y":2400}]}), 2),
        [(0, 2.0), (3_000_000, 1.6039125306847177), (5_000_000, 1.2615020068186995)]
    );
}

#[test]
fn bmson_extra_uses_original_channels_and_retains_each_slice_for_playback() {
    let settings = RecordedChartModifiers { extranote_depth: 1, ..Default::default() };
    let first = json!({"x":0,"y":960,"l":0,"c":false});
    let second = json!({"x":0,"y":1200,"l":0,"c":true});
    let repeated = json!([{"name":"a.wav","notes":[first,second]}]);
    let separate = json!([{"name":"a.wav","notes":[first]},{"name":"a.wav","notes":[second]}]);
    for (mode, channels, lanes) in [
        ("beat-7k", repeated.clone(), [Lane::Key1, Lane::Key1]),
        ("beat-7k", separate, [Lane::Key1, Lane::Key7]),
        ("popn-5k", repeated, [Lane::Key5, Lane::Key5]),
    ] {
        let source = bmson(mode, channels, json!({}));
        let sounds = source.bgm_events.iter().map(|event| event.sound).collect::<Vec<_>>();
        assert_ne!(sounds[0], sounds[1]);
        let chart = apply(source, settings);
        assert!(chart.bgm_events.is_empty());
        let notes =
            chart.lane_notes.iter().flatten().map(|n| (n.lane, n.sound)).collect::<Vec<_>>();
        assert_eq!(notes, [(lanes[0], Some(sounds[0])), (lanes[1], Some(sounds[1]))]);
    }
}

#[test]
fn bmson_popn_five_key_mines_stay_within_the_source_layout() {
    let channels = json!([{"name":"a.wav","notes":[{"x":1,"y":240,"l":0,"c":false}]}]);
    let settings = RecordedChartModifiers { mine_mode: 4, ..Default::default() };
    for (mode, width) in [("popn-5k", 5), ("popn-9k", 9)] {
        let chart = apply(bmson(mode, channels.clone(), json!({"lines":[]})), settings);
        assert_eq!(chart.layout_key_mode().raw(), KeyMode::K9);
        // The inserted row and the shifted origin both receive mines.
        for t in [0, 500_000, 1_000_000] {
            let row = chart
                .lane_notes
                .iter()
                .flatten()
                .filter(|n| n.time.0 == t)
                .map(|n| n.lane)
                .collect::<Vec<_>>();
            assert_eq!(row, &KeyMode::K9.active_lanes()[..width]);
        }
    }
}

#[test]
fn speed_only_rows_can_end_a_cn_or_hold_mines_at_the_exact_beat() {
    for row in ["0001", "00010000000000"] {
        let bms = format!("#SPEED01 1.5\n#00111:01\n#001SP:{row}\n#00219:01\n");
        let chart = modified(
            &bms,
            RecordedChartModifiers { longnote_mode: 3, longnote_rate: 1.0, ..Default::default() },
        );
        let event = &chart.speed_events[0];
        if row == "0001" {
            assert_eq!(event.time.0, 3_000_000);
        } else {
            assert_ne!(event.sub_tick, 0);
        }
        let position = (event.time, event.tick, event.sub_tick);
        let pair = &chart.long_notes[0];
        assert_eq!((pair.end_time, pair.end_tick, pair.end_sub_tick), position);

        let chart = modified(&bms, RecordedChartModifiers { mine_mode: 4, ..Default::default() });
        assert!(chart.lane_notes[Lane::Key1.index()].iter().any(|note| {
            note.kind == NoteKind::Mine && (note.time, note.tick, note.sub_tick) == position
        }));
    }
}

#[test]
fn random_scroll_replaces_the_initial_factor_and_skips_the_synthetic_margin_bar() {
    let settings = RecordedChartModifiers {
        scroll_mode: 2,
        scroll_section: 1,
        scroll_rate: 0.5,
        ..Default::default()
    };
    let chart = modified("#SCROLL01 2\n#000SC:01\n#00011:00010000\n#00119:01\n", settings);
    assert_eq!(
        chart.scroll_events.iter().map(|e| (e.time.0, e.factor)).collect::<Vec<_>>(),
        [(500_000, 0.8019562653423589), (2_500_000, 0.6307510034093498)]
    );
    let chart = modified("#SCROLL01 2\n#000SC:01\n#00111:01\n#00219:01\n", settings);
    assert_eq!(
        chart.scroll_events.iter().map(|e| (e.time.0, e.factor)).collect::<Vec<_>>(),
        [(0, 1.6039125306847177), (2_000_000, 1.2615020068186995), (4_000_000, 1.2525572503201285)]
    );
}

#[test]
fn chart_scoring_plan_matches_beatoraja_090_after_every_pass() {
    use NoteKind::{LongEnd, LongStart, Mine, Tap};
    // This synthetic chart and the expected values were checked with the
    // official 0.9.0 BMSDecoder and ChartScoringPlan for each prefix of
    // [ScrollSpeedModifier, LongNoteModifier, MineNoteModifier, ExtraNoteModifier].
    let source = fixture(
        "#PLAYER 1
#TITLE BMZ playback fixture
#BPM 120
#RANK 2
#TOTAL 180
#WAV01 a.wav
#WAV02 b.wav
#WAV03 c.wav
#WAV04 d.wav
#WAV05 e.wav
#WAV06 f.wav
#00111:01020000
#00119:03000000
#00101:04000500
#00101:05000000
#00101:06000000
#00112:00000003
#00213:0004
#00318:05
#00411:06
",
    );
    assert_eq!(source.layout_key_mode().raw(), KeyMode::K7);
    for stage in 0..=4 {
        let settings = RecordedChartModifiers {
            seed: 123456789,
            scroll_mode: if stage >= 1 { 2 } else { 0 },
            scroll_section: 1,
            scroll_rate: 0.5,
            longnote_mode: if stage >= 2 { 5 } else { 0 },
            longnote_rate: 0.6,
            mine_mode: if stage >= 3 { 2 } else { 0 },
            extranote_depth: if stage >= 4 { 3 } else { 0 },
            ..Default::default()
        };
        let mut chart = source.clone();
        settings.apply(&mut chart, AssistOptionConfig::default());
        assert_eq!(chart.metadata.beatoraja_modifier_total, (stage > 0).then_some(180.0));
        if stage >= 1 {
            assert_eq!(
                chart.scroll_events.iter().map(|row| (row.time.0, row.factor)).collect::<Vec<_>>(),
                [
                    (0, 0.8019562653423589),
                    (2_000_000, 0.6307510034093498),
                    (4_000_000, 0.6262786251600643),
                    (6_000_000, 0.5195931098064204),
                    (8_000_000, 0.5372708636554657)
                ],
                "stage {stage}"
            );
        }
        let mut expected = vec![
            (2_000_000, 0, Tap, Some(0)),
            (2_000_000, 6, Tap, Some(2)),
            (2_500_000, 0, if stage >= 2 { LongStart } else { Tap }, Some(1)),
            (3_500_000, 1, Tap, Some(2)),
            (5_000_000, 2, Tap, Some(3)),
            (6_000_000, 5, if stage >= 2 { LongStart } else { Tap }, Some(4)),
            (8_000_000, 0, Tap, Some(5)),
        ];
        if stage >= 2 {
            expected.extend([(3_000_000, 0, LongEnd, None), (8_000_000, 5, LongEnd, None)]);
            assert_eq!(
                chart
                    .long_notes
                    .iter()
                    .map(|p| (p.start_time.0, p.end_time.0, p.mode))
                    .collect::<Vec<_>>(),
                [
                    (2_500_000, 3_000_000, Some(LongNoteMode::Cn)),
                    (6_000_000, 8_000_000, Some(LongNoteMode::Cn))
                ]
            );
        }
        if stage >= 3 {
            expected.extend([
                (0, 0, Mine, None),
                (0, 6, Mine, None),
                (3_000_000, 4, Mine, None),
                (3_500_000, 6, Mine, None),
                (4_000_000, 5, Mine, None),
            ]);
        }
        if stage >= 4 {
            // At 2 s the second BGM note replaces the first on lane 1.
            expected.extend([
                (2_000_000, 1, Tap, Some(4)),
                (2_000_000, 5, Tap, Some(5)),
                (3_000_000, 1, Tap, Some(4)),
            ]);
            assert!(chart.bgm_events.is_empty());
        } else {
            assert_eq!(
                chart.bgm_events.iter().map(|bg| (bg.time.0, bg.sound.0)).collect::<Vec<_>>(),
                [(2_000_000, 3), (2_000_000, 4), (2_000_000, 5), (3_000_000, 4)]
            );
        }
        let mut notes = chart
            .lane_notes
            .iter()
            .flatten()
            .map(|note| {
                assert_eq!(note.damage, (note.kind == Mine).then_some(10.0));
                let key = if note.lane == Lane::Scratch { 7 } else { note.lane.index() - 1 };
                (note.time.0, key, note.kind, note.sound.map(|s| s.0))
            })
            .collect::<Vec<_>>();
        notes.sort_by_key(|row| (row.0, row.1));
        expected.sort_by_key(|row| (row.0, row.1));
        assert_eq!(notes, expected, "stage {stage}");
        assert_eq!(chart.total_notes, if stage >= 4 { 10 } else { 7 }, "stage {stage}");
    }
}
