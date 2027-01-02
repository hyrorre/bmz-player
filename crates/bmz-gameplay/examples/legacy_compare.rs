//! Offline recorded OpenLR2 vs BMZ LR2 judge-engine comparison.
//! One JSON request/result per line; see scripts/legacy-compare/README.md.
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Write},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use bmz_chart::{
    import::{AssetLookup, BmsRandomSource, import_chart_with_assets, openlr2::PlacementOutcome},
    model::{LongNoteMode, NoteKind},
};
use bmz_core::{
    input::{InputEvent, InputKind, InputSource},
    judge::Judge,
    lane::{KeyMode, Lane},
    time::TimeUs,
};
use bmz_gameplay::gauge::LegacyCourseType;
use bmz_gameplay::{
    judge::{
        engine::JudgeEngine,
        window::{
            judge_rank_spec_to_percent_optional_for_keymode_and_rule_mode,
            judge_windows_for_keymode_and_rule_mode, judge_windows_for_rule_mode_and_keymode,
        },
    },
    rule::RuleMode,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[path = "legacy_compare/arrange.rs"]
mod arrange;
#[path = "legacy_compare/captured.rs"]
mod captured;
#[path = "legacy_compare/dump.rs"]
mod dump;
#[path = "legacy_compare/lr2_score.rs"]
mod lr2_score;
#[path = "legacy_compare/oracle_out.rs"]
mod oracle_out;
use captured::compare_poll_trace;

#[derive(Deserialize, Default)]
struct Request {
    chart_path: String,
    replay_path: String,
    md5: String,
    trace_path: Option<String>,
    poll_trace: Option<String>,
    #[serde(default)]
    analysis_only: bool,
    /// Also write judgements, mines and score/gauge state in the
    /// openlr2_oracle output format, stopping when the gauge closes play.
    oracle_output_path: Option<String>,
    /// Play the oracle output as a course stage: "grade" or "other".
    course: Option<String>,
    /// Course stage only: the six HP values carried from the previous stage, as
    /// decimal strings. serde_json does not read every f64 back exactly.
    start_hp: Option<[String; 6]>,
    /// The note count the gauge is built from, when it is not the chart's own
    /// (OpenLR2 can count a course load differently).
    gauge_notes: Option<u32>,
    /// Loader dump only: write `H` / `N` lines here.
    dump_path: Option<String>,
    /// LR2 random seed for a loader dump.
    #[serde(default = "default_seed")]
    seed: u32,
    /// Placement of a loader dump, as a replay records it: OPTION_RANDOM_* of each side
    /// (0 NORMAL, 1 MIRROR, 2 RANDOM, 3 S-RANDOM), `randSC` of each side and the DP flip.
    #[serde(default)]
    arrange: i64,
    #[serde(default)]
    arrange_2p: i64,
    #[serde(default)]
    randsc: i64,
    #[serde(default)]
    randsc_2p: i64,
    #[serde(default)]
    dpflip: bool,
}

fn default_seed() -> u32 {
    1
}

#[derive(Clone, Copy, Debug)]
struct Record {
    ms: i32,
    op: u8,
    value: i32,
}

fn records(bytes: &[u8]) -> Result<Vec<Record>> {
    ensure!(
        !bytes.is_empty() && bytes.len().is_multiple_of(12),
        "invalid 12-byte ReplayData length"
    );
    Ok(bytes
        .as_chunks::<12>()
        .0
        .iter()
        .map(|b| Record {
            ms: i32::from_le_bytes(b[0..4].try_into().unwrap()),
            op: b[4],
            value: i32::from_le_bytes(b[8..12].try_into().unwrap()),
        })
        .collect())
}

fn value(j: Judge) -> usize {
    match j {
        Judge::PGreat => 5,
        Judge::Great => 4,
        Judge::Good => 3,
        Judge::Bad => 2,
        Judge::Poor => 1,
        Judge::EmptyPoor => 0,
    }
}

fn input_lane(op: u8, keys: usize, sides: usize) -> Option<Lane> {
    if keys == 9 {
        return Lane::from_pms_key(op);
    }
    if usize::from(op) <= keys {
        return Some(Lane::ALL[usize::from(op)]);
    }
    if sides == 2 && op == 20 {
        return Some(Lane::Scratch2);
    }
    if sides == 2 && (21..=20 + keys as u8).contains(&op) {
        return Some(Lane::ALL[usize::from(op) - 13]);
    }
    None
}

fn placement_key_mode(
    chart: &bmz_chart::model::PlayableChart,
    path: &Path,
    bytes: &[u8],
    seed: u32,
) -> Result<KeyMode> {
    // PMS is nine keys by format, even if the channels look like a double chart.
    if chart.metadata.source_format == bmz_chart::model::ChartSourceFormat::Pms {
        return Ok(KeyMode::K9);
    }
    Ok(bmz_chart::import::openlr2::lr2_play_key_mode(
        chart,
        path,
        bytes,
        &BmsRandomSource::Lr2Seed(seed),
        None,
    )?)
}

fn compare(req: &Request) -> Result<Value> {
    if let Some(path) = &req.dump_path {
        let options = arrange::Options {
            arrange: [req.arrange, req.arrange_2p],
            randsc: [req.randsc, req.randsc_2p],
            fixed_key: 0,
            dp_flip: req.dpflip,
        };
        return Ok(match dump::dump_chart(&req.chart_path, &req.md5, req.seed, &options, path)? {
            dump::Dumped::Written => json!({"status":"dumped"}),
            dump::Dumped::WouldNotTerminate => json!({"status":"would_not_terminate"}),
            dump::Dumped::NotPlaced => json!({"status":"not_placed"}),
        });
    }
    let replay = if let Some(path) = &req.poll_trace {
        captured::headers_from_trace(Path::new(path), &req.md5)?
    } else {
        records(&std::fs::read(&req.replay_path)?)?
    };
    let mut headers = BTreeMap::new();
    for r in &replay {
        if r.ms == 0 && r.op >= 40 && r.op != 210 {
            headers.insert(r.op, r.value);
        }
    }
    let header =
        |op| headers.get(&op).copied().with_context(|| format!("missing replay header {op}"));
    // Reject options whose interpretation is not reproduced here. Never infer a layout
    // from expected judgements: the reference must remain independent.
    for op in [107, 201, 202, 204, 205] {
        ensure!(header(op)? == 0, "unsupported replay option {op}={}", header(op)?);
    }
    let flip = header(206)?;
    ensure!(matches!(flip, 0 | 1), "unsupported replay option 206={flip}");
    ensure!(header(90)? == 0, "pitch playback is unsupported");
    // 2P's arrangement (op 153) and `randSC` (op 156) count for a single play too: OpenLR2
    // draws the 2P RANDOM table whatever the chart, and S-RANDOM goes on from there.
    let optional = |op| headers.get(&op).copied().unwrap_or(0);
    let arrange = header(103)?;
    ensure!((0..=3).contains(&arrange), "unsupported arrangement {arrange}");
    let seed = u32::try_from(header(200)?).context("negative seed")?;
    ensure!(seed <= 0x7ffe, "unsupported seed {seed}");
    let mut imported = import_chart_with_assets(
        Path::new(&req.chart_path),
        BmsRandomSource::Lr2Seed(seed),
        AssetLookup::Declared,
    )?;
    let actual_md5: String =
        imported.chart.identity.file_md5.iter().map(|b| format!("{b:02x}")).collect();
    ensure!(actual_md5 == req.md5.to_ascii_lowercase(), "chart MD5 does not match replay filename");
    let chart_bytes = std::fs::read(&req.chart_path)?;
    let fixed_key = usize::try_from(header(105)?).context("negative fixed key")?;
    let arrange_options = arrange::Options {
        arrange: [i64::from(arrange), i64::from(optional(153))],
        randsc: [i64::from(header(106)?), i64::from(optional(156))],
        fixed_key,
        dp_flip: flip == 1,
    };
    // The loader swaps each object before choosing the destination side's
    // S-RANDOM draws. The remaining fixed tables are applied below.
    let mut prepared = None;
    if arrange_options.needs_placement() {
        let scanned =
            placement_key_mode(&imported.chart, Path::new(&req.chart_path), &chart_bytes, seed)?;
        let rng = imported.lr2_random_state.take().context("missing LR2 random state")?;
        prepared = Some(arrange::prepare(rng, scanned, &arrange_options)?);
        let outcome = bmz_chart::import::openlr2::apply_from_bytes_placed(
            &mut imported.chart,
            Path::new(&req.chart_path),
            &chart_bytes,
            &BmsRandomSource::Lr2Seed(seed),
            None,
            prepared.as_mut().and_then(|p| p.placement.as_mut()),
        )?;
        match outcome {
            PlacementOutcome::WouldNotTerminate => {
                return Ok(json!({"status":"would_not_terminate"}));
            }
            PlacementOutcome::NotPlaced => ensure!(
                prepared.as_ref().is_none_or(|p| p.placement.is_none()),
                "S-RANDOM or DP FLIP cannot be placed on this chart"
            ),
            PlacementOutcome::Placed => {}
        }
    } else {
        bmz_chart::import::openlr2::apply_from_bytes(
            &mut imported.chart,
            Path::new(&req.chart_path),
            &chart_bytes,
            &BmsRandomSource::Lr2Seed(seed),
            None,
        )?;
    }
    let chart = &mut imported.chart;
    let mode = chart.layout_key_mode().raw();
    let (keys, sides) = arrange::key_layout(mode)?;
    // OpenLR2 draws for the 2P notes a single play keeps with any arrangement from S-RANDOM up;
    // the ones this runner does not know cannot be read as NORMAL then.
    let arrange_2p = optional(153);
    ensure!(
        sides == 2
            || (0..=3).contains(&arrange_2p)
            || chart.lane_notes.iter().flatten().all(|note| {
                note.kind == NoteKind::Invisible
                    || (mode == KeyMode::K9 && matches!(note.lane, Lane::Key8 | Lane::Key9))
                    || !(Lane::Key8.index()..=Lane::Scratch2.index()).contains(&note.lane.index())
            }),
        "unsupported 2P arrangement {arrange_2p} on a single-play chart with 2P notes"
    );
    ensure!(chart.judge_rank_events.is_empty(), "dynamic judge rank is unsupported");
    ensure!(
        chart.metadata.conditional.is_none() && chart.metadata.free_zones.is_empty(),
        "conditional/free-zone chart is unsupported"
    );
    ensure!(
        chart.metadata.long_note_mode == LongNoteMode::Ln
            && chart.long_notes.iter().all(|p| p.mode.is_none_or(|m| m == LongNoteMode::Ln)),
        "only standard LN is supported"
    );
    ensure!(
        chart.lane_notes.iter().flatten().all(|n| matches!(
            n.kind,
            NoteKind::Tap
                | NoteKind::LongStart
                | NoteKind::LongEnd
                | NoteKind::Invisible
                | NoteKind::Mine
        )),
        "unsupported note kind (extension)"
    );
    let has_mines = chart.lane_notes.iter().flatten().any(|n| n.kind == NoteKind::Mine);
    // The poll trace records ProcNoteOnTiming arguments only, not held lanes.
    ensure!(!(has_mines && req.poll_trace.is_some()), "mines are unsupported with a poll trace");
    ensure!(fixed_key <= keys, "invalid fixed key {fixed_key}");
    if sides == 2 {
        ensure!(header(157)? == 0, "unsupported P2 option 157");
    }
    // The tables are drawn in OpenLR2's order; without S-RANDOM they come from the random
    // state after the chart's `#RANDOM`.
    let table = match prepared {
        Some(prepared) => prepared.table,
        None => {
            let rng = imported.lr2_random_state.take().context("missing LR2 random state")?;
            arrange::prepare(rng, chart.source_key_mode().raw(), &arrange_options)?.table
        }
    };
    // Source chart lane -> replay input lane. Apply identically to LN pairs.
    arrange::apply_table(chart, &table);

    let inputs: Vec<_> =
        replay.iter().filter(|r| input_lane(r.op, keys, sides).is_some()).collect();
    ensure!(inputs.iter().all(|r| r.value == 0 || r.value == 1), "invalid input value");
    ensure!(inputs.windows(2).all(|p| p[0].ms <= p[1].ms), "non-monotonic inputs");
    ensure!(inputs.iter().all(|r| r.ms >= 0), "negative input timestamp");
    let percent = judge_rank_spec_to_percent_optional_for_keymode_and_rule_mode(
        chart.metadata.judge_rank_spec,
        chart.metadata.key_modes.rule(),
        RuleMode::Lr2,
    );
    let base =
        judge_windows_for_keymode_and_rule_mode(chart.metadata.key_modes.rule(), RuleMode::Lr2);
    let windows = judge_windows_for_rule_mode_and_keymode(
        base,
        percent,
        RuleMode::Lr2,
        chart.metadata.key_modes.rule(),
    );
    if req.analysis_only {
        let notes: Vec<_> = chart.lane_notes.iter().flatten()
            .filter(|n| matches!(n.kind, NoteKind::Tap | NoteKind::LongStart))
            .map(|n| json!({"id":n.id.0,"lane":n.lane.index(),"time_us":n.time.0,
                "kind":format!("{:?}",n.kind),
                "tail_us":chart.long_notes.iter().find(|p|p.start_note_id==n.id).map(|p|p.end_time.0)}))
            .collect();
        return Ok(json!({"status":"analysis_input","notes":notes,"windows":windows.note,
            "rank_percent":percent,"seed":seed,"arrange":arrange,"chart_notes":chart.total_notes}));
    }
    let chart = std::sync::Arc::new(imported.chart);
    let mut judge =
        JudgeEngine::new_with_window_set(windows, RuleMode::Lr2).with_chart_index(chart.clone());
    // Mines share the lane cursor with notes, as on the BMZ LR2 polling clock.
    judge.set_legacy_inline_mines(true);
    if let Some(path) = &req.poll_trace {
        return compare_poll_trace(&mut judge, &chart, Path::new(path), &req.md5, seed, flip);
    }
    let expected: Vec<_> =
        replay.iter().filter(|r| r.op == 210 || (sides == 2 && r.op == 211)).collect();
    // A synthetic oracle comparison has key edges only and no recorded judgements.
    ensure!(
        !expected.is_empty() || req.oracle_output_path.is_some(),
        "no recorded judgements (op 210/211)"
    );
    ensure!(expected.iter().all(|r| (0..=5).contains(&r.value)), "invalid recorded judgement");
    let mut expected_counts = [0u32; 6];
    for r in &expected {
        expected_counts[r.value as usize] += 1;
    }
    // ApplyJudgeMine records op 214 (+1 for the right DP side) with the damage.
    let expected_mines: Vec<_> =
        replay.iter().filter(|r| r.op == 214 || (sides == 2 && r.op == 215)).collect();
    let mut mine_hits: Vec<(i64, Lane, f64)> = Vec::new();
    let mut held = [false; bmz_core::lane::LANE_COUNT];
    let reference_notes: u32 = expected_counts[1..].iter().sum();
    let complete = reference_notes == chart.total_notes;
    let last_input = inputs.last().map_or(0, |r| i64::from(r.ms));
    let end_ms = (chart.end_time.0 / 1000 + 2001).max(last_input + 2001);
    ensure!(end_ms <= 3_600_000, "chart/replay exceeds one-hour safety limit");
    let mut cursor = 0;
    let mut counts = [0_u32; 6];
    let mut sequence_len = 0;
    let mut first_difference = None;
    let mut trace = req
        .trace_path
        .as_ref()
        .map(|p| std::fs::File::create(p).map(io::BufWriter::new))
        .transpose()?;
    if let Some(out) = &mut trace {
        writeln!(
            out,
            "index,bmz_ms,reference_ms,bmz_judge,reference_judge,bmz_lane,bmz_note_id,delta_us"
        )?;
    }
    let mut oracle = match &req.oracle_output_path {
        Some(path) => {
            let start_hp = match &req.start_hp {
                Some(values) => {
                    let mut hp = [0.0; 6];
                    for (hp, value) in hp.iter_mut().zip(values) {
                        *hp = value.parse()?;
                    }
                    Some(hp)
                }
                None => None,
            };
            let course = match req.course.as_deref() {
                None => None,
                Some("grade") => Some((LegacyCourseType::Grade, start_hp)),
                Some("other") => Some((LegacyCourseType::Other, start_hp)),
                Some(other) => bail!("unknown course type {other}"),
            };
            Some(oracle_out::OracleOut::new(
                Path::new(path),
                &chart,
                header(101)?,
                course,
                req.gauge_notes,
            )?)
        }
        None => None,
    };
    let mut closed_at = None;
    // Explicit 1ms polling model. Original OpenLR2 frame boundaries are not recorded.
    // This is a judge-engine diagnostic, not a full GameSession/gauge simulation.
    for ms in 0..=end_ms {
        let now = TimeUs(ms * 1000);
        let mut events = Vec::new();
        let start = cursor;
        while inputs.get(cursor).is_some_and(|r| i64::from(r.ms) == ms) {
            cursor += 1;
        }
        for lane in bmz_gameplay::judge::engine::LEGACY_LANE_ORDER {
            let mut has_input = false;
            for r in
                inputs[start..cursor].iter().filter(|r| input_lane(r.op, keys, sides) == Some(lane))
            {
                has_input = true;
                held[lane.index()] = r.value == 1;
                let outcome = judge.process_input(
                    &chart,
                    InputEvent {
                        lane,
                        kind: if r.value == 1 { InputKind::Press } else { InputKind::Release },
                        time: now,
                        source: InputSource::Replay,
                        device_kind: Default::default(),
                        scratch_direction: None,
                    },
                );
                record_lane(&mut oracle, ms, lane, &outcome, &mut mine_hits, &mut events)?;
            }
            if !has_input {
                let outcome =
                    judge.process_legacy_lane_poll(&chart, lane, now, held[lane.index()], false);
                record_lane(&mut oracle, ms, lane, &outcome, &mut mine_hits, &mut events)?;
            }
        }
        if let Some(oracle) = &mut oracle
            && oracle.end_poll(ms)?
        {
            closed_at = Some(ms + 1);
        }
        for event in events.into_iter().filter(|e| e.affects_score) {
            let got = value(event.judge);
            let index = sequence_len;
            let op = 210 + u8::from(mode.is_second_player(event.lane));
            if let Some(out) = &mut trace {
                let reference = expected.get(index);
                writeln!(
                    out,
                    "{index},{ms},{},{got},{},{},{},{}",
                    reference.map(|r| r.ms.to_string()).unwrap_or_default(),
                    reference.map(|r| r.value.to_string()).unwrap_or_default(),
                    event.lane.index(),
                    event.note_id.map(|id| id.0.to_string()).unwrap_or_default(),
                    event.delta.0
                )?;
            }
            if first_difference.is_none()
                && expected.get(index).is_none_or(|r| r.op != op || r.value as usize != got)
            {
                first_difference = Some(json!({"index": index, "bmz_ms": ms, "bmz_judge": got,
                    "bmz_op": op, "reference_op": expected.get(index).map(|r| r.op),
                    "reference_ms": expected.get(index).map(|r| r.ms), "reference_judge": expected.get(index).map(|r| r.value),
                    "lane": event.lane.index(), "note_id": event.note_id.map(|id| id.0), "delta_us": event.delta.0}));
            }
            counts[got] += 1;
            sequence_len += 1;
        }
        if closed_at.is_some() {
            break;
        }
    }
    if let Some(oracle) = oracle {
        match closed_at {
            Some(ms) => oracle.finish(ms, "closed")?,
            None => oracle.finish(end_ms + 1, "end")?,
        }
    }
    if let Some(out) = &mut trace {
        for (index, reference) in expected.iter().enumerate().skip(sequence_len) {
            writeln!(out, "{index},,{},,{},,,", reference.ms, reference.value)?;
        }
        out.flush()?;
    }
    if first_difference.is_none() && sequence_len < expected.len() {
        let r = expected[sequence_len];
        first_difference = Some(json!({"index":sequence_len, "bmz_judge":null,
            "reference_ms":r.ms, "reference_judge":r.value, "reference_op":r.op}));
    }
    let sequence_equal = first_difference.is_none();
    let mines_equal = mine_hits.len() == expected_mines.len()
        && mine_hits.iter().zip(&expected_mines).all(|(got, want)| {
            got.2 as i32 == want.value && 214 + u8::from(mode.is_second_player(got.1)) == want.op
        });
    let mine_ms_deltas: Vec<i64> = mine_hits
        .iter()
        .zip(&expected_mines)
        .map(|(got, want)| got.0 - i64::from(want.ms))
        .collect();
    let status = if !complete {
        "incomplete_reference"
    } else if !mines_equal {
        "mismatch"
    } else if counts == expected_counts && sequence_equal {
        "match"
    } else if counts == expected_counts {
        "judgement_sequence_mismatch"
    } else {
        "mismatch"
    };
    Ok(
        json!({"status":status, "bmz_counts_ep_p_b_g_gr_pg":counts, "reference_counts_ep_p_b_g_gr_pg":expected_counts,
        "bmz_ex":counts[5]*2+counts[4], "reference_ex":expected_counts[5]*2+expected_counts[4],
        "ex_delta": i64::from(counts[5]*2+counts[4])-i64::from(expected_counts[5]*2+expected_counts[4]),
        "sequence_equal":sequence_equal, "first_sequence_difference":first_difference,
        "chart_has_mines":has_mines, "bmz_mine_hits":mine_hits.len(), "reference_mine_hits":expected_mines.len(),
        "mine_hits_equal":mines_equal, "mine_hit_ms_deltas":mine_ms_deltas,
        "bmz_mine_hit_list":mine_hits.iter().map(|h| (h.0, h.1.index())).collect::<Vec<_>>(),
        "reference_mine_hit_list":expected_mines.iter().map(|m| m.ms).collect::<Vec<_>>(),
        "reference_mine_ops":expected_mines.iter().map(|m| m.op).collect::<Vec<_>>(),
        "chart_mines":has_mines.then(|| chart.lane_notes.iter().flatten()
            .filter(|n| n.kind == NoteKind::Mine)
            .map(|n| (n.time.0, n.lane.index())).collect::<Vec<_>>()),
        "chart_notes":chart.total_notes, "reference_notes":reference_notes, "rank_percent":percent,
        "lr2_undefined":judge.legacy_read_past_lane_buffer(),
        "arrange":arrange, "arrange_2p":arrange_2p, "dpflip":flip, "fixed_key":fixed_key, "seed":seed,
        "source_to_input_lanes":table, "import_warning_count":imported.warnings.len(),
        "model":"openlr2-sequential-timing-lane-polls-1ms", "full_session_verified":false}),
    )
}

/// Collects one lane's outcome and, in oracle mode, applies it to the score
/// and gauges in lane order as GameSession does.
fn record_lane(
    oracle: &mut Option<oracle_out::OracleOut>,
    ms: i64,
    lane: Lane,
    outcome: &bmz_gameplay::judge::model::JudgeOutcome,
    mine_hits: &mut Vec<(i64, Lane, f64)>,
    events: &mut Vec<bmz_gameplay::judge::model::JudgementEvent>,
) -> Result<()> {
    mine_hits.extend(outcome.mine_hits.iter().map(|h| (ms, lane, h.damage)));
    if let Some(oracle) = oracle {
        let mines: Vec<_> = outcome.mine_hits.iter().map(|h| (lane, h.damage)).collect();
        oracle.lane(ms, &outcome.events, &mines, |e| value(e.judge))?;
    }
    events.extend(outcome.events.iter().cloned());
    Ok(())
}

fn main() -> Result<()> {
    for line in io::stdin().lock().lines() {
        let line = line?;
        let result = serde_json::from_str::<Request>(&line)
            .map_err(anyhow::Error::from)
            .and_then(|r| compare(&r));
        let output = result.unwrap_or_else(
            |e| json!({"status":"unsupported_or_error", "reason":format!("{e:#}")}),
        );
        println!("{}", serde_json::to_string(&output)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pms_dump_uses_the_shared_table_once_for_fixed_and_per_note_options() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outer.pms");
        std::fs::write(&path, "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00225:01\n").unwrap();
        let source =
            import_chart_with_assets(&path, BmsRandomSource::Lr2Seed(1), AssetLookup::Declared)
                .unwrap();
        let md5 =
            source.chart.identity.file_md5.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let out = dir.path().join("notes.csv");
        for (arrange, arrange_2p, keys) in [
            (1, 0, [9, 1]),
            (0, 1, [9, 1]),
            (1, 1, [9, 1]),
            (2, 1, [9, 1]),
            (3, 0, [9, 1]),
            (0, 3, [1, 9]),
            (3, 1, [1, 9]),
            (3, 2, [3, 1]),
        ] {
            let result = compare(&Request {
                chart_path: path.to_string_lossy().into_owned(),
                md5: md5.clone(),
                dump_path: Some(out.to_string_lossy().into_owned()),
                seed: 1,
                arrange,
                arrange_2p,
                ..Default::default()
            })
            .unwrap();
            assert_eq!(result["status"], "dumped");
            let dump = std::fs::read_to_string(&out).unwrap();
            for (key, us) in keys.into_iter().zip([2_000_000, 4_000_000]) {
                let expected = format!("N,{key},{us},");
                assert!(
                    dump.lines().any(|l| l.starts_with(&expected)),
                    "{arrange}/{arrange_2p}: {dump}"
                );
            }
        }
        for (arrange, arrange_2p, dpflip) in
            [(4, 0, false), (0, 4, false), (3, 4, false), (0, 0, true)]
        {
            assert!(
                compare(&Request {
                    chart_path: path.to_string_lossy().into_owned(),
                    md5: md5.clone(),
                    dump_path: Some(out.to_string_lossy().into_owned()),
                    seed: 1,
                    arrange,
                    arrange_2p,
                    dpflip,
                    ..Default::default()
                })
                .is_err()
            );
        }
    }

    #[test]
    fn pms_recording_uses_nine_keys_without_a_scratch() {
        for key in 1..=9 {
            let lane = input_lane(key, 9, 1).unwrap();
            assert_eq!(lr2_score::lr2_column(KeyMode::K9, lane), key as usize);
            assert_eq!(captured::capture_lane(KeyMode::K9, key as usize), Some(lane));
        }
        for op in [0, 10, 20, 21, 22] {
            assert_eq!(input_lane(op, 9, 1), None);
        }
        assert_eq!(lr2_score::lr2_column(KeyMode::K14, Lane::Key8), 11);
        assert_eq!(captured::capture_lane(KeyMode::K14, 12), Some(Lane::Key9));
    }

    #[test]
    fn dp_replay_input_lanes_keep_both_scratches_and_keys() {
        assert_eq!(input_lane(20, 7, 2), Some(Lane::Scratch2));
        assert_eq!(input_lane(21, 7, 2), Some(Lane::Key8));
        assert_eq!(input_lane(27, 7, 2), Some(Lane::Key14));
        assert_eq!(input_lane(30, 7, 2), None);
        assert_eq!(input_lane(20, 7, 1), None);
    }

    #[test]
    fn dp_and_standard_long_scratch_recordings_can_be_compared() {
        let dir = tempfile::tempdir().unwrap();
        for (text, inputs, expected_ex) in [
            (
                "#BPM 120\n#RANK 3\n#PLAYER 3\n#00111:01\n#00129:01\n",
                vec![(2000, 1, 1), (2000, 210, 5), (2000, 27, 1), (2000, 211, 5)],
                4,
            ),
            (
                "#BPM 120\n#RANK 3\n#PLAYER 1\n#00156:01\n#00256:01\n",
                vec![(2000, 0, 1), (4000, 0, 0), (4000, 210, 5)],
                2,
            ),
        ] {
            let path = dir.path().join("chart.bms");
            std::fs::write(&path, text).unwrap();
            let imported =
                import_chart_with_assets(&path, BmsRandomSource::Lr2Seed(1), AssetLookup::Declared)
                    .unwrap();
            let md5 = imported.chart.identity.file_md5.iter().map(|b| format!("{b:02x}")).collect();
            let replay_path = dir.path().join("chart.lr2rep");
            let mut rows = vec![
                (0_i32, 105, 0),
                (0, 106, 0),
                (0, 107, 0),
                (0, 201, 0),
                (0, 202, 0),
                (0, 204, 0),
                (0, 205, 0),
                (0, 206, 0),
                (0, 90, 0),
                (0, 103, 0),
                (0, 200, 1),
                (0, 153, 0),
                (0, 155, 0),
                (0, 156, 0),
                (0, 157, 0),
            ];
            rows.extend(inputs);
            let mut bytes = Vec::new();
            for (ms, op, val) in rows {
                bytes.extend_from_slice(&ms.to_le_bytes());
                bytes.extend_from_slice(&[op, 0, 0, 0]);
                bytes.extend_from_slice(&i32::to_le_bytes(val));
            }
            std::fs::write(&replay_path, bytes).unwrap();
            let result = compare(&Request {
                chart_path: path.to_string_lossy().into_owned(),
                replay_path: replay_path.to_string_lossy().into_owned(),
                md5,
                trace_path: None,
                poll_trace: None,
                analysis_only: false,
                oracle_output_path: None,
                dump_path: None,
                seed: 1,
                ..Default::default()
            })
            .unwrap();
            assert_eq!(result["status"], "match");
            assert_eq!(result["bmz_ex"], expected_ex);
        }
    }

    /// The O5-3 cases of `scripts/legacy-compare/cases/`: a chart, a placement option (the
    /// replay's op 103) and key edges. The runner's judgements (`J` lines) and mine hits (`M` lines)
    /// are the case's `expected.csv`, which the OpenLR2 oracle also prints (checked by
    /// `scripts/legacy-compare/test_oracle_cases.py` when an oracle is given).
    #[test]
    fn the_shared_cases_give_their_expected_judgements() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/legacy-compare/cases");
        let mut names: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert!(!names.is_empty());
        let dir = tempfile::tempdir().unwrap();
        for name in names {
            let case_dir = root.join(&name);
            let case: Value =
                serde_json::from_str(&std::fs::read_to_string(case_dir.join("case.json")).unwrap())
                    .unwrap();
            let chart_path = case_dir.join(case["chart"].as_str().unwrap_or("chart.bms"));
            // Optional per case: the LR2 seed, second side, scratch options and DP FLIP.
            let optional = |key: &str, default: i64| case[key].as_i64().unwrap_or(default);
            let seed = optional("seed", 1);
            let imported = import_chart_with_assets(
                &chart_path,
                BmsRandomSource::Lr2Seed(seed as u32),
                AssetLookup::Declared,
            )
            .unwrap();
            let md5: String =
                imported.chart.identity.file_md5.iter().map(|b| format!("{b:02x}")).collect();
            let mut rows = vec![
                (0_i64, 105_i64, 0_i64),
                (0, 106, optional("randsc", 0)),
                (0, 107, 0),
                (0, 201, 0),
                (0, 202, 0),
                (0, 204, 0),
                (0, 205, 0),
                (0, 206, optional("dpflip", 0)),
                (0, 90, 0),
                (0, 103, case["arrange"].as_i64().unwrap()),
                (0, 200, seed),
                (0, 153, optional("arrange_2p", 0)),
                (0, 155, 0),
                (0, 156, optional("randsc_2p", 0)),
                (0, 157, 0),
                (0, 101, 0),
            ];
            for edge in case["edges"].as_array().unwrap() {
                let edge: Vec<_> =
                    edge.as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
                rows.push((edge[0], edge[1], edge[2]));
            }
            let mut bytes = Vec::new();
            for (ms, op, val) in rows {
                bytes.extend_from_slice(&(ms as i32).to_le_bytes());
                bytes.extend_from_slice(&[op as u8, 0, 0, 0]);
                bytes.extend_from_slice(&(val as i32).to_le_bytes());
            }
            let replay_path = dir.path().join(format!("{name}.lr2rep"));
            std::fs::write(&replay_path, bytes).unwrap();
            let out_path = dir.path().join(format!("{name}.csv"));
            let result = compare(&Request {
                chart_path: chart_path.to_string_lossy().into_owned(),
                replay_path: replay_path.to_string_lossy().into_owned(),
                md5,
                trace_path: None,
                poll_trace: None,
                analysis_only: false,
                oracle_output_path: Some(out_path.to_string_lossy().into_owned()),
                dump_path: None,
                seed: seed as u32,
                ..Default::default()
            })
            .unwrap();
            assert_ne!(result["status"], "unsupported_or_error", "{name}: {result}");
            let judged = |text: &str| -> Vec<String> {
                text.lines()
                    .filter(|line| line.starts_with("J,") || line.starts_with("M,"))
                    .map(str::to_string)
                    .collect()
            };
            let expected = std::fs::read_to_string(case_dir.join("expected.csv")).unwrap();
            let actual = std::fs::read_to_string(&out_path).unwrap();
            assert_eq!(judged(&actual), judged(&expected), "{name}");
        }
    }

    /// The analysis of a replay without inputs whose header has these options.
    fn analyze(
        chart_path: &Path,
        arrange: i64,
        arrange_2p: i64,
        randsc_2p: i64,
        seed: i64,
        flip: i64,
    ) -> Result<Value> {
        let imported = import_chart_with_assets(
            chart_path,
            BmsRandomSource::Lr2Seed(seed as u32),
            AssetLookup::Declared,
        )?;
        let md5 = imported.chart.identity.file_md5.iter().map(|b| format!("{b:02x}")).collect();
        let mut bytes = Vec::new();
        for (op, val) in [
            (105_u8, 0_i64),
            (106, 0),
            (107, 0),
            (201, 0),
            (202, 0),
            (204, 0),
            (205, 0),
            (206, flip),
            (90, 0),
            (103, arrange),
            (200, seed),
            (153, arrange_2p),
            (155, 0),
            (156, randsc_2p),
            (157, 0),
        ] {
            bytes.extend_from_slice(&0_i32.to_le_bytes());
            bytes.extend_from_slice(&[op, 0, 0, 0]);
            bytes.extend_from_slice(&(val as i32).to_le_bytes());
        }
        let dir = tempfile::tempdir().unwrap();
        let replay_path = dir.path().join("header.lr2rep");
        std::fs::write(&replay_path, bytes).unwrap();
        compare(&Request {
            chart_path: chart_path.to_string_lossy().into_owned(),
            replay_path: replay_path.to_string_lossy().into_owned(),
            md5,
            analysis_only: true,
            ..Default::default()
        })
    }

    fn case_chart(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/legacy-compare/cases")
            .join(name)
            .join("chart.bms")
    }

    /// `(lane, time)` of the analyzed notes, in time order.
    fn analyzed_notes(result: &Value) -> Vec<(u64, i64)> {
        let mut notes: Vec<_> = result["notes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| (n["lane"].as_u64().unwrap(), n["time_us"].as_i64().unwrap()))
            .collect();
        notes.sort_by_key(|&(_, time)| time);
        notes
    }

    #[test]
    fn replay_flip_uses_the_destination_table_and_requires_double_play() {
        let chart = case_chart("dp_flip_10k");
        let flipped = analyze(&chart, 1, 0, 0, 391, 1).unwrap();
        let notes = analyzed_notes(&flipped);
        // 21 -> 11 -> 15 (MIRROR); 11 -> 21 (NORMAL); 26 -> 16.
        assert_eq!(
            &notes[..4],
            &[
                (Lane::Key5.index() as u64, 2_000_000),
                (Lane::Key5.index() as u64, 2_500_000),
                (Lane::Key8.index() as u64, 3_000_000),
                (Lane::Scratch.index() as u64, 3_500_000),
            ]
        );
        for flag in [-1, 2] {
            let error = analyze(&chart, 0, 0, 0, 1, flag).unwrap_err();
            assert!(error.to_string().contains("206="), "{error}");
        }
        let error = analyze(&case_chart("srandom_7k_seed7"), 0, 0, 0, 1, 1).unwrap_err();
        assert!(error.to_string().contains("double chart"), "{error}");
    }

    #[test]
    fn poll_headers_allow_only_the_flip_column_to_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.csv");
        for (column, value) in [(31, "1"), (30, "1"), (31, "2"), (32, "1")] {
            let mut row = ["0"; 33];
            row[0] = "P";
            row[19] = "chart";
            row[column] = value;
            std::fs::write(&path, format!("header\n{}\n", row.join(","))).unwrap();
            let headers = captured::headers_from_trace(&path, "chart");
            if column == 31 && value == "1" {
                assert_eq!(headers.unwrap().iter().find(|r| r.op == 206).unwrap().value, 1);
            } else {
                assert!(headers.is_err());
            }
        }
    }

    #[test]
    fn a_single_play_replay_with_a_second_side_s_random_is_compared() {
        let chart = case_chart("srandom_7k_seed7");
        let results: Vec<_> = [(0, 0), (3, 0), (3, 1)]
            .into_iter()
            .map(|(arrange_2p, randsc_2p)| {
                let result = analyze(&chart, 0, arrange_2p, randsc_2p, 7, 0).unwrap();
                assert_eq!(result["status"], "analysis_input");
                assert_eq!(result["notes"].as_array().unwrap().len(), 9);
                result["notes"].clone()
            })
            .collect();
        assert_eq!(results[0], results[1]);
        assert_eq!(results[0], results[2]);
    }

    /// A 2P note under a `#RANDOM` branch stays in the chart OpenLR2 plays as 7 keys.
    const SECOND_SIDE_TEXT: &str = "#BPM 120\n#WAV01 a.wav\n#RANDOM 2\n#IF 2\n#00121:01\n\
        #ENDIF\n#ENDRANDOM\n#00219:01\n#00311:01\n";

    #[test]
    fn a_single_play_replay_draws_for_the_second_side_notes_it_keeps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("second.bms");
        std::fs::write(&path, SECOND_SIDE_TEXT).unwrap();
        let lane = |lane: Lane| lane.index() as u64;
        for (arrange, arrange_2p, expected) in [
            (3, 3, [Lane::Key14, Lane::Key1, Lane::Key1]),
            (3, 0, [Lane::Key8, Lane::Key7, Lane::Key1]),
            (0, 3, [Lane::Key14, Lane::Key7, Lane::Key1]),
            (0, 0, [Lane::Key8, Lane::Key7, Lane::Key1]),
        ] {
            let result = analyze(&path, arrange, arrange_2p, 0, 1, 0).unwrap();
            assert_eq!(result["status"], "analysis_input");
            assert_eq!(
                analyzed_notes(&result),
                [
                    (lane(expected[0]), 2_000_000),
                    (lane(expected[1]), 4_000_000),
                    (lane(expected[2]), 6_000_000)
                ],
                "{arrange} / {arrange_2p}"
            );
        }
    }

    #[test]
    fn a_single_play_second_side_option_that_is_not_reproduced_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("second.bms");
        std::fs::write(&path, SECOND_SIDE_TEXT).unwrap();
        // A 2P RANDOM with `randSC` takes another number of draws before S-RANDOM.
        assert!(analyze(&path, 3, 2, 1, 1, 0).is_err());
        // OpenLR2 draws for the 2P notes of an arrangement this runner does not know.
        assert!(analyze(&path, 0, 4, 0, 1, 0).is_err());
        let result = analyze(&case_chart("srandom_7k_seed7"), 0, 4, 0, 1, 0).unwrap();
        assert_eq!(result["status"], "analysis_input");
        assert_eq!(result["notes"].as_array().unwrap().len(), 9);
    }

    #[test]
    fn rejects_truncated_and_empty_replays() {
        assert!(records(&[]).is_err());
        assert!(records(&[0; 11]).is_err());
        assert!(records(&[0; 13]).is_err());
    }

    #[test]
    fn reads_padded_little_endian_records() {
        let bytes = [0x78, 0x56, 0x34, 0x12, 210, 99, 88, 77, 5, 0, 0, 0];
        let rows = records(&bytes).unwrap();
        assert_eq!(rows[0].ms, 0x12345678);
        assert_eq!(rows[0].op, 210);
        assert_eq!(rows[0].value, 5);
    }

    #[test]
    fn compares_a_complete_recorded_play_and_detects_a_score_difference() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tap.bms");
        std::fs::write(&path, b"#TITLE comparison test\n#BPM 120\n#RANK 3\n#PLAYER 1\n#00111:01\n")
            .unwrap();
        let imported =
            import_chart_with_assets(&path, BmsRandomSource::Lr2Seed(1), AssetLookup::Declared)
                .unwrap();
        assert_eq!(imported.chart.lane_notes[Lane::Key1.index()][0].time.0, 2_000_000);
        let md5: String =
            imported.chart.identity.file_md5.iter().map(|b| format!("{b:02x}")).collect();
        let replay_path = dir.path().join("tap.lr2rep");
        let req = Request {
            chart_path: path.to_string_lossy().into_owned(),
            replay_path: replay_path.to_string_lossy().into_owned(),
            md5,
            trace_path: Some(dir.path().join("trace.csv").to_string_lossy().into_owned()),
            poll_trace: None,
            analysis_only: false,
            oracle_output_path: None,
            dump_path: None,
            seed: 1,
            ..Default::default()
        };
        for (input_ms, status, ex, arrange, fixed_key, lane) in [
            (2000_i32, "match", 2, 0, 0, 1),
            (2025, "mismatch", 1, 0, 0, 1),
            (2000, "match", 2, 2, 5, 5),
        ] {
            let mut bytes = Vec::new();
            for (ms, op, val) in [
                (0, 105, fixed_key),
                (0, 106, 0),
                (0, 107, 0),
                (0, 201, 0),
                (0, 202, 0),
                (0, 204, 0),
                (0, 205, 0),
                (0, 206, 0),
                (0, 90, 0),
                (0, 103, arrange),
                (0, 200, 1),
                (input_ms, lane, 1),
                (input_ms, 210, 5),
            ] {
                bytes.extend_from_slice(&ms.to_le_bytes());
                bytes.extend_from_slice(&[op, 0, 0, 0]);
                bytes.extend_from_slice(&i32::to_le_bytes(val));
            }
            std::fs::write(&replay_path, bytes).unwrap();
            let result = compare(&req).unwrap();
            assert_eq!(result["status"], status);
            assert_eq!(result["bmz_ex"], ex);
            assert_eq!(result["reference_ex"], 2);
            let trace = std::fs::read_to_string(req.trace_path.as_ref().unwrap()).unwrap();
            assert_eq!(trace.lines().count(), 2);
        }
        let invalid = Request { md5: "0".repeat(32), ..req };
        assert!(compare(&invalid).unwrap_err().to_string().contains("MD5"));
    }

    #[test]
    fn recorded_dp_judgements_and_mines_must_match_the_flipped_side() {
        let dir = tempfile::tempdir().unwrap();
        let chart = dir.path().join("flip.bms");
        std::fs::write(&chart, b"#PLAYER 3\n#BPM 120\n#00121:01\n#002D1:04\n#00311:01\n").unwrap();
        let imported =
            import_chart_with_assets(&chart, BmsRandomSource::Lr2Seed(1), AssetLookup::Declared)
                .unwrap();
        let path = dir.path().join("flip.lr2rep");
        let req = Request {
            chart_path: chart.to_string_lossy().into_owned(),
            replay_path: path.to_string_lossy().into_owned(),
            md5: imported.chart.identity.file_md5.iter().map(|b| format!("{b:02x}")).collect(),
            ..Default::default()
        };
        for (first, mine, status) in
            [(210, 215, "match"), (211, 215, "judgement_sequence_mismatch"), (210, 214, "mismatch")]
        {
            let mut bytes = Vec::new();
            for (ms, op, val) in [
                (0_i32, 105, 0),
                (0, 106, 0),
                (0, 107, 0),
                (0, 201, 0),
                (0, 202, 0),
                (0, 204, 0),
                (0, 205, 0),
                (0, 206, 1),
                (0, 90, 0),
                (0, 103, 0),
                (0, 157, 0),
                (0, 200, 1),
                (2000, 1, 1),
                (2000, first, 5),
                (2010, 1, 0),
                (4000, 21, 1),
                (4000, mine, 4),
                (4010, 21, 0),
                (6000, 21, 1),
                (6000, 211, 5),
            ] {
                bytes.extend_from_slice(&ms.to_le_bytes());
                bytes.extend_from_slice(&[op, 0, 0, 0]);
                bytes.extend_from_slice(&i32::to_le_bytes(val));
            }
            std::fs::write(&path, bytes).unwrap();
            let result = compare(&req).unwrap();
            assert_eq!(result["status"], status, "{result}");
            assert_eq!(result["sequence_equal"], first == 210);
            assert_eq!(result["mine_hits_equal"], mine == 215);
        }
    }

    #[test]
    fn equal_counts_with_different_judgement_order_are_not_a_match() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("two.bms");
        std::fs::write(
            &path,
            b"#TITLE order test\n#BPM 120\n#RANK 3\n#PLAYER 1\n#00111:01\n#00112:01\n",
        )
        .unwrap();
        let imported =
            import_chart_with_assets(&path, BmsRandomSource::Lr2Seed(1), AssetLookup::Declared)
                .unwrap();
        let md5: String =
            imported.chart.identity.file_md5.iter().map(|b| format!("{b:02x}")).collect();
        let replay_path = dir.path().join("two.lr2rep");
        let mut bytes = Vec::new();
        for (ms, op, val) in [
            (0_i32, 105, 0),
            (0, 106, 0),
            (0, 107, 0),
            (0, 201, 0),
            (0, 202, 0),
            (0, 204, 0),
            (0, 205, 0),
            (0, 206, 0),
            (0, 90, 0),
            (0, 103, 0),
            (0, 200, 1),
            (2000, 1, 1),
            (2000, 210, 4),
            (2025, 2, 1),
            (2025, 210, 5),
        ] {
            bytes.extend_from_slice(&ms.to_le_bytes());
            bytes.extend_from_slice(&[op, 0, 0, 0]);
            bytes.extend_from_slice(&i32::to_le_bytes(val));
        }
        std::fs::write(&replay_path, bytes).unwrap();
        let result = compare(&Request {
            chart_path: path.to_string_lossy().into_owned(),
            replay_path: replay_path.to_string_lossy().into_owned(),
            md5,
            trace_path: None,
            poll_trace: None,
            analysis_only: false,
            oracle_output_path: None,
            dump_path: None,
            seed: 1,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(result["status"], "judgement_sequence_mismatch");
        assert_eq!(result["ex_delta"], 0);
        assert_eq!(result["sequence_equal"], false);
    }
}
