use super::*;

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

fn encoded_chart(title: &str) -> String {
    format!(
        "#TITLE {title}\r\n#BPM 120\r\n#TOTAL 200\r\n#WAV01 {title}.wav\r\n#BMP01 {title}.png\r\n\
         #00111:01\r\n#00104:01\r\n"
    )
}

fn assert_encoded_chart(path: &str, bytes: &[u8], title: &str) -> Vec<ImportWarning> {
    let result = import_chart_bytes_with_assets(
        Path::new(path),
        bytes,
        BmsRandomSource::Seed(None),
        AssetLookup::Declared,
    )
    .unwrap();
    assert_eq!(result.chart.identity, compute_chart_identity(bytes));
    assert_eq!(result.chart.metadata.title, title);
    assert_eq!(result.chart.total_notes, 1);
    assert!(result.chart.sounds[0].path.ends_with(format!("{title}.wav")));
    assert!(result.chart.bga_assets[0].path.ends_with(format!("{title}.png")));
    result.warnings
}

#[test]
fn utf8_bom_preserves_the_first_command_for_utf8_and_cp932_bodies() {
    let title = "日本語の試験";
    let text = encoded_chart(title);
    for (encoding, path) in [(encoding_rs::UTF_8, "song.bms"), (encoding_rs::SHIFT_JIS, "song.pms")]
    {
        let (body, _, unmappable) = encoding.encode(&text);
        assert!(!unmappable);
        let bytes = [UTF8_BOM, &body].concat();
        let warnings = assert_encoded_chart(path, &bytes, title);
        assert!(
            !warnings
                .iter()
                .any(|warning| matches!(warning, ImportWarning::TextReplacementOccurred))
        );
    }
}

#[test]
fn resource_case_bmson_uses_the_same_sound_and_video_lookup() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("Data")).unwrap();
    for name in ["Data/Key.WAV", "Data/Clip.Mp4"] {
        std::fs::write(root.path().join(name), []).unwrap();
    }
    let bytes = br#"{"version":"1.0.0","info":{"title":"Assets","artist":"Test","genre":"Test","level":5,"init_bpm":120.0,"judge_rank":100.0,"total":200.0,"resolution":240},
        "sound_channels":[{"name":"data/key.wav","notes":[{"x":1,"y":240,"l":0,"c":false}]}],
        "bga":{"bga_header":[{"id":1,"name":"data/clip.bmp"}],"bga_events":[{"y":0,"id":1}],"layer_events":[],"poor_events":[]}}"#;
    let result = import_chart_bytes_with_assets(
        &root.path().join("test.bmson"),
        bytes,
        BmsRandomSource::Seed(None),
        AssetLookup::Resolve { warn_missing: true },
    )
    .unwrap();
    assert_eq!(result.chart.sounds.len(), 1);
    assert!(crate::sound_asset::sound_asset_exists(&result.chart.sounds[0].path));
    assert_eq!(result.chart.bga_assets[0].kind, crate::model::BgaAssetKind::Video);
    assert!(result.chart.bga_assets[0].path.is_file());
}

#[test]
fn resource_case_import_resolves_poor_layers_video_and_sound_without_false_warnings() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("Part.V2");
    std::fs::create_dir(&dir).unwrap();
    for name in ["Key.OgG", "Poor.PNG", "Layer.PnG", "Movie.Mp4"] {
        std::fs::write(dir.join(name), []).unwrap();
    }
    let bytes = b"#TITLE case\n#BPM 120\n#WAV01 part.v2\\key.wav\n#BMP00 part.v2/poor.png\n#BMP01 part.v2/movie.bmp\n#BMP02 part.v2/layer.png\n#00111:01\n#00104:01\n#00107:02\n#0010A:02\n";
    let result = import_chart_bytes_with_assets(
        &root.path().join("test.bms"),
        bytes,
        BmsRandomSource::Seed(None),
        AssetLookup::Resolve { warn_missing: true },
    )
    .unwrap();
    assert_eq!(result.chart.identity, compute_chart_identity(bytes));
    assert!(
        !result.warnings.iter().any(|w| matches!(
            w,
            ImportWarning::MissingSoundFile { .. } | ImportWarning::MissingBmpFile { .. }
        )),
        "{:?}",
        result.warnings
    );
    assert_eq!(result.chart.bga_assets.len(), 3);
    assert!(result.chart.bga_assets.iter().all(|a| a.path.is_file()));
    assert!(result.chart.bga_assets.iter().any(|a| a.kind == crate::model::BgaAssetKind::Video));
}

#[test]
fn utf16_and_utf32_both_byte_orders_import_with_and_without_bom() {
    type Encode = fn(&str) -> Vec<u8>;
    let encoders: [(Encode, &[u8]); 4] = [
        (|s| s.encode_utf16().flat_map(u16::to_le_bytes).collect(), b"\xFF\xFE"),
        (|s| s.encode_utf16().flat_map(u16::to_be_bytes).collect(), b"\xFE\xFF"),
        (|s| s.chars().flat_map(|c| (c as u32).to_le_bytes()).collect(), b"\xFF\xFE\x00\x00"),
        (|s| s.chars().flat_map(|c| (c as u32).to_be_bytes()).collect(), b"\x00\x00\xFE\xFF"),
    ];
    for (encode, bom) in encoders {
        for title in ["ASCII", "日本語🎵"] {
            let body = encode(&encoded_chart(title));
            let warnings = assert_encoded_chart("song.bms", &body, title);
            assert!(warnings.is_empty(), "{warnings:?}");

            let bytes = [bom, &body].concat();
            let warnings = assert_encoded_chart("song.bms", &bytes, title);
            assert!(warnings.is_empty(), "{warnings:?}");
        }
    }
}

#[test]
fn malformed_wide_characters_report_replacements() {
    for (bytes, expected) in [
        (&b"\xFF\xFEA\x00\x00\xD8"[..], "A�"),
        (&b"\x00\x00\xFE\xFF\x00\x00\x00A\x00\x00\xD8\x00\x00"[..], "A��"),
    ] {
        let mut warnings = Vec::new();
        assert_eq!(crate::import::decode::decode_bms_text(bytes, &mut warnings), expected);
        assert!(matches!(&warnings[..], [ImportWarning::TextReplacementOccurred]));
    }
}

#[test]
fn ms949_fallback_recovers_metadata_and_asset_references_without_redecoding_valid_cp932() {
    for (encoding, title) in [(encoding_rs::EUC_KR, "겖한글음악"), (encoding_rs::SHIFT_JIS, "ｶﾅ")]
    {
        let text = encoded_chart(title);
        let (bytes, _, unmappable) = encoding.encode(&text);
        assert!(!unmappable);
        let warnings = assert_encoded_chart("song.bms", &bytes, title);
        if encoding == encoding_rs::EUC_KR {
            assert!(
                matches!(
                    &warnings[..],
                    [ImportWarning::CjkEncodingFallback(BmsTextEncoding::Ms949)]
                ),
                "{warnings:?}"
            );
        } else {
            assert!(matches!(&warnings[..], [ImportWarning::EncodingFallback]), "{warnings:?}");
        }
    }
}

#[test]
fn chinese_fallback_recovers_text_and_asset_names_when_cp932_fails() {
    for (codec, detected, title) in [
        (encoding_rs::GBK, BmsTextEncoding::Gb18030, "喆简体音乐"),
        (encoding_rs::GB18030, BmsTextEncoding::Gb18030, "简体音乐𠀀"),
        (encoding_rs::BIG5, BmsTextEncoding::Big5, "繁體中文音樂歡迎來到台灣"),
    ] {
        let text = encoded_chart(title);
        let (body, _, unmappable) = codec.encode(&text);
        assert!(!unmappable);
        assert!(BmsTextEncoding::Cp932.decode_strict(&body).is_none());
        let warnings = assert_encoded_chart("song.bms", &body, title);
        assert!(
            matches!(&warnings[..], [ImportWarning::CjkEncodingFallback(encoding)] if *encoding == detected),
            "{warnings:?}"
        );
    }
}

#[test]
fn valid_cp932_keeps_half_width_kana_that_the_detector_guesses_as_big5() {
    let text = encoded_chart("ﾒｶﾞﾃﾞﾘｯｸ");
    let (body, _, unmappable) = encoding_rs::SHIFT_JIS.encode(&text);
    assert!(!unmappable);
    assert_encoded_chart("song.bms", &body, "ﾒｶﾞﾃﾞﾘｯｸ");
}

#[test]
fn encoding_override_keeps_importing_charts_with_invalid_bytes() {
    let text = encoded_chart("한글");
    let (body, _, unmappable) = encoding_rs::EUC_KR.encode(&text);
    assert!(!unmappable);
    // A stray byte that MS949 cannot decode, as in charts edited with mixed encodings.
    let bytes = [&b"#ARTIST \xFF\r\n"[..], &body].concat();
    let result = crate::import::import_chart_bytes_with_encoding(
        Path::new("song.bms"),
        &bytes,
        BmsRandomSource::Seed(None),
        AssetLookup::Declared,
        Some(BmsTextEncoding::Ms949),
    )
    .unwrap();
    assert_eq!(result.chart.identity, compute_chart_identity(&bytes));
    assert_eq!(result.chart.metadata.title, "한글");
    assert_eq!(result.chart.metadata.artist, "\u{FFFD}");
    assert!(
        result
            .warnings
            .iter()
            .any(|warning| matches!(warning, ImportWarning::TextReplacementOccurred))
    );
}

#[test]
fn byte_import_matches_file_import_and_keeps_raw_identity_for_all_formats() {
    let fixtures = [
        (
            "bms",
            "#RANDOM 2\n#IF 1\n#TITLE First\n#ENDIF\n#IF 2\n#TITLE Second\n#ENDIF\n#BPM 120\n#00011:01\n",
        ),
        ("pms", "#TITLE Pop\n#BPM 120\n#00011:01\n#00019:01\n"),
        (
            "bmson",
            r#"{"version":"1.0.0","info":{"title":"Bytes","artist":"Test","genre":"Test","level":5,"init_bpm":120.0,"judge_rank":100.0,"total":200.0,"resolution":240},"sound_channels":[]}"#,
        ),
    ];
    for (extension, text) in fixtures {
        let path = write_temp_file_with_ext(text, extension);
        let from_file = import_chart(&path, Some(12), false).unwrap();
        std::fs::remove_file(&path).unwrap();
        let from_bytes = import_chart_bytes_with_random_source(
            &path,
            text.as_bytes(),
            BmsRandomSource::Seed(Some(12)),
            false,
        )
        .unwrap();
        assert_eq!(from_bytes.chart.identity, compute_chart_identity(text.as_bytes()));
        assert_eq!(from_bytes.chart.identity, from_file.chart.identity);
        assert_eq!(from_bytes.chart.metadata.title, from_file.chart.metadata.title);
        assert_eq!(
            from_bytes.chart.source_key_mode().raw(),
            from_file.chart.source_key_mode().raw()
        );
        assert_eq!(from_bytes.chart.metadata.source_format, from_file.chart.metadata.source_format);
        assert_eq!(from_bytes.chart.total_notes, from_file.chart.total_notes);
        assert_eq!(from_bytes.bms_random_choices, from_file.bms_random_choices);
    }
}

#[test]
fn declared_asset_lookup_keeps_declared_bga_paths_without_probing_files() {
    let dir = tempfile::tempdir().unwrap();
    let chart = dir.path().join("song.bms");
    // Only the same-stem alternatives exist, so resolving picks them up.
    std::fs::write(dir.path().join("movie.mp4"), b"mp4").unwrap();
    std::fs::write(dir.path().join("still.png"), b"png").unwrap();
    let text = "#TITLE Assets\n#BPM 120\n#BMP01 movie.mpg\n#BMP02 still.bmp\n\
                #BMP03 missing.jpg\n#00004:010203\n#00011:01\n";
    std::fs::write(&chart, text).unwrap();
    let asset = |result: &ImportResult, key: u16| {
        let id = result.chart.bga_asset_by_bmp_key[&key];
        let asset = result.chart.bga_assets.iter().find(|asset| asset.id == id).unwrap();
        (asset.path.file_name().unwrap().to_string_lossy().into_owned(), asset.kind)
    };

    let resolved = import_chart_with_assets(
        &chart,
        BmsRandomSource::Seed(None),
        AssetLookup::Resolve { warn_missing: true },
    )
    .unwrap();
    assert_eq!(asset(&resolved, 1), ("movie.mp4".to_string(), BgaAssetKind::Video));
    assert_eq!(asset(&resolved, 2), ("still.png".to_string(), BgaAssetKind::Static));
    assert!(resolved.warnings.iter().any(|warning| matches!(
        warning,
        ImportWarning::MissingBmpFile { path } if path.ends_with("missing.jpg")
    )));

    let declared =
        import_chart_with_assets(&chart, BmsRandomSource::Seed(None), AssetLookup::Declared)
            .unwrap();
    assert_eq!(asset(&declared, 1), ("movie.mpg".to_string(), BgaAssetKind::Video));
    assert_eq!(asset(&declared, 2), ("still.bmp".to_string(), BgaAssetKind::Static));
    assert!(
        !declared
            .warnings
            .iter()
            .any(|warning| matches!(warning, ImportWarning::MissingBmpFile { .. }))
    );
    // Apart from the asset paths, the chart (all a library scan stores) is the same.
    let without_assets = |result: &ImportResult| {
        let mut chart = result.chart.clone();
        chart.bga_assets.clear();
        // A HashMap prints in arbitrary order; it is compared on its own below.
        chart.bga_asset_by_bmp_key.clear();
        format!("{chart:?}")
    };
    assert_eq!(without_assets(&declared), without_assets(&resolved));
    assert_eq!(declared.chart.bga_asset_by_bmp_key, resolved.chart.bga_asset_by_bmp_key);
}

#[test]
fn conditional_branches_reuse_import_asset_paths_after_files_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("song.bmc");
    let movie = dir.path().join("movie.mp4");
    std::fs::write(&movie, b"mp4").unwrap();
    let text = b"#BPM 120\n#BMP01 movie.mpg\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00204:01\n#DEFAULT\n#00304:01\n#ENDCONDITIONAL\n";
    let import = |assets| {
        import_chart_bytes_with_assets(&path, text, BmsRandomSource::Seed(None), assets)
            .unwrap()
            .chart
    };
    let resolved = import(AssetLookup::Resolve { warn_missing: true });
    let declared = import(AssetLookup::Declared);
    assert_eq!(resolved.bga_assets[0].path, movie);
    assert_eq!(declared.bga_assets[0].path, dir.path().join("movie.mpg"));
    // A branch must neither repeat disk probes nor change the preloaded BGA's path.
    std::fs::remove_file(&movie).unwrap();
    for chart in [resolved, declared] {
        let program = chart.metadata.conditional.as_ref().unwrap();
        for choice in [None, Some(0), Some(1)] {
            let branch = program.materialize(&[choice]).unwrap();
            assert_eq!(branch.bga_assets[0].path, chart.bga_assets[0].path);
            assert_eq!(branch.bga_assets[0].kind, chart.bga_assets[0].kind);
            assert_eq!(branch.bga_asset_by_bmp_key, chart.bga_asset_by_bmp_key);
        }
    }
}
