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
        assert_eq!(reread.source_key_mode().raw(), imported.source_key_mode().raw());
        assert_eq!(shape(&reread), shape(&imported));
        assert_eq!(key(&reread, 2), 1);
    }
    // The 2P channel in the DEFAULT branch still makes the double mode, in both.
    let default_2p = text.replace("#00112:01", "#00121:01");
    let (imported, reread) = import_and_reread(default_2p.as_bytes());
    assert_eq!(reread.source_key_mode().raw(), imported.source_key_mode().raw());
}

/// Repro 1 of the review of #335: one block spans `#IF` branches. `#IF 1` is the branch the key
/// mode scan reads, and `#RANDOM` picks `#IF 2` for `Lr2Seed(1)`. A key mode of 14K for both seeds.
const SPANNING: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#RANDOM 2\n#IF 1\n#CONDITIONAL 1.9\n\
    #WHEN SCORE>=0\n#00111:01\n#ENDIF\n#IF 2\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00112:01\n\
    #ENDIF\n#ENDRANDOM\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n#00318:01\n#00421:01\n";
const SPANNING_STATIC: &str =
    "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00318:01\n#00421:01\n";

/// Repro 2: a block in each `#IF` branch. The unselected `#IF 1` branch has a 2P channel the scan
/// does not read as a line of the DEFAULT, so 7K.
const PER_BRANCH: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#RANDOM 2\n#IF 1\n#CONDITIONAL 1.9\n\
    #WHEN SCORE>=0\n#00121:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n#ENDIF\n#IF 2\n\
    #CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n#ENDIF\n\
    #ENDRANDOM\n#00318:01\n";
const PER_BRANCH_STATIC: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00318:01\n";

/// `text` with CRLF line ends and / or a UTF-8 BOM.
fn variants(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (crlf, bom) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut text = if crlf { text.replace('\n', "\r\n") } else { text.to_string() };
        if bom {
            text.insert(0, '\u{feff}');
        }
        out.push((format!("crlf={crlf} bom={bom}"), text));
    }
    out
}

/// The import and the re-read of `bytes` with `#RANDOM` of `Lr2Seed(seed)`.
fn import_and_reread_seed(bytes: &[u8], seed: u32) -> (PlayableChart, PlayableChart) {
    let path = Path::new("legacy.bms");
    let source = BmsRandomSource::Lr2Seed(seed);
    let imported =
        import_chart_bytes_with_assets(path, bytes, source.clone(), AssetLookup::Declared).unwrap();
    let mut reread = imported.chart.clone();
    apply_from_bytes(&mut reread, path, bytes, &source, None).unwrap();
    (imported.chart, reread)
}

/// The re-read is the static chart in key mode, lanes and notes, and the notes of the import, for
/// each seed and each line ending / BOM.
fn assert_reread_matches_static(dropped: &str, fixed: &str, mode: bmz_core::lane::KeyMode) {
    for seed in [0, 1] {
        for ((label, text), (_, fixed_text)) in variants(dropped).into_iter().zip(variants(fixed)) {
            let what = format!("seed {seed} {label}");
            let (imported, reread) = import_and_reread_seed(text.as_bytes(), seed);
            let (_, fixed) = import_and_reread_seed(fixed_text.as_bytes(), seed);
            assert!(imported.metadata.conditional.is_none(), "{what}");
            assert_eq!(reread.source_key_mode().raw(), mode, "{what}");
            assert_eq!(imported.source_key_mode().raw(), mode, "{what}");
            assert_eq!(fixed.source_key_mode().raw(), mode, "{what}");
            assert_eq!(
                reread.source_key_mode().raw().active_lanes(),
                fixed.source_key_mode().raw().active_lanes(),
                "{what}"
            );
            assert_eq!(shape(&reread), shape(&fixed), "{what}");
            assert_eq!(shape(&reread), shape(&imported), "{what}");
            assert_eq!(describe(&reread), describe(&fixed), "{what}");
        }
    }
}

/// D15: a block that spans `#IF` branches keeps the pairing of `#IF` and `#ENDIF` in the key mode
/// scan, whichever branch `#RANDOM` picks (14K, all four notes).
#[test]
fn d15_a_block_spanning_if_branches_has_the_static_key_mode_for_each_seed() {
    assert_reread_matches_static(SPANNING, SPANNING_STATIC, bmz_core::lane::KeyMode::K14);
    let (_, reread) = import_and_reread_seed(SPANNING.as_bytes(), 1);
    assert_eq!(reread.total_notes, 4);
    assert_eq!(key(&reread, 2), 1);
}

/// D16: the scan reads the `#IF 1` branches, and of them only the common part and the `#DEFAULT`:
/// the `#WHEN` line of the unselected `#IF 1` branch (a 2P channel) does not make 14K.
#[test]
fn d16_the_scan_reads_only_the_common_part_and_default_of_the_if_1_branches() {
    assert_reread_matches_static(PER_BRANCH, PER_BRANCH_STATIC, bmz_core::lane::KeyMode::K7);
}

/// D17: a 2P channel in the `#DEFAULT` of an `#IF 1` branch still makes the double mode, and one
/// in the `#DEFAULT` of an `#IF 2` branch does not (the scan skips that branch).
#[test]
fn d17_a_2p_channel_in_the_default_of_the_if_1_branch_is_read() {
    let text = PER_BRANCH.replacen(
        "#00212:01\n#ENDCONDITIONAL\n#ENDIF\n#IF 2",
        "#00222:01\n#ENDCONDITIONAL\n#ENDIF\n#IF 2",
        1,
    );
    for seed in [0, 1] {
        let (_, reread) = import_and_reread_seed(text.as_bytes(), seed);
        assert_eq!(reread.source_key_mode().raw(), bmz_core::lane::KeyMode::K14, "seed {seed}");
    }
    let text = PER_BRANCH.replacen(
        "#00212:01\n#ENDCONDITIONAL\n#ENDIF\n#ENDRANDOM",
        "#00222:01\n#ENDCONDITIONAL\n#ENDIF\n#ENDRANDOM",
        1,
    );
    for seed in [0, 1] {
        let (_, reread) = import_and_reread_seed(text.as_bytes(), seed);
        assert_eq!(reread.source_key_mode().raw(), bmz_core::lane::KeyMode::K7, "seed {seed}");
    }
}

/// The key mode and lanes of the re-read are those of the normal import, for each seed, line ending
/// and BOM, and no note lies outside the enabled lanes. Returns the key mode of each seed.
fn assert_key_mode_like_import(text: &str) -> Vec<bmz_core::lane::KeyMode> {
    let mut modes = Vec::new();
    for seed in [0, 1] {
        for (label, text) in variants(text) {
            let what = format!("seed {seed} {label}");
            let (imported, reread) = import_and_reread_seed(text.as_bytes(), seed);
            assert_eq!(reread.source_key_mode().raw(), imported.source_key_mode().raw(), "{what}");
            assert_eq!(
                reread.source_key_mode().raw().active_lanes(),
                imported.source_key_mode().raw().active_lanes(),
                "{what}"
            );
            for chart in [&imported, &reread] {
                for (index, notes) in chart.lane_notes.iter().enumerate() {
                    let lane = bmz_core::lane::Lane::ALL.get(index).copied();
                    let enabled = lane.is_some_and(|lane| {
                        chart.source_key_mode().raw().active_lanes().contains(&lane)
                    });
                    assert!(notes.is_empty() || enabled, "{what}: lane {index} has notes");
                }
            }
            assert_eq!(shape(&reread), shape(&imported), "{what}");
            if label == "crlf=false bom=false" {
                modes.push(reread.source_key_mode().raw());
            }
        }
    }
    modes
}

const PREFIX: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n";

/// D18 (B1): `#ELSE` is ignored by the resolver but read by the scan: the blocks of both `#IF`
/// branches stay open for the scan under seed 1, and the notes after them stay in the lanes.
#[test]
fn d18_an_else_the_resolver_ignores_does_not_open_blocks_for_the_scan() {
    let text = format!(
        "{PREFIX}#RANDOM 2\n#IF 1\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#ELSE\n\
         #CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00112:01\n#ENDIF\n#ENDRANDOM\n#DEFAULT\n#00212:01\n\
         #ENDCONDITIONAL\n#00318:01\n#00421:01\n"
    );
    let modes = assert_key_mode_like_import(&text);
    assert_eq!(modes[1], bmz_core::lane::KeyMode::K14);
}

/// D19 (B2, B2'): lower case and indented `#RANDOM` / `#IF` / `#ENDIF` lines.
#[test]
fn d19_lower_case_and_indented_random_lines() {
    let lower = SPANNING
        .replace("#RANDOM", "#random")
        .replace("#ENDRANDOM", "#endrandom")
        .replace("#IF", "#if")
        .replace("#ENDIF", "#endif");
    let modes = assert_key_mode_like_import(&lower);
    assert_eq!(modes[1], bmz_core::lane::KeyMode::K14);
    let indented = SPANNING.replace("#IF", " #IF").replace("#ENDIF", " #ENDIF");
    let modes = assert_key_mode_like_import(&indented);
    assert_eq!(modes[1], bmz_core::lane::KeyMode::K14);
}

/// D20 (B3): `#IF 10` is read by the scan (a prefix of `#IF 1`) and chosen by no seed.
#[test]
fn d20_an_if_the_scan_reads_by_prefix_and_no_seed_selects() {
    let text = SPANNING.replace("#IF 2", "#IF 10");
    let modes = assert_key_mode_like_import(&text);
    assert_eq!(modes, vec![bmz_core::lane::KeyMode::K14; 2]);
}

/// D21 (B4): a block opened in `#IF 1` and closed inside `#IF 2`.
#[test]
fn d21_a_block_closed_in_another_if_branch() {
    let text = format!(
        "{PREFIX}#RANDOM 2\n#IF 1\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#ENDIF\n#IF 2\n\
         #00112:01\n#ENDCONDITIONAL\n#ENDIF\n#ENDRANDOM\n#00221:01\n"
    );
    let modes = assert_key_mode_like_import(&text);
    assert_eq!(modes[1], bmz_core::lane::KeyMode::K10);
}

/// D22 (R1): the program sits in the unselected `#IF 1` branch, so the resolved text has none.
#[test]
fn d22_a_program_only_in_the_unselected_if_1_branch() {
    let text = format!(
        "{PREFIX}#RANDOM 2\n#IF 1\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00121:01\n#DEFAULT\n\
         #00212:01\n#ENDCONDITIONAL\n#ENDIF\n#IF 2\n#00212:01\n#ENDIF\n#ENDRANDOM\n#00318:01\n"
    );
    let modes = assert_key_mode_like_import(&text);
    assert_eq!(modes[1], bmz_core::lane::KeyMode::K7);
}

/// D23 (R2): a block opened inside `#IF 2` and closed outside the `#RANDOM`.
#[test]
fn d23_a_block_opened_in_an_if_branch_and_closed_outside() {
    let text = format!(
        "{PREFIX}#RANDOM 2\n#IF 1\n#00112:01\n#ENDIF\n#IF 2\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n\
         #ENDIF\n#ENDRANDOM\n#00121:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n#00318:01\n"
    );
    let modes = assert_key_mode_like_import(&text);
    assert_eq!(modes[1], bmz_core::lane::KeyMode::K7);
}

/// D24 (N1): the scan cuts a line every 102,399 bytes; a piece that starts with `#` and digits is a
/// data line of its own, and its fate is the fate of its line: a 2P piece of a long line in a `#WHEN`
/// branch stays out of the key mode, one in the `#DEFAULT` branch counts.
#[test]
fn d24_the_pieces_of_a_long_line_are_scanned_like_lines() {
    let long = format!("#00111{}#00121:01\n", " ".repeat(102_399 - 6));
    let when = format!(
        "{PREFIX}#CONDITIONAL 1.9\n#WHEN SCORE>=0\n{long}#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n"
    );
    let default = format!(
        "{PREFIX}#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#DEFAULT\n{long}#ENDCONDITIONAL\n"
    );
    for (text, mode) in
        [(when, bmz_core::lane::KeyMode::K5), (default, bmz_core::lane::KeyMode::K10)]
    {
        let (_, reread) = import_and_reread_seed(text.as_bytes(), 1);
        assert_eq!(reread.source_key_mode().raw(), mode);
    }
}

/// D25 (N1): a piece of a long line that starts with `#IF 2` makes the scan skip what follows, as
/// the pieces of the line do for the scan of a chart without directives.
#[test]
fn d25_a_piece_that_starts_an_if_skips_the_following_lines() {
    let long = format!("#00111{}#IF 2\n", " ".repeat(102_399 - 6));
    let text = format!(
        "{PREFIX}#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#DEFAULT\n#ENDCONDITIONAL\n{long}#00121:01\n"
    );
    let (_, reread) = import_and_reread_seed(text.as_bytes(), 1);
    assert_eq!(reread.source_key_mode().raw(), bmz_core::lane::KeyMode::K5);
}

/// D26 (B-a): a CP932 chart whose directive lines are indented by a full-width space (`0x81 0x40`).
/// The directive is the one the import reads, so the `#WHEN` branch (2P lane 1) stays out of the key
/// mode of the re-read, for each seed. An ASCII-space indent reads the same.
#[test]
fn d26_a_full_width_indent_before_a_directive_is_read_as_the_import_reads_it() {
    for indent in ["\u{3000}", " "] {
        let text = format!(
            "#TITLE \u{65e5}\u{672c}\u{8a9e}\n#BPM 120\n#WAV01 a.wav\n#00111:01\n\
             {indent}#CONDITIONAL 1.9\n{indent}#WHEN SCORE>=0\n#00121:01\n{indent}#DEFAULT\n\
             #00212:01\n{indent}#ENDCONDITIONAL\n"
        );
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode(&text);
        for seed in 0..4 {
            let what = format!("indent {indent:?} seed {seed}");
            let (imported, reread) = import_and_reread_seed(&bytes, seed);
            assert!(imported.metadata.conditional.is_none(), "{what}");
            assert_eq!(imported.source_key_mode().raw(), bmz_core::lane::KeyMode::K5, "{what}");
            assert_eq!(reread.source_key_mode().raw(), imported.source_key_mode().raw(), "{what}");
            assert_eq!(
                reread.source_key_mode().raw().active_lanes(),
                imported.source_key_mode().raw().active_lanes(),
                "{what}"
            );
            assert_eq!(shape(&reread), shape(&imported), "{what}");
        }
    }
}

/// D27 (R-a): two runs of lines the scan reads and `#RANDOM` does not select (the unselected `#IF 1`
/// branches of two `#RANDOM`s) share no state, whatever lies between them: the key mode of the
/// re-read is the same for an empty line, a comment, a header or a whole program between them.
/// Seed 1 selects the `#IF 2` branches, so the second run (`#00121:01`, a 2P channel the scan reads
/// like a static chart's) starts from the state of the selected lines (outside every block).
#[test]
fn d27_two_unselected_runs_do_not_share_a_state_whatever_lies_between_them() {
    let real_program = "#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00212:01\n#DEFAULT\n#ENDCONDITIONAL\n";
    let chart = |mid: &str| {
        format!(
            "#BPM 120\n#WAV01 a.wav\n#00111:01\n#RANDOM 2\n#IF 1\n#CONDITIONAL 1.9\n\
             #WHEN SCORE>=0\n#00112:01\n#ENDIF\n#ENDRANDOM\n{mid}#RANDOM 2\n#IF 1\n\
             #00121:01\n#ENDIF\n#ENDRANDOM\n#00211:01\n"
        )
    };
    for seed in [0, 1] {
        let mut modes = Vec::new();
        for mid in ["", "*comment\n", "#TITLE x\n", "\n"] {
            let text = chart(mid);
            let (imported, reread) = import_and_reread_seed(text.as_bytes(), seed);
            for chart in [&imported, &reread] {
                for (index, notes) in chart.lane_notes.iter().enumerate() {
                    let lane = bmz_core::lane::Lane::ALL.get(index).copied();
                    let enabled = lane.is_some_and(|lane| {
                        chart.source_key_mode().raw().active_lanes().contains(&lane)
                    });
                    assert!(notes.is_empty() || enabled, "seed {seed} {mid:?}: lane {index}");
                }
            }
            assert_eq!(shape(&reread), shape(&imported), "seed {seed} {mid:?}");
            modes.push(reread.source_key_mode().raw());
        }
        assert!(modes.windows(2).all(|pair| pair[0] == pair[1]), "seed {seed}: {modes:?}");
        // Seed 0 selects the `#IF 1` branch with the block, which the import drops with it.
        let expected =
            if seed == 0 { bmz_core::lane::KeyMode::K5 } else { bmz_core::lane::KeyMode::K10 };
        assert_eq!(modes[0], expected, "seed {seed}");
        // A real dropped program between the runs: still the same as the import in lanes and notes.
        let (imported, reread) = import_and_reread_seed(chart(real_program).as_bytes(), seed);
        assert_eq!(shape(&reread), shape(&imported), "seed {seed} program");
        let lanes = reread.source_key_mode().raw().active_lanes();
        for (index, notes) in reread.lane_notes.iter().enumerate() {
            let lane = bmz_core::lane::Lane::ALL.get(index).copied();
            assert!(notes.is_empty() || lane.is_some_and(|lane| lanes.contains(&lane)));
        }
    }
}

/// D28 (R-b): a UTF-8 BOM and a first line longer than the scan's piece: only the first piece is
/// hidden by the BOM, the data line that starts the second piece counts (7 keys), with a directive
/// elsewhere in the file as without.
#[test]
fn d28_a_bom_hides_only_the_first_piece_of_a_long_first_line() {
    let first = format!("*x{}#00118:01\n", "x".repeat(102_399 - 4 - 1));
    let plain = format!("\u{feff}{first}#BPM 120\n#WAV01 a.wav\n#00111:01\n");
    let with_directive = format!(
        "{plain}#00411:01\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#DEFAULT\n#ENDCONDITIONAL\n"
    );
    for text in [&plain, &with_directive] {
        for seed in [0, 1] {
            // The scan reads the second piece; the import (which is not the scan) does not.
            let (imported, reread) = import_and_reread_seed(text.as_bytes(), seed);
            assert!(text == &plain || imported.metadata.conditional.is_none(), "seed {seed}");
            assert_eq!(reread.source_key_mode().raw(), bmz_core::lane::KeyMode::K7, "seed {seed}");
        }
    }
}

/// The chart of the owner's second repro (`PER_BRANCH`) with the `#IF 1` block as `block`.
fn per_branch_with(block: &str) -> String {
    format!(
        "#BPM 120\n#WAV01 a.wav\n#00111:01\n#RANDOM 2\n#IF 1\n{block}#ENDIF\n#IF 2\n\
         #CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00111:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n\
         #ENDIF\n#ENDRANDOM\n#00318:01\n"
    )
}

/// D29 (review of #335, 1): `#ELSEWHEN` is a `#CONDITIONAL` directive, not the `#ELSE` of `#RANDOM`.
/// It does not end the run of unselected lines, so the 2P channel in its branch (read by the scan
/// from the unselected `#IF 1`, but not a line of the DEFAULT) stays out of the key mode: 7K for
/// both seeds, the notes of the import, for each line ending and BOM.
#[test]
fn d29_an_elsewhen_does_not_reset_the_state_of_the_key_mode_scan() {
    let text = per_branch_with(
        "#CONDITIONAL 1.9\n#WHEN SCORE>=100\n#00111:01\n#ELSEWHEN SCORE>=0\n#00121:01\n\
         #DEFAULT\n#00212:01\n#ENDCONDITIONAL\n",
    );
    for seed in [0, 1] {
        let (imported, _) = import_and_reread_seed(text.as_bytes(), seed);
        assert!(imported.metadata.conditional.is_none(), "seed {seed}");
        assert_eq!(imported.source_key_mode().raw(), bmz_core::lane::KeyMode::K7, "seed {seed}");
    }
    let modes = assert_key_mode_like_import(&text);
    assert_eq!(modes, [bmz_core::lane::KeyMode::K7; 2]);
    assert_reread_matches_static(&text, PER_BRANCH_STATIC, bmz_core::lane::KeyMode::K7);
}

/// D30: `#ELSEWHEN` in lower case, mixed case and indented is no control line of `#RANDOM` either.
#[test]
fn d30_conditional_directives_that_start_like_random_controls_are_not_controls() {
    for elsewhen in ["#ELSEWHEN SCORE>=0", "#elsewhen SCORE>=0", "  #ElseWhen SCORE>=0"] {
        let text = per_branch_with(&format!(
            "#CONDITIONAL 1.9\n#WHEN SCORE>=100\n#00111:01\n{elsewhen}\n#00121:01\n\
             #DEFAULT\n#00212:01\n#ENDCONDITIONAL\n"
        ));
        let modes = assert_key_mode_like_import(&text);
        assert_eq!(modes, [bmz_core::lane::KeyMode::K7; 2], "{elsewhen}");
    }
}

/// The bytes of the owner's BOM + CP932 repro: a UTF-8 BOM, a full-width space (`0x81 0x40`) and
/// `#CONDITIONAL` on the first line.
fn bom_full_width_chart() -> Vec<u8> {
    let mut bytes = vec![0xEF, 0xBB, 0xBF, 0x81, 0x40];
    bytes.extend_from_slice(
        b"#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#00121:01\n#RANK 0\n#TOTAL 999\n#DEFAULT\n\
          #00212:01\n#ENDCONDITIONAL\n#BPM 120\n#WAV01 a.wav\n#00318:01\n",
    );
    bytes
}

/// D31 (review of #335, 2): a UTF-8 BOM hides the first line from LR2, and when that line is
/// indented by a CP932 full-width space its directive is the one the import reads: the `#WHEN`
/// branch (`#00121:01`, `#RANK 0`, `#TOTAL 999`) stays out of the re-read as of the import: 7K, two
/// notes, the rank and the total of the import (the DEFAULT / the file's, not the branch's).
#[test]
fn d31_a_bom_hidden_first_line_with_a_full_width_indent_is_read_as_the_import_reads_it() {
    let bytes = bom_full_width_chart();
    for seed in [0, 1] {
        let (imported, reread) = import_and_reread_seed(&bytes, seed);
        assert!(imported.metadata.conditional.is_none(), "seed {seed}");
        assert_eq!(imported.source_key_mode().raw(), bmz_core::lane::KeyMode::K7, "seed {seed}");
        assert_eq!(imported.total_notes, 2, "seed {seed}");
        assert_eq!(reread.source_key_mode().raw(), bmz_core::lane::KeyMode::K7, "seed {seed}");
        assert_eq!(reread.total_notes, 2, "seed {seed}");
        assert_eq!(shape(&reread), shape(&imported), "seed {seed}");
        assert_eq!(reread.metadata.lr2_rank, imported.metadata.lr2_rank, "seed {seed}");
        assert_eq!(reread.metadata.total, imported.metadata.total, "seed {seed}");
        assert_eq!(reread.metadata.lr2_rank, None, "seed {seed}");
        assert_eq!(reread.metadata.total, None, "seed {seed}");
        assert_eq!(key(&reread, 1), 0, "seed {seed}");
    }
}

/// The `#WHEN` branch of the `#IF 1` block with its 2P note `#00121:01` between `before` and
/// `after` (lines the resolver skips without changing the `#IF` state).
fn wrapped_when_block(before: &str, after: &str) -> String {
    per_branch_with(&format!(
        "#CONDITIONAL 1.9\n#WHEN SCORE>=0\n{before}#00121:01\n{after}#DEFAULT\n#00212:01\n\
         #ENDCONDITIONAL\n"
    ))
}

/// D32 (review of #335, P2): the owner's chart. `#SWITCH` / `#CASE` / `#ENDSW` around the 2P note
/// in the dropped `#WHEN` are lines the resolver skips without moving its `#IF` state, so the note
/// stays out of the key mode scan: 7K for both seeds, three notes, as the normal import reads it,
/// for each line ending and BOM.
#[test]
fn d32_a_switch_around_a_dropped_branch_note_keeps_the_state_of_the_key_mode_scan() {
    let text = wrapped_when_block("#SWITCH 1\n#CASE 1\n", "#ENDSW\n");
    for seed in [0, 1] {
        let (imported, reread) = import_and_reread_seed(text.as_bytes(), seed);
        assert!(imported.metadata.conditional.is_none(), "seed {seed}");
        assert_eq!(imported.source_key_mode().raw(), bmz_core::lane::KeyMode::K7, "seed {seed}");
        assert_eq!(reread.source_key_mode().raw(), bmz_core::lane::KeyMode::K7, "seed {seed}");
        assert_eq!(reread.total_notes, 3, "seed {seed}");
        assert_eq!(imported.total_notes, 3, "seed {seed}");
    }
    let modes = assert_key_mode_like_import(&text);
    assert_eq!(modes, [bmz_core::lane::KeyMode::K7; 2]);
    assert_reread_matches_static(&text, PER_BRANCH_STATIC, bmz_core::lane::KeyMode::K7);
}

/// D33: every other line the resolver skips (or ignores) without moving its `#IF` state, in any
/// case and indented, leaves the state of the scan alone too: 7K and the notes of the import.
#[test]
fn d33_lines_the_resolver_skips_do_not_reset_the_state_of_the_key_mode_scan() {
    let wraps = [
        ("#SETSWITCH 1\n", ""),
        ("#SKIP\n", ""),
        ("#DEF\n", ""),
        ("#SETRANDOM 1\n", ""),
        ("#ENDRANDOM\n", ""),
        ("#ELSE\n", ""),
        ("#ELSEIF 1\n", ""),
        ("#END IF\n", ""),
        ("#END RANDOM\n", ""),
        ("#SWITCH 1\n#CASE 1\n#SKIP\n#CASE 2\n#DEF\n", "#ENDSWITCH\n"),
        ("#switch 1\n#case 1\n", "#endsw\n"),
        ("  #Switch 1\n  #Case 1\n", "  #EndSw\n"),
        ("#IF x\n", ""),
        ("  #if abc\n", ""),
    ];
    for (before, after) in wraps {
        let text = wrapped_when_block(before, after);
        let modes = assert_key_mode_like_import(&text);
        assert_eq!(modes, [bmz_core::lane::KeyMode::K7; 2], "{before:?}");
        assert_reread_matches_static(&text, PER_BRANCH_STATIC, bmz_core::lane::KeyMode::K7);
    }
}

/// D34: OpenLR2's S-RANDOM of a chart whose program was dropped sees the narrowed key mode, not
/// the one of the whole file. The dropped `#WHEN` of the unselected `#IF 1` has a 7-key note; the
/// chart in play is 5K, so its notes go on the lanes the static 5K chart gives them.
#[test]
fn d34_s_random_places_a_dropped_program_on_the_lanes_of_the_static_chart() {
    let notes: String = (1..=12).map(|m| format!("#{m:03}11:01\n#{m:03}12:0001\n")).collect();
    let fixed = format!("#BPM 120\n#WAV01 a.wav\n{notes}");
    let dropped = format!(
        "{fixed}#RANDOM 2\n#IF 1\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#02018:01\n#ENDCONDITIONAL\n\
         #ENDIF\n#ENDRANDOM\n"
    );
    let path = Path::new("legacy.bms");
    let placed = |text: &str, seed: u32| {
        let source = BmsRandomSource::Lr2Seed(seed);
        let mut chart = import_chart_bytes_with_assets(
            path,
            text.as_bytes(),
            source.clone(),
            AssetLookup::Declared,
        )
        .unwrap()
        .chart;
        assert!(chart.metadata.conditional.is_none(), "seed {seed}");
        let mut placement = crate::import::openlr2::Lr2Placement {
            rng: crate::lr2_random::Lr2Mt19937::new(1),
            s_random: [true, false],
            scratch: [false; 2],
            dp_flip: false,
            pms_table: None,
        };
        let outcome = crate::import::openlr2::apply_from_bytes_placed(
            &mut chart,
            path,
            text.as_bytes(),
            &source,
            None,
            Some(&mut placement),
        )
        .unwrap();
        assert_eq!(outcome, crate::import::openlr2::PlacementOutcome::Placed, "seed {seed}");
        assert_eq!(chart.source_key_mode().raw(), bmz_core::lane::KeyMode::K5, "seed {seed}");
        chart
    };
    // Seed 1 draws `#IF 2`, so the program is only in the branch the scan reads.
    let (chart, expected) = (placed(&dropped, 1), placed(&fixed, 1));
    assert_eq!(chart.total_notes, 24);
    assert_eq!(shape(&chart), shape(&expected));
}
