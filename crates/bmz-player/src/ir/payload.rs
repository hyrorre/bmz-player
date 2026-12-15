use bmz_chart::model::{LongNoteMode, NoteKind, PlayableChart, TimingEventKind};
use bmz_core::input::InputDeviceKind;
use bmz_gameplay::gauge::gauge_total_for_key_mode;
use bmz_gameplay::result::PlayResult;
use bmz_gameplay::score::scored_note_count;

use crate::ln_policy::{ChartLnProfile, LnScorePolicy, played_ln_mode};
use crate::select_options::{ArrangeOption, DoubleOption, DoubleOptionScoreBucket};
use crate::storage::common::hash_to_hex;
use crate::storage::score_db::encode_beatoraja_ghost;

use super::types::{
    IrChartBpm, IrChartFeatures, IrChartLnProfile, IrChartNotes, IrChartPayload, IrChartUrls,
    IrClientInfo, IrEffectiveLnMode, IrJudgePayload, IrJudgeSidePayload, IrResultPayload,
    IrRulePayload, IrScoreSubmission,
};

/// Generate once before enqueue; retries must use the persisted payload.
/// `play_options.auto_scratch_scoring` for BATTLE AS scores that leave the auto
/// scratch out of scoring. BMZ IR uses it to distinguish new and old BMZ plays.
pub const AUTO_SCRATCH_SCORING_UNSCORED: &str = "unscored";
pub(crate) const LEGACY_BATTLE_AS_MESSAGE: &str =
    "BATTLE AS score recorded before auto scratch left scoring";

pub(crate) fn is_legacy_battle_as(
    double_option: Option<&str>,
    source_kind: Option<&str>,
    scoring: Option<&str>,
) -> bool {
    let normalize = |value: Option<&str>| {
        value.unwrap_or_default().trim().to_ascii_lowercase().replace('-', "_")
    };
    matches!(normalize(double_option).as_str(), "battle_auto_scratch" | "battle_assist")
        && matches!(normalize(source_kind).as_str(), "" | "local")
        && scoring != Some(AUTO_SCRATCH_SCORING_UNSCORED)
}

pub(crate) fn insert_auto_scratch_scoring(
    play_options: &mut std::collections::BTreeMap<String, serde_json::Value>,
    double_option: DoubleOptionScoreBucket,
) {
    if double_option == DoubleOptionScoreBucket::BattleAutoScratch {
        play_options.insert(
            "auto_scratch_scoring".to_string(),
            serde_json::Value::String(AUTO_SCRATCH_SCORING_UNSCORED.to_string()),
        );
    }
}

pub fn new_score_idempotency_key() -> anyhow::Result<String> {
    Ok(format!("bmz-score-v2-{}", new_submission_uuid()?))
}

pub(crate) fn new_course_idempotency_key() -> anyhow::Result<String> {
    Ok(format!("bmz-course-v2-{}", new_submission_uuid()?))
}

fn new_submission_uuid() -> anyhow::Result<uuid::Uuid> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| anyhow::anyhow!("failed to generate IR submission UUID: {error}"))?;
    Ok(uuid::Builder::from_random_bytes(bytes).into_uuid())
}

#[derive(Debug, Clone)]
pub struct IrSubmissionContext {
    pub played_at: i64,
    /// Hardware-paced time actually played from chart time zero to the terminal state.
    pub play_duration_ms: Option<u64>,
    /// Duration stored by the library scan, before play-time chart transforms.
    pub chart_length_ms: Option<u64>,
    pub ln_policy: LnScorePolicy,
    /// FORCE変換前の元譜面に含まれるLN種別。
    pub source_ln_profile: ChartLnProfile,
    pub gauge_option: String,
    pub device_type: InputDeviceKind,
    pub idempotency_key: String,
    pub arrange: ArrangeOption,
    pub arrange_2p: ArrangeOption,
    pub double_option: DoubleOptionScoreBucket,
    pub applied_double_option: DoubleOption,
    pub arrange_seed: Option<i64>,
    pub random_seed: Option<i64>,
    /// Provider-neutral seed semantics. Providers decide which options/schemes they accept.
    pub seed_scheme: String,
    pub bms_random_choices: Vec<i32>,
    pub bms_switch_choices: Vec<u64>,
    pub rule_mode: String,
    /// コース/Dan進行中の単曲結果。IRごとの互換lamp制約に使う。
    pub course_stage: bool,
    /// 保存済みリプレイファイルの SHA256 (hex)。リプレイが無ければ None。
    pub replay_hash: Option<String>,
}

pub fn build_score_submission(
    chart: &PlayableChart,
    result: &PlayResult,
    context: IrSubmissionContext,
) -> IrScoreSubmission {
    let effective_ln_mode =
        played_ln_mode(context.source_ln_profile, context.ln_policy).unwrap_or(LongNoteMode::Ln);
    let judges = &result.score.judges;
    let mut play_options = std::collections::BTreeMap::new();
    let arrange_1p = arrange_option_ir(context.arrange).to_string();
    let arrange_2p = arrange_option_ir(context.arrange_2p).to_string();
    play_options.insert(
        "device_type".to_string(),
        serde_json::Value::String(context.device_type.as_str().to_string()),
    );
    // "option" is the legacy 1P arrange key used by early BMZ IR payloads.
    play_options.insert("option".to_string(), serde_json::Value::String(arrange_1p.clone()));
    play_options.insert("arrange_1p".to_string(), serde_json::Value::String(arrange_1p));
    play_options.insert("arrange_2p".to_string(), serde_json::Value::String(arrange_2p));
    play_options.insert(
        "double_option".to_string(),
        serde_json::Value::String(context.double_option.ir_value().to_string()),
    );
    play_options.insert(
        "applied_double_option".to_string(),
        serde_json::Value::String(context.applied_double_option.ir_value().to_string()),
    );
    insert_auto_scratch_scoring(&mut play_options, context.double_option);
    play_options.insert("source_kind".to_string(), serde_json::Value::String("local".to_string()));
    if let Some(seed) = context.arrange_seed {
        play_options.insert("seed".to_string(), serde_json::json!(seed.to_string()));
    }
    if let Some(seed) = context.random_seed {
        play_options.insert("random_seed".to_string(), serde_json::json!(seed.to_string()));
    }
    if !context.seed_scheme.is_empty() {
        play_options.insert(
            "seed_scheme".to_string(),
            serde_json::Value::String(context.seed_scheme.clone()),
        );
    }
    if !context.bms_random_choices.is_empty() {
        play_options.insert(
            "bms_random_choices".to_string(),
            serde_json::json!(context.bms_random_choices),
        );
    }
    if !context.bms_switch_choices.is_empty() {
        play_options.insert(
            "bms_switch_choices".to_string(),
            serde_json::json!(context.bms_switch_choices),
        );
    }
    if !context.rule_mode.is_empty() {
        play_options
            .insert("rule_mode".to_string(), serde_json::Value::String(context.rule_mode.clone()));
    }
    if context.course_stage {
        play_options.insert("course_stage".to_string(), serde_json::Value::Bool(true));
    }
    let ghost =
        encode_beatoraja_ghost(&result.score.ghost).ok().filter(|encoded| !encoded.is_empty());

    let mut chart_payload =
        build_ir_chart_payload_with_ln_profile(chart, context.source_ln_profile);
    // The hash identifies the original SP chart. D-BATTLE doubles the scoring
    // denominator, but must not register that hash as a DP chart in either IR.
    if context.applied_double_option.is_battle()
        && let Some(mode) = DoubleOption::battle_source_key_mode(chart.metadata.key_mode)
    {
        chart_payload.mode = mode.as_str().to_string();
        if let Some(source) = chart.metadata.source_note_counts {
            chart_payload.notes = source;
            chart_payload.features.mine = source.mine > 0;
        } else {
            // Plain BATTLE copies each note, LN and mine to both sides.
            let notes = &mut chart_payload.notes;
            for count in [
                &mut notes.total,
                &mut notes.ln,
                &mut notes.cn,
                &mut notes.hcn,
                &mut notes.hln,
                &mut notes.mine,
            ] {
                debug_assert!(*count % 2 == 0, "BATTLE chart count is not doubled: {count}");
                *count /= 2;
            }
        }
        chart_payload.total =
            Some(gauge_total_for_key_mode(mode, chart.metadata.total, chart_payload.notes.total));
    }
    chart_payload.length_ms = context.chart_length_ms;
    let key_mode = chart_payload.mode.clone();
    let clear = if context.course_stage {
        crate::storage::play_result::course_stage_clear_type(result.clear_type)
    } else {
        result.clear_type
    };

    IrScoreSubmission {
        client: IrClientInfo {
            name: "BMZ".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            platform: std::env::consts::OS.to_string(),
        },
        chart: chart_payload,
        rule: IrRulePayload {
            play_mode: play_mode_payload(&key_mode),
            key_mode,
            gauge: context.gauge_option,
            ln_policy: context.ln_policy,
            effective_ln_mode: effective_ln_mode_payload(effective_ln_mode),
            judge_algorithm: "bmz_v1".to_string(),
            scoring: "bms_ex_score_v1".to_string(),
            rule_mode: context.rule_mode.clone(),
        },
        result: IrResultPayload {
            clear: clear.as_str().to_string(),
            played_at: context.played_at,
            duration_ms: context.play_duration_ms,
            judges: IrJudgePayload {
                fast: IrJudgeSidePayload {
                    pgreat: judges.fast_pgreat,
                    great: judges.fast_great,
                    good: judges.fast_good,
                    bad: judges.fast_bad,
                    poor: judges.fast_poor,
                    empty_poor: judges.fast_empty_poor,
                },
                slow: IrJudgeSidePayload {
                    pgreat: judges.slow_pgreat,
                    great: judges.slow_great,
                    good: judges.slow_good,
                    bad: judges.slow_bad,
                    poor: judges.slow_poor,
                    empty_poor: judges.slow_empty_poor,
                },
            },
            ex_score: result.score.ex_score(),
            max_combo: result.score.max_combo,
            notes: result.total_notes,
            pass_notes: Some(result.score.past_notes.min(result.total_notes)),
            min_bp: result.record_bp(),
            min_cb: result.record_cb(),
            ghost,
        },
        play_options,
        replay: context.replay_hash.map(|hash| super::types::IrReplayPayload {
            hash,
            format: crate::storage::replay::GZIP_FORMAT.to_string(),
            upload_intent: "later".to_string(),
        }),
        evidence: Default::default(),
        idempotency_key: context.idempotency_key,
    }
}

pub fn build_ir_chart_payload(chart: &PlayableChart) -> IrChartPayload {
    build_ir_chart_payload_with_ln_profile(chart, ChartLnProfile::from_chart(chart))
}

fn build_ir_chart_payload_with_ln_profile(
    chart: &PlayableChart,
    ln_profile: ChartLnProfile,
) -> IrChartPayload {
    let (min_bpm, max_bpm) = chart_bpm_range(chart);
    let notes = chart_note_counts(chart);
    let gauge_total =
        gauge_total_for_key_mode(chart.metadata.key_mode, chart.metadata.total, notes.total);

    IrChartPayload {
        kaleid: chart.metadata.kaleid.clone(),
        source_format: chart.metadata.source_format.as_str().to_string(),
        sha256: hash_to_hex(&chart.identity.file_sha256),
        md5: Some(hash_to_hex(&chart.identity.file_md5)),
        length_ms: None,
        ln_profile: IrChartLnProfile {
            has_undefined_ln: ln_profile.has_undefined_ln,
            has_defined_ln: ln_profile.has_defined_ln,
            has_defined_cn: ln_profile.has_defined_cn,
            has_defined_hcn: ln_profile.has_defined_hcn,
            has_defined_hln: ln_profile.has_defined_hln,
        },
        title: chart.metadata.title.clone(),
        subtitle: chart.metadata.subtitle.clone(),
        genre: chart.metadata.genre.clone(),
        artist: chart.metadata.artist.clone(),
        subartists: subartists(&chart.metadata.subartist),
        mode: chart.metadata.key_mode.as_str().to_string(),
        level: parse_play_level(&chart.metadata.play_level),
        difficulty: chart.metadata.difficulty_name.clone(),
        total: Some(gauge_total),
        judge: chart.metadata.judge_rank,
        bpm: Some(IrChartBpm { min: Some(min_bpm), max: Some(max_bpm) }),
        notes,
        features: IrChartFeatures {
            hln: chart.metadata.kaleid.effective.hln,
            conditional: chart.metadata.kaleid.source.conditional,
            free_zone: chart.metadata.kaleid.effective.free_zone,
            potion: chart.metadata.kaleid.effective.potion,
            dummy: chart.metadata.kaleid.effective.dummy,
            random: chart.metadata.has_bms_random,
            stop: chart
                .timing_events
                .iter()
                .any(|event| matches!(event.kind, TimingEventKind::Stop { .. })),
            ln: ln_profile.has_undefined_ln || ln_profile.has_defined_ln,
            cn: ln_profile.has_defined_cn,
            hcn: ln_profile.has_defined_hcn,
            mine: notes.mine > 0,
        },
        urls: chart_registry_urls(chart),
        headers: Default::default(),
    }
}

pub(crate) fn chart_note_counts(chart: &PlayableChart) -> IrChartNotes {
    let mut notes = IrChartNotes {
        total: scored_note_count(chart),
        mine: chart.lane_notes.iter().flatten().filter(|note| note.kind == NoteKind::Mine).count()
            as u32,
        ..Default::default()
    };
    for pair in &chart.long_notes {
        if chart.is_dummy_long(pair) || chart.is_free_zone_inner(pair.start_note_id) {
            continue;
        }
        notes.ln += 1;
        notes.cn += u32::from(pair.mode == Some(LongNoteMode::Cn));
        notes.hcn += u32::from(pair.mode == Some(LongNoteMode::Hcn));
        notes.hln +=
            u32::from(pair.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hln);
    }
    notes
}

fn chart_registry_urls(chart: &PlayableChart) -> Option<IrChartUrls> {
    let source = non_empty_string(&chart.metadata.source_url);
    let append = non_empty_string(&chart.metadata.append_url);
    if source.is_none() && append.is_none() { None } else { Some(IrChartUrls { source, append }) }
}

fn non_empty_string(value: &str) -> Option<String> {
    if value.is_empty() { None } else { Some(value.to_string()) }
}

fn chart_bpm_range(chart: &PlayableChart) -> (f64, f64) {
    let mut min_bpm = chart.metadata.initial_bpm;
    let mut max_bpm = chart.metadata.initial_bpm;
    for event in &chart.timing_events {
        if let TimingEventKind::BpmChange { bpm } = event.kind {
            min_bpm = min_bpm.min(bpm);
            max_bpm = max_bpm.max(bpm);
        }
    }
    (min_bpm, max_bpm)
}

fn parse_play_level(value: &str) -> Option<i32> {
    let trimmed = value.trim();
    if trimmed.is_empty() { None } else { trimmed.parse().ok() }
}

fn effective_ln_mode_payload(mode: LongNoteMode) -> IrEffectiveLnMode {
    match mode {
        LongNoteMode::Ln => IrEffectiveLnMode::Ln,
        LongNoteMode::Cn => IrEffectiveLnMode::Cn,
        LongNoteMode::Hcn => IrEffectiveLnMode::Hcn,
        LongNoteMode::Hln => IrEffectiveLnMode::Hln,
    }
}

fn play_mode_payload(value: &str) -> String {
    match value {
        "10K" | "14K" | "48K" => "double",
        _ => "single",
    }
    .to_string()
}

fn subartists(value: &str) -> Vec<String> {
    if value.is_empty() { Vec::new() } else { vec![value.to_string()] }
}

fn arrange_option_ir(arrange: ArrangeOption) -> &'static str {
    match arrange {
        ArrangeOption::Normal => "normal",
        ArrangeOption::Mirror => "mirror",
        ArrangeOption::Random => "random",
        ArrangeOption::RRandom => "r-random",
        ArrangeOption::SRandom => "s-random",
        ArrangeOption::Spiral => "spiral",
        ArrangeOption::HRandom => "h-random",
        ArrangeOption::AllScratch => "all-scr",
        ArrangeOption::RandomEx => "random-ex",
        ArrangeOption::SRandomEx => "s-random-ex",
        ArrangeOption::FRandom => "f-random",
        ArrangeOption::MFRandom => "mf-random",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use bmz_chart::model::{ChartMetadata, PlayableChart};
    use bmz_core::chart::ChartIdentity;
    use bmz_core::clear::{ClearType, GaugeType};
    use bmz_core::lane::KeyMode;
    use bmz_gameplay::result::PlayResult;
    use bmz_gameplay::score::ScoreState;

    use crate::select_options::ArrangeOption;

    use super::*;

    #[test]
    fn f_random_options_remain_available_to_ir_providers() {
        assert_eq!(arrange_option_ir(ArrangeOption::FRandom), "f-random");
        assert_eq!(arrange_option_ir(ArrangeOption::MFRandom), "mf-random");
    }

    #[test]
    fn build_score_submission_uses_bmz_bp_and_cb() {
        let chart = PlayableChart {
            identity: ChartIdentity { file_md5: [1; 16], file_sha256: [2; 32] },
            metadata: ChartMetadata {
                title: "Title".to_string(),
                key_mode: KeyMode::K7,
                ..ChartMetadata::default()
            },
            lane_notes: std::array::from_fn(|_| Default::default()),
            long_notes: Vec::new(),
            bgm_events: Vec::new(),
            bga_events: Vec::new(),
            timing_events: Vec::new(),
            scroll_events: Vec::new(),
            speed_events: Vec::new(),
            judge_rank_events: Vec::new(),
            bgm_volume_events: Vec::new(),
            key_volume_events: Vec::new(),
            text_events: Vec::new(),
            bga_opacity_events: Vec::new(),
            bga_argb_events: Vec::new(),
            swbga_definitions: Vec::new(),
            bga_keybound_events: Vec::new(),
            bga_asset_by_bmp_key: Default::default(),
            bar_lines: Vec::new(),
            sounds: Vec::new(),
            bga_assets: Vec::new(),
            total_notes: 1,
            end_time: bmz_core::time::TimeUs(0),
        };
        let mut score = ScoreState::default();
        score.judges.fast_bad = 1;
        score.judges.slow_poor = 2;
        score.judges.fast_empty_poor = 3;
        let result = PlayResult {
            chart_sha256: [2; 32],
            clear_type: ClearType::Normal,
            gauge_type: GaugeType::Normal,
            gauge_value: 80.0,
            total_notes: 1,
            score,
            autoplay: false,
        };

        let context = IrSubmissionContext {
            played_at: 100,
            play_duration_ms: Some(123_456),
            chart_length_ms: Some(125_000),
            ln_policy: LnScorePolicy::ForceLn,
            source_ln_profile: ChartLnProfile { has_defined_cn: true, ..Default::default() },
            gauge_option: "normal".to_string(),
            device_type: InputDeviceKind::Controller,
            idempotency_key: "score_local_1".to_string(),
            arrange: ArrangeOption::Random,
            arrange_2p: ArrangeOption::Mirror,
            double_option: DoubleOptionScoreBucket::Battle,
            applied_double_option: DoubleOption::Battle,
            arrange_seed: Some(42),
            random_seed: Some(42),
            seed_scheme: "beatoraja_24bit_v1".to_string(),
            bms_random_choices: vec![2, 1],
            bms_switch_choices: vec![2_000_000_000_000],
            rule_mode: "Beatoraja".to_string(),
            course_stage: false,
            replay_hash: Some("ab".repeat(32)),
        };
        let payload = build_score_submission(&chart, &result, context.clone());
        for (profile, setting, force, mode) in [
            (
                ChartLnProfile {
                    has_undefined_ln: true,
                    has_defined_ln: true,
                    ..Default::default()
                },
                crate::ln_policy::LnPolicySetting::AutoLn,
                LnScorePolicy::ForceLn,
                IrEffectiveLnMode::Ln,
            ),
            (
                ChartLnProfile {
                    has_undefined_ln: true,
                    has_defined_cn: true,
                    ..Default::default()
                },
                crate::ln_policy::LnPolicySetting::AutoCn,
                LnScorePolicy::ForceCn,
                IrEffectiveLnMode::Cn,
            ),
            (
                ChartLnProfile {
                    has_undefined_ln: true,
                    has_defined_hcn: true,
                    ..Default::default()
                },
                crate::ln_policy::LnPolicySetting::AutoHcn,
                LnScorePolicy::ForceHcn,
                IrEffectiveLnMode::Hcn,
            ),
        ] {
            let policy = crate::ln_policy::score_ln_policy(setting, profile);
            let normalized = build_score_submission(
                &chart,
                &result,
                IrSubmissionContext {
                    source_ln_profile: profile,
                    ln_policy: policy,
                    ..context.clone()
                },
            );
            assert_eq!(normalized.rule.ln_policy, force);
            assert_eq!(normalized.rule.effective_ln_mode, mode);
            assert!(normalized.chart.ln_profile.has_undefined_ln);
            assert_eq!(normalized.chart.ln_profile.has_defined_ln, profile.has_defined_ln);
            assert_eq!(normalized.chart.ln_profile.has_defined_cn, profile.has_defined_cn);
            assert_eq!(normalized.chart.ln_profile.has_defined_hcn, profile.has_defined_hcn);
        }

        assert_eq!(payload.result.min_bp, 6);
        assert_eq!(payload.result.min_cb, 3);
        assert_eq!(payload.result.duration_ms, Some(123_456));
        assert_eq!(payload.chart.length_ms, Some(125_000));
        assert_eq!(payload.result.pass_notes, Some(result.score.past_notes));
        assert_eq!(payload.rule.ln_policy, LnScorePolicy::ForceLn);
        assert_eq!(payload.rule.effective_ln_mode, IrEffectiveLnMode::Ln);
        assert!(payload.chart.ln_profile.has_defined_cn);
        assert!(!payload.chart.ln_profile.has_defined_ln);
        assert_eq!(payload.rule.rule_mode, "Beatoraja");
        assert_eq!(payload.rule.key_mode, "7K");
        assert_eq!(
            payload.play_options.get("device_type"),
            Some(&serde_json::Value::String("controller".to_string()))
        );
        assert_eq!(
            payload.play_options.get("option"),
            Some(&serde_json::Value::String("random".to_string()))
        );
        assert_eq!(
            payload.play_options.get("arrange_1p"),
            Some(&serde_json::Value::String("random".to_string()))
        );
        assert_eq!(
            payload.play_options.get("arrange_2p"),
            Some(&serde_json::Value::String("mirror".to_string()))
        );
        assert_eq!(
            payload.play_options.get("applied_double_option"),
            Some(&serde_json::Value::String("battle".to_string()))
        );
        assert_eq!(
            payload.play_options.get("source_kind"),
            Some(&serde_json::Value::String("local".to_string()))
        );
        assert_eq!(
            payload.play_options.get("double_option"),
            Some(&serde_json::Value::String("battle".to_string()))
        );
        assert_eq!(payload.play_options.get("seed"), Some(&serde_json::json!("42")));
        assert_eq!(payload.play_options.get("random_seed"), Some(&serde_json::json!("42")));
        assert_eq!(
            payload.play_options.get("seed_scheme"),
            Some(&serde_json::json!("beatoraja_24bit_v1"))
        );
        assert_eq!(
            payload.play_options.get("bms_random_choices"),
            Some(&serde_json::json!([2, 1]))
        );
        assert_eq!(
            payload.play_options.get("bms_switch_choices"),
            Some(&serde_json::json!([2_000_000_000_000_u64]))
        );
        for (dp, sp) in [(KeyMode::K10, "5K"), (KeyMode::K14, "7K")] {
            let mut battle_chart = chart.clone();
            battle_chart.metadata.key_mode = dp;
            battle_chart.metadata.source_format = bmz_chart::model::ChartSourceFormat::Bms;
            battle_chart.metadata.kaleid = bmz_chart::kaleid::KaleidProvenance::imported();
            battle_chart.total_notes = 2;
            battle_chart.metadata.total = None;
            for (index, lane) in
                [bmz_core::lane::Lane::Key1, bmz_core::lane::Lane::Key8].into_iter().enumerate()
            {
                battle_chart.lane_notes[lane.index()].push(bmz_chart::model::NoteEvent {
                    id: bmz_core::ids::NoteId(index as u32),
                    lane,
                    tick: bmz_core::time::ChartTick(0),
                    sub_tick: 0,
                    time: bmz_core::time::TimeUs(0),
                    kind: NoteKind::Tap,
                    sound: None,
                    layered_sounds: Vec::new(),
                    damage: None,
                });
            }
            for double in [DoubleOption::Battle, DoubleOption::BattleAutoScratch] {
                let battle = build_score_submission(
                    &battle_chart,
                    &PlayResult { total_notes: 2, ..result.clone() },
                    IrSubmissionContext {
                        double_option: double.score_bucket(),
                        applied_double_option: double,
                        ..context.clone()
                    },
                );
                assert_eq!(battle.chart.mode, sp);
                assert_eq!(battle.rule.key_mode, sp);
                assert_eq!(battle.rule.play_mode, "single");
                assert_eq!(battle.chart.notes.total, 1);
                assert_eq!(battle.result.notes, 2);
                assert_eq!(
                    battle.chart.total,
                    Some(bmz_gameplay::gauge::gauge_total_for_chart(None, 1))
                );
                assert_eq!(battle.play_options["double_option"], double.ir_value());
                assert_eq!(
                    battle.play_options.get("auto_scratch_scoring").and_then(|v| v.as_str()),
                    (double == DoubleOption::BattleAutoScratch)
                        .then_some(AUTO_SCRATCH_SCORING_UNSCORED)
                );
                crate::ir::bms_ir::ensure_score_payload_supported(&battle).unwrap();
            }
        }
        let replay = payload.replay.expect("replay payload");
        assert_eq!(replay.hash, "ab".repeat(32));
        assert_eq!(replay.format, "bmz-replay-gzip-v1");
        assert_eq!(replay.upload_intent, "later");
    }

    #[test]
    fn battle_submission_restores_source_ln_mine_counts_and_total() {
        use bmz_chart::model::{LongNotePair, LongNoteStyle, NoteEvent};
        use bmz_core::lane::Lane;

        fn note(id: u32, lane: Lane, kind: NoteKind, tick: u64) -> NoteEvent {
            NoteEvent {
                id: bmz_core::ids::NoteId(id),
                lane,
                tick: bmz_core::time::ChartTick(tick),
                sub_tick: 0,
                time: bmz_core::time::TimeUs(tick as i64 * 1_000),
                kind,
                sound: None,
                layered_sounds: Vec::new(),
                damage: (kind == NoteKind::Mine).then_some(10.0),
            }
        }
        fn long(id: u32, lane: Lane, mode: Option<LongNoteMode>) -> (LongNotePair, [NoteEvent; 2]) {
            let pair = LongNotePair {
                lane,
                style: LongNoteStyle::ChannelPair,
                mode,
                start_note_id: bmz_core::ids::NoteId(id),
                end_note_id: bmz_core::ids::NoteId(id + 1),
                start_tick: bmz_core::time::ChartTick(0),
                start_sub_tick: 0,
                end_tick: bmz_core::time::ChartTick(96),
                end_sub_tick: 0,
                start_time: bmz_core::time::TimeUs(0),
                end_time: bmz_core::time::TimeUs(96_000),
                sound: None,
            };
            let start = note(id, lane, NoteKind::LongStart, 0);
            (pair, [start, note(id + 1, lane, NoteKind::LongEnd, 96)])
        }
        // Mirrors `apply_battle_double_option`: every 1P note is copied to the
        // matching 2P lane with a fresh ID.
        fn build(
            key_mode: KeyMode,
            lanes: &[(Lane, Lane)],
            doubled: bool,
            total: Option<f64>,
        ) -> PlayableChart {
            let mut chart = PlayableChart {
                identity: ChartIdentity { file_md5: [1; 16], file_sha256: [2; 32] },
                metadata: ChartMetadata {
                    title: "Title".to_string(),
                    key_mode,
                    total,
                    source_format: bmz_chart::model::ChartSourceFormat::Bms,
                    kaleid: bmz_chart::kaleid::KaleidProvenance::imported(),
                    ..ChartMetadata::default()
                },
                lane_notes: std::array::from_fn(|_| Default::default()),
                long_notes: Vec::new(),
                bgm_events: Vec::new(),
                bga_events: Vec::new(),
                timing_events: Vec::new(),
                scroll_events: Vec::new(),
                speed_events: Vec::new(),
                judge_rank_events: Vec::new(),
                bgm_volume_events: Vec::new(),
                key_volume_events: Vec::new(),
                text_events: Vec::new(),
                bga_opacity_events: Vec::new(),
                bga_argb_events: Vec::new(),
                swbga_definitions: Vec::new(),
                bga_keybound_events: Vec::new(),
                bga_asset_by_bmp_key: Default::default(),
                bar_lines: Vec::new(),
                sounds: Vec::new(),
                bga_assets: Vec::new(),
                total_notes: 0,
                end_time: bmz_core::time::TimeUs(96_000),
            };
            let sides = if doubled { 2 } else { 1 };
            for side in 0..sides {
                let lane = |index: usize| if side == 0 { lanes[index].0 } else { lanes[index].1 };
                let base = side * 100;
                chart.lane_notes[lane(0).index()].push(note(base, lane(0), NoteKind::Tap, 0));
                chart.lane_notes[lane(0).index()].push(note(base + 1, lane(0), NoteKind::Mine, 48));
                for (offset, index, mode) in [
                    (10, 2, Some(LongNoteMode::Ln)),
                    (20, 0, Some(LongNoteMode::Cn)),
                    (30, 4, Some(LongNoteMode::Hcn)),
                    (40, 5, Some(LongNoteMode::Hln)),
                ] {
                    let (pair, notes) = long(base + offset, lane(index), mode);
                    chart.lane_notes[pair.lane.index()].extend(notes);
                    chart.long_notes.push(pair);
                }
                chart.lane_notes[lane(0).index()].sort_by_key(|note| (note.time, note.id.0));
                // Tap and four LN heads; CN/HCN ends are added by the scorer.
                chart.total_notes += 5;
            }
            chart
        }

        let context = IrSubmissionContext {
            played_at: 100,
            play_duration_ms: Some(96),
            chart_length_ms: Some(96),
            ln_policy: LnScorePolicy::AutoLn,
            source_ln_profile: ChartLnProfile {
                has_defined_ln: true,
                has_defined_cn: true,
                has_defined_hcn: true,
                has_defined_hln: true,
                ..Default::default()
            },
            gauge_option: "normal".to_string(),
            device_type: InputDeviceKind::Keyboard,
            idempotency_key: "score_local_1".to_string(),
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOptionScoreBucket::Off,
            applied_double_option: DoubleOption::Off,
            arrange_seed: None,
            random_seed: None,
            seed_scheme: String::new(),
            bms_random_choices: Vec::new(),
            bms_switch_choices: Vec::new(),
            rule_mode: "Beatoraja".to_string(),
            course_stage: false,
            replay_hash: None,
        };
        fn counts(notes: IrChartNotes) -> (u32, u32, u32, u32, u32, u32) {
            (notes.total, notes.ln, notes.cn, notes.hcn, notes.hln, notes.mine)
        }
        // Lanes shared by 5K and 7K, paired with their 2P copies.
        let lanes = [
            (Lane::Scratch, Lane::Scratch2),
            (Lane::Key1, Lane::Key8),
            (Lane::Key2, Lane::Key9),
            (Lane::Key3, Lane::Key10),
            (Lane::Key4, Lane::Key11),
            (Lane::Key5, Lane::Key12),
        ];
        for (source_mode, doubled_mode) in
            [(KeyMode::K7, KeyMode::K14), (KeyMode::K5, KeyMode::K10), (KeyMode::K24, KeyMode::K48)]
        {
            let mut lanes = lanes;
            if source_mode == KeyMode::K24 {
                lanes = [
                    (Lane::WheelUp, Lane::WheelUp2),
                    (Lane::Key1, Lane::Key25),
                    (Lane::Key2, Lane::Key26),
                    (Lane::Key3, Lane::Key27),
                    (Lane::Key23, Lane::Key47),
                    (Lane::Key24, Lane::Key48),
                ];
            }
            for total in [Some(345.0), None] {
                let source = build(source_mode, &lanes, false, total);
                let battle_chart = build(doubled_mode, &lanes, true, total);
                let source_result = PlayResult {
                    chart_sha256: [2; 32],
                    clear_type: ClearType::Normal,
                    gauge_type: GaugeType::Normal,
                    gauge_value: 80.0,
                    total_notes: scored_note_count(&source),
                    score: ScoreState::default(),
                    autoplay: false,
                };
                let expected = build_score_submission(&source, &source_result, context.clone());
                assert_eq!(counts(expected.chart.notes), (7, 4, 1, 1, 1, 1));
                assert_eq!(
                    expected.chart.total,
                    Some(total.unwrap_or(if source_mode.is_keyboard() { 300.0 } else { 260.0 }))
                );
                assert_eq!(expected.chart.mode, source_mode.as_str());
                assert_eq!(expected.rule.play_mode, "single");
                let direct = build_score_submission(
                    &battle_chart,
                    &PlayResult { total_notes: 14, ..source_result.clone() },
                    IrSubmissionContext { device_type: InputDeviceKind::Midi, ..context.clone() },
                );
                assert_eq!(direct.rule.key_mode, doubled_mode.as_str());
                assert_eq!(direct.rule.play_mode, "double");
                assert_eq!(direct.play_options["device_type"], "midi");
                assert_eq!(direct.chart.notes.total, 14);
                assert_eq!(scored_note_count(&battle_chart), 14);
                for double in [DoubleOption::Battle, DoubleOption::BattleAutoScratch] {
                    let mut played_chart = battle_chart.clone();
                    let expected_result_notes = if double == DoubleOption::BattleAutoScratch {
                        played_chart.metadata.source_note_counts = Some(chart_note_counts(&source));
                        crate::assist::move_auto_scratch_notes_to_background(
                            &mut played_chart,
                            &[lanes[0].0, lanes[0].1],
                        );
                        8
                    } else {
                        14
                    };
                    assert_eq!(scored_note_count(&played_chart), expected_result_notes);
                    let battle = build_score_submission(
                        &played_chart,
                        &PlayResult { total_notes: expected_result_notes, ..source_result.clone() },
                        IrSubmissionContext {
                            double_option: double.score_bucket(),
                            applied_double_option: double,
                            ..context.clone()
                        },
                    );
                    let label = format!("{source_mode:?} {total:?} {double:?}");
                    assert_eq!(battle.chart.mode, expected.chart.mode, "{label}");
                    assert_eq!(counts(battle.chart.notes), counts(expected.chart.notes), "{label}");
                    assert_eq!(battle.chart.total, expected.chart.total, "{label}");
                    assert!(battle.chart.features.mine, "{label}");
                    assert_eq!(battle.result.notes, expected_result_notes, "{label}");
                }
            }
        }
    }

    #[test]
    fn build_ir_chart_payload_includes_registry_metadata() {
        let chart = PlayableChart {
            identity: ChartIdentity { file_md5: [0xAB; 16], file_sha256: [0xCD; 32] },
            metadata: ChartMetadata {
                title: "Song".to_string(),
                play_level: "12".to_string(),
                difficulty_name: "ANOTHER".to_string(),
                judge_rank: Some(3),
                total: Some(400.0),
                initial_bpm: 180.0,
                has_bms_random: true,
                source_url: "http://example.com/bms".to_string(),
                append_url: "http://example.com/append".to_string(),
                bms_headers: BTreeMap::from([
                    ("TITLE".to_string(), "Song".to_string()),
                    ("URL".to_string(), "http://example.com/bms".to_string()),
                ]),
                key_mode: KeyMode::K7,
                ..ChartMetadata::default()
            },
            lane_notes: std::array::from_fn(|_| Default::default()),
            long_notes: Vec::new(),
            bgm_events: Vec::new(),
            bga_events: Vec::new(),
            timing_events: Vec::new(),
            scroll_events: Vec::new(),
            speed_events: Vec::new(),
            judge_rank_events: Vec::new(),
            bgm_volume_events: Vec::new(),
            key_volume_events: Vec::new(),
            text_events: Vec::new(),
            bga_opacity_events: Vec::new(),
            bga_argb_events: Vec::new(),
            swbga_definitions: Vec::new(),
            bga_keybound_events: Vec::new(),
            bga_asset_by_bmp_key: Default::default(),
            bar_lines: Vec::new(),
            sounds: Vec::new(),
            bga_assets: Vec::new(),
            total_notes: 100,
            end_time: bmz_core::time::TimeUs(0),
        };

        let payload = build_ir_chart_payload(&chart);

        assert_eq!(payload.mode, "7K");
        assert_eq!(payload.md5.as_deref(), Some("abababababababababababababababab"));
        assert_eq!(payload.level, Some(12));
        assert_eq!(payload.difficulty, "ANOTHER");
        assert_eq!(payload.judge, Some(3));
        assert_eq!(payload.total, Some(400.0));
        assert!(payload.features.random);
        assert_eq!(payload.bpm.and_then(|bpm| bpm.min), Some(180.0));
        assert!(!payload.ln_profile.has_defined_ln);
        assert_eq!(
            payload.urls.as_ref().and_then(|urls| urls.source.as_deref()),
            Some("http://example.com/bms")
        );
        assert_eq!(
            payload.urls.as_ref().and_then(|urls| urls.append.as_deref()),
            Some("http://example.com/append")
        );
        assert!(payload.headers.is_empty());
    }
}
