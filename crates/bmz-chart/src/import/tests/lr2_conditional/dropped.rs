//! A `#CONDITIONAL` program the import drops as invalid keeps only the common part and the DEFAULT
//! branches in the first read of LR2 too (#326): the chart is the chart written statically with them.
use super::*;

/// The chart of the import alone (no re-read for LR2).
fn import_only(text: &str) -> PlayableChart {
    import_chart_bytes_with_assets(
        Path::new("legacy.bms"),
        text.as_bytes(),
        BmsRandomSource::Lr2Seed(1),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart
}

/// The `(kind, tick)` of every note of every lane, and the number of notes.
fn shape(chart: &PlayableChart) -> (Vec<Vec<(String, i64)>>, u32) {
    let lanes = chart
        .lane_notes
        .iter()
        .map(|notes| notes.iter().map(|n| (format!("{:?}", n.kind), n.tick.0 as i64)).collect())
        .collect();
    (lanes, chart.total_notes)
}

/// The re-read chart is the static chart of the common part and the DEFAULT branches, and has the
/// notes of the import.
fn assert_reread_is_static_and_imported(text: &str, blocks: usize) -> PlayableChart {
    let imported = import_only(text);
    assert!(imported.metadata.conditional.is_none(), "the program must be dropped");
    assert!(imported.metadata.kaleid.diagnostics.iter().any(|d| !d.is_empty()));
    let reread = read(text);
    assert!(reread.metadata.conditional.is_none());
    let fixed = read(&static_text(text, &vec![None; blocks]));
    assert_eq!(describe(&reread), describe(&fixed));
    assert_eq!(shape(&reread), shape(&imported));
    reread
}

fn key(chart: &PlayableChart, lane: usize) -> usize {
    chart.lane_notes[lane].len()
}

/// D1: the example of the issue. A branch row before the evaluation position drops the program.
#[test]
fn d1_a_dropped_program_is_reread_as_the_common_part_and_the_default() {
    let text = format!(
        "{HEAD}#00418:01\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#00211:01\n#DEFAULT\n#ENDCONDITIONAL\n"
    );
    let imported = import_only(&text);
    assert!(imported.metadata.conditional.is_none());
    assert!(
        imported
            .metadata
            .kaleid
            .diagnostics
            .iter()
            .any(|d| d.contains("before its evaluation position")),
        "{:?}",
        imported.metadata.kaleid.diagnostics
    );
    let reread = assert_reread_is_static_and_imported(&text, 1);
    assert_eq!(key(&reread, 1), 0);
}

/// D2: a row in both branches is read once.
#[test]
fn d2_a_line_in_both_branches_is_read_once() {
    let text = format!(
        "{HEAD}#00418:01\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#00212:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n"
    );
    let reread = assert_reread_is_static_and_imported(&text, 1);
    assert_eq!(key(&reread, 2), 1);
    assert_eq!(key(&reread, 1), 0);
}

/// D3: the long note starts in the `#WHEN` branch and its row of the `#DEFAULT` branch has other marks.
/// Read with the `#WHEN` row, the long note paired across the branches and took the taps of the
/// common part: the first chart a search found where the re-read had fewer notes than the static
/// chart (4 against 5 on Key1). Not compared with the import: the import drops the lone mark of
/// the LN channel together with the tap under it, and OpenLR2 does not (the same as for a static
/// chart).
#[test]
fn d3_a_long_note_across_branches_keeps_the_taps() {
    let text = format!(
        "{HEAD}#00418:01\n#00211:0001010100000000\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n\
         #00111:01\n#00251:01000000\n#DEFAULT\n#00251:00000000000000000100000100000000\n\
         #ENDCONDITIONAL\n"
    );
    assert!(import_only(&text).metadata.conditional.is_none());
    let reread = read(&text);
    let fixed = read(&static_text(&text, &[None]));
    assert_eq!(describe(&reread), describe(&fixed));
    assert_eq!(reread.total_notes, fixed.total_notes);
    assert_eq!(key(&reread, 1), key(&fixed, 1));
}

/// D4: `#RANDOM` inside a dropped program, with each choice.
#[test]
fn d4_random_inside_a_dropped_program() {
    for pick in [1, 2] {
        let source = BmsRandomSource::Choices { random: vec![pick, pick, pick], switches: vec![] };
        let text = format!(
            "{HEAD}#00418:01\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#RANDOM 2\n#IF 1\n#00213:01\n#ENDIF\n#IF 2\n#00214:01\n#ENDIF\n#ENDRANDOM\n\
             #DEFAULT\n#RANDOM 2\n#IF 1\n#00215:01\n#ENDIF\n#IF 2\n#00216:01\n#ENDIF\n#ENDRANDOM\n#ENDCONDITIONAL\n"
        );
        let path = Path::new("legacy.bms");
        let mut imported = import_chart_bytes_with_assets(
            path,
            text.as_bytes(),
            source.clone(),
            AssetLookup::Declared,
        )
        .unwrap();
        assert!(imported.chart.metadata.conditional.is_none());
        apply_from_bytes(&mut imported.chart, path, text.as_bytes(), &source, None).unwrap();
        let reread = imported.chart;
        let kept = if pick == 1 { "#00215:01\n" } else { "#00216:01\n" };
        let fixed_text = format!("{HEAD}#00418:01\n{kept}");
        let mut fixed = import_chart_bytes_with_assets(
            path,
            fixed_text.as_bytes(),
            source.clone(),
            AssetLookup::Declared,
        )
        .unwrap();
        apply_from_bytes(&mut fixed.chart, path, fixed_text.as_bytes(), &source, None).unwrap();
        assert_eq!(describe(&reread), describe(&fixed.chart), "pick {pick}");
        let imported_again =
            import_chart_bytes_with_assets(path, text.as_bytes(), source, AssetLookup::Declared)
                .unwrap()
                .chart;
        assert_eq!(shape(&reread), shape(&imported_again), "pick {pick}");
    }
}

/// D5: every block of a dropped program reads its DEFAULT, also a valid block.
#[test]
fn d5_every_block_of_a_dropped_program_reads_its_default() {
    let text = format!(
        "{HEAD}#00418:01\n#CONDITIONAL 3\n#WHEN SCORE>=0\n#00312:01\n#DEFAULT\n#00313:01\n#ENDCONDITIONAL\n\
         #CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#DEFAULT\n#00115:01\n#ENDCONDITIONAL\n"
    );
    let reread = assert_reread_is_static_and_imported(&text, 2);
    assert_eq!(key(&reread, 2), 0);
    assert_eq!(key(&reread, 3), 1);
    assert_eq!(key(&reread, 5), 1);
    assert_eq!(key(&reread, 1), 0);
}

/// D6: the headers of a dropped branch are not read.
#[test]
fn d6_headers_of_a_dropped_branch_are_not_read() {
    let text = format!(
        "{HEAD}#RANK 3\n#TOTAL 300\n#00111:01\n#CONDITIONAL 1\n#WHEN SCORE>=0\n#RANK 0\n#TOTAL 999\n#00211:01\n#DEFAULT\n#ENDCONDITIONAL\n"
    );
    let imported = import_only(&text);
    assert!(imported.metadata.conditional.is_none());
    let reread = read(&text);
    assert_eq!(reread.metadata.lr2_rank, imported.metadata.lr2_rank);
    assert_eq!(reread.metadata.lr2_rank, Some(3));
    assert_eq!(reread.metadata.total, imported.metadata.total);
    assert_eq!(reread.metadata.total, Some(300.0));
    assert_eq!(describe(&reread), describe(&read(&static_text(&text, &[None]))));
}

/// D7: a UTF-8 BOM hides the first directive line; the branches are still dropped.
#[test]
fn d7_a_bom_that_hides_the_first_directive_still_drops_the_branches() {
    let body = format!(
        "#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#00211:01\n#DEFAULT\n#ENDCONDITIONAL\n{HEAD}#00418:01\n"
    );
    let text = format!("\u{feff}{body}");
    let path = Path::new("legacy.bms");
    let source = BmsRandomSource::Lr2Seed(1);
    let mut imported = import_chart_bytes_with_assets(
        path,
        text.as_bytes(),
        source.clone(),
        AssetLookup::Declared,
    )
    .unwrap();
    assert!(imported.chart.metadata.conditional.is_none());
    let before = shape(&imported.chart);
    apply_from_bytes(&mut imported.chart, path, text.as_bytes(), &source, None).unwrap();
    assert_eq!(key(&imported.chart, 1), 0);
    assert_eq!(shape(&imported.chart), before);
}

/// D8: a valid program and a static chart are read as before.
#[test]
fn d8_a_valid_program_and_a_static_chart_are_unchanged() {
    let valid = format!(
        "{HEAD}#00111:01\n#CONDITIONAL 2\n#WHEN RATE>=40\n#00312:01\n#DEFAULT\n#00313:01\n#ENDCONDITIONAL\n"
    );
    let chart = read(&valid);
    assert!(chart.metadata.conditional.as_ref().unwrap().uses_openlr2_clock());
    assert_eq!(describe(&chart), describe(&read(&static_text(&valid, &[None]))));
    let fixed = format!("{HEAD}#00111:01\n#00312:01\n#00411:0101\n");
    let chart = read(&fixed);
    assert!(chart.metadata.conditional.is_none());
    assert_eq!(key(&chart, 1), 3);
    assert_eq!(key(&chart, 2), 1);
}

/// D9: a `#DEFAULT` with notes and headers, and a `#WHEN` branch whose headers drop the program. The
/// headers read are the common part's and the DEFAULT's, not the dropped branch's.
#[test]
fn d9_headers_of_the_default_are_read_when_a_branch_header_drops_the_program() {
    let text = format!(
        "{HEAD}#00418:01\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#RANK 0\n#TOTAL 999\n#00111:01\n\
         #DEFAULT\n#RANK 2\n#TOTAL 200\n#00212:01\n#ENDCONDITIONAL\n"
    );
    let imported = assert_reread_is_static_and_imported(&text, 1);
    assert_eq!(imported.metadata.lr2_rank, Some(2));
    assert_eq!(imported.metadata.total, Some(200.0));
    let reread = read(&text);
    assert_eq!(reread.metadata.lr2_rank, Some(2));
    assert_eq!(reread.metadata.total, Some(200.0));
    assert_eq!(key(&reread, 1), 0);
    assert_eq!(key(&reread, 2), 1);
}

/// D10: CRLF line endings read as LF ones, for a dropped program with notes in both branches.
#[test]
fn d10_crlf_line_endings_are_read_like_lf() {
    let lf = format!(
        "{HEAD}#00418:01\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#00212:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n"
    );
    let crlf = lf.replace('\n', "\r\n");
    let reread = assert_reread_is_static_and_imported(&crlf, 1);
    assert_eq!(describe(&reread), describe(&read(&lf)));
    assert_eq!(key(&reread, 2), 1);
    assert_eq!(key(&reread, 1), 0);
}

/// D11: directive names are case-insensitive, in a dropped program.
#[test]
fn d11_lowercase_directive_names_drop_and_read_like_uppercase() {
    for (conditional, when, default, endconditional) in [
        ("#conditional", "#when", "#default", "#endconditional"),
        ("#Conditional", "#When", "#Default", "#EndConditional"),
    ] {
        let text = format!(
            "{HEAD}#00418:01\n{conditional} 1.9\n{when} SCORE>=0\n#00111:01\n#00211:01\n\
             {default}\n#00212:01\n{endconditional}\n"
        );
        let reread = assert_reread_is_static_and_imported(&text, 1);
        assert_eq!(key(&reread, 1), 0, "{conditional}");
        assert_eq!(key(&reread, 2), 1, "{conditional}");
    }
}

/// The chart of the import alone and the chart after the re-read of LR2, for the same bytes.
fn import_and_reread(bytes: &[u8]) -> (PlayableChart, PlayableChart) {
    let path = Path::new("legacy.bms");
    let source = BmsRandomSource::Lr2Seed(1);
    let imported =
        import_chart_bytes_with_assets(path, bytes, source.clone(), AssetLookup::Declared).unwrap();
    let mut reread = imported.chart.clone();
    apply_from_bytes(&mut reread, path, bytes, &source, None).unwrap();
    (imported.chart, reread)
}

/// D12: with a UTF-8 BOM, the rank of the select screen is the rank of the play (the import
/// reads the lines of the dropped program as OpenLR2 does).
#[test]
fn d12_a_bom_gives_the_select_screen_the_rank_of_the_play() {
    for (text, expected) in [
        (
            "#PLAYER 1\n#RANK 3\n#BPM 120\n#RANDOM 1\n#IF 1\n#ENDIF\n#00118:01\n\
             #CONDITIONAL 1.9\n#WHEN SCORE>=0\n#RANK 0\n#DEFAULT\n#ENDCONDITIONAL\n",
            Some(3),
        ),
        (
            // The BOM hides `#RANK 3` of the first line.
            "#RANK 3\n#BPM 120\n#00118:01\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#RANK 0\n\
             #DEFAULT\n#ENDCONDITIONAL\n",
            None,
        ),
    ] {
        let bytes = format!("\u{feff}{text}");
        let (imported, reread) = import_and_reread(bytes.as_bytes());
        assert!(imported.metadata.conditional.is_none(), "{text}");
        assert_eq!(imported.metadata.lr2_rank, reread.metadata.lr2_rank, "{text}");
        assert_eq!(reread.metadata.lr2_rank, expected, "{text}");
    }
}

/// D13: the same without a BOM and the same rank in a branch that stays (the DEFAULT).
#[test]
fn d13_a_bom_rank_is_read_from_the_default_branch() {
    let text = "#PLAYER 1\n#BPM 120\n#RANDOM 1\n#IF 1\n#ENDIF\n#00118:01\n#CONDITIONAL 1.9\n\
                #WHEN SCORE>=0\n#RANK 0\n#DEFAULT\n#RANK 2\n#ENDCONDITIONAL\n\
                #CONDITIONAL 1.9\n#WHEN SCORE>=0\n#RANK 1\n#DEFAULT\n#ENDCONDITIONAL\n";
    for bytes in [format!("\u{feff}{text}"), text.to_string()] {
        let (imported, reread) = import_and_reread(bytes.as_bytes());
        assert!(imported.metadata.conditional.is_none());
        assert_eq!(imported.metadata.lr2_rank, reread.metadata.lr2_rank);
        assert_eq!(reread.metadata.lr2_rank, Some(2));
    }
}

/// D14: the key mode of the re-read is the key mode of the import: a 2P channel only in a dropped
/// branch makes no double mode.
#[test]
fn d14_the_key_mode_of_a_dropped_program_is_the_key_mode_of_the_import() {
    let text = format!(
        "{HEAD}#00418:01\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#00121:01\n#DEFAULT\n\
         #00112:01\n#ENDCONDITIONAL\n"
    );
    for bytes in [text.clone(), format!("\u{feff}{text}")] {
        let (imported, reread) = import_and_reread(bytes.as_bytes());
        assert!(imported.metadata.conditional.is_none());
        assert_eq!(reread.metadata.key_mode, imported.metadata.key_mode);
        assert_eq!(shape(&reread), shape(&imported));
        assert_eq!(key(&reread, 2), 1);
    }
    // The 2P channel in the DEFAULT branch still makes the double mode, in both.
    let default_2p = text.replace("#00112:01", "#00121:01");
    let (imported, reread) = import_and_reread(default_2p.as_bytes());
    assert_eq!(reread.metadata.key_mode, imported.metadata.key_mode);
}
