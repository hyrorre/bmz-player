//! A dynamic `#CONDITIONAL` read for LR2 takes OpenLR2's clock in every branch: the chart of a
//! choice of branches is the chart written statically with those branches.
use std::path::Path;

use crate::import::{
    AssetLookup, BmsRandomSource, import_chart_bytes_with_assets,
    openlr2::{apply_from_bytes, keeps_bmz_clock},
};
use crate::model::PlayableChart;

mod dropped;

fn read_as(text: &str, name: &str) -> PlayableChart {
    let path = Path::new(name);
    let source = BmsRandomSource::Lr2Seed(1);
    let mut imported = import_chart_bytes_with_assets(
        path,
        text.as_bytes(),
        source.clone(),
        AssetLookup::Declared,
    )
    .unwrap();
    apply_from_bytes(&mut imported.chart, path, text.as_bytes(), &source, None).unwrap();
    imported.chart
}

fn read(text: &str) -> PlayableChart {
    read_as(text, "legacy.bms")
}

/// The text of the chart written statically with the branches `choices` select (`None` is the
/// DEFAULT): the directive lines and the other branches' lines are left out.
fn static_text(text: &str, choices: &[Option<usize>]) -> String {
    let mut out = String::new();
    let mut block: i64 = -1;
    let mut branch: Option<usize> = None;
    let mut branches: Vec<usize> = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let command = line.trim().trim_start_matches('#').split_whitespace().next().unwrap_or("");
        match command.to_ascii_uppercase().as_str() {
            "CONDITIONAL" => {
                block += 1;
                branches.push(0);
                inside = true;
                branch = None;
            }
            "WHEN" | "ELSEWHEN" | "DEFAULT" => {
                let count = branches.last_mut().unwrap();
                branch = Some(*count);
                *count += 1;
            }
            "ENDCONDITIONAL" => {
                inside = false;
                branch = None;
            }
            _ => {
                if inside {
                    // The default is the last branch: count it from the whole text.
                    let chosen = choices.get(block as usize).copied().flatten();
                    let wanted = chosen.unwrap_or_else(|| default_branch(text, block as usize));
                    if branch == Some(wanted) {
                        out.push_str(line);
                        out.push('\n');
                    }
                } else {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
    out
}

/// The index of the DEFAULT branch of the `block`-th block of the text.
fn default_branch(text: &str, block: usize) -> usize {
    let mut current: i64 = -1;
    let mut count = 0;
    for line in text.lines() {
        let command = line.trim().trim_start_matches('#').split_whitespace().next().unwrap_or("");
        match command.to_ascii_uppercase().as_str() {
            "CONDITIONAL" => {
                current += 1;
                count = 0;
            }
            "WHEN" | "ELSEWHEN" if current == block as i64 => count += 1,
            "DEFAULT" if current == block as i64 => return count,
            _ => {}
        }
    }
    unreachable!("no DEFAULT in block {block}")
}

/// What "the same chart" means: every time and the order of the lanes, not the note IDs.
fn describe(chart: &PlayableChart) -> String {
    let mut out = String::new();
    for (lane, notes) in chart.lane_notes.iter().enumerate() {
        for note in notes {
            let ms = chart
                .metadata
                .legacy_note_ms
                .as_ref()
                .and_then(|table| table.get(&note.id))
                .map(|ms| ms.to_bits());
            out.push_str(&format!(
                "n{lane} {:?} {} {} {} {:?} {:?} {:?} {:?}\n",
                note.kind,
                note.time.0,
                note.tick.0,
                note.sub_tick,
                note.sound,
                note.layered_sounds,
                note.damage,
                ms
            ));
        }
    }
    let mut pairs: Vec<_> = chart
        .long_notes
        .iter()
        .map(|p| {
            format!(
                "l{:?} {} {} {} {} {:?} {:?} {:?} {}..{}",
                p.lane,
                p.start_time.0,
                p.end_time.0,
                p.start_tick.0,
                p.end_tick.0,
                p.mode,
                p.style,
                p.sound,
                p.start_sub_tick,
                p.end_sub_tick
            )
        })
        .collect();
    pairs.sort();
    out.push_str(&pairs.join("\n"));
    out.push_str(&format!(
        "\nbgm {:?}\nbga {:?}\ntiming {:?}\ntotal_notes {} end {} margin {} runtime {:?} \
         rank {:?} total {:?} key_mode {:?}\n",
        chart.bgm_events,
        chart.bga_events,
        chart.timing_events,
        chart.total_notes,
        chart.end_time.0,
        chart.metadata.start_note_margin.0,
        chart.metadata.legacy_song_runtime_ms.map(f64::to_bits),
        chart.metadata.judge_rank,
        chart.metadata.total,
        chart.source_key_mode().raw(),
    ));
    out
}

/// The bar lines of the static chart are the first of the branch's: the branch can have bar lines
/// after them, as far as its program reaches (BMZ's own clock has them too).
fn assert_bars(branch: &PlayableChart, fixed: &PlayableChart) {
    assert!(branch.bar_lines.len() >= fixed.bar_lines.len());
    assert_eq!(&branch.bar_lines[..fixed.bar_lines.len()], &fixed.bar_lines[..]);
}

/// Every choice of branches: the dynamic chart's branch is the static chart of its text.
fn assert_every_choice_is_static(text: &str) {
    let dynamic = read(text);
    let program = dynamic.metadata.conditional.clone().expect("a dynamic chart");
    assert!(program.uses_openlr2_clock());
    assert!(!keeps_bmz_clock(&dynamic));
    let counts: Vec<usize> =
        (0..program.blocks.len()).map(|block| program.blocks[block].conditions.len() + 1).collect();
    let mut choice = vec![0usize; counts.len()];
    loop {
        let choices: Vec<Option<usize>> = choice
            .iter()
            .zip(&program.blocks)
            .map(|(&c, block)| (c < block.conditions.len()).then_some(c))
            .collect();
        let branch = program.materialize(&choices).unwrap();
        let fixed = read(&static_text(text, &choices));
        assert_eq!(describe(&branch), describe(&fixed), "choices {choices:?}");
        assert_bars(&branch, &fixed);
        // Another materialization of the same choice is the same chart.
        assert_eq!(describe(&branch), describe(&program.materialize(&choices).unwrap()));
        // The evaluation time of a block is where the text puts its position.
        let mut next = 0;
        while next < choice.len() {
            choice[next] += 1;
            if choice[next] < counts[next] {
                break;
            }
            choice[next] = 0;
            next += 1;
        }
        if next == choice.len() {
            break;
        }
    }
    // The chart the program holds is the DEFAULT branch.
    let defaults = vec![None; program.blocks.len()];
    let fixed = read(&static_text(text, &defaults));
    assert_eq!(describe(&dynamic), describe(&fixed));
    assert_bars(&dynamic, &fixed);
}

const HEAD: &str = "#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n#WAV03 c.wav\n#BPM01 180\n#BPM02 90\n#STOP01 96\n#STOP02 48\n";

/// A1: the dynamic chart keeps its program and the DEFAULT branch is the static chart.
#[test]
fn a1_a_dynamic_conditional_takes_openlr2s_clock_in_its_default_branch() {
    let text = format!(
        "{HEAD}#00111:01\n#CONDITIONAL 2\n#WHEN RATE>=40\n#00312:01\n#DEFAULT\n#00313:01\n#ENDCONDITIONAL\n"
    );
    let chart = read(&text);
    assert!(chart.metadata.conditional.is_some());
    assert!(chart.metadata.conditional.as_ref().unwrap().uses_openlr2_clock());
    assert!(!keeps_bmz_clock(&chart));
    assert!(chart.metadata.legacy_note_ms.is_some());
    assert_eq!(chart.total_notes, 2);
    assert_every_choice_is_static(&text);
}

/// A2: BPM changes in the common part and in the branches, with both channels.
#[test]
fn a2_bpm_changes_in_the_common_part_and_the_branches() {
    let text = format!(
        "{HEAD}#00103:0078\n#00111:01\n#00208:00010000\n#00211:01\n#CONDITIONAL 3\n#WHEN RATE>=40\n#00303:0090\n#00308:00020000\n#00311:0101\n#00411:01\n#ELSEWHEN SCORE>=1\n#00308:01\n#00311:01\n#DEFAULT\n#00311:01\n#00403:00F0\n#ENDCONDITIONAL\n#00511:01\n"
    );
    assert_every_choice_is_static(&text);
}

/// A3: STOPs in the common part and the branches, and one that a branch puts at the position of
/// the common part's (the later line wins).
#[test]
fn a3_stops_in_the_common_part_and_the_branches() {
    let text = format!(
        "{HEAD}#00209:01\n#00111:01\n#CONDITIONAL 3\n#WHEN RATE>=40\n#00309:0200\n#00311:01\n#00409:01\n#DEFAULT\n#00309:01\n#00311:01\n#ENDCONDITIONAL\n#00309:0001\n#00511:01\n"
    );
    assert_every_choice_is_static(&text);
}

/// A4: measure lengths in the common part and in the branches, with a 1/100000 grain.
#[test]
fn a4_measure_lengths_in_the_common_part_and_the_branches() {
    let text = format!(
        "{HEAD}#00102:0.5\n#00111:01\n#CONDITIONAL 2\n#WHEN RATE>=40\n#00302:0.75\n#00311:0101\n#00402:1.50025\n#DEFAULT\n#00302:1.5\n#00311:01\n#ENDCONDITIONAL\n#00511:01\n#00602:0.5\n#00611:01\n"
    );
    assert_every_choice_is_static(&text);
}

/// A5: long notes: channel pairs, `#LNOBJ`, a common start with a branch's end and a common note
/// inside a branch's long note.
#[test]
fn a5_long_notes_across_the_common_part_and_the_branches() {
    let text = format!(
        "{HEAD}#LNOBJ ZZ\n#00151:01\n#00251:01\n#00311:01\n#00411:01\n#CONDITIONAL 3\n#WHEN RATE>=40\n#00351:0100\n#00412:ZZ\n#00311:0101\n#00512:01ZZ\n#DEFAULT\n#00311:ZZ\n#00451:01\n#ENDCONDITIONAL\n#00412:01\n#00613:01\n"
    );
    assert_every_choice_is_static(&text);
}

/// A5 (the pair of a common start and a branch's end): the head is before the evaluation, the end
/// is in the branch after it. OpenLR2 pairs them in the static chart of that branch.
#[test]
fn a5b_a_common_long_note_start_pairs_with_a_branch_end() {
    let text = format!(
        "{HEAD}#LNOBJ ZZ\n#00111:0100\n#CONDITIONAL 0.7503\n#WHEN RATE>=40\n#00211:ZZ\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n#00311:01\n"
    );
    assert_every_choice_is_static(&text);
}

/// A6: notes less than a millisecond apart on one lane, in the common part and in a branch.
#[test]
fn a6_notes_less_than_a_millisecond_apart() {
    let dense = format!("0101{}", "00".repeat(2000));
    let text = format!(
        "{HEAD}#BPM 240\n#00111:{dense}\n#00211:{dense}\n#CONDITIONAL 2\n#WHEN RATE>=40\n#00311:{dense}\n#00312:{dense}\n#00403:00F0\n#DEFAULT\n#00311:01\n#ENDCONDITIONAL\n#00511:01\n"
    );
    assert_every_choice_is_static(&text);
}

/// A7 / A8: blocks whose time depends on the branches before them; `#BASE 62` and mines after it.
#[test]
fn a7_later_blocks_follow_the_branches_before_them() {
    let text = format!(
        "{HEAD}#00111:01\n#CONDITIONAL 1\n#WHEN RATE>=40\n#00103:0078\n#00208:0001\n#00209:01\n#00202:0.5\n#DEFAULT\n#00211:01\n#ENDCONDITIONAL\n#CONDITIONAL 3\n#WHEN RATE>=40\n#00311:0202\n#00312:01\n#DEFAULT\n#00403:00F0\n#00411:01\n#ENDCONDITIONAL\n#CONDITIONAL 5\n#WHEN SCORE>=1\n#00511:01\n#DEFAULT\n#00609:01\n#00611:01\n#ENDCONDITIONAL\n"
    );
    assert_every_choice_is_static(&text);
    let dynamic = read(&text);
    let program = dynamic.metadata.conditional.clone().unwrap();
    let times = |choices: &[Option<usize>]| {
        program.materialize(choices).unwrap().metadata.conditional_evaluation_times
    };
    let first = times(&[Some(0), None, None]);
    let second = times(&[None, None, None]);
    assert_ne!(first[1], second[1]);
    assert_ne!(first[2], second[2]);
    // The time is that of the position in the static chart's clock, cut to a microsecond.
    let fixed = read(&static_text(&text, &[Some(0), None, None]));
    let branch = program.materialize(&[Some(0), None, None]).unwrap();
    let measure =
        |index: usize| branch.bar_lines.iter().find(|b| b.measure == index as u32).unwrap();
    assert_eq!(first[1], measure(3).time);
    assert_eq!(first[2], measure(5).time);
    assert_eq!(fixed.bar_lines[3].time, measure(3).time);
}

#[test]
fn a8_mines_and_lower_case_ids_after_base_62() {
    let text = "#BPM 120\n#WAV01 a.wav\n#BASE 62\n#00111:01\n#CONDITIONAL 2\n#WHEN RATE>=40\n#002D1:0a\n#00311:0a\n#00411:01\n#DEFAULT\n#002D1:0Z\n#00311:0Z\n#ENDCONDITIONAL\n#00511:0a\n";
    assert_every_choice_is_static(text);
    let dynamic = read(text);
    let program = dynamic.metadata.conditional.clone().unwrap();
    let chart = program.materialize(&[Some(0)]).unwrap();
    let mine = chart.lane_notes.iter().flatten().find(|n| n.kind == crate::model::NoteKind::Mine);
    assert!(mine.is_some());
}

/// A9 / A10: no start margin, and the origin shift (a note at 0 moves everything a measure).
#[test]
fn a9_a10_the_start_margin_and_the_origin_shift() {
    let plain = format!(
        "{HEAD}#00101:01\n#00111:01\n#CONDITIONAL 2\n#WHEN RATE>=40\n#00211:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n"
    );
    let dynamic = read(&plain);
    assert_eq!(dynamic.metadata.start_note_margin.0, 0);
    assert_eq!(dynamic.metadata.conditional.as_ref().unwrap().margin.0, 0);
    assert_every_choice_is_static(&plain);
    // The common part has a note at the very start.
    let shifted = format!(
        "{HEAD}#00011:01\n#CONDITIONAL 2\n#WHEN RATE>=40\n#00211:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n"
    );
    let chart = read(&shifted);
    assert_ne!(chart.metadata.start_note_margin.0, 0);
    let program = chart.metadata.conditional.clone().unwrap();
    assert_eq!(chart.metadata.conditional_evaluation_times[0].0, 6_000_000);
    assert_eq!(
        program.materialize(&[Some(0)]).unwrap().metadata.start_note_margin,
        chart.metadata.start_note_margin
    );
    assert_every_choice_is_static(&shifted);
    // Only a branch of a block at position 0 puts a note at the very start.
    let branch_shift = format!(
        "{HEAD}#00111:01\n#CONDITIONAL 0\n#WHEN RATE>=40\n#00011:01\n#DEFAULT\n#00012:01\n#ENDCONDITIONAL\n"
    );
    let chart = read(&branch_shift);
    assert_eq!(chart.metadata.conditional_evaluation_times[0].0, 0);
    let program = chart.metadata.conditional.clone().unwrap();
    assert_eq!(
        program.materialize(&[Some(0)]).unwrap().metadata.conditional_evaluation_times[0].0,
        0
    );
    assert_every_choice_is_static(&branch_shift);
    // Only DEFAULT does.
    let default_shift = format!(
        "{HEAD}#00111:01\n#CONDITIONAL 0\n#WHEN RATE>=40\n#00211:01\n#DEFAULT\n#00011:01\n#ENDCONDITIONAL\n"
    );
    assert_every_choice_is_static(&default_shift);
}

/// A11 / A12: a note of the common part has one ID in every branch, no ID is used twice, the exact
/// times are keyed by those IDs, and the BGM keys follow the events.
#[test]
fn a11_a12_ids_and_bgm_keys_are_the_same_in_every_branch() {
    let text = format!(
        "{HEAD}#00111:01\n#00201:0102\n#00111:0001\n#00151:01\n#00251:01\n#001D1:0300\n#CONDITIONAL 2\n#WHEN RATE>=40\n#00311:0102\n#00301:03\n#00351:01\n#DEFAULT\n#00311:02\n#00301:02\n#ENDCONDITIONAL\n#00411:01\n#001F1:0100\n#001H2:0001\n"
    );
    let dynamic = read(&text);
    let program = dynamic.metadata.conditional.clone().unwrap();
    let selected = program.materialize(&[Some(0)]).unwrap();
    for chart in [&dynamic, &selected] {
        let ids: Vec<_> = chart.lane_notes.iter().flatten().map(|n| n.id).collect();
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(ids.len(), unique.len(), "IDs are not unique");
        let table = chart.metadata.legacy_note_ms.as_ref().unwrap();
        assert!(table.keys().all(|id| ids.contains(id)));
        assert_eq!(chart.bgm_events.len(), chart.metadata.conditional_bgm_keys.len());
    }
    // The common notes: the same lane and tick, the same ID.
    let by_place = |chart: &PlayableChart| {
        chart
            .lane_notes
            .iter()
            .flatten()
            .map(|n| ((n.lane, n.tick.0, n.sub_tick, format!("{:?}", n.kind)), n.id))
            .collect::<std::collections::HashMap<_, _>>()
    };
    let (a, b) = (by_place(&dynamic), by_place(&selected));
    let common: Vec<_> = a.keys().filter(|k| b.contains_key(*k)).collect();
    assert!(common.len() >= 4, "{common:?}");
    for key in common {
        assert_eq!(a[key], b[key], "{key:?}");
    }
    // A BGM at the same place has the same key in both.
    let keys = |chart: &PlayableChart| {
        chart
            .bgm_events
            .iter()
            .zip(&chart.metadata.conditional_bgm_keys)
            .map(|(event, key)| (event.tick.0, event.sound.0, *key))
            .collect::<std::collections::HashSet<_>>()
    };
    assert!(keys(&dynamic).intersection(&keys(&selected)).count() >= 2);
}

/// A13: the BMZ extension notes keep their IDs and match the static chart.
#[test]
fn a13_extension_notes_in_the_common_part_and_the_branches() {
    let text = format!(
        "{HEAD}#00111:01\n#001F1:0100\n#001H1:0001\n#001J1:0100\n#00251:01\n#CONDITIONAL 2\n#WHEN RATE>=40\n#003F1:01\n#00336:01\n#00311:01\n#DEFAULT\n#003H1:01\n#00311:02\n#ENDCONDITIONAL\n#004F2:01\n#004H2:0100\n"
    );
    assert_every_choice_is_static(&text);
    let dynamic = read(&text);
    let program = dynamic.metadata.conditional.clone().unwrap();
    // The IDs of the extension notes are the ones BMZ's clock gives them.
    let bmz = program.materialize_without_openlr2_for_test(&[Some(0)]);
    let lr2 = program.materialize(&[Some(0)]).unwrap();
    let ext = |chart: &PlayableChart| {
        chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|n| {
                !matches!(
                    n.kind,
                    crate::model::NoteKind::Tap
                        | crate::model::NoteKind::LongStart
                        | crate::model::NoteKind::LongEnd
                        | crate::model::NoteKind::Mine
                )
            })
            .map(|n| (n.lane.index(), format!("{:?}", n.kind), n.id.0))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert_eq!(ext(&bmz), ext(&lr2));
}

/// Both native nine-key formats use the LR2 clock and channel mapping in every branch.
#[test]
fn a14_pms_and_dsc_read_the_selected_branch_as_a_static_nine_key_chart() {
    let text = "#BPM 120\n#WAV01 a.wav\n#BPM01 180\n#00111:01\n#CONDITIONAL 2\n#WHEN RATE>=40\n#00208:01\n#00224:01\n#DEFAULT\n#00225:01\n#ENDCONDITIONAL\n#00411:01\n";
    for (name, body) in
        [("legacy.pms", text.to_string()), ("legacy.bms", format!("#FP/DSC\n{text}"))]
    {
        let dynamic = read_as(&body, name);
        let program = dynamic.metadata.conditional.as_ref().unwrap();
        assert!(!keeps_bmz_clock(&dynamic));
        for (choices, lane) in
            [(vec![Some(0)], bmz_core::lane::Lane::Key8), (vec![None], bmz_core::lane::Lane::Key9)]
        {
            let branch = program.materialize(&choices).unwrap();
            let fixed = read_as(&static_text(&body, &choices), name);
            assert_eq!(describe(&branch), describe(&fixed), "{name} {choices:?}");
            assert_eq!(branch.source_key_mode().raw(), bmz_core::lane::KeyMode::K9);
            assert_eq!(branch.notes_for_lane(lane).len(), 1);
            assert!(branch.metadata.legacy_note_ms.is_some());
        }
    }
}

/// A15 / A16: BMSON and a program whose text does not show its structure keep BMZ's clock.
#[test]
fn a15_a16_a_chart_that_cannot_be_read_keeps_bmz_clock() {
    // A UTF-8 BOM hides the directive line on the first line.
    let text = "#CONDITIONAL 1\n#WHEN RATE>=40\n#00211:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n";
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(format!("#BPM 120\n#WAV01 a.wav\n#00111:01\n{text}").as_bytes());
    // The first line is #BPM, so the structure is intact here...
    let path = Path::new("legacy.bms");
    let source = BmsRandomSource::Lr2Seed(1);
    let mut chart =
        import_chart_bytes_with_assets(path, &bytes, source.clone(), AssetLookup::Declared)
            .unwrap()
            .chart;
    apply_from_bytes(&mut chart, path, &bytes, &source, None).unwrap();
    assert!(!keeps_bmz_clock(&chart));
    // ...and here the directive is the first line.
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(
        "#CONDITIONAL 1\n#WHEN RATE>=40\n#00211:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n#BPM 120\n#WAV01 a.wav\n#00111:01\n"
            .as_bytes(),
    );
    let mut chart =
        import_chart_bytes_with_assets(path, &bytes, source.clone(), AssetLookup::Declared)
            .unwrap()
            .chart;
    let before = describe(&chart);
    apply_from_bytes(&mut chart, path, &bytes, &source, None).unwrap();
    assert!(keeps_bmz_clock(&chart));
    assert_eq!(describe(&chart), before);
    assert_eq!(
        chart.metadata.kaleid.diagnostics.len(),
        1,
        "{:?}",
        chart.metadata.kaleid.diagnostics
    );
}

/// A17: the selected text has no directive lines and none of the other branches' lines, in the
/// original order.
#[test]
fn a17_the_selected_text_keeps_the_original_order() {
    let text = "#TITLE x\n#00111:01\n#CONDITIONAL 2\n#WHEN RATE>=40\n#00211:01\n#ELSEWHEN SCORE>=1\n#00212:01\n#DEFAULT\n#00213:01\n#ENDCONDITIONAL\n#00311:01\n";
    let chart = read(text);
    let program = chart.metadata.conditional.clone().unwrap();
    assert_eq!(
        program.selected_text(&[Some(0)]).unwrap(),
        "#TITLE x\n#00111:01\n#00211:01\n#00311:01\n"
    );
    assert_eq!(
        program.selected_text(&[Some(1)]).unwrap(),
        "#TITLE x\n#00111:01\n#00212:01\n#00311:01\n"
    );
    assert_eq!(
        program.selected_text(&[None]).unwrap(),
        "#TITLE x\n#00111:01\n#00213:01\n#00311:01\n"
    );
}

/// E6: a chart without a dynamic branch is read as before.
#[test]
fn e2_a_static_chart_keeps_its_ids() {
    let chart = read(&format!("{HEAD}#00111:0101\n#00211:01\n#00252:01\n#00352:01\n"));
    let mut ids: Vec<_> = chart.lane_notes.iter().flatten().map(|n| n.id.0).collect();
    ids.sort_unstable();
    assert_eq!(ids, [0, 1, 2, 3, 4]);
}

/// U6: the cost of one branch evaluation (the choice of branches is materialized again, with and
/// without OpenLR2's clock) on a dense chart. Run with
/// `cargo test -p bmz-chart --release --lib u6_ -- --ignored --nocapture`.
#[test]
#[ignore = "release timing probe"]
fn u6_evaluation_cost_on_a_dense_chart() {
    let mut text = String::from("#BPM 150\n#WAV01 a.wav\n#WAV02 b.wav\n");
    // 300 measures, 7 lanes of 32 notes each: 67200 notes, with a dynamic block at measure 150.
    let measures = 300;
    for bar in 1..=measures {
        if bar == 150 {
            text.push_str("#CONDITIONAL 150\n#WHEN SCORE>=0\n#15118:01\n#DEFAULT\n#15128:02\n#ENDCONDITIONAL\n");
        }
        for lane in 1..=7 {
            let data = "01".repeat(32);
            text.push_str(&format!("#{bar:03}1{lane}:{data}\n"));
        }
    }
    let chart = read(&text);
    let program = chart.metadata.conditional.clone().unwrap();
    let notes: usize = chart.lane_notes.iter().map(Vec::len).sum();
    let rounds = 10;
    let time = |f: &dyn Fn()| {
        f();
        let start = std::time::Instant::now();
        for _ in 0..rounds {
            f();
        }
        start.elapsed() / rounds
    };
    let with = time(&|| {
        std::hint::black_box(program.materialize(&[Some(0)]).unwrap());
    });
    let without = time(&|| {
        std::hint::black_box(program.materialize_without_openlr2_for_test(&[Some(0)]));
    });
    println!("u6: {notes} notes, materialize with OpenLR2 {with:?}, without {without:?}");
}

/// A18: a branch holds only channel rows, so the `#RANK` of a dynamic chart is the one of its common
/// part: the chart of each choice has the rank (and the LR2 rank, and the rank the replays of
/// revision 7 and older use) of the chart written statically with it, and a DEFEXRANK of the file
/// does not count. Before the re-read `uses_lr2_headers` is false, but the song list stores the
/// LR2 rank by `reads_lr2_headers_in_play`, which is already true (see A19).
#[test]
fn a18_the_rank_of_a_dynamic_chart_is_the_rank_of_the_static_chart() {
    use crate::import::openlr2::uses_lr2_headers;

    let text = format!(
        "{HEAD}#RANK 1\n#DEFEXRANK 150\n#00111:01\n#CONDITIONAL 1\n#WHEN SCORE>=1\n\
         #00211:01\n#ELSEWHEN SCORE>=2\n#00311:01\n#DEFAULT\n#00411:01\n#ENDCONDITIONAL\n"
    );
    let path = Path::new("legacy.bms");
    let source = BmsRandomSource::Lr2Seed(1);
    let imported =
        import_chart_bytes_with_assets(path, text.as_bytes(), source, AssetLookup::Declared)
            .unwrap()
            .chart;
    assert!(imported.metadata.conditional.is_some());
    assert!(!uses_lr2_headers(&imported));
    let dynamic = read(&text);
    assert!(uses_lr2_headers(&dynamic));
    let program = dynamic.metadata.conditional.clone().expect("a dynamic chart");
    let ranks = |chart: &PlayableChart| {
        let m = &chart.metadata;
        (m.lr2_rank, m.judge_rank, m.judge_rank_spec, m.legacy_judge_rank_spec)
    };
    for choices in [vec![Some(0)], vec![Some(1)], vec![None]] {
        let branch = program.materialize(&choices).unwrap();
        let fixed = read(&static_text(&text, &choices));
        assert_eq!(ranks(&branch), ranks(&fixed), "choices {choices:?}");
        assert_eq!(branch.metadata.lr2_rank, Some(1), "choices {choices:?}");
    }
    assert_eq!(ranks(&dynamic), ranks(&read(&static_text(&text, &[None]))));
}

const RANK_BODY: &str =
    "#00111:01\n#CONDITIONAL 1\n#WHEN SCORE>=1\n#00211:01\n#DEFAULT\n#00411:01\n#ENDCONDITIONAL\n";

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

/// A19: the song list knows the LR2 rank of a dynamic chart before the re-read, and it is the one
/// of the re-read chart and of the chart written statically.
#[test]
fn a19_the_song_list_knows_the_lr2_rank_of_a_dynamic_chart_before_the_reread() {
    use crate::import::openlr2::{reads_lr2_headers_in_play, uses_lr2_headers};

    for (ranks, expected) in [("#RANK 1\n#DEFEXRANK 150\n", Some(1)), ("#DEFEXRANK 150\n", None)] {
        let text = format!("{HEAD}{ranks}{RANK_BODY}");
        let imported = import_only(&text);
        assert!(imported.metadata.conditional.is_some());
        assert!(!uses_lr2_headers(&imported));
        assert!(reads_lr2_headers_in_play(&imported));
        assert_eq!(imported.metadata.lr2_rank, expected, "{ranks:?}");

        let reread = read(&text);
        assert!(reads_lr2_headers_in_play(&reread));
        assert_eq!(reread.metadata.lr2_rank, expected);
        let program = reread.metadata.conditional.clone().unwrap();
        for choices in [vec![Some(0)], vec![None]] {
            assert_eq!(program.materialize(&choices).unwrap().metadata.lr2_rank, expected);
        }

        let static_chart = static_text(&text, &[None]);
        let before = import_only(&static_chart);
        assert!(before.metadata.conditional.is_none());
        assert!(reads_lr2_headers_in_play(&before));
        assert_eq!(before.metadata.lr2_rank, expected);
        let after = read(&static_chart);
        assert!(reads_lr2_headers_in_play(&after));
        assert_eq!(after.metadata.lr2_rank, expected);
    }
}

/// A20: what the importer predicts before the re-read is what the re-read does.
#[test]
fn a20_the_prediction_matches_the_reread() {
    use crate::import::openlr2::{reads_lr2_headers_in_play, uses_lr2_headers};

    let source = BmsRandomSource::Lr2Seed(1);
    let check = |name: &str, bytes: &[u8], expected: bool| {
        let path = Path::new(name);
        let mut chart =
            import_chart_bytes_with_assets(path, bytes, source.clone(), AssetLookup::Declared)
                .unwrap()
                .chart;
        let predicted = reads_lr2_headers_in_play(&chart);
        let before = chart.metadata.lr2_rank;
        apply_from_bytes(&mut chart, path, bytes, &source, None).unwrap();
        assert_eq!(predicted, uses_lr2_headers(&chart), "{name}");
        assert_eq!(predicted, expected, "{name}");
        (before, chart)
    };
    let dynamic = format!("{HEAD}#RANK 1\n{RANK_BODY}");
    check("legacy.bms", dynamic.as_bytes(), true);
    check("legacy.bms", static_text(&dynamic, &[None]).as_bytes(), true);

    let bom = |text: &str| {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(text.as_bytes());
        bytes
    };
    let branches =
        "#CONDITIONAL 1\n#WHEN RATE>=40\n#00211:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n";
    // The first line is #BPM: the directives are intact.
    check("legacy.bms", &bom(&format!("#BPM 120\n#WAV01 a.wav\n#00111:01\n{branches}")), true);
    // The first line is the directive: OpenLR2 cannot find the branches.
    check("legacy.bms", &bom(&format!("{branches}#BPM 120\n#WAV01 a.wav\n#00111:01\n")), false);
    // The first line is #RANK: OpenLR2 does not read it, before or after the re-read.
    let hidden_rank = check(
        "legacy.bms",
        &bom(&format!("#RANK 1\n#BPM 120\n#WAV01 a.wav\n#00111:01\n{branches}")),
        true,
    );
    assert_eq!(hidden_rank.0, None);
    assert_eq!(hidden_rank.1.metadata.lr2_rank, None);

    let pms = format!("{HEAD}{RANK_BODY}");
    check("legacy.pms", pms.as_bytes(), true);
    check("legacy.pms", &bom(&format!("{branches}#BPM 120\n#WAV01 a.wav\n")), false);
    let (before, after) = check("legacy.pms", &bom("#RANK 1\n#BPM 120\n#00124:01\n"), true);
    assert_eq!((before, after.metadata.lr2_rank), (None, None));

    let bmson = r#"{"version":"1.0.0","info":{"title":"t","artist":"a","genre":"g","level":1,"init_bpm":120,"resolution":240,"mode_hint":"beat-7k"},"sound_channels":[],"conditional_blocks":[{"y":960,"branches":[{"when":"SCORE>=1"},{"default":true}]}]}"#;
    let (_, chart) = check("legacy.bmson", bmson.as_bytes(), false);
    assert!(chart.metadata.conditional.is_some());
}
