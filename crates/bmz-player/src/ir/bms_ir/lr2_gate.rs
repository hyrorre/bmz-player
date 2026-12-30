//! Which LR2 rule scores BMS-IR gets (hyrorre/bmz-player#8).
//!
//! Only plays that OpenLR2 would have had the same way are sent. [`lr2_submit_refusal`] is asked
//! before a score is queued and knows the session; [`ensure_lr2_score_payload_supported`] repeats
//! the part a payload shows, when queueing and again just before sending.

use anyhow::{Result, bail};
use bmz_chart::model::{ChartSourceFormat, LongNoteMode, PlayableChart};
use bmz_core::clear::GaugeType;
use bmz_core::key_mode::SourceKeyMode;
use bmz_gameplay::judge::window::JudgeWindowRates;
use bmz_gameplay::session::{AssistLevel, AssistRuntime};
use serde_json::Value;

use crate::assist::CONSTANT_MASK;
use crate::ir::types::{IrEffectiveLnMode, IrScoreSubmission};
use crate::ln_policy::{ChartLnProfile, LnScorePolicy, played_ln_mode};
use crate::screens::play_session::{
    AppliedArrange, Lr2PlacementOrigin, SRandomScheme, is_lr2_s_random,
};
use crate::select_options::{ArrangeOption, DoubleOption};

use bmz_chart::lr2_random::LR2_SEED_MAX;

/// What the queueing decision needs beyond the payload.
pub(crate) struct Lr2SubmitFacts<'a> {
    pub(crate) normal_finish: bool,
    pub(crate) practice_mode: bool,
    pub(crate) autoplay: bool,
    pub(crate) replay_playback: bool,
    pub(crate) persistence_disabled: bool,
    pub(crate) assist: AssistRuntime,
    pub(crate) judge_window_rates: JudgeWindowRates,
    pub(crate) chart: &'a PlayableChart,
    pub(crate) source_ln_profile: ChartLnProfile,
    pub(crate) ln_policy: LnScorePolicy,
    pub(crate) applied_arrange: &'a AppliedArrange,
    pub(crate) start_gauge: GaugeType,
    pub(crate) result_gauge: GaugeType,
    pub(crate) g_battle: bool,
    pub(crate) good_or_better: u32,
    pub(crate) past_notes: u32,
}

const fn is_supported_gauge(gauge: GaugeType) -> bool {
    matches!(
        gauge,
        GaugeType::AssistEasy
            | GaugeType::Easy
            | GaugeType::Normal
            | GaugeType::Hard
            | GaugeType::ExHard
            | GaugeType::Hazard
    )
}

const fn is_supported_arrange(arrange: ArrangeOption) -> bool {
    matches!(
        arrange,
        ArrangeOption::Normal
            | ArrangeOption::Mirror
            | ArrangeOption::Random
            | ArrangeOption::SRandom
    )
}

/// Why the play is outside the LR2 range that is sent, or `None` when it is inside.
pub(crate) fn lr2_submit_refusal(facts: &Lr2SubmitFacts<'_>) -> Option<&'static str> {
    let chart = facts.chart;
    let applied = facts.applied_arrange;
    let source = chart.source_key_mode();
    let double = source.is_double();
    if !facts.normal_finish {
        return Some("LR2 rule course stages are not sent");
    }
    if facts.practice_mode || facts.autoplay || facts.replay_playback {
        return Some("LR2 rule practice, autoplay and replay playback are not sent");
    }
    // Judged by what reached the play, not by what is switched on: JUDGE AREA and MARK NOTE only
    // draw, and BPM GUIDE, EXTRA NOTE, LEGACY NOTE, NO MINE and EXPAND JUDGE count only once they
    // change something. CONSTANT rebuilds and retimes the chart even with nothing to remove.
    // EXPAND JUDGE can also narrow the windows, which is no assist.
    if facts.assist.level != AssistLevel::None
        || facts.assist.effective_mask != 0
        || facts.assist.configured_mask & CONSTANT_MASK != 0
        || facts.judge_window_rates != JudgeWindowRates::default()
    {
        return Some("LR2 rule assisted scores are not sent");
    }
    if !matches!(
        source,
        SourceKeyMode::K5 | SourceKeyMode::K7 | SourceKeyMode::K10 | SourceKeyMode::K14
    ) {
        return Some("LR2 rule key mode is not sent");
    }
    if chart.metadata.source_format != ChartSourceFormat::Bms {
        return Some("LR2 rule chart source format is not sent");
    }
    if applied.freq_semitones != 0 {
        return Some("LR2 rule FREQ scores are not sent");
    }
    if facts.source_ln_profile.has_defined_cn
        || facts.source_ln_profile.has_defined_hcn
        || facts.source_ln_profile.has_defined_hln
        || played_ln_mode(facts.source_ln_profile, facts.ln_policy)
            .is_some_and(|mode| mode != LongNoteMode::Ln)
    {
        return Some("LR2 rule scores are sent for ordinary long notes only");
    }
    if !is_supported_gauge(facts.start_gauge) || !is_supported_gauge(facts.result_gauge) {
        return Some("LR2 rule course gauges are not sent");
    }
    if facts.g_battle && !matches!(source, SourceKeyMode::K5 | SourceKeyMode::K7) {
        return Some("LR2 rule G-BATTLE is sent for 5K and 7K only");
    }
    if applied.double_option != DoubleOption::Off {
        return Some("LR2 rule DOUBLE options are not sent");
    }
    if applied.key_mode_converted() {
        return Some("LR2 rule key mode conversions are not sent");
    }
    if applied.bmz_chart_modifiers.is_some_and(|modifiers| modifiers.changes_unassisted_chart())
        || applied.beatoraja_replay_layout.is_some()
    {
        return Some("LR2 rule changed charts are not sent");
    }
    if !is_supported_arrange(applied.arrange)
        || (double && !is_supported_arrange(applied.arrange_2p))
    {
        return Some("LR2 rule arrange option is not sent");
    }
    // The 2P option of a single play moves 1P only where its draws come first: 2P RANDOM
    // before a 1P S-RANDOM. Otherwise it is sent as "normal".
    if (!double && is_lr2_s_random(applied.arrange) && applied.arrange_2p == ArrangeOption::Random)
        || applied.lr2_placement == Lr2PlacementOrigin::SingleSecondOption
    {
        return Some("LR2 rule single play with a 2P option is not sent");
    }
    if applied.lr2_placement == Lr2PlacementOrigin::SingleSecondNotes {
        return Some("LR2 rule single play with notes on 2P lanes is not sent");
    }
    let s_random_is_openlr2 =
        |arrange, scheme| !is_lr2_s_random(arrange) || scheme == Some(SRandomScheme::OpenLr2V1);
    if applied.legacy_seed
        || !s_random_is_openlr2(applied.arrange, Some(applied.s_random_scheme))
        || (double && !s_random_is_openlr2(applied.arrange_2p, applied.s_random_scheme_2p))
    {
        return Some("LR2 rule S-RANDOM not placed as OpenLR2 does is not sent");
    }
    let draws = applied.arrange.uses_seed()
        || (double && applied.arrange_2p.uses_seed())
        || !applied.bms_random_choices.is_empty();
    if draws && applied.lr2_seed.is_none_or(|seed| seed > LR2_SEED_MAX) {
        return Some("LR2 rule placement without an LR2 seed is not sent");
    }
    if applied.lr2_placement != Lr2PlacementOrigin::OpenLr2 {
        return Some("LR2 rule placement is not OpenLR2's");
    }
    let kaleid = &chart.metadata.kaleid;
    if kaleid.declared.any()
        || kaleid.source.any()
        || kaleid.effective.any()
        || chart.metadata.conditional.is_some()
        || !applied.bms_switch_choices.is_empty()
        || !chart.scroll_events.is_empty()
        || !chart.speed_events.is_empty()
    {
        return Some("LR2 rule charts with extensions beyond LR2 are not sent");
    }
    if facts.persistence_disabled {
        return Some("LR2 rule unsaved plays are not sent");
    }
    if facts.past_notes == 0 || facts.good_or_better == 0 {
        return Some("LR2 rule plays without a GOOD or better are not sent");
    }
    None
}

/// The conditions a payload shows by itself.
pub(crate) fn ensure_lr2_score_payload_supported(payload: &IrScoreSubmission) -> Result<()> {
    if let Some(reason) = crate::ir::kaleid::bms_ir_block_reason(&payload.chart.kaleid) {
        bail!(reason);
    }
    let text = |key: &str| payload.play_options.get(key).and_then(Value::as_str);
    let flag = |key: &str| payload.play_options.get(key).and_then(Value::as_bool);
    let number = |key: &str| payload.play_options.get(key).and_then(Value::as_i64);
    let source = SourceKeyMode::from_str_opt(&payload.chart.mode);
    if !matches!(
        source,
        Some(SourceKeyMode::K5 | SourceKeyMode::K7 | SourceKeyMode::K10 | SourceKeyMode::K14)
    ) {
        bail!("LR2 rule key mode is not sent");
    }
    let source = source.expect("checked above");
    if payload.chart.source_format != "bms" {
        bail!("LR2 rule chart source format is not sent");
    }
    let ln = &payload.chart.ln_profile;
    if ln.has_defined_cn
        || ln.has_defined_hcn
        || ln.has_defined_hln
        || payload.rule.effective_ln_mode != IrEffectiveLnMode::Ln
    {
        bail!("LR2 rule scores are sent for ordinary long notes only");
    }
    if payload.rule.judge_algorithm != "bmz_v1" || payload.rule.scoring != "bms_ex_score_v1" {
        bail!("BMS-IR score algorithm is not supported");
    }
    let gauges = [
        GaugeType::AssistEasy,
        GaugeType::Easy,
        GaugeType::Normal,
        GaugeType::Hard,
        GaugeType::ExHard,
        GaugeType::Hazard,
    ];
    if !gauges.iter().any(|gauge| gauge.as_str() == payload.rule.gauge) {
        bail!("LR2 rule course gauges are not sent");
    }
    let clear_supported = match payload.result.clear.as_str() {
        "Failed" | "Easy" | "Normal" | "Hard" | "ExHard" | "FullCombo" | "Perfect" | "Max" => true,
        // The clear of an ASSIST EASY gauge; assisted plays are refused by their assist.
        "LightAssistEasy" => payload.rule.gauge == GaugeType::AssistEasy.as_str(),
        _ => false,
    };
    if !clear_supported {
        bail!("BMS-IR clear type is not supported");
    }
    if number("assist_mask").unwrap_or(0) != 0 || flag("constant_used") != Some(false) {
        bail!("LR2 rule assisted scores are not sent");
    }
    if flag("course_stage") == Some(true) {
        bail!("LR2 rule course stages are not sent");
    }
    if number("freq_semitones") != Some(0) {
        bail!("LR2 rule FREQ scores are not sent");
    }
    let Some(g_battle) = flag("g_battle") else {
        bail!("LR2 rule play options are incomplete");
    };
    if g_battle && source.is_double() {
        bail!("LR2 rule G-BATTLE is sent for 5K and 7K only");
    }
    if text("double_option") != Some("off") || text("applied_double_option") != Some("off") {
        bail!("LR2 rule DOUBLE options are not sent");
    }
    let supported =
        |name: Option<&str>| matches!(name, Some("normal" | "mirror" | "random" | "s-random"));
    let (first, second) = (text("arrange_1p"), text("arrange_2p"));
    if !supported(first) || !supported(second) {
        bail!("LR2 rule arrange option is not sent");
    }
    if !source.is_double() && second != Some("normal") {
        bail!("LR2 rule single play with a 2P option is not sent");
    }
    let draws = [first, second].iter().any(|name| matches!(name, Some("random" | "s-random")))
        || payload.play_options.contains_key("bms_random_choices");
    if payload.play_options.contains_key("seed")
        || payload.play_options.contains_key("bms_switch_choices")
    {
        bail!("LR2 rule play options are not those of an LR2 play");
    }
    let seed = match (text("seed_scheme"), text("random_seed")) {
        (None, None) => None,
        (Some("lr2"), Some(seed)) if seed.parse::<u32>().is_ok_and(|seed| seed <= LR2_SEED_MAX) => {
            Some(seed)
        }
        _ => bail!("LR2 rule seed is not an LR2 seed"),
    };
    if draws && seed.is_none() {
        bail!("LR2 rule placement without an LR2 seed is not sent");
    }
    let judges = &payload.result.judges;
    let good_or_better = [&judges.fast, &judges.slow]
        .iter()
        .map(|side| side.pgreat + side.great + side.good)
        .sum::<u32>();
    if good_or_better == 0 || payload.result.pass_notes.unwrap_or(0) == 0 {
        bail!("LR2 rule plays without a GOOD or better are not sent");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use bmz_core::lane::KeyMode;

    use super::*;

    fn chart(key_mode: KeyMode) -> PlayableChart {
        let mut chart = crate::screens::play_finish::tests::chart();
        chart.metadata.source_format = ChartSourceFormat::Bms;
        chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
        chart
    }

    fn applied() -> AppliedArrange {
        AppliedArrange { lr2_placement: Lr2PlacementOrigin::OpenLr2, ..Default::default() }
    }

    fn facts<'a>(chart: &'a PlayableChart, applied: &'a AppliedArrange) -> Lr2SubmitFacts<'a> {
        Lr2SubmitFacts {
            normal_finish: true,
            practice_mode: false,
            autoplay: false,
            replay_playback: false,
            persistence_disabled: false,
            assist: AssistRuntime::default(),
            judge_window_rates: Default::default(),
            chart,
            source_ln_profile: ChartLnProfile::default(),
            ln_policy: LnScorePolicy::ForceLn,
            applied_arrange: applied,
            start_gauge: GaugeType::Normal,
            result_gauge: GaugeType::Normal,
            g_battle: false,
            good_or_better: 1,
            past_notes: 1,
        }
    }

    #[test]
    fn a_plain_openlr2_play_is_sent_and_each_difference_is_refused() {
        let chart_7k = chart(KeyMode::K7);
        let plain = applied();
        assert_eq!(lr2_submit_refusal(&facts(&chart_7k, &plain)), None);

        let refused = |change: fn(&mut Lr2SubmitFacts<'_>)| {
            let mut facts = facts(&chart_7k, &plain);
            change(&mut facts);
            assert!(lr2_submit_refusal(&facts).is_some());
        };
        refused(|f| f.normal_finish = false);
        refused(|f| f.practice_mode = true);
        refused(|f| f.autoplay = true);
        refused(|f| f.replay_playback = true);
        refused(|f| f.persistence_disabled = true);
        refused(|f| f.assist.level = AssistLevel::LightAssist);
        refused(|f| f.assist.configured_mask = CONSTANT_MASK);
        refused(|f| f.assist.effective_mask = 1);
        refused(|f| f.judge_window_rates.keys = [50; 3]);
        refused(|f| f.source_ln_profile.has_defined_cn = true);
        refused(|f| {
            f.source_ln_profile.has_undefined_ln = true;
            f.ln_policy = LnScorePolicy::ForceCn;
        });
        refused(|f| f.start_gauge = GaugeType::Class);
        refused(|f| f.result_gauge = GaugeType::ExHardClass);
        refused(|f| f.good_or_better = 0);
        refused(|f| f.past_notes = 0);

        let refused_arrange = |change: fn(&mut AppliedArrange)| {
            let mut applied = applied();
            change(&mut applied);
            lr2_submit_refusal(&facts(&chart_7k, &applied))
        };
        for change in [
            (|a| a.freq_semitones = 1) as fn(&mut AppliedArrange),
            |a| a.double_option = DoubleOption::Flip,
            |a| a.arrange = ArrangeOption::RRandom,
            |a| a.arrange = ArrangeOption::Random,
            |a| a.legacy_seed = true,
            |a| a.lr2_placement = Lr2PlacementOrigin::Unproven,
            |a| a.lr2_placement = Lr2PlacementOrigin::SingleSecondOption,
            |a| a.lr2_placement = Lr2PlacementOrigin::SingleSecondNotes,
            |a| a.bms_switch_choices = vec![1],
        ] {
            assert!(refused_arrange(change).is_some());
        }
        assert_eq!(
            refused_arrange(|a| {
                a.arrange = ArrangeOption::Random;
                a.lr2_seed = Some(LR2_SEED_MAX);
            }),
            None
        );
        assert!(
            refused_arrange(|a| {
                a.arrange = ArrangeOption::Random;
                a.lr2_seed = Some(LR2_SEED_MAX + 1);
            })
            .is_some()
        );
        // The S-RANDOM scheme is checked even when the placement claims to be OpenLR2's.
        assert_eq!(
            refused_arrange(|a| {
                a.arrange = ArrangeOption::SRandom;
                a.lr2_seed = Some(1);
            }),
            Some("LR2 rule S-RANDOM not placed as OpenLR2 does is not sent")
        );
        assert_eq!(
            refused_arrange(|a| {
                a.arrange = ArrangeOption::SRandom;
                a.s_random_scheme = SRandomScheme::OpenLr2V1;
                a.lr2_seed = Some(1);
            }),
            None
        );

        // The 2P option a DP left behind does not change the 1P lanes OpenLR2 draws.
        for second in [
            ArrangeOption::Mirror,
            ArrangeOption::Random,
            ArrangeOption::SRandom,
            ArrangeOption::RandomEx,
        ] {
            let applied = AppliedArrange { arrange_2p: second, ..applied() };
            assert_eq!(lr2_submit_refusal(&facts(&chart_7k, &applied)), None, "{second:?}");
        }

        let pms = chart(KeyMode::K9);
        assert!(lr2_submit_refusal(&facts(&pms, &plain)).is_some());
        let dp = chart(KeyMode::K14);
        assert_eq!(lr2_submit_refusal(&facts(&dp, &plain)), None);
        assert!(
            lr2_submit_refusal(&Lr2SubmitFacts { g_battle: true, ..facts(&dp, &plain) }).is_some()
        );
        assert_eq!(
            lr2_submit_refusal(&Lr2SubmitFacts { g_battle: true, ..facts(&chart_7k, &plain) }),
            None
        );
    }

    /// The play every case changes one thing of: an OpenLR2 7K play that is sent.
    struct Case {
        chart: PlayableChart,
        applied: AppliedArrange,
        source_ln_profile: ChartLnProfile,
        start_gauge: GaugeType,
        result_gauge: GaugeType,
        g_battle: bool,
        assist: AssistRuntime,
        normal_finish: bool,
        practice_mode: bool,
        good_or_better: u32,
        past_notes: u32,
    }

    fn base_case() -> Case {
        Case {
            chart: chart(KeyMode::K7),
            applied: applied(),
            source_ln_profile: ChartLnProfile::default(),
            start_gauge: GaugeType::Normal,
            result_gauge: GaugeType::Normal,
            g_battle: false,
            assist: AssistRuntime::default(),
            normal_finish: true,
            practice_mode: false,
            good_or_better: 1,
            past_notes: 1,
        }
    }

    fn case_facts(case: &Case) -> Lr2SubmitFacts<'_> {
        Lr2SubmitFacts {
            normal_finish: case.normal_finish,
            practice_mode: case.practice_mode,
            autoplay: false,
            replay_playback: false,
            persistence_disabled: false,
            assist: case.assist,
            judge_window_rates: Default::default(),
            chart: &case.chart,
            source_ln_profile: case.source_ln_profile,
            ln_policy: LnScorePolicy::ForceLn,
            applied_arrange: &case.applied,
            start_gauge: case.start_gauge,
            result_gauge: case.result_gauge,
            g_battle: case.g_battle,
            good_or_better: case.good_or_better,
            past_notes: case.past_notes,
        }
    }

    /// Every assist option, on a chart it has nothing to change and on one it changes.
    #[test]
    fn an_assist_option_is_refused_only_where_it_changes_the_play() {
        use crate::config::profile_config::{
            AssistLongNoteMode, AssistMineMode, AssistOptionConfig, AssistScrollMode,
        };
        use crate::storage::replay::RecordedBmzModifiers;

        let off = AssistOptionConfig::default();
        let expand = |rate| AssistOptionConfig {
            expand_judge: true,
            key_pgreat_rate: rate,
            key_great_rate: rate,
            key_good_rate: rate,
            scratch_pgreat_rate: rate,
            scratch_great_rate: rate,
            scratch_good_rate: rate,
            long_note_margin_rate: rate,
            ..off
        };
        let cases = [
            ("JUDGE AREA", AssistOptionConfig { judge_area: true, ..off }, true),
            ("MARK NOTE", AssistOptionConfig { mark_note: true, ..off }, true),
            ("both", AssistOptionConfig { judge_area: true, mark_note: true, ..off }, true),
            ("BPM GUIDE", AssistOptionConfig { bpm_guide: true, ..off }, true),
            (
                "LEGACY NOTE",
                AssistOptionConfig { long_note_mode: AssistLongNoteMode::Remove, ..off },
                true,
            ),
            ("NO MINE", AssistOptionConfig { mine_mode: AssistMineMode::Remove, ..off }, true),
            ("EXTRA NOTE", AssistOptionConfig { extra_note_depth: 3, ..off }, true),
            ("EXPAND JUDGE at 100%", expand(100), true),
            ("EXPAND JUDGE at 75%", expand(75), false),
            ("EXPAND JUDGE at 150%", expand(150), false),
            (
                "CONSTANT",
                AssistOptionConfig { scroll_mode: AssistScrollMode::Remove, ..off },
                false,
            ),
        ];
        let refusal = |mut chart: PlayableChart, config: AssistOptionConfig| {
            let assist = crate::assist::apply_chart_assists(&mut chart, config, 1);
            let applied = AppliedArrange {
                bmz_chart_modifiers: Some(RecordedBmzModifiers::capture(config, 1)),
                ..applied()
            };
            lr2_submit_refusal(&Lr2SubmitFacts {
                assist,
                judge_window_rates: crate::assist::judge_window_rates(
                    config,
                    bmz_gameplay::rule::RuleMode::Lr2,
                    bmz_core::course::CourseJudgeConstraint::Normal,
                ),
                ..facts(&chart, &applied)
            })
        };

        let mut plain = chart(KeyMode::K7);
        plain.lane_notes.iter_mut().for_each(Vec::clear);
        plain.long_notes.clear();
        plain.timing_events.clear();
        plain.bgm_events.clear();
        for (name, config, sent) in cases {
            assert_eq!(refusal(plain.clone(), config).is_none(), sent, "{name}");
        }

        // With a mine to remove or a BPM to guide, the same settings are assists.
        let mut mined = plain.clone();
        mined.lane_notes[bmz_core::lane::Lane::Key1.index()].push(bmz_chart::model::NoteEvent {
            id: bmz_core::ids::NoteId(1),
            lane: bmz_core::lane::Lane::Key1,
            kind: bmz_chart::model::NoteKind::Mine,
            tick: bmz_core::time::ChartTick(960),
            sub_tick: 0,
            time: bmz_core::time::TimeUs(1_000_000),
            sound: None,
            layered_sounds: Vec::new(),
            damage: Some(1.0),
        });
        let no_mine = AssistOptionConfig { mine_mode: AssistMineMode::Remove, ..off };
        assert!(refusal(mined, no_mine).is_some());
        let mut variable = plain;
        variable.metadata.initial_bpm = 120.0;
        variable.timing_events.push(bmz_chart::model::TimingEvent {
            tick: bmz_core::time::ChartTick(960),
            sub_tick: 0,
            time: bmz_core::time::TimeUs(1_000_000),
            kind: bmz_chart::model::TimingEventKind::BpmChange { bpm: 240.0 },
        });
        assert!(refusal(variable, AssistOptionConfig { bpm_guide: true, ..off }).is_some());
    }

    #[test]
    fn each_condition_outside_the_range_is_refused() {
        use crate::config::profile_config::{
            AssistLongNoteMode, AssistMineMode, AssistOptionConfig, KeyModeConversionConfig,
        };
        use crate::storage::replay::RecordedBmzModifiers;
        use bmz_core::key_mode::PlayKeyModes;

        const SOURCE: &str = "LR2 rule chart source format is not sent";
        const KEY: &str = "LR2 rule key mode is not sent";
        const EXTENSION: &str = "LR2 rule charts with extensions beyond LR2 are not sent";
        const CONVERSION: &str = "LR2 rule key mode conversions are not sent";
        const CHANGED: &str = "LR2 rule changed charts are not sent";
        const DOUBLE: &str = "LR2 rule DOUBLE options are not sent";
        const ARRANGE: &str = "LR2 rule arrange option is not sent";
        const SINGLE_2P: &str = "LR2 rule single play with a 2P option is not sent";
        const LONG_NOTE: &str = "LR2 rule scores are sent for ordinary long notes only";
        const GAUGE: &str = "LR2 rule course gauges are not sent";
        const G_BATTLE: &str = "LR2 rule G-BATTLE is sent for 5K and 7K only";
        const FREQ: &str = "LR2 rule FREQ scores are not sent";
        const ASSIST: &str = "LR2 rule assisted scores are not sent";
        const COURSE: &str = "LR2 rule course stages are not sent";
        const ORDINARY: &str = "LR2 rule practice, autoplay and replay playback are not sent";
        const GOOD: &str = "LR2 rule plays without a GOOD or better are not sent";
        fn modifiers(
            long_note_mode: AssistLongNoteMode,
            mine_mode: AssistMineMode,
        ) -> Option<RecordedBmzModifiers> {
            Some(RecordedBmzModifiers::capture(
                AssistOptionConfig { long_note_mode, mine_mode, ..Default::default() },
                1,
            ))
        }

        let cases: [(&str, fn(&mut Case), &str); 33] = [
            ("9K", |c| c.chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K9), KEY),
            ("24K", |c| c.chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K24), KEY),
            ("BMSON", |c| c.chart.metadata.source_format = ChartSourceFormat::Bmson, SOURCE),
            ("FREQ +1", |c| c.applied.freq_semitones = 1, FREQ),
            ("FREQ -1", |c| c.applied.freq_semitones = -1, FREQ),
            ("CN", |c| c.source_ln_profile.has_defined_cn = true, LONG_NOTE),
            ("HCN", |c| c.source_ln_profile.has_defined_hcn = true, LONG_NOTE),
            ("HLN", |c| c.source_ln_profile.has_defined_hln = true, LONG_NOTE),
            ("start gauge Class", |c| c.start_gauge = GaugeType::Class, GAUGE),
            ("result gauge ExHard Class", |c| c.result_gauge = GaugeType::ExHardClass, GAUGE),
            (
                "10K G-BATTLE",
                |c| {
                    c.chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K10);
                    c.g_battle = true;
                },
                G_BATTLE,
            ),
            (
                "14K G-BATTLE",
                |c| {
                    c.chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K14);
                    c.g_battle = true;
                },
                G_BATTLE,
            ),
            ("FLIP", |c| c.applied.double_option = DoubleOption::Flip, DOUBLE),
            ("BATTLE", |c| c.applied.double_option = DoubleOption::Battle, DOUBLE),
            ("BATTLE AS", |c| c.applied.double_option = DoubleOption::BattleAutoScratch, DOUBLE),
            (
                "key mode conversion",
                |c| c.applied.key_mode_conversion = KeyModeConversionConfig::SevenToNine,
                CONVERSION,
            ),
            (
                "ADD LN",
                |c| {
                    c.applied.bmz_chart_modifiers =
                        modifiers(AssistLongNoteMode::AddLn, AssistMineMode::Off)
                },
                CHANGED,
            ),
            (
                "ADD MINE",
                |c| {
                    c.applied.bmz_chart_modifiers =
                        modifiers(AssistLongNoteMode::Off, AssistMineMode::AddRandom)
                },
                CHANGED,
            ),
            ("R-RANDOM", |c| c.applied.arrange = ArrangeOption::RRandom, ARRANGE),
            ("F-RANDOM", |c| c.applied.arrange = ArrangeOption::FRandom, ARRANGE),
            ("MF-RANDOM", |c| c.applied.arrange = ArrangeOption::MFRandom, ARRANGE),
            ("H-RANDOM", |c| c.applied.arrange = ArrangeOption::HRandom, ARRANGE),
            ("SPIRAL", |c| c.applied.arrange = ArrangeOption::Spiral, ARRANGE),
            ("ALL-SCR", |c| c.applied.arrange = ArrangeOption::AllScratch, ARRANGE),
            ("RANDOM-EX", |c| c.applied.arrange = ArrangeOption::RandomEx, ARRANGE),
            ("S-RANDOM-EX", |c| c.applied.arrange = ArrangeOption::SRandomEx, ARRANGE),
            (
                "2P RANDOM before 1P S-RANDOM on SP",
                |c| {
                    c.applied.arrange = ArrangeOption::SRandom;
                    c.applied.s_random_scheme = SRandomScheme::OpenLr2V1;
                    c.applied.lr2_seed = Some(1);
                    c.applied.arrange_2p = ArrangeOption::Random;
                },
                SINGLE_2P,
            ),
            ("assisted", |c| c.assist.level = AssistLevel::LightAssist, ASSIST),
            ("practice", |c| c.practice_mode = true, ORDINARY),
            ("course stage", |c| c.normal_finish = false, COURSE),
            ("no GOOD", |c| c.good_or_better = 0, GOOD),
            ("no processed note", |c| c.past_notes = 0, GOOD),
            ("kaleid extension", |c| c.chart.metadata.kaleid.declared.typed_end = true, EXTENSION),
        ];
        // The play with no change is sent, so each refusal below has only its own cause.
        let base = base_case();
        assert_eq!(lr2_submit_refusal(&case_facts(&base)), None);

        let mut mismatches = Vec::new();
        for (name, change, reason) in cases {
            let mut case = base_case();
            change(&mut case);
            let refusal = lr2_submit_refusal(&case_facts(&case));
            if refusal != Some(reason) {
                mismatches.push(format!("{name}: {refusal:?}"));
            }
        }
        assert!(mismatches.is_empty(), "{mismatches:#?}");
    }
}
