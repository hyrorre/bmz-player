use super::*;

#[test]
fn imports_scroll_and_speed_events() {
    // SCROLL チャネル (SC) と SPEED チャネル (SP) を含む BMS。
    // bms-rs は `#SCROLLxx` / `#SPEEDxx` 定義と `#xxxSC` / `#xxxSP` 行を
    // 解釈して factor を引き出す。
    let text = "\
#TITLE Scroll Song
#BPM 120
#TOTAL 200
#SCROLL01 2.0
#SCROLL02 0.5
#SPEED01 1.5
#00111:01
#001SC:0102
#001SP:0001
";
    let path = write_temp_bms(text);
    let result = import_bms_chart(&path, None, false).unwrap();
    assert_eq!(
        result.chart.scroll_events.len(),
        2,
        "scroll events: {:?}",
        result.chart.scroll_events
    );
    assert_eq!(result.chart.scroll_events[0].factor, 2.0);
    assert_eq!(result.chart.scroll_events[1].factor, 0.5);
    assert_eq!(result.chart.speed_events.len(), 1, "speed events: {:?}", result.chart.speed_events);
    assert_eq!(result.chart.speed_events[0].factor, 1.5);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_exrank_judge_events() {
    let text = "\
#TITLE Exrank Song
#BPM 120
#TOTAL 200
#RANK 3
#EXRANK01 1
#EXRANK02 0
#00111:01
#001A0:01000000
#002A0:02000000
";
    let path = write_temp_bms(text);
    let result = import_bms_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.judge_rank_events.len(), 2);
    assert_eq!(result.chart.judge_rank_events[0].rank_percent, 50);
    assert_eq!(result.chart.judge_rank_events[1].rank_percent, 25);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_rank_as_bms_rank_source() {
    let text = "\
#TITLE Rank Song
#BPM 120
#RANK 4
#00111:01
";
    let path = write_temp_bms(text);
    let result = import_bms_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.metadata.judge_rank, Some(4));
    let spec = result.chart.metadata.judge_rank_spec.unwrap();
    assert_eq!(spec.value, 4);
    assert_eq!(spec.kind, JudgeRankKind::BmsRank);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn rank_accepts_beatoraja_separators_and_full_width_digits() {
    use JudgeRankKind::{BmsRank, DefExRank};
    for (header, kind, value) in [
        ("#RANK:3", BmsRank, 3),
        ("#rank ４", BmsRank, 4),
        ("#DEFEXRANK:１1０", DefExRank, 110),
        ("#defexrank　１２５", DefExRank, 125),
        ("#RANK 1\n#RANK:５", BmsRank, 1),
        ("#RANK 1\n#DEFEXRANK:３x", BmsRank, 1),
    ] {
        let path = write_temp_bms(&format!("#BPM 120\n{header}\n#00111:01\n"));
        let result = import_bms_chart(&path, None, false).unwrap();
        assert_eq!(
            result.chart.metadata.judge_rank_spec,
            Some(crate::model::JudgeRankSpec { kind, value }),
            "{header}"
        );
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn rank_follows_the_last_valid_active_header_and_keeps_the_replay_value() {
    use JudgeRankKind::{BmsRank, DefExRank};
    for (headers, expected, legacy) in [
        ("#RANK 3\n#DEFEXRANK 110", (110, DefExRank), 110),
        ("#DEFEXRANK 110\n#RANK 3", (3, BmsRank), 110),
        ("#RANK 3\n#DEFEXRANK 0", (3, BmsRank), 0),
        ("#RANK 1\n#DEFEXRANK 110 x", (1, BmsRank), 110),
        ("#DEFEXRANK 3\n#RANK 9", (3, DefExRank), 3),
        ("#RANK 2\n#RANDOM 1\n#IF 2\n#DEFEXRANK 150\n#ENDIF\n#ENDRANDOM", (2, BmsRank), 150),
    ] {
        let path = write_temp_bms(&format!("#BPM 120\n{headers}\n#00111:01\n"));
        let metadata = import_bms_chart(&path, None, false).unwrap().chart.metadata;
        let rank = metadata.judge_rank_spec.unwrap();
        assert_eq!((rank.value, rank.kind), expected, "{headers}");
        assert_eq!(metadata.legacy_judge_rank_spec.unwrap().value, legacy);
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn invalid_final_raw_header_keeps_legacy_rank_absent() {
    let path = write_temp_bms("#BPM 120\n#DEFEXRANK 110\n#DEFEXRANK invalid\n#00111:01\n");
    let metadata = import_bms_chart(&path, None, false).unwrap().chart.metadata;
    assert_eq!(metadata.judge_rank, Some(110));
    assert_eq!(metadata.legacy_judge_rank_spec, None);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_defexrank_as_judge_rank_source() {
    let text = "\
#TITLE Defexrank Song
#BPM 120
#RANK 3
#DEFEXRANK 125
#00111:01
";
    let path = write_temp_bms(text);
    let result = import_bms_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.metadata.judge_rank, Some(125));
    let spec = result.chart.metadata.judge_rank_spec.unwrap();
    assert_eq!(spec.value, 125);
    assert_eq!(spec.kind, JudgeRankKind::DefExRank);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_volwav_and_volume_channels() {
    let text = "\
#TITLE Volume Song
#BPM 120
#TOTAL 200
#VOLWAV 50
#00111:01
#00197:80
#00198:40
#00297:FF
";
    let path = write_temp_bms(text);
    let result = import_bms_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.metadata.volwav_percent, 50);
    assert_eq!(result.chart.bgm_volume_events.len(), 2);
    assert_eq!(result.chart.bgm_volume_events[0].value, 0x80);
    assert_eq!(result.chart.bgm_volume_events[1].value, 0xFF);
    assert_eq!(result.chart.key_volume_events.len(), 1);
    assert_eq!(result.chart.key_volume_events[0].value, 0x40);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_text_events() {
    let text = "\
#TITLE Text Song
#BPM 120
#TOTAL 200
#TEXT01 Hello World
#TEXT02 Test Message
#00111:01
#00199:01000200
#00299:02000100
";
    let path = write_temp_bms(text);
    let result = import_bms_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.text_events.len(), 4);
    assert!(result.chart.text_events.iter().any(|event| &*event.text == "Hello World"));
    assert!(result.chart.text_events.iter().any(|event| &*event.text == "Test Message"));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_bga_opacity_and_argb_events() {
    let text = "\
#TITLE BGA FX Song
#BPM 120
#TOTAL 200
#ARGB01 255,255,0,0
#00111:01
#0010B:80
#001A1:01000000
";
    let path = write_temp_bms(text);
    let result = import_bms_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.bga_opacity_events.len(), 1);
    assert_eq!(result.chart.bga_opacity_events[0].opacity, 0x80);
    assert_eq!(result.chart.bga_argb_events.len(), 1);
    assert_eq!(result.chart.bga_argb_events[0].red, 255);
    assert_eq!(result.chart.bga_argb_events[0].green, 0);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_bga_layer2_separate_from_layer() {
    let text = "\
#TITLE Layer2 Song
#BPM 120
#TOTAL 200
#BMP01 layer.png
#BMP02 layer2.png
#00007:0001
#0010A:0002
#00011:01
";
    let path = write_temp_bms(text);
    let result = import_bms_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.bga_events.len(), 2);
    assert_eq!(result.chart.bga_events[0].kind, BgaEventKind::Layer);
    assert_eq!(result.chart.bga_events[1].kind, BgaEventKind::Layer2);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_swbga_and_keybound_events() {
    let text = "\
#TITLE Keybound Song
#BPM 120
#TOTAL 200
#BMP01 f1.png
#BMP02 f2.png
#SWBGA01 100:0:11:0:255,0,0,0 0102
#000A5:01
#00011:01
";
    let path = write_temp_bms(text);
    let result = import_bms_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.swbga_definitions.len(), 1);
    assert_eq!(result.chart.swbga_definitions[0].pattern_bmp_keys, vec![1, 2]);
    assert_eq!(result.chart.swbga_definitions[0].line, 11);
    assert_eq!(result.chart.bga_keybound_events.len(), 1);
    assert_eq!(result.chart.bga_keybound_events[0].swbga_id, 1);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn sets_base62_obj_ids_metadata() {
    let text = "\
#TITLE Base62 Flag
#BPM 120
#BASE 62
";
    let path = write_temp_bms(text);
    let mut warnings = Vec::new();
    let intermediate =
        super::bms_rs_adapter::import_bms_to_intermediate(&path, None, &mut warnings).unwrap();
    assert!(intermediate.metadata.base62_obj_ids, "warnings: {warnings:?}");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_base62_swbga_pattern_with_distinct_case_ids() {
    let text = "\
#TITLE Base62 SWBGA
#BPM 120
#TOTAL 200
#BASE 62
#BMPaa aa.png
#BMPAA AA.png
#SWBGA01 100:0:11:0:255,0,0,0 aaAA
#000A5:01
#00011:01
";
    let path = write_temp_bms(text);
    let result = import_bms_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.swbga_definitions.len(), 1);
    assert_eq!(
        result.chart.swbga_definitions[0].pattern_bmp_keys,
        vec![36 * 62 + 36, 10 * 62 + 10]
    );
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_sparse_long_bms_bpm_message_without_dense_expansion() {
    let mut payload = vec!["00"; 10_000];
    payload[9_999] = "01";
    let text = format!(
        "\
#TITLE Sparse BPM
#BPM 120
#TOTAL 200
#BPM01 180
#00108:{}
#00211:01
",
        payload.join("")
    );
    let path = write_temp_bms(&text);
    let result = import_bms_chart(&path, None, false).unwrap();

    assert!(result.warnings.iter().any(|warning| {
        matches!(
            warning,
            ImportWarning::ParserDiagnostic { code, .. } if code == "SparseBmsMessage"
        )
    }));
    assert!(
        result.chart.timing_events.iter().any(|event| {
            matches!(event.kind, TimingEventKind::BpmChange { bpm } if bpm == 180.0)
        })
    );
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_bmson_into_playable_chart() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Bmson Song",
            "artist": "Test Artist",
            "genre": "Test",
            "level": 5,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 200.0,
            "resolution": 240
        },
        "sound_channels": []
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.metadata.source_format, crate::model::ChartSourceFormat::Bmson);
    assert_eq!(result.chart.metadata.title, "Bmson Song");
    assert_eq!(result.chart.metadata.difficulty_name, "BEGINNER");
    assert_eq!(result.chart.metadata.total, Some(520.0));
    assert_eq!(result.chart.metadata.bmson_total_percent, Some(200.0));
    assert_eq!(result.chart.metadata.judge_rank, Some(100));
    assert_eq!(
        result.chart.metadata.judge_rank_spec,
        Some(crate::model::JudgeRankSpec { value: 100, kind: JudgeRankKind::BmsonJudgeRank })
    );
    assert_eq!(result.chart.metadata.long_note_mode, crate::model::LongNoteMode::Ln);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn explicit_bmson_null_is_rank_zero() {
    let result = import_chart_bytes_with_random_source(
        Path::new("rank.bmson"),
        br#"{"version":"1.0.0","info":{"title":"Rank","artist":"","genre":"","level":1,"init_bpm":120,"judge_rank":null},"sound_channels":[]}"#,
        BmsRandomSource::Seed(None), false,
    ).unwrap();
    let spec = result.chart.metadata.judge_rank_spec.unwrap();
    assert_eq!((spec.kind, spec.value), (JudgeRankKind::BmsRank, 0));
}

#[test]
fn bmson_judge_rank_distinguishes_rank_indices_from_percentages() {
    for (raw, value, kind) in [
        (Some(-1), 2, JudgeRankKind::BmsRank),
        (Some(0), 0, JudgeRankKind::BmsRank),
        (Some(1), 1, JudgeRankKind::BmsRank),
        (Some(2), 2, JudgeRankKind::BmsRank),
        (Some(3), 3, JudgeRankKind::BmsRank),
        (Some(4), 4, JudgeRankKind::BmsRank),
        (Some(5), 5, JudgeRankKind::BmsonJudgeRank),
        (Some(75), 75, JudgeRankKind::BmsonJudgeRank),
        (None, 100, JudgeRankKind::BmsonJudgeRank),
    ] {
        let mut json = serde_json::json!({
            "version": "1.0.0",
            "info": {"title": "Rank", "artist": "", "genre": "", "level": 1, "init_bpm": 120},
            "sound_channels": []
        });
        if let Some(raw) = raw {
            json["info"]["judge_rank"] = raw.into();
        }
        let result = import_chart_bytes_with_random_source(
            Path::new("rank.bmson"),
            &serde_json::to_vec(&json).unwrap(),
            BmsRandomSource::Seed(None),
            false,
        )
        .unwrap();
        assert_eq!(result.chart.metadata.judge_rank, Some(value));
        assert_eq!(
            result.chart.metadata.judge_rank_spec,
            Some(crate::model::JudgeRankSpec { value, kind }),
            "{raw:?}"
        );
    }
}

#[test]
fn bmson_rejects_pulses_past_the_measure_limit() {
    let limit = crate::import::bmson_timing::MAX_BMSON_MEASURES;
    let import_note = |pulse| {
        let text = serde_json::json!({
            "version": "1.0.0",
            "info": {"title": "Late note", "artist": "Test", "genre": "Test", "level": 1,
                "init_bpm": 120, "resolution": 240, "mode_hint": "beat-7k"},
            "sound_channels": [{"name": "note.wav", "notes": [{"x": 1, "y": pulse, "l": 0, "c": false}]}],
        }).to_string();
        import_chart_bytes_with_random_source(
            Path::new("late-note.bmson"),
            text.as_bytes(),
            BmsRandomSource::Seed(None),
            false,
        )
    };

    let result = import_note(limit * 960 - 1).unwrap();
    assert_eq!(result.chart.total_notes, 1);
    for pulse in [limit * 960, u64::MAX / 2] {
        let error = import_note(pulse).unwrap_err();
        assert!(
            matches!(error, ImportError::Parse { ref message, .. } if message.contains("measure limit")),
            "{error}"
        );
    }
}

#[test]
fn bmson_appends_chart_name_to_subtitle_and_preserves_full_level_value() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Metadata",
            "artist": "Test",
            "genre": "Test",
            "subtitle": "Original",
            "chart_name": "FOUR DIMENSIONS",
            "level": 300,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "mode_hint": "beat-7k"
        },
        "sound_channels": []
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");

    let result = import_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.metadata.subtitle, "Original [FOUR DIMENSIONS]");
    assert_eq!(result.chart.metadata.difficulty_name, "BEGINNER");
    assert_eq!(result.chart.metadata.play_level, "300");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn bmson_preserves_simultaneous_base_layer_and_poor_bga_events() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Simultaneous BGA",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "mode_hint": "beat-7k"
        },
        "sound_channels": [],
        "bga": {
            "bga_header": [
                {"id": 10, "name": "base.png"},
                {"id": 20, "name": "layer.png"},
                {"id": 30, "name": "poor.png"}
            ],
            "bga_events": [{"y": 0, "id": 10}],
            "layer_events": [{"y": 0, "id": 20}],
            "poor_events": [{"y": 0, "id": 30}]
        }
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");

    let result = import_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.bga_events.len(), 3);
    assert!(result.chart.bga_events.iter().any(|event| event.kind == BgaEventKind::Base));
    assert!(result.chart.bga_events.iter().any(|event| event.kind == BgaEventKind::Layer));
    assert!(result.chart.bga_events.iter().any(|event| event.kind == BgaEventKind::Poor));
    assert!(result.chart.bga_events.iter().all(|event| event.tick.0 == 0 && event.time.0 == 0));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_bmson_title_image_fallback_to_backbmp() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Title Image Song",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "back_image": "",
            "title_image": "_Back.png"
        },
        "sound_channels": []
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.metadata.backbmp_file, "_Back.png");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_bmson_subartists_into_subartist() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Subartist Song",
            "artist": "Main",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "subartists": ["music:Alice", "chart:Bob"]
        },
        "sound_channels": []
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.metadata.subartist, "music:Alice / chart:Bob");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_bmson_ln_type_into_long_note_mode() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Hcn Song",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "ln_type": 3
        },
        "sound_channels": [{
            "name": "long.wav",
            "notes": [{"x": 1, "y": 0, "l": 240, "c": false}]
        }]
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.metadata.long_note_mode, crate::model::LongNoteMode::Hcn);
    assert!(result.chart.metadata.long_note_mode_defined);
    assert_eq!(result.chart.long_notes[0].mode, Some(crate::model::LongNoteMode::Hcn));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn bmson_note_type_overrides_global_ln_type_per_note() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Mixed LN",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "mode_hint": "beat-7k",
            "ln_type": 1
        },
        "sound_channels": [
            {"name": "cn.wav", "notes": [{"x": 1, "y": 0, "l": 240, "c": false, "t": 2}]},
            {"name": "hcn.wav", "notes": [{"x": 2, "y": 480, "l": 240, "c": false, "t": 3}]}
        ]
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    let modes = result.chart.long_notes.iter().map(|pair| pair.mode).collect::<Vec<_>>();
    assert_eq!(
        modes,
        vec![Some(crate::model::LongNoteMode::Cn), Some(crate::model::LongNoteMode::Hcn)]
    );
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn bmson_up_note_becomes_long_note_end_sound() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "LN End Sound",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "mode_hint": "beat-7k"
        },
        "sound_channels": [
            {"name": "end.wav", "notes": [{"x": 1, "y": 240, "l": 0, "c": false, "up": true}]},
            {"name": "start.wav", "notes": [{"x": 1, "y": 0, "l": 240, "c": false}]}
        ]
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    let notes = &result.chart.lane_notes[bmz_core::lane::Lane::Key1.index()];
    assert_eq!(notes.len(), 2, "notes: {notes:?}");
    let end = notes.iter().find(|note| note.kind == crate::model::NoteKind::LongEnd).unwrap();
    let end_sound = end.sound.expect("up note should define the LN end sound");
    assert_eq!(
        result.chart.sounds[end_sound.0 as usize].path.file_name().and_then(|name| name.to_str()),
        Some("end.wav")
    );
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn bmson_stop_duration_uses_pulses_at_current_resolution() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Pulse Stop",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "mode_hint": "beat-7k"
        },
        "stop_events": [{"y": 240, "duration": 240}],
        "sound_channels": [{
            "name": "key.wav",
            "notes": [
                {"x": 1, "y": 0, "l": 0, "c": false},
                {"x": 1, "y": 480, "l": 0, "c": false}
            ]
        }]
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    let notes = &result.chart.lane_notes[bmz_core::lane::Lane::Key1.index()];
    assert_eq!(notes[1].time, bmz_core::time::TimeUs(1_500_000));
    assert!(matches!(
        result.chart.timing_events.as_slice(),
        [crate::model::TimingEvent {
            time: bmz_core::time::TimeUs(500_000),
            kind: crate::model::TimingEventKind::Stop { duration_us: 500_000 },
            ..
        }]
    ));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn bmson_stop_at_bpm_change_uses_the_new_bpm() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Changed BPM Stop",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "mode_hint": "beat-7k"
        },
        "bpm_events": [{"y": 240, "bpm": 240.0}],
        "stop_events": [{"y": 240, "duration": 240}],
        "sound_channels": [{
            "name": "key.wav",
            "notes": [{"x": 1, "y": 480, "l": 0, "c": false}]
        }]
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    let note = &result.chart.lane_notes[bmz_core::lane::Lane::Key1.index()][0];
    assert_eq!(note.time, bmz_core::time::TimeUs(1_000_000));
    assert!(result.chart.timing_events.iter().any(|event| {
        matches!(event.kind, crate::model::TimingEventKind::Stop { duration_us: 250_000 })
    }));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn bmson_mine_keeps_fractional_damage_and_channel_sound() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Mine",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "mode_hint": "beat-7k"
        },
        "mine_channels": [{
            "name": "mine.wav",
            "notes": [{"x": 1, "y": 240, "damage": 12.5}]
        }],
        "sound_channels": []
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    let mine = &result.chart.lane_notes[bmz_core::lane::Lane::Key1.index()][0];
    assert_eq!(mine.kind, crate::model::NoteKind::Mine);
    assert_eq!(mine.damage, Some(12.5));
    let sound = mine.sound.expect("mine channel name should become a chart sound");
    assert_eq!(
        result.chart.sounds[sound.0 as usize].path.file_name().and_then(|name| name.to_str()),
        Some("mine.wav")
    );
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn bmson_keeps_sound_regions_beyond_two_digit_ids() {
    for continuous in [false, true] {
        let notes = (0..4002)
            .map(|index| {
                format!(r#"{{"x":1,"y":{},"l":0,"c":{}}}"#, index * 24, continuous && index > 0)
            })
            .collect::<Vec<_>>()
            .join(",");
        let json = r#"{
            "version":"1.0.0",
            "info":{"title":"t","artist":"a","genre":"g","level":1,"init_bpm":120,
                    "resolution":240,"mode_hint":"beat-7k"},
            "sound_channels":[
                {"name":"full.wav","notes":[NOTES]},
                {"name":"layer.wav","notes":[{"x":1,"y":96024,"l":0,"c":false}]},
                {"name":"bgm.wav","notes":[{"x":0,"y":96024,"l":0,"c":false}]},
                {"name":"start.wav","notes":[{"x":2,"y":96024,"l":240,"c":false}]},
                {"name":"end.wav","notes":[{"x":2,"y":96264,"l":0,"up":true,"c":false}]}
            ]
        }"#
        .replace("NOTES", &notes);
        let result = import_chart_bytes_with_random_source(
            Path::new("large.bmson"),
            json.as_bytes(),
            BmsRandomSource::Seed(None),
            false,
        )
        .unwrap();
        let chart = result.chart;
        let keys = &chart.lane_notes[Lane::Key1.index()];
        assert_eq!(keys.len(), 4002);
        for (index, note) in keys.iter().enumerate() {
            let sound = &chart.sounds[note.sound.expect("missing BMSON sound").0 as usize];
            assert!(sound.path.ends_with("full.wav"));
            let slice = sound.slice.unwrap();
            assert_eq!(slice.start_us, if continuous { index as u64 * 50_000 } else { 0 });
            assert_eq!(slice.duration_us, (continuous && index < 4001).then_some(50_000));
        }
        let last = keys.last().unwrap();
        assert!(chart.sounds[last.layered_sounds[0].0 as usize].path.ends_with("layer.wav"));
        assert!(chart.sounds[chart.bgm_events[0].sound.0 as usize].path.ends_with("bgm.wav"));
        let long = &chart.lane_notes[Lane::Key2.index()];
        assert!(chart.sounds[long[0].sound.unwrap().0 as usize].path.ends_with("start.wav"));
        assert!(chart.sounds[long[1].sound.unwrap().0 as usize].path.ends_with("end.wav"));
        assert!(result.warnings.is_empty(), "{:?}", result.warnings.first());
    }
}

#[test]
fn bmson_sound_channel_c_builds_continuous_file_slices() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "One WAV",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "mode_hint": "beat-7k"
        },
        "sound_channels": [{
            "name": "full.wav",
            "notes": [
                {"x": 1, "y": 0, "l": 0, "c": false},
                {"x": 1, "y": 240, "l": 0, "c": true},
                {"x": 1, "y": 480, "l": 0, "c": true},
                {"x": 1, "y": 720, "l": 0, "c": false}
            ]
        }]
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    let notes = &result.chart.lane_notes[bmz_core::lane::Lane::Key1.index()];
    let slices = notes
        .iter()
        .map(|note| {
            let sound = note.sound.expect("BMSON sound note should have a slice sound");
            result.chart.sounds[sound.0 as usize].slice
        })
        .collect::<Vec<_>>();
    assert_eq!(
        slices,
        vec![
            Some(crate::model::SoundSlice { start_us: 0, duration_us: Some(500_000) }),
            Some(crate::model::SoundSlice { start_us: 500_000, duration_us: Some(500_000) }),
            Some(crate::model::SoundSlice { start_us: 1_000_000, duration_us: None }),
            Some(crate::model::SoundSlice { start_us: 0, duration_us: None }),
        ]
    );
    let sound_ids =
        notes.iter().filter_map(|note| note.sound).collect::<std::collections::HashSet<_>>();
    assert_eq!(sound_ids.len(), 4);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn bmson_bgm_notes_use_the_same_sound_slice_rules() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "One WAV BGM",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "mode_hint": "beat-7k"
        },
        "sound_channels": [{
            "name": "full.wav",
            "notes": [
                {"x": 0, "y": 0, "l": 0, "c": false},
                {"x": 0, "y": 240, "l": 0, "c": true}
            ]
        }]
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.bgm_events.len(), 2);
    let first = result.chart.bgm_events[0].sound;
    let second = result.chart.bgm_events[1].sound;
    assert_eq!(
        result.chart.sounds[first.0 as usize].slice,
        Some(crate::model::SoundSlice { start_us: 0, duration_us: Some(500_000) })
    );
    assert_eq!(
        result.chart.sounds[second.0 as usize].slice,
        Some(crate::model::SoundSlice { start_us: 500_000, duration_us: None })
    );
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn bmson_same_lane_position_layers_sounds_from_distinct_channels() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Layered keysound",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240,
            "mode_hint": "beat-7k"
        },
        "sound_channels": [
            {"name": "primary.wav", "notes": [{"x": 1, "y": 0, "l": 0, "c": false}]},
            {"name": "layer.wav", "notes": [{"x": 1, "y": 0, "l": 0, "c": false}]}
        ]
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");

    let result = import_chart(&path, None, false).unwrap();
    let notes = &result.chart.lane_notes[bmz_core::lane::Lane::Key1.index()];
    assert_eq!(notes.len(), 1);
    let sound_paths = notes[0]
        .sounds()
        .map(|sound_id| {
            result.chart.sounds[sound_id.0 as usize]
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(sound_paths, vec!["primary.wav", "layer.wav"]);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_bmson_irregular_meter_lines() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "Irregular",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240
        },
        "lines": [
            { "y": 960 },
            { "y": 1680 },
            { "y": 2640 }
        ],
        "sound_channels": [
            {
                "name": "key.wav",
                "notes": [
                    { "x": 1, "y": 1680, "l": 0, "c": false }
                ]
            }
        ]
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    let note = result
        .chart
        .lane_notes
        .iter()
        .flat_map(|lane| lane.iter())
        .find(|note| note.kind == crate::model::NoteKind::Tap)
        .expect("note at pulse 1680");
    assert_eq!(note.tick, bmz_core::time::ChartTick(6_720));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_bmson_empty_lines_without_bar_lines() {
    let json = r#"{
        "version": "1.0.0",
        "info": {
            "title": "No Barlines",
            "artist": "Test",
            "genre": "Test",
            "level": 1,
            "init_bpm": 120.0,
            "judge_rank": 100.0,
            "total": 100.0,
            "resolution": 240
        },
        "lines": [],
        "sound_channels": [
            {
                "name": "key.wav",
                "notes": [
                    { "x": 1, "y": 960, "l": 0, "c": false }
                ]
            }
        ]
    }"#;
    let path = write_temp_file_with_ext(json, "bmson");
    let result = import_chart(&path, None, false).unwrap();
    assert!(result.chart.bar_lines.is_empty());
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn imports_lnmode_from_bms_header() {
    let text = "\
#TITLE Lnmode Song
#BPM 120
#TOTAL 200
#LNMODE 3
#00011:01
";
    let path = write_temp_bms(text);
    let result = import_chart(&path, None, false).unwrap();
    assert_eq!(result.chart.metadata.long_note_mode, crate::model::LongNoteMode::Hcn);
    std::fs::remove_file(&path).unwrap();
}

fn import_lnmode_text(text: &str, random_choice: Option<i32>) -> ImportResult {
    let random_source = match random_choice {
        Some(choice) => BmsRandomSource::Choices { random: vec![choice], switches: Vec::new() },
        None => BmsRandomSource::Seed(Some(1)),
    };
    import_chart_bytes_with_random_source(
        std::path::Path::new("lnmode.bms"),
        text.as_bytes(),
        random_source,
        false,
    )
    .unwrap()
}

/// The whole interpretation apart from the source bytes' hashes and raw header text.
fn lnmode_interpretation(result: &ImportResult) -> String {
    let mut chart = result.chart.clone();
    chart.identity = compute_chart_identity(b"");
    chart.metadata.bms_headers.clear();
    format!("{chart:?}\n{:?}", result.warnings)
}

// Two backspin scratches (LNOBJ on the scratch lane) and an ordinary LNOBJ key note.
const LNMODE_LNOBJ_CHART: &str = "#TITLE Lnmode\n#BPM 189\n#WAV01 a.wav\n#WAV02 b.wav\n\
    #WAV03 c.wav\n#LNOBJ 02\n#LNMODE {}\n#00116:01000002\n#00216:0100000000000002\n\
    #00111:0300\n#00212:01000200\n";

#[test]
fn zero_padded_lnmode_matches_plain_value_without_kaleid_diagnostics() {
    use crate::model::LongNoteMode;
    let import = |value: &str| import_lnmode_text(&LNMODE_LNOBJ_CHART.replace("{}", value), None);
    for (plain, spellings, mode) in [
        ("1", ["01", "001", "+1"], LongNoteMode::Ln),
        ("2", ["02", "0002", "+02"], LongNoteMode::Cn),
        ("3", ["03", "003", "+3"], LongNoteMode::Hcn),
        ("4", ["04", "0004", "+4"], LongNoteMode::Hln),
    ] {
        let expected = import(plain);
        let chart = &expected.chart;
        assert_eq!(chart.metadata.long_note_mode, mode);
        assert!(chart.metadata.long_note_mode_defined);
        assert!(!chart.metadata.kaleid.partial(), "{:?}", chart.metadata.kaleid);
        assert_eq!(chart.metadata.kaleid.declared.hln, mode == LongNoteMode::Hln);
        let scratch = chart.long_notes.iter().filter(|pair| pair.lane == Lane::Scratch);
        assert_eq!(scratch.count(), 2, "#LNMODE {plain}");
        assert_eq!(chart.long_notes.len(), 3, "#LNMODE {plain}");
        for value in spellings {
            let result = import(value);
            assert_eq!(
                lnmode_interpretation(&result),
                lnmode_interpretation(&expected),
                "#LNMODE {value}"
            );
        }
    }
    // Upstream rejects these too. They keep the IR restriction and the earlier valid value.
    for value in ["0", "-1", "5", "1.0", "1 2", "x", ""] {
        let result = import(&format!("03\n#LNMODE {value}"));
        assert!(result.chart.metadata.kaleid.partial(), "#LNMODE {value}");
        assert_eq!(result.chart.metadata.long_note_mode, LongNoteMode::Hcn, "#LNMODE {value}");
    }
}

#[test]
fn zero_padded_lnmode_keeps_last_valid_declaration_across_random_branches() {
    use crate::model::LongNoteMode;
    let body = "#TITLE Lnmode\n#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n#LNOBJ 02\n";
    let notes = "#00111:01000002\n";
    for (headers, choice, mode, partial) in [
        ("#LNMODE {2}\n#LNMODE {4}\n", None, LongNoteMode::Hln, false),
        ("#LNMODE {4}\n#LNMODE {3}\n", None, LongNoteMode::Hcn, false),
        ("#LNMODE {4}\n#LNMODE 05\n", None, LongNoteMode::Hln, true),
        (
            "#LNMODE {2}\n#RANDOM 2\n#IF 1\n#LNMODE {4}\n#ENDIF\n#ENDRANDOM\n",
            Some(1),
            LongNoteMode::Hln,
            false,
        ),
        (
            "#LNMODE {2}\n#RANDOM 2\n#IF 1\n#LNMODE {4}\n#ENDIF\n#ENDRANDOM\n",
            Some(2),
            LongNoteMode::Cn,
            false,
        ),
        (
            "#RANDOM 2\n#IF 1\n#LNMODE {4}\n#ENDIF\n#ENDRANDOM\n#LNMODE {2}\n",
            Some(1),
            LongNoteMode::Cn,
            false,
        ),
        (
            "#RANDOM 2\n#IF 1\n#LNMODE {3}\n#ENDIF\n#IF 2\n#LNMODE {4}\n#ENDIF\n#ENDRANDOM\n",
            Some(2),
            LongNoteMode::Hln,
            false,
        ),
    ] {
        let source = |padded: bool| {
            let mut text = format!("{body}{headers}{notes}");
            for value in ["2", "3", "4"] {
                let spelled = if padded { format!("0{value}") } else { value.to_string() };
                text = text.replace(&format!("{{{value}}}"), &spelled);
            }
            text
        };
        let plain = import_lnmode_text(&source(false), choice);
        let padded = import_lnmode_text(&source(true), choice);
        assert_eq!(plain.chart.metadata.long_note_mode, mode, "{headers}");
        assert_eq!(plain.chart.metadata.kaleid.partial(), partial, "{headers}");
        assert_eq!(lnmode_interpretation(&padded), lnmode_interpretation(&plain), "{headers}");
    }
}

#[test]
fn integer_spellings_of_base_62_select_base62_object_ids() {
    // Lower- and upper-case IDs name different sounds only in base62. The H4 dummy note
    // sends the chart through the Kaleid passes before bms-rs.
    for kaleid in ["", "#001H4:aa\n"] {
        let source = |value: &str| {
            format!(
                "#TITLE Base\n#BPM 120\n#BASE {value}\n#WAVaa lower.wav\n#WAVAA upper.wav\n\
                 #WAVzz end.wav\n#LNOBJ zz\n#00111:aA00zz00\n#00112:AA00\n#00113:aa00\n{kaleid}"
            )
        };
        let chart_only = |result: &ImportResult| {
            let mut chart = result.chart.clone();
            chart.identity = compute_chart_identity(b"");
            chart.metadata.bms_headers.clear();
            format!("{chart:?}")
        };
        let base62 = import_lnmode_text(&source("62"), None);
        let base36 = import_lnmode_text(&source("36"), None);
        assert_ne!(chart_only(&base62), chart_only(&base36), "{kaleid}");
        assert!(!base62.chart.metadata.kaleid.partial(), "{:?}", base62.chart.metadata.kaleid);

        for value in ["062", "0062", "+62", "+062", " 62 ", "62\t"] {
            let spelled = import_lnmode_text(&source(value), None);
            assert_eq!(
                lnmode_interpretation(&spelled),
                lnmode_interpretation(&base62),
                "#BASE {value:?} {kaleid}"
            );
        }
        for value in ["", "6 2", "62.0", "620", "-62", "x62", "0x3E"] {
            let ignored = import_lnmode_text(&source(value), None);
            assert_eq!(chart_only(&ignored), chart_only(&base36), "#BASE {value:?} {kaleid}");
        }
    }
}

#[test]
fn import_records_bms_and_pms_source_formats() {
    let text = "#TITLE Source Format\n#BPM 120\n#00111:01\n";
    for (extension, expected) in [
        ("bms", crate::model::ChartSourceFormat::Bms),
        ("pms", crate::model::ChartSourceFormat::Pms),
    ] {
        let path = write_temp_file_with_ext(text, extension);
        let result = import_chart(&path, None, false).unwrap();
        assert_eq!(result.chart.metadata.source_format, expected);
        std::fs::remove_file(path).unwrap();
    }
}
