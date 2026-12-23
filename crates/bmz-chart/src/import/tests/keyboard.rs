use super::*;
use crate::model::LongNoteMode;
use bmz_core::lane::KeyMode;

fn parse(data: serde_json::Value) -> crate::model::PlayableChart {
    let mut bytes = b"\xef\xbb\xbf".to_vec();
    bytes.extend(serde_json::to_vec(&data).unwrap());
    let parsed = import_chart_bytes_with_assets(
        std::path::Path::new("keyboard.bmson"),
        &bytes,
        BmsRandomSource::Seed(None),
        AssetLookup::Declared,
    )
    .unwrap();
    assert_eq!(parsed.chart.identity, compute_chart_identity(&bytes));
    parsed.chart
}

#[test]
fn keyboard_second_wheel_keeps_slices_and_layers_beyond_two_digit_ids() {
    let notes: Vec<_> =
        (0..4_002).map(|i| serde_json::json!({"x":52,"y":i * 24,"l":0,"c":i > 0})).collect();
    let chart = parse(serde_json::json!({
        "version":"1.0.0",
        "info":{"mode_hint":"keyboard-24k-double","title":"KB","artist":"Test","genre":"Test","level":1,"resolution":240,"init_bpm":120,"judge_rank":2},
        "sound_channels":[
            {"name":"full.wav","notes":notes},
            {"name":"layer.wav","notes":[{"x":52,"y":96_024,"l":0,"c":false}]},
            {"name":"bg.wav","notes":[{"x":53,"y":96_024,"l":0,"c":false}]}
        ],
        "key_channels":[{"name":"key.wav","notes":[{"x":0,"y":96_000},{"x":50,"y":96_024}]}]
    }));
    let wheel = chart.notes_for_lane(Lane::WheelDown2);
    assert_eq!(wheel.len(), 4_002);
    let last = wheel.last().unwrap();
    let wav = &chart.sounds[last.sound.unwrap().0 as usize];
    assert_eq!(wav.slice.unwrap().start_us, 4_001 * 50_000);
    assert!(wav.path.ends_with("full.wav"));
    assert!(chart.sounds[last.layered_sounds[0].0 as usize].path.ends_with("layer.wav"));
    assert_eq!(chart.bgm_events.len(), 1);
    assert!(chart.sounds[chart.bgm_events[0].sound.0 as usize].path.ends_with("bg.wav"));
    let hidden = &chart.notes_for_lane(Lane::Key48)[0];
    assert_eq!(hidden.kind, NoteKind::Invisible);
    assert!(chart.sounds[hidden.sound.unwrap().0 as usize].path.ends_with("key.wav"));
}

#[test]
fn keyboard_every_column_maps_once_including_wheel_chords() {
    for (hint, mode, n) in
        [("keyboard-24k", KeyMode::K24, 26), ("keyboard-24k-double", KeyMode::K48, 52)]
    {
        let notes: Vec<_> =
            (0..=n + 1).map(|x| serde_json::json!({"x":x,"y":0,"l":0,"c":false})).collect();
        let chart = parse(serde_json::json!({
            "version":"1.0.0","info":{"mode_hint":hint,"title":"Keyboard","artist":"Test","genre":"Test","level":1,"resolution":240,"init_bpm":120,"total":150,"judge_rank":2},
            "sound_channels":[{"name":"tone.wav","notes":notes},
                {"name":"bg.wav","notes":[{"x":n+1,"y":0,"l":240,"c":false}]}]
        }));
        assert_eq!(chart.source_key_mode().raw(), mode);
        assert_eq!(chart.metadata.judge_rank_spec.unwrap().kind, JudgeRankKind::BmsRank);
        assert_eq!(chart.metadata.total, Some(450.0));
        assert_eq!(chart.total_notes, n);
        assert_eq!(chart.bgm_events.len(), 3);
        assert!(chart.long_notes.is_empty());
        for &lane in mode.active_lanes() {
            let notes = chart.notes_for_lane(lane);
            assert_eq!(notes.len(), 1);
            assert_eq!(notes[0].kind, NoteKind::Tap);
            assert_eq!(notes[0].lane, lane);
        }
        for lane in [Lane::Scratch, Lane::Scratch2] {
            assert!(chart.notes_for_lane(lane).is_empty());
        }
    }
}

#[test]
fn keyboard_double_preserves_slice_layer_hidden_mine_and_independent_wheel_ends() {
    let chart = parse(serde_json::json!({
        "version":"1.0.0","info":{"mode_hint":"keyboard-24k-double","title":"Keyboard","artist":"Test","genre":"Test","level":1,"resolution":240,"init_bpm":120},
        "bpm_events":[{"y":480,"bpm":240}],
        "stop_events":[{"y":720,"duration":240}],
        "sound_channels":[
            {"name":"keys.wav","notes":[{"x":24,"y":0,"l":0,"c":false},{"x":27,"y":240,"l":0,"c":true}]},
            {"name":"layer.wav","notes":[{"x":27,"y":240,"l":0,"c":false}]},
            {"name":"wheel.wav","notes":[{"x":25,"y":480,"l":240,"t":1,"c":false},{"x":26,"y":480,"l":480,"t":2,"c":false},
                {"x":51,"y":480,"l":480,"t":3,"c":false},{"x":52,"y":480,"l":960,"t":2,"c":false}]},
            {"name":"release.wav","notes":[{"x":52,"y":1440,"l":0,"up":true,"c":false}]}],
        "key_channels":[{"name":"hidden.wav","notes":[{"x":50,"y":960},{"x":53,"y":1200}]}],
        "mine_channels":[{"name":"mine.wav","notes":[{"x":49,"y":2400,"damage":5.5},{"x":53,"y":1920,"damage":7.5}]}]
    }));
    assert_eq!(chart.total_notes, 6);
    assert!(chart.bgm_events.is_empty());
    let chord = &chart.notes_for_lane(Lane::Key25)[0];
    assert_eq!(chord.sounds().count(), 2);
    assert_eq!(chart.sounds[chord.sound.unwrap().0 as usize].slice.unwrap().start_us, 500_000);
    assert_eq!(chart.notes_for_lane(Lane::Key48)[0].kind, NoteKind::Invisible);
    assert_eq!(chart.notes_for_lane(Lane::Key47)[0].damage, Some(5.5));
    assert_eq!(chart.long_notes.len(), 4);
    for (lane, mode) in [
        (Lane::WheelUp, LongNoteMode::Ln),
        (Lane::WheelDown, LongNoteMode::Cn),
        (Lane::WheelUp2, LongNoteMode::Hcn),
        (Lane::WheelDown2, LongNoteMode::Cn),
    ] {
        let pair = chart.long_notes.iter().find(|p| p.lane == lane).unwrap();
        assert_eq!(pair.mode, Some(mode));
        assert_eq!(pair.start_time.0, 1_000_000);
    }
    let tail = chart.notes_for_lane(Lane::WheelDown2).last().unwrap();
    assert!(chart.sounds[tail.sound.unwrap().0 as usize].path.ends_with("release.wav"));
    assert_eq!(tail.time.0, 2_250_000);
}
