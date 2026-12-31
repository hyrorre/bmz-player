use anyhow::Result;
use bmz_chart::model::LongNoteMode;
use bmz_core::clear::GaugeType;
use bmz_core::course::{
    CourseClassConstraint, CourseConstraints, CourseGaugeConstraint, CourseJudgeConstraint,
    CourseKind, CourseLnConstraint, CourseSpeedConstraint,
};
use bmz_core::key_mode::SourceKeyMode;
use bmz_core::time::TimeUs;
use bmz_gameplay::gauge::{GaugeCarryValue, GaugeProperty, LegacyCourseType};
use bmz_gameplay::input::backend::{InputBackend, NullInputBackend};
use bmz_gameplay::replay::ReplayPlayer;
use bmz_gameplay::rule::RuleMode;

use crate::audio::{AudioRuntime, RunningPlaySession, open_prepared_play_audio};
use crate::config::app_config::AppConfig;
use crate::config::play::{
    bottom_shiftable_gauge_from_config, clamp_freq_semitones, freq_playback_rate_percent,
    gauge_auto_shift_from_config, gauge_type_from_config,
};
use crate::config::profile_config::{
    AssistOptionConfig, GaugeAutoShiftConfig, GaugeTypeConfig, KeyModeConversionConfig,
    ProfileConfig, SevenToNinePattern, SevenToNineRuleMode, SevenToNineType,
};
use crate::input::gamepad::GamepadSlotMap;
use crate::input::shared::SharedInputBackend;
use crate::random_option_seed::RandomOptionSeeds;
use crate::screens::play_session::{
    BattleOpponentOptions, Lr2CourseGauge, Lr2PlacementMode, PlaySessionOptions,
    PreloadedPlaySession, PreparedPlaySession, SRandomScheme,
    build_practice_prepared_from_preloaded, build_prepared_play_session_from_preloaded,
    is_lr2_s_random, load_prepared_play_session_for_chart_with_input_backend,
};
use crate::screens::practice::PracticeProperty;
use crate::select_options::{
    ArrangeOption, DoubleOption, HsFixOption, ResolvedTarget, SessionMode, TargetOption,
};
use crate::storage::library_db::LibraryDatabase;
use crate::storage::replay::{
    BeatorajaReplayLayout, RecordedBmzModifiers, RecordedGaugeAutoShift, ReplayFile,
};
use crate::storage::score_db::{Lr2BattleLayout, ScoreDatabase};

#[derive(Debug, Clone)]
pub struct BattleTarget {
    pub provider: String,
    pub score_id: String,
    pub player_id: String,
    pub player_name: String,
    pub rank: u32,
    pub ex_score: u32,
    pub gauge: Option<GaugeType>,
    pub playback: BattleTargetPlayback,
}

#[derive(Debug, Clone)]
pub enum BattleTargetPlayback {
    Replay(Box<ReplayFile>),
    /// A seed with an explicit record of the layout, before attaching a ghost.
    RecordedSeed(BattleTargetArrangement),
    Ghost {
        arrangement: BattleTargetArrangement,
        judges: std::sync::Arc<[bmz_core::judge::Judge]>,
    },
    Seed {
        arrange: ArrangeOption,
        arrange_2p: ArrangeOption,
        double_option: DoubleOption,
        /// IRが返した生のseed値。形式は `seed_scheme` で判別する。
        packed_seed: Option<i64>,
        seed_scheme: SeedScheme,
    },
}

/// IRランキング行が持つ配置seedの形式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedScheme {
    /// beatoraja互換の、side別24bitに詰めたseed。
    Beatoraja24,
    /// LR2形式のseed（`0..=0x7ffe` の単一値）。譜面の `#RANDOM` と RANDOM の
    /// レーン配置をLR2と同じ乱数列で再現する。
    Lr2,
    /// 形式を判別できないseed。
    Unknown,
}

impl SeedScheme {
    pub(crate) fn accepts_seed(self, seed: i64, is_double: bool) -> bool {
        match self {
            Self::Unknown => false,
            Self::Lr2 => lr2_seed_from_ir(seed).is_some(),
            Self::Beatoraja24 => u64::try_from(seed)
                .ok()
                .and_then(|value| RandomOptionSeeds::unpack(value, is_double))
                .is_some(),
        }
    }

    /// IRの `seed_scheme` 値を解釈する。欠落・空文字の場合は `fallback` を返す。
    pub fn from_ir_value(value: Option<&str>, fallback: Self) -> Self {
        let Some(value) = value else {
            return fallback;
        };
        match value.trim().to_ascii_lowercase().as_str() {
            "" => fallback,
            "beatoraja" | "beatoraja_24bit_v1" => Self::Beatoraja24,
            "lr2" => Self::Lr2,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lr2BattleSource {
    Recorded,
    /// The applied FLIP survived in the EX row but its branch choices did not.
    FlipWithoutLayout,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct BattleChartData {
    pub random: Option<Vec<i32>>,
    pub switches: Option<Vec<u64>>,
    pub modifiers: Option<RecordedBmzModifiers>,
    pub lr2: Option<Lr2BattleSource>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BattleTargetArrangement {
    pub(crate) chart: Option<Box<BattleChartData>>,
    pub(crate) arrange: ArrangeOption,
    pub(crate) arrange_2p: ArrangeOption,
    pub(crate) double_option: DoubleOption,
    pub(crate) arrange_seed: Option<i64>,
    pub(crate) arrange_seed_2p: Option<i64>,
    pub(crate) packed_seed: Option<i64>,
    /// LR2形式のseed。`#RANDOM` の解決と RANDOM のレーン配置をLR2方式にする。
    pub(crate) lr2_seed: Option<u32>,
    pub(crate) arrange_pattern: Option<Vec<u8>>,
    pub(crate) legacy_arrange_seed: bool,
    pub(crate) s_random_scheme: SRandomScheme,
    pub(crate) s_random_scheme_2p: Option<SRandomScheme>,
    pub(crate) h_random_threshold_ms: Option<u32>,
}

/// Legacy DP derives its second seed from the first at arrangement time.
/// The saved second value, if any, is never an independent seed in this mode.
fn has_second_arrange_seed(legacy: bool, first: Option<i64>, second: Option<i64>) -> bool {
    if legacy { first.is_some() } else { second.is_some() }
}

/// A recorded permutation can cover just the fixed side of a DP layout.
fn needs_arrange_seed(option: ArrangeOption, has_pattern: bool) -> bool {
    option.uses_seed() && (option.is_per_note() || !has_pattern)
}

impl BattleTargetArrangement {
    /// A local EX row records the applied FLIP. Decode its side seeds as DP
    /// even on an SP listing, including an all-zero upper half.
    pub(crate) fn with_lr2_flip_history(mut self) -> Self {
        self.chart = Some(Box::new(BattleChartData {
            lr2: Some(Lr2BattleSource::FlipWithoutLayout),
            ..Default::default()
        }));
        if let Some(seeds) = self
            .packed_seed
            .take()
            .and_then(|value| u64::try_from(value).ok())
            .and_then(|packed| RandomOptionSeeds::unpack(packed, true))
        {
            self.arrange_seed = Some(i64::from(seeds.p1.value()));
            self.arrange_seed_2p = seeds.p2.map(|seed| i64::from(seed.value()));
        }
        self
    }

    /// A packed seed alone never identifies the per-note algorithm. Accept a
    /// recorded layout as a unit, without filling gaps from the host's options.
    pub(crate) fn with_lr2_layout(
        mut self,
        layout: Lr2BattleLayout,
        legacy_seed: bool,
    ) -> Option<Self> {
        // LR2 may play an SP chart even when an unselected branch makes the
        // library list it as DP. Use the mode recorded after branch selection.
        let mode = SourceKeyMode::new(layout.source_key_mode);
        if !matches!(
            mode,
            SourceKeyMode::K5
                | SourceKeyMode::K7
                | SourceKeyMode::K9
                | SourceKeyMode::K10
                | SourceKeyMode::K14
        ) || layout.lr2_seed.is_some_and(|s| s > bmz_chart::lr2_random::LR2_SEED_MAX)
        {
            return None;
        }
        if let Some(pattern) = layout.lane_shuffle_pattern.as_deref() {
            super::play_session::checked_lane_pattern(mode.raw(), pattern)?;
        }
        if legacy_seed {
            layout.arrange_seed?;
        } else {
            for seed in [layout.arrange_seed, layout.arrange_seed_2p].into_iter().flatten() {
                crate::random_option_seed::RandomOptionSeed::new(u32::try_from(seed).ok()?)?;
            }
        }
        let first = SRandomScheme::from_persistent_str(&layout.s_random_scheme).ok()?;
        // Unlike replay compression, schema 55 records the second DP scheme
        // even if it is identical to the first.
        let second = match layout.s_random_scheme_2p.as_deref() {
            Some(name) => SRandomScheme::from_persistent_str(name).ok()?,
            None if mode.is_double() => return None,
            None => first,
        };
        let mut openlr2 = None;
        let has_second =
            has_second_arrange_seed(legacy_seed, layout.arrange_seed, layout.arrange_seed_2p);
        for (option, scheme, has_seed) in [
            (self.arrange, first, layout.arrange_seed.is_some()),
            (self.arrange_2p, second, has_second),
        ]
        .into_iter()
        .take(if mode.is_double() { 2 } else { 1 })
        {
            if is_lr2_s_random(option) {
                let placed = scheme == SRandomScheme::OpenLr2V1;
                if openlr2.is_some_and(|prior| prior != placed)
                    || (placed && layout.lr2_seed.is_none())
                    || (!placed && !has_seed)
                {
                    return None;
                }
                openlr2 = Some(placed);
            } else if !has_seed && needs_arrange_seed(option, layout.lane_shuffle_pattern.is_some())
            {
                return None;
            }
        }
        if openlr2.is_none()
            && !(mode.is_double()
                && super::play_session::is_fixed_lr2_flip(
                    self.double_option,
                    self.arrange,
                    self.arrange_2p,
                ))
        {
            return None;
        }
        if openlr2 == Some(true)
            && !super::play_session::supports_lr2_s_random(
                mode.raw(),
                self.arrange,
                self.arrange_2p,
            )
        {
            return None;
        }
        self.packed_seed = None;
        self.lr2_seed = layout.lr2_seed;
        self.arrange_seed = layout.arrange_seed;
        self.arrange_seed_2p = layout.arrange_seed_2p;
        self.legacy_arrange_seed = legacy_seed;
        self.arrange_pattern = layout.lane_shuffle_pattern;
        self.s_random_scheme = first;
        self.s_random_scheme_2p = Some(second);
        self.h_random_threshold_ms = layout.h_random_threshold_ms;
        self.chart = Some(Box::new(BattleChartData {
            random: Some(layout.bms_random_choices),
            switches: Some(layout.bms_switch_choices),
            modifiers: layout.bmz_chart_modifiers,
            lr2: Some(Lr2BattleSource::Recorded),
        }));
        Some(self)
    }
}

impl BattleTargetPlayback {
    /// Only accept a judgement history belonging to the selected EX record.
    /// The resolved chart's scoring count is checked separately during preload.
    pub(crate) fn with_ghost(
        self,
        judges: Vec<bmz_core::judge::Judge>,
        expected_ex: u32,
    ) -> Option<Self> {
        use bmz_core::judge::Judge;
        let ex: u64 = judges
            .iter()
            .map(|judge| match judge {
                Judge::PGreat => 2_u64,
                Judge::Great => 1,
                _ => 0,
            })
            .sum();
        if !matches!(self, Self::Seed { .. } | Self::RecordedSeed(_))
            || !judges.iter().any(|judge| *judge != Judge::EmptyPoor)
            || ex != u64::from(expected_ex)
        {
            return None;
        }
        Some(Self::Ghost { arrangement: self.arrangement(), judges: judges.into() })
    }

    pub(crate) fn arrangement(&self) -> BattleTargetArrangement {
        match self {
            Self::Ghost { arrangement, .. } | Self::RecordedSeed(arrangement) => {
                arrangement.clone()
            }
            Self::Replay(replay) => BattleTargetArrangement {
                chart: Some(Box::new(BattleChartData {
                    random: replay.bms_random_choices.clone(),
                    switches: replay.bms_switch_choices.clone(),
                    modifiers: replay.bmz_chart_modifiers,
                    lr2: (replay.playback_rule() == Some(RuleMode::Lr2))
                        .then_some(Lr2BattleSource::Recorded),
                })),
                arrange: replay.arrange_option(),
                arrange_2p: replay.arrange_2p_option(),
                double_option: replay.double_option(),
                arrange_seed: replay.arrange_seed,
                arrange_seed_2p: replay.arrange_seed_2p,
                packed_seed: None,
                lr2_seed: replay.lr2_seed,
                arrange_pattern: replay.lane_shuffle_pattern.clone(),
                legacy_arrange_seed: replay.uses_legacy_seed_scheme(),
                s_random_scheme: replay.effective_s_random_scheme().unwrap_or_default(),
                s_random_scheme_2p: replay.effective_s_random_scheme_2p().ok(),
                h_random_threshold_ms: replay.h_random_threshold_ms,
            },
            Self::Seed { arrange, arrange_2p, double_option, packed_seed, seed_scheme } => {
                let beatoraja_seed =
                    packed_seed.filter(|_| *seed_scheme == SeedScheme::Beatoraja24);
                // D-BATTLEの行は、譜面が5K / 7KでもDPと同じ形式で両サイドのseedを
                // 詰めている。G-BATTLEはSPの譜面へ1P側だけを写すので、P1を取り出す。
                let battle_seed = beatoraja_seed
                    .filter(|_| double_option.is_battle())
                    .and_then(|seed| u64::try_from(seed).ok())
                    .and_then(|seed| RandomOptionSeeds::unpack(seed, true));
                BattleTargetArrangement {
                    chart: None,
                    arrange: *arrange,
                    arrange_2p: *arrange_2p,
                    double_option: if double_option.is_battle() {
                        DoubleOption::Off
                    } else {
                        *double_option
                    },
                    arrange_seed: battle_seed.map(|seeds| i64::from(seeds.p1.value())),
                    arrange_seed_2p: None,
                    // beatoraja形式のseedはBMZの配置seedへ展開し、LR2形式のseedは
                    // LR2方式で配置を再現する。それ以外はseedを渡さず、
                    // ローカルseedにフォールバックする。
                    packed_seed: beatoraja_seed.filter(|_| battle_seed.is_none()),
                    lr2_seed: packed_seed
                        .filter(|_| *seed_scheme == SeedScheme::Lr2)
                        .and_then(lr2_seed_from_ir),
                    arrange_pattern: None,
                    legacy_arrange_seed: false,
                    s_random_scheme: SRandomScheme::default(),
                    s_random_scheme_2p: None,
                    // Seed-only IR targets carry no threshold. Rebuild them with
                    // the same default a fresh BMZ or beatoraja play would use.
                    h_random_threshold_ms: Some(
                        crate::screens::play_session::DEFAULT_H_RANDOM_THRESHOLD_MS,
                    ),
                }
            }
        }
    }
}

/// IRが返したLR2形式のseed。範囲外は `None` にし、ローカルseedへフォールバックさせる。
fn lr2_seed_from_ir(seed: i64) -> Option<u32> {
    u32::try_from(seed).ok().filter(|&seed| seed <= bmz_chart::lr2_random::LR2_SEED_MAX)
}

/// The sides of `replay` that OpenLR2's S-RANDOM placed: the record is `openlr2_v1` and has the
/// LR2 seed the placement comes from.
pub(crate) fn openlr2_placed_sides(replay: &ReplayFile) -> [bool; 2] {
    let placed = |arrange, scheme| {
        replay.lr2_seed.is_some()
            && is_lr2_s_random(arrange)
            && matches!(scheme, Ok(SRandomScheme::OpenLr2V1))
    };
    [
        placed(replay.arrange_option(), replay.effective_s_random_scheme()),
        placed(replay.arrange_2p_option(), replay.effective_s_random_scheme_2p()),
    ]
}

/// G-BATTLEの相手は元譜面のプレイヤー側入力だけを再生する。
///
/// 旧BMZでは5K/7Kのバトル表示中に2P側キーバインドが有効だったため、表示用入力が
/// リプレイへ混入することがあった。また、同じpollで得た複数入力のtimestampが数usだけ
/// 前後する場合がある。再生対象を元譜面のレーンへ限定し、分岐評価の区間ごとに安定ソートする。
pub(crate) fn normalize_battle_replay_for_key_mode(
    replay: &mut ReplayFile,
    key_mode: SourceKeyMode,
) -> Result<()> {
    // Filtering a converted key log to the original chart would silently
    // change PMS inputs or discard the entire second side of DOUBLE MIRROR.
    match replay.beatoraja_replay_layout() {
        Some(BeatorajaReplayLayout::SevenToNine { .. }) => {
            anyhow::bail!("7-to-9 replay inputs cannot be used as a 7K G-BATTLE opponent");
        }
        Some(BeatorajaReplayLayout::DoubleMirror { .. }) => {
            anyhow::bail!(
                "DOUBLE MIRROR needs both sides and cannot be used as an SP G-BATTLE opponent"
            );
        }
        Some(BeatorajaReplayLayout::Modified { .. }) => {
            anyhow::bail!(
                "beatoraja chartModifiers cannot be reproduced on a G-BATTLE opponent chart"
            );
        }
        None => {}
    }
    if replay.events.is_empty() && replay.ready_holds.is_empty() {
        anyhow::bail!("battle score has no full input replay");
    }
    let has_arrangement_pattern = replay
        .lane_shuffle_pattern
        .as_deref()
        .and_then(|pattern| super::play_session::checked_lane_pattern(key_mode.raw(), pattern))
        .is_some();
    // OpenLR2's S-RANDOM placement comes from the LR2 seed alone, without a side seed. A single
    // play records a 2P RANDOM or S-RANDOM beside it only for the draws it takes.
    let [placed_1p, placed_2p] = openlr2_placed_sides(replay);
    let drawn_only_2p = !key_mode.is_double()
        && placed_1p
        && matches!(
            replay.arrange_2p_option(),
            ArrangeOption::Random | ArrangeOption::SRandom | ArrangeOption::SRandomEx
        );
    let has_second = has_second_arrange_seed(
        key_mode.is_double() && replay.uses_legacy_seed_scheme(),
        replay.arrange_seed,
        replay.arrange_seed_2p,
    );
    let missing_1p_arrangement =
        needs_arrange_seed(replay.arrange_option(), has_arrangement_pattern)
            && replay.arrange_seed.is_none()
            && !placed_1p;
    let missing_2p_arrangement =
        needs_arrange_seed(replay.arrange_2p_option(), has_arrangement_pattern)
            && !has_second
            && !placed_2p
            && !drawn_only_2p;
    if missing_1p_arrangement || missing_2p_arrangement {
        anyhow::bail!("battle replay has no seed or pattern for its recorded arrangement");
    }
    let active_lanes = key_mode.raw().active_lanes();
    replay.ready_holds.retain(|hold| active_lanes.contains(&hold.lane));
    if let Some(evidence) = &mut replay.kaleid {
        let mut removed_indices = Vec::new();
        let mut index = 0;
        replay.events.retain(|event| {
            let keep = active_lanes.contains(&event.lane);
            if !keep {
                removed_indices.push(index);
            }
            index += 1;
            keep
        });
        for position in evidence.evaluations.iter_mut().filter_map(|e| e.score_position.as_mut()) {
            position.input_count -=
                removed_indices.partition_point(|&index| index < position.input_count);
        }
    } else {
        replay.events.retain(|event| active_lanes.contains(&event.lane));
    }
    if replay.events.is_empty() && replay.ready_holds.is_empty() {
        anyhow::bail!("battle replay has no playable input for the selected key mode");
    }
    crate::storage::replay::sort_replay_events(&mut replay.events, replay.kaleid.as_ref());
    Ok(())
}

/// Which start procedure of an arena room a play belongs to. In a room only a play with the tag
/// of the current procedure is loaded or installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArenaPlayTag {
    pub link_generation: u64,
    pub attempt_id: u64,
    pub start_id: u64,
}

#[derive(Debug, Clone, Default)]
pub struct PlayStartOptions {
    pub arena: Option<ArenaPlayTag>,
    pub read_archive_assets: bool,
    pub session_mode: SessionMode,
    pub autoplay: bool,
    pub key_mode_conversion: KeyModeConversionConfig,
    pub seven_to_nine_pattern: SevenToNinePattern,
    pub seven_to_nine_type: SevenToNineType,
    pub seven_to_nine_rule_mode: SevenToNineRuleMode,
    pub beatoraja_replay_layout: Option<BeatorajaReplayLayout>,
    pub score_save_disabled: bool,
    pub playback_rate_percent: u16,
    /// LR2 FREQ semitones that produced `playback_rate_percent`. Set both
    /// together through [`apply_freq_option`].
    pub freq_semitones: i8,
    pub freq_audio_mode: bmz_core::freq::FreqAudioMode,
    pub assist: AssistOptionConfig,
    /// Input to the native chart modifiers before lane seeds are resolved.
    pub bmz_modifier_seed: Option<i64>,
    pub replay_player: Option<ReplayPlayer>,
    /// Single-chart replays use their recorded policy. A course has its own
    /// normalized policy and constraints for all stages.
    pub replay_ln_setting: Option<crate::ln_policy::LnPolicySetting>,
    /// Target required by `SessionMode::GBattle`.
    pub battle_target: Option<BattleTarget>,
    pub chart_zero_time: TimeUs,
    /// Override profile gauge type. None means use the profile default.
    pub gauge: Option<GaugeTypeConfig>,
    /// Gauge stored in a replay, which takes priority over the current profile.
    pub replay_gauge_override: Option<GaugeType>,
    /// Auto-shift settings stored in a replay, which take priority over
    /// `gauge`, `gauge_auto_shift` and `bottom_shiftable_gauge`.
    pub replay_gauge_auto_shift: Option<RecordedGaugeAutoShift>,
    pub gauge_auto_shift: GaugeAutoShiftConfig,
    pub bottom_shiftable_gauge: crate::config::profile_config::BottomShiftableGaugeConfig,
    pub arrange: ArrangeOption,
    pub arrange_2p: ArrangeOption,
    pub double_option: DoubleOption,
    pub hs_fix: HsFixOption,
    pub target: TargetOption,
    pub resolved_target: Option<ResolvedTarget>,
    pub arrange_seed: Option<i64>,
    pub arrange_seed_2p: Option<i64>,
    /// Fresh play 用 Random Trainer seed。7K の通常 RANDOM かつ記録済み pattern が
    /// 無い場合だけ `PlaySessionOptions` 側で 1P seed より優先する。
    pub random_trainer_seed: Option<i64>,
    pub legacy_arrange_seed: bool,
    pub s_random_scheme: SRandomScheme,
    pub s_random_scheme_2p: Option<SRandomScheme>,
    pub h_random_threshold_ms: Option<u32>,
    pub bms_random_seed: Option<u64>,
    /// LR2 branch seed from a battle target or previously played arrangement.
    pub lr2_seed: Option<u32>,
    pub mirror_lr2_arrangement: bool,
    /// See [`PlaySessionOptions::mirrored_copy`].
    pub mirrored_copy: bool,
    /// See [`PlaySessionOptions::seed_fixed`].
    pub seed_fixed: bool,
    /// Fresh plays take OpenLR2's S-RANDOM placement under the LR2 rule; everything else only
    /// reproduces what was recorded.
    pub lr2_placement: crate::screens::play_session::Lr2PlacementMode,
    pub bms_random_choices: Option<Vec<i32>>,
    pub bms_switch_choices: Option<Vec<u64>>,
    pub arrange_pattern: Option<Vec<u8>>,
    /// Start from the previous play's resolved arrangement.
    pub reuse_applied_arrangement: bool,
    /// The chart that supplied the arrangement for a single-song retry.
    pub retry_chart_sha256: Option<[u8; 32]>,
    /// See `PlaySessionOptions::lr2_read_version`.
    pub lr2_read_version: bmz_chart::import::Lr2ReadVersion,
    /// Override the starting gauge value (used to carry the gauge between
    /// charts in a course).  None means use the gauge's default `init`.
    pub initial_gauge_value: Option<f32>,
    /// Per-gauge starting values for course carry.  This takes priority over
    /// `initial_gauge_value` when present.
    pub initial_gauge_values: Option<Vec<GaugeCarryValue>>,
    /// Course-mode combo carried from the previous chart. None means this is
    /// not a course carry boundary.
    pub initial_course_combo: Option<u32>,
    /// Course judge constraint (e.g. NoGood / NoGreat).  Forwarded to the
    /// JudgeEngine via PlaySessionOptions::judge_constraint.
    pub judge_constraint: CourseJudgeConstraint,
    /// The class restriction is known before each stage's effective key mode.
    pub course_blocks_pms_second: bool,
    /// Course speed constraint. `NoSpeed` forces HS 1.0 with no lane covers
    /// for the duration of the course without changing the saved profile.
    pub speed_constraint: CourseSpeedConstraint,
    /// Course fallback for undefined long notes (Ln/Cn/Hcn). AUTO settings use
    /// this instead of their configured fallback while preserving explicitly
    /// typed notes. FORCE settings ignore it and convert every long note.
    pub ln_mode_override: Option<LongNoteMode>,
    /// Course-forced gauge override (CLASS / EXCLASS / EXHARDCLASS).
    /// `apply_course_constraints` populates this for course play so the user's
    /// selected gauge translates into a course-only class gauge; takes priority
    /// over `gauge`.
    pub course_gauge_override: Option<GaugeType>,
    /// LR2ルールのコースで使うゲージ。`apply_course_constraints` が設定する。
    pub lr2_course: Option<Lr2CourseGauge>,
    /// 段位ゲージの `GaugeProperty` 上書き。`apply_course_constraints` で
    /// `CourseGaugeConstraint::Lr2/Keys5/Keys7/Keys9/Keys24` を解釈して設定。
    /// `None` なら `PlaySessionOptions` 側でチャート由来の値が使われる。
    pub course_gauge_property_override: Option<GaugeProperty>,
}

impl PlayStartOptions {
    pub(crate) fn playback_rule(&self, selected: RuleMode) -> RuleMode {
        self.replay_player.as_ref().and_then(|p| p.recorded_rule_mode).unwrap_or(selected)
    }

    pub(crate) fn chart_mode(
        &self,
        chart: &crate::storage::library_db::ChartListItem,
        rule: RuleMode,
    ) -> Option<SourceKeyMode> {
        if self.lr2_read_version == bmz_chart::import::Lr2ReadVersion::Current {
            chart.mode_for_rule(self.playback_rule(rule))
        } else {
            chart.source_key_mode()
        }
    }

    pub fn base_playback_rate_percent(&self) -> u16 {
        let rate = if self.playback_rate_percent == 0 { 100 } else { self.playback_rate_percent };
        bmz_audio::clock::clamp_playback_rate_percent(rate)
    }
}

pub struct StartedInputPlaySession {
    pub running: RunningPlaySession,
    pub input: SharedInputBackend,
}

pub struct PreparedInputPlaySession {
    pub prepared: PreparedPlaySession,
    pub input: SharedInputBackend,
}

pub struct PreloadedInputPlaySession {
    pub chart_id: i64,
    pub preloaded: PreloadedPlaySession,
    pub input: SharedInputBackend,
    pub session_options: PlaySessionOptions,
}

impl PreloadedInputPlaySession {
    pub fn clone_loaded_resources(&self) -> Self {
        Self {
            chart_id: self.chart_id,
            preloaded: self.preloaded.clone_loaded_resources(),
            input: SharedInputBackend::default(),
            session_options: self.session_options.clone(),
        }
    }
}

pub fn play_session_options_from_start(
    app_config: &AppConfig,
    start_options: PlayStartOptions,
) -> PlaySessionOptions {
    let gauge_override = start_options
        .course_gauge_override
        .or(start_options.replay_gauge_override)
        .or_else(|| start_options.gauge.map(gauge_type_from_config));
    let (gauge_auto_shift, bottom_shiftable_gauge) = match start_options.replay_gauge_auto_shift {
        Some(recorded) => (recorded.mode, recorded.bottom_shiftable_gauge),
        None => (
            start_options
                .gauge
                .map(|gauge| gauge_auto_shift_from_config(gauge, start_options.gauge_auto_shift))
                .unwrap_or_default(),
            bottom_shiftable_gauge_from_config(start_options.bottom_shiftable_gauge),
        ),
    };
    let mut battle_uses_stored_flip_seeds = false;
    let battle_opponent = start_options.battle_target.as_ref().map(|target| {
        let arrangement = target.playback.arrangement();
        if let BattleTargetPlayback::Seed { packed_seed, seed_scheme, .. } = &target.playback
            && *seed_scheme == SeedScheme::Lr2
            && let Some(seed) = packed_seed
            && arrangement.lr2_seed.is_none()
        {
            tracing::warn!(seed, "ignoring out-of-range LR2 battle target seed");
        }
        let replay = match &target.playback {
            BattleTargetPlayback::Replay(replay) => Some(replay.as_ref()),
            _ => None,
        };
        let mut chart = arrangement.chart.map(|chart| *chart).unwrap_or_default();
        let mut lr2_seed = arrangement.lr2_seed;
        if chart.lr2 == Some(Lr2BattleSource::FlipWithoutLayout) {
            battle_uses_stored_flip_seeds = arrangement.arrange_seed.is_some();
            if start_options.reuse_applied_arrangement && lr2_seed.is_none() {
                // The first attempt selected a branch for both players. A
                // same-arrangement retry must keep it even on a full reload.
                lr2_seed = start_options.lr2_seed;
                chart.random = start_options.bms_random_choices.clone();
                chart.switches = start_options.bms_switch_choices.clone();
            }
        }
        BattleOpponentOptions {
            bmz_chart_modifiers: chart.modifiers,
            ghost: match &target.playback {
                BattleTargetPlayback::Ghost { judges, .. } => Some(judges.clone()),
                _ => None,
            },
            replay_player: replay.map(ReplayFile::player),
            replay_judge_rate_percent: replay
                .map_or(100, |replay| freq_playback_rate_percent(replay.recorded_freq_semitones())),
            gauge: target.gauge,
            arrange: arrangement.arrange,
            arrange_2p: arrangement.arrange_2p,
            double_option: arrangement.double_option,
            arrange_seed: arrangement.arrange_seed,
            arrange_seed_2p: arrangement.arrange_seed_2p,
            legacy_arrange_seed: arrangement.legacy_arrange_seed,
            packed_seed: arrangement.packed_seed,
            lr2_seed,
            bms_random_choices: chart.random,
            bms_switch_choices: chart.switches,
            arrange_pattern: arrangement.arrange_pattern,
            s_random_scheme: arrangement.s_random_scheme,
            s_random_scheme_2p: arrangement.s_random_scheme_2p,
            h_random_threshold_ms: arrangement.h_random_threshold_ms,
            lr2_read_version: replay.map(ReplayFile::lr2_read_version).unwrap_or_default(),
        }
    });

    PlaySessionOptions {
        lr2_course: start_options.lr2_course,
        replay_gauge: start_options.replay_gauge_override,
        read_archive_assets: start_options.read_archive_assets,
        compare_rules: start_options.course_gauge_override.is_none()
            && start_options.session_mode == SessionMode::Normal
            && !start_options.autoplay
            && start_options.battle_target.is_none(),
        session_mode: start_options.session_mode,
        autoplay: start_options.autoplay,
        key_mode_conversion: start_options.key_mode_conversion,
        seven_to_nine_pattern: start_options.seven_to_nine_pattern,
        seven_to_nine_type: start_options.seven_to_nine_type,
        seven_to_nine_rule_mode: start_options.seven_to_nine_rule_mode,
        beatoraja_replay_layout: start_options.beatoraja_replay_layout,
        bmz_modifier_seed: start_options.bmz_modifier_seed,
        score_save_disabled: start_options.score_save_disabled,
        playback_rate_percent: start_options.base_playback_rate_percent(),
        freq_semitones: start_options.freq_semitones,
        freq_audio_mode: start_options.freq_audio_mode,
        assist: start_options.assist,
        assist_runtime: Default::default(),
        replay_player: start_options.replay_player,
        viewer_replay_seek: false,
        require_battle_ghost: start_options.battle_target.as_ref().is_some_and(|target| {
            crate::ir::bms_ir::is_bms_ir_provider(&target.provider)
                && matches!(&target.playback, BattleTargetPlayback::Ghost { arrangement, .. }
                    if arrangement.arrange_seed.is_none()
                        && arrangement.packed_seed.is_none()
                        && arrangement.lr2_seed.is_none())
        }),
        battle_opponent,
        battle_uses_stored_flip_seeds,
        opponent_chart: None,
        sample_rate: app_config.audio.sample_rate,
        gauge_override,
        opponent_gauge_override: start_options
            .battle_target
            .as_ref()
            .and_then(|target| target.gauge),
        gauge_auto_shift,
        bottom_shiftable_gauge,
        arrange: start_options.arrange,
        arrange_2p: start_options.arrange_2p,
        double_option: start_options.double_option,
        hs_fix: start_options.hs_fix,
        target: start_options.target,
        resolved_target: start_options.resolved_target,
        arrange_seed: start_options.arrange_seed,
        arrange_seed_2p: start_options.arrange_seed_2p,
        random_trainer_seed: start_options.random_trainer_seed,
        legacy_arrange_seed: start_options.legacy_arrange_seed,
        s_random_scheme: start_options.s_random_scheme,
        s_random_scheme_2p: start_options.s_random_scheme_2p,
        h_random_threshold_ms: start_options.h_random_threshold_ms,
        bms_random_seed: start_options.bms_random_seed,
        lr2_seed: start_options.lr2_seed,
        mirror_lr2_arrangement: start_options.mirror_lr2_arrangement,
        mirrored_copy: start_options.mirrored_copy,
        seed_fixed: start_options.seed_fixed,
        lr2_placement: start_options.lr2_placement,
        bms_random_choices: start_options.bms_random_choices,
        bms_switch_choices: start_options.bms_switch_choices,
        arrange_pattern: start_options.arrange_pattern,
        require_recorded_arrangement: false,
        reuse_applied_arrangement: start_options.reuse_applied_arrangement,
        retry_chart_sha256: start_options.retry_chart_sha256,
        lr2_read_version: start_options.lr2_read_version,
        initial_gauge_value: start_options.initial_gauge_value,
        initial_gauge_values: start_options.initial_gauge_values,
        initial_course_combo: start_options.initial_course_combo,
        judge_constraint: start_options.judge_constraint,
        course_blocks_pms_second: start_options.course_blocks_pms_second,
        speed_constraint: start_options.speed_constraint,
        ln_mode_override: start_options.ln_mode_override,
        ln_policy_setting: start_options.replay_ln_setting.unwrap_or_default(),
        rule_mode: Default::default(),
        gauge_property: start_options.course_gauge_property_override,
        gamepad_slots: GamepadSlotMap::from_runtime_or_legacy(
            app_config.input.gamepad_slot_runtime_device_ids,
            app_config.input.gamepad_slot_gilrs_ids,
        ),
    }
}

pub fn start_running_play_session_for_chart(
    library_db: &LibraryDatabase,
    score_db: &ScoreDatabase,
    app_config: &AppConfig,
    profile: &ProfileConfig,
    chart_id: i64,
    start_options: PlayStartOptions,
) -> Result<RunningPlaySession> {
    start_running_play_session_for_chart_with_input_backend(
        library_db,
        score_db,
        app_config,
        profile,
        chart_id,
        start_options,
        Box::new(NullInputBackend),
    )
}

pub fn start_running_play_session_for_chart_with_input_backend(
    library_db: &LibraryDatabase,
    score_db: &ScoreDatabase,
    app_config: &AppConfig,
    profile: &ProfileConfig,
    chart_id: i64,
    start_options: PlayStartOptions,
    input_backend: Box<dyn InputBackend>,
) -> Result<RunningPlaySession> {
    let runtime = AudioRuntime::open(&app_config.audio)?;
    runtime.set_mixer(profile.audio_mix.mixer);
    start_running_play_session_for_chart_with_audio_runtime_and_input_backend(
        library_db,
        score_db,
        app_config,
        profile,
        chart_id,
        start_options,
        input_backend,
        &runtime,
    )
}

pub fn start_running_play_session_for_chart_with_audio_runtime_and_input_backend(
    library_db: &LibraryDatabase,
    score_db: &ScoreDatabase,
    app_config: &AppConfig,
    profile: &ProfileConfig,
    chart_id: i64,
    start_options: PlayStartOptions,
    input_backend: Box<dyn InputBackend>,
    runtime: &AudioRuntime,
) -> Result<RunningPlaySession> {
    let chart_zero_time = start_options.chart_zero_time;
    let ln_setting = start_options.replay_ln_setting.unwrap_or(profile.play.ln_mode_policy);
    let mut session_options = play_session_options_from_start(app_config, start_options);
    session_options.sample_rate = runtime.sample_rate();
    session_options.ln_policy_setting = ln_setting;
    let prepared = load_prepared_play_session_for_chart_with_input_backend(
        library_db,
        chart_id,
        profile,
        session_options,
        input_backend,
    )?;
    let score_key = prepared.score_key;
    let mut running = open_prepared_play_audio(runtime, prepared, score_key)?;
    // 表示値とFIRST_PLAY判定にはscore保存可否にかかわらず既存履歴が必要。
    let best = score_db.best_scores_for_charts(&[score_key]).ok().and_then(|mut rows| rows.pop());
    running.best_ex_score = best.as_ref().map(|best| best.ex_score);
    let lamp = best
        .as_ref()
        .map(|best| bmz_core::clear::ClearType::rank_from_label(&best.clear_type))
        .unwrap_or(0);
    running.set_preplay_lamp_from_score(lamp);
    running.skin_attempt.best_score_options = best.and_then(|best| best.play_options);
    if !running.score_save_disabled {
        running.best_ghost =
            score_db.best_ghost(score_key, running.session.scored_total_notes).unwrap_or(None);
    }
    resolve_local_play_target(&mut running);
    running.start(chart_zero_time)?;
    Ok(running)
}

pub fn prepare_play_session_for_chart_with_winit_input(
    library_db: &LibraryDatabase,
    app_config: &AppConfig,
    profile: &ProfileConfig,
    chart_id: i64,
    start_options: PlayStartOptions,
) -> Result<PreparedInputPlaySession> {
    let input = SharedInputBackend::default();
    let ln_setting = start_options.replay_ln_setting.unwrap_or(profile.play.ln_mode_policy);
    let mut session_options = play_session_options_from_start(app_config, start_options);
    session_options.ln_policy_setting = ln_setting;
    let prepared = load_prepared_play_session_for_chart_with_input_backend(
        library_db,
        chart_id,
        profile,
        session_options,
        Box::new(input.clone()),
    )?;
    Ok(PreparedInputPlaySession { prepared, input })
}

pub fn prepare_winit_play_session_from_preloaded(
    profile: &ProfileConfig,
    preloaded: PreloadedInputPlaySession,
) -> PreparedInputPlaySession {
    let prepared = build_prepared_play_session_from_preloaded(
        preloaded.preloaded,
        profile,
        preloaded.session_options,
        Box::new(preloaded.input.clone()),
    );
    PreparedInputPlaySession { prepared, input: preloaded.input }
}

pub fn prepare_practice_winit_play_session_from_preloaded(
    profile: &ProfileConfig,
    property: &PracticeProperty,
    preloaded: PreloadedInputPlaySession,
) -> PreparedInputPlaySession {
    let prepared = build_practice_prepared_from_preloaded(
        preloaded.preloaded,
        profile,
        property,
        preloaded.session_options,
        Box::new(preloaded.input.clone()),
    );
    PreparedInputPlaySession { prepared, input: preloaded.input }
}

pub fn open_prepared_winit_play_session(
    score_db: &ScoreDatabase,
    runtime: &AudioRuntime,
    prepared: PreparedInputPlaySession,
) -> Result<StartedInputPlaySession> {
    let score_key = prepared.prepared.score_key;
    let mut running = open_prepared_play_audio(runtime, prepared.prepared, score_key)?;
    // 表示値とFIRST_PLAY判定にはscore保存可否にかかわらず既存履歴が必要。
    let best = score_db.best_scores_for_charts(&[score_key]).ok().and_then(|mut rows| rows.pop());
    running.best_ex_score = best.as_ref().map(|best| best.ex_score);
    let lamp = best
        .as_ref()
        .map(|best| bmz_core::clear::ClearType::rank_from_label(&best.clear_type))
        .unwrap_or(0);
    running.set_preplay_lamp_from_score(lamp);
    running.skin_attempt.best_score_options = best.and_then(|best| best.play_options);
    if !running.score_save_disabled {
        running.best_ghost =
            score_db.best_ghost(score_key, running.session.scored_total_notes).unwrap_or(None);
    }
    resolve_local_play_target(&mut running);
    Ok(StartedInputPlaySession { running, input: prepared.input })
}

fn resolve_local_play_target(running: &mut RunningPlaySession) {
    if running.effective_target.is_some() {
        return;
    }
    // 既存挙動どおり、保存無効プレイではMyBestターゲットの解決にDB値を使わない。
    // best_ex_score自体はskin表示とFIRST_PLAY判定のため保持する。
    let target_best = if running.score_save_disabled { None } else { running.best_ex_score };
    running.effective_target =
        running.target_option.resolve_local_target(running.session.scored_total_notes, target_best);
}

pub fn start_running_play_session_for_chart_with_winit_input(
    library_db: &LibraryDatabase,
    score_db: &ScoreDatabase,
    app_config: &AppConfig,
    profile: &ProfileConfig,
    chart_id: i64,
    start_options: PlayStartOptions,
) -> Result<StartedInputPlaySession> {
    let input = SharedInputBackend::default();
    let runtime = AudioRuntime::open(&app_config.audio)?;
    runtime.set_mixer(profile.audio_mix.mixer);
    let running = start_running_play_session_for_chart_with_audio_runtime_and_input_backend(
        library_db,
        score_db,
        app_config,
        profile,
        chart_id,
        start_options,
        Box::new(input.clone()),
        &runtime,
    )?;
    Ok(StartedInputPlaySession { running, input })
}

/// Applies LR2 FREQ to a fresh play start.
///
/// The rate follows [`freq_playback_rate_percent`]. A negative FREQ makes the
/// chart easier to read, so it joins the other score-disabling options; a
/// positive FREQ stays score eligible.
pub fn apply_freq_option(options: &mut PlayStartOptions, semitones: i8) {
    let semitones = clamp_freq_semitones(semitones);
    options.freq_semitones = semitones;
    options.playback_rate_percent = freq_playback_rate_percent(semitones);
    options.score_save_disabled |= semitones < 0;
}

/// FREQ used by a course start. DAN courses always play at FREQ 0, while
/// normal courses keep the player's setting.
pub fn course_freq_semitones(kind: CourseKind, profile_semitones: i8) -> i8 {
    match kind {
        CourseKind::Dan => 0,
        CourseKind::Course => profile_semitones,
    }
}

/// Overrides `options` fields based on the course constraints.
///
/// - Gauge: course play always uses one of the class gauges (CLASS / EXCLASS /
///   EXHARDCLASS).  We pick which one based on the user's selected gauge type:
///   AssistEasy/Easy/Normal → CLASS, Hard → EXCLASS, ExHard/Hazard/AutoShift →
///   EXHARDCLASS (mirrors beatoraja `GrooveGauge.create`: `type<=2?6:type==3?7:8`).
///   `CourseGaugeConstraint` (gauge_lr2 / gauge_5k / gauge_7k / gauge_9k /
///   gauge_24k) はキーモード別 `GaugeProperty`（FIVEKEYS / SEVENKEYS / PMS /
///   KEYBOARD / LR2）を選び、段位ゲージ係数を決める。`Default` ならチャートの
///   キーモード由来で `PlaySessionOptions` 側が自動推定する。
/// - Arrange: class constraints restrict which arrange options are allowed.
///   If the user's current arrange is not in the allowed set, it falls back to Normal.
pub fn apply_course_constraints(options: &mut PlayStartOptions, constraints: &CourseConstraints) {
    let selected = options.gauge.unwrap_or(GaugeTypeConfig::Normal);
    options.course_gauge_override = Some(course_gauge_for(selected));
    // The LR2 rule uses OpenLR2's course gauges instead. The rule is only known
    // when the session is built, so both choices are carried until then.
    let grade = constraints.is_dan();
    options.lr2_course = Some(Lr2CourseGauge {
        course: if grade { LegacyCourseType::Grade } else { LegacyCourseType::Other },
        gauge: lr2_course_gauge_for(selected, grade),
    });
    // beatoraja `GrooveGauge.create` の `case GAUGE_X` 分岐に対応。`Default` は
    // 選択ルールの既定値を使うため None のまま (play_session 側で導出)。
    options.course_gauge_property_override = match constraints.gauge {
        CourseGaugeConstraint::Default => None,
        CourseGaugeConstraint::Lr2 => Some(GaugeProperty::Lr2),
        CourseGaugeConstraint::Keys5 => Some(GaugeProperty::FiveKeys),
        CourseGaugeConstraint::Keys7 => Some(GaugeProperty::SevenKeys),
        CourseGaugeConstraint::Keys9 => Some(GaugeProperty::Pms),
        CourseGaugeConstraint::Keys24 => Some(GaugeProperty::Keyboard),
    };

    // NoSpeed is applied while constructing both the placeholder and real
    // session, then kept locked by the app-side input handling.
    options.speed_constraint = constraints.speed;

    // Judge constraints are applied at GameSession construction by narrowing
    // the judge window inside play_session_options_from_start.
    options.judge_constraint = constraints.judge;

    // In beatoraja, LN constraints replace PlayerConfig.lnmode for the course.
    // BMZ applies that as the undefined-LN fallback for AUTO; FORCE remains the
    // stronger explicit player choice and ignores this value.
    options.ln_mode_override = match constraints.ln {
        CourseLnConstraint::Default => None,
        CourseLnConstraint::Ln => Some(LongNoteMode::Ln),
        CourseLnConstraint::Cn => Some(LongNoteMode::Cn),
        CourseLnConstraint::Hcn => Some(LongNoteMode::Hcn),
    };

    options.course_blocks_pms_second = false;
    let allowed: &[ArrangeOption] = match constraints.class {
        CourseClassConstraint::None => return,
        CourseClassConstraint::Grade => &[ArrangeOption::Normal],
        CourseClassConstraint::GradeMirrorAllowed => {
            &[ArrangeOption::Normal, ArrangeOption::Mirror]
        }
        CourseClassConstraint::GradeRandomAllowed => &[
            ArrangeOption::Normal,
            ArrangeOption::Mirror,
            ArrangeOption::Random,
            ArrangeOption::RRandom,
            ArrangeOption::SRandom,
            ArrangeOption::Spiral,
        ],
    };
    // A 2P option can change the 1P table on a native LR2 nine-key stage.
    // Preserve the selection for other modes in a mixed course.
    options.course_blocks_pms_second = !allowed.contains(&options.arrange_2p);
    if !allowed.contains(&options.arrange) {
        options.arrange = ArrangeOption::Normal;
        options.arrange_pattern = None;
    }
}

/// プレイヤー選択の Gauge から段位ゲージ (CLASS / EXCLASS / EXHARDCLASS) を決める。
/// beatoraja `GrooveGauge.create`: `type<=2?CLASS:type==3?EXCLASS:EXHARDCLASS` 準拠。
/// `AutoShift` は beatoraja に存在しないため EXHARDCLASS にマップする。
pub(crate) fn course_gauge_for(gauge: GaugeTypeConfig) -> GaugeType {
    match gauge {
        GaugeTypeConfig::AssistEasy | GaugeTypeConfig::Easy | GaugeTypeConfig::Normal => {
            GaugeType::Class
        }
        GaugeTypeConfig::Hard => GaugeType::ExClass,
        GaugeTypeConfig::ExHard | GaugeTypeConfig::Hazard | GaugeTypeConfig::AutoShift => {
            GaugeType::ExHardClass
        }
    }
}

/// LR2ルールのコースのゲージ。OpenLR2 の段位は EASY を GROOVE にする。
/// ASSIST EASY と EX-HARD は OpenLR2 にないので EASY と HARD として扱う。
pub(crate) fn lr2_course_gauge_for(gauge: GaugeTypeConfig, grade: bool) -> GaugeType {
    match gauge {
        GaugeTypeConfig::AssistEasy | GaugeTypeConfig::Easy => {
            if grade {
                GaugeType::Normal
            } else {
                GaugeType::Easy
            }
        }
        GaugeTypeConfig::Normal => GaugeType::Normal,
        GaugeTypeConfig::Hard | GaugeTypeConfig::ExHard | GaugeTypeConfig::AutoShift => {
            GaugeType::Hard
        }
        GaugeTypeConfig::Hazard => GaugeType::Hazard,
    }
}

/// Reproduce a recorded arrange (option / seed / lane shuffle pattern) on a
/// fresh PLAY start.  Unlike [`apply_queued_replay`] this attaches no replay
/// player, so the chart is actually played, not played back.  Must be called
/// *after* `apply_course_constraints` so constraints don't overwrite the
/// arrange.
pub fn apply_arrange_override(
    options: &mut PlayStartOptions,
    arrange: &crate::screens::play_session::AppliedArrange,
) {
    options.arrange = arrange.arrange;
    options.arrange_2p = arrange.arrange_2p;
    options.double_option = arrange.double_option;
    options.arrange_seed = arrange.seed;
    options.arrange_seed_2p = arrange.seed_2p;
    options.random_trainer_seed = None;
    options.course_blocks_pms_second = false;
    options.legacy_arrange_seed = arrange.legacy_seed;
    options.s_random_scheme = arrange.s_random_scheme;
    options.s_random_scheme_2p = arrange.s_random_scheme_2p;
    options.h_random_threshold_ms = arrange.h_random_threshold_ms;
    options.bms_random_choices = Some(arrange.bms_random_choices.clone());
    options.bms_switch_choices = Some(arrange.bms_switch_choices.clone());
    options.lr2_seed = arrange.lr2_seed;
    options.mirror_lr2_arrangement = false;
    options.mirrored_copy = false;
    // Mixed keyboard DP can have a fixed layout with no inverse seed on
    // one side. The per-note side is applied independently on retry.
    options.arrange_pattern = if (arrange.pattern_is_partial
        && !arrange.source_key_mode.is_some_and(SourceKeyMode::is_keyboard))
        || (arrange.lr2_seed.is_some() && arrange.seed.is_some())
    {
        None
    } else {
        arrange.pattern.clone()
    };
    options.reuse_applied_arrangement = true;
    options.key_mode_conversion = arrange.key_mode_conversion;
    options.seven_to_nine_pattern = arrange.seven_to_nine_pattern;
    options.seven_to_nine_type = arrange.seven_to_nine_type;
    options.seven_to_nine_rule_mode = arrange.seven_to_nine_rule_mode;
    options.beatoraja_replay_layout = arrange.beatoraja_replay_layout;
    if let Some(settings) = arrange.bmz_chart_modifiers {
        settings.restore(&mut options.assist);
        options.bmz_modifier_seed = Some(settings.seed);
    }
    options.score_save_disabled |= arrange.score_persistence_disabled();
}

impl PlayStartOptions {
    /// `--seed`: the option seeds of both sides and the BMS branch seed all come from `seed`.
    pub(crate) fn fix_seed(&mut self, seed: u64) {
        self.arrange_seed = Some((seed & 0xff_ffff) as i64);
        self.arrange_seed_2p = Some(((seed >> 24) & 0xff_ffff) as i64);
        self.bms_random_seed = Some(seed);
        self.seed_fixed = true;
    }
}

/// Apply the recorded arrangement after the course constraints have been set.
pub fn apply_queued_replay(
    options: &mut PlayStartOptions,
    replay: &crate::storage::replay::QueuedCourseReplay,
) -> Result<()> {
    // The course owns the LN policy for all stages.
    apply_replay_settings(options, &replay.replay, None)
}

pub(crate) fn apply_replay(options: &mut PlayStartOptions, replay: &ReplayFile) -> Result<()> {
    apply_replay_settings(options, replay, replay.recorded_ln_setting()?)
}

/// Restore recorded playback settings without replacing the caller's display
/// options or course constraints. Validate both sides before changing anything.
fn apply_replay_settings(
    options: &mut PlayStartOptions,
    replay: &ReplayFile,
    ln_setting: Option<crate::ln_policy::LnPolicySetting>,
) -> Result<()> {
    let s_random_scheme = replay.effective_s_random_scheme()?;
    let s_random_scheme_2p = replay
        .effective_s_random_scheme_2p()
        .map_err(|error| error.context("unsupported 2P arrangement scheme"))?;
    options.replay_ln_setting = ln_setting;
    options.replay_player = Some(replay.player());
    // Course entries start with fresh play options. Keep current overlays,
    // but never let a trainer layout or a new random draw replace the recording.
    (options.assist, options.bmz_modifier_seed) = replay.playback_assists(options.assist);
    options.random_trainer_seed = None;
    options.course_blocks_pms_second = false;
    options.bms_random_seed = None;
    options.arrange = replay.arrange_option();
    options.arrange_2p = replay.arrange_2p_option();
    options.double_option = replay.double_option();
    options.arrange_seed = replay.arrange_seed;
    options.arrange_seed_2p = replay.arrange_seed_2p;
    options.legacy_arrange_seed = replay.uses_legacy_seed_scheme();
    options.s_random_scheme = s_random_scheme;
    options.s_random_scheme_2p = Some(s_random_scheme_2p);
    options.h_random_threshold_ms = replay.h_random_threshold_ms;
    options.beatoraja_replay_layout = replay.beatoraja_replay_layout();
    if options.beatoraja_replay_layout.is_some() {
        options.key_mode_conversion = KeyModeConversionConfig::Off;
    }
    options.score_save_disabled |= replay.beatoraja_chart_modifiers.is_some();
    if let Some(recorded) = replay.seven_to_nine {
        options.key_mode_conversion = KeyModeConversionConfig::SevenToNine;
        options.seven_to_nine_pattern = recorded.pattern;
        options.seven_to_nine_type = recorded.scratch;
        options.seven_to_nine_rule_mode = SevenToNineRuleMode::Keys9;
        options.score_save_disabled = true;
    }
    options.replay_gauge_override = replay.recorded_gauge_type();
    options.replay_gauge_auto_shift = replay.recorded_gauge_auto_shift();
    options.bms_random_choices = replay.bms_random_choices.clone();
    options.bms_switch_choices = replay.bms_switch_choices.clone();
    options.lr2_seed = replay.lr2_seed;
    // A replay places the notes as it was recorded (the version's placement), never by a
    // mirrored copy of a G-BATTLE opponent.
    options.mirror_lr2_arrangement = false;
    options.mirrored_copy = false;
    options.lr2_placement = Lr2PlacementMode::Recorded;
    options.arrange_pattern = replay.lane_shuffle_pattern.clone();
    options.lr2_read_version = replay.lr2_read_version();
    // Play back at the recorded rate, not the player's current FREQ.
    options.freq_semitones = replay.recorded_freq_semitones();
    options.freq_audio_mode = replay.freq_audio_mode;
    options.playback_rate_percent = freq_playback_rate_percent(options.freq_semitones);
    // Replays of past plays were recorded by a human; never autoplay them.
    options.autoplay = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::app_config::AppConfig;
    use crate::config::profile_config::BottomShiftableGaugeConfig;
    use bmz_core::course::CourseGaugeConstraint;
    use bmz_gameplay::gauge::GaugeAutoShiftMode;
    use winit::event::ElementState;
    use winit::keyboard::{KeyCode, PhysicalKey};

    /// Only what OpenLR2's placement makes reproducible goes without a side seed.
    #[test]
    fn battle_replay_without_a_side_seed_needs_the_openlr2_placement() {
        use bmz_core::input::{InputDeviceKind, InputKind};
        use bmz_core::lane::Lane;
        use bmz_core::replay::ReplayEvent;

        let replay = |arrange_2p: ArrangeOption, scheme, lr2_seed| {
            let mut replay = ReplayFile::new(
                [1; 32],
                1,
                None,
                ArrangeOption::SRandom,
                Some(5),
                None,
                vec![ReplayEvent {
                    applied_after: None,
                    lane: Lane::Key1,
                    kind: InputKind::Press,
                    time: TimeUs(1),
                    device_kind: InputDeviceKind::Keyboard,
                    scratch_direction: None,
                }],
            )
            .with_s_random_scheme(scheme);
            replay.arrange_2p = arrange_2p.to_persistent_str().to_string();
            replay.lr2_seed = lr2_seed;
            replay
        };
        let accepts = |mut replay: ReplayFile, key_mode| {
            normalize_battle_replay_for_key_mode(&mut replay, key_mode).is_ok()
        };
        let random = ArrangeOption::Random;
        let placed = SRandomScheme::OpenLr2V1;
        assert!(accepts(replay(random, placed, Some(1)), SourceKeyMode::K7));
        assert!(accepts(replay(random, placed, Some(1)), SourceKeyMode::K5));
        // A DP RANDOM side draws its lanes from its own seed or pattern.
        assert!(!accepts(replay(random, placed, Some(1)), SourceKeyMode::K14));
        let mut fixed = replay(random, placed, Some(1));
        fixed.lane_shuffle_pattern = Some(vec![0; 16]);
        assert!(!accepts(fixed.clone(), SourceKeyMode::K14));
        fixed.lane_shuffle_pattern = Some((0..16).collect());
        assert!(accepts(fixed, SourceKeyMode::K14));
        assert!(!accepts(replay(random, placed, None), SourceKeyMode::K7));
        assert!(!accepts(replay(random, SRandomScheme::NoThresholdV1, Some(1)), SourceKeyMode::K7));
        assert!(!accepts(replay(ArrangeOption::RRandom, placed, Some(1)), SourceKeyMode::K7));
    }

    #[test]
    fn apply_arrange_override_copies_arrange_without_replay() {
        use crate::screens::play_session::AppliedArrange;
        use crate::select_options::ArrangeOption;

        let mut options = PlayStartOptions::default();
        let arrange = AppliedArrange {
            auto_scratch_applied: false,
            lr2_placement: Default::default(),
            source_key_mode: None,
            arrange: ArrangeOption::Random,
            arrange_2p: ArrangeOption::Mirror,
            double_option: crate::select_options::DoubleOption::Flip,
            seed: Some(42),
            seed_2p: Some(24),
            legacy_seed: false,
            s_random_scheme: SRandomScheme::Legacy40MsV1,
            s_random_scheme_2p: Some(SRandomScheme::Lm120HzV1),
            h_random_threshold_ms: Some(125),
            lr2_seed: None,
            bms_random_choices: vec![2],
            bms_switch_choices: vec![2_000_000_000_000],
            pattern: Some(vec![3, 1, 2, 0]),
            pattern_is_partial: false,
            draws_for_2p: false,
            requested_keys: None,
            key_mode_conversion: KeyModeConversionConfig::SevenToSix,
            seven_to_nine_pattern: SevenToNinePattern::default(),
            seven_to_nine_type: SevenToNineType::default(),
            seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
            beatoraja_replay_layout: None,
            bmz_chart_modifiers: None,
            freq_semitones: 0,
            freq_audio_mode: Default::default(),
        };
        apply_arrange_override(&mut options, &arrange);

        assert_eq!(options.arrange, ArrangeOption::Random);
        assert_eq!(options.arrange_2p, ArrangeOption::Mirror);
        assert_eq!(options.double_option, crate::select_options::DoubleOption::Flip);
        assert_eq!(options.arrange_seed, Some(42));
        assert_eq!(options.s_random_scheme, SRandomScheme::Legacy40MsV1);
        assert_eq!(options.s_random_scheme_2p, Some(SRandomScheme::Lm120HzV1));
        assert_eq!(options.arrange_pattern, Some(vec![3, 1, 2, 0]));
        assert_eq!(options.key_mode_conversion, KeyModeConversionConfig::SevenToSix);
        assert!(options.score_save_disabled);
        // Unlike a replay, no playback player is attached: the chart is played.
        assert!(options.replay_player.is_none());
    }

    #[test]
    fn battle_target_arrangement_reads_replay_randomization() {
        let replay = ReplayFile::new(
            [1; 32],
            1,
            Some(42),
            ArrangeOption::SRandom,
            Some(42),
            Some(vec![2, 0, 1]),
            Vec::new(),
        )
        .with_randomization(Some(24), Vec::new(), Vec::new())
        .with_seed_scheme(crate::storage::replay::SEED_SCHEME_LEGACY_SHARED_V3)
        .with_s_random_schemes(SRandomScheme::Legacy40MsV1, Some(SRandomScheme::Lm120HzV1));

        let arrangement = BattleTargetPlayback::Replay(Box::new(replay)).arrangement();

        assert_eq!(arrangement.arrange, ArrangeOption::SRandom);
        assert_eq!(arrangement.arrange_seed, Some(42));
        assert_eq!(arrangement.arrange_seed_2p, Some(24));
        assert_eq!(arrangement.arrange_pattern, Some(vec![2, 0, 1]));
        assert!(arrangement.legacy_arrange_seed);
        assert_eq!(arrangement.s_random_scheme, SRandomScheme::Legacy40MsV1);
        assert_eq!(arrangement.s_random_scheme_2p, Some(SRandomScheme::Lm120HzV1));
    }

    #[test]
    fn battle_target_arrangement_passes_only_beatoraja_seeds() {
        let seed_playback = |seed_scheme| BattleTargetPlayback::Seed {
            arrange: ArrangeOption::Random,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOption::Off,
            packed_seed: Some(123),
            seed_scheme,
        };

        let beatoraja = seed_playback(SeedScheme::Beatoraja24);
        assert_eq!(beatoraja.arrangement().packed_seed, Some(123));
        assert_eq!(beatoraja.arrangement().lr2_seed, None);
        assert_eq!(seed_playback(SeedScheme::Lr2).arrangement().lr2_seed, Some(123));
        assert_eq!(seed_playback(SeedScheme::Unknown).arrangement().lr2_seed, None);
        for out_of_range in [-1, 0x7fff] {
            let playback = BattleTargetPlayback::Seed {
                arrange: ArrangeOption::Random,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                packed_seed: Some(out_of_range),
                seed_scheme: SeedScheme::Lr2,
            };
            assert_eq!(playback.arrangement().lr2_seed, None, "{out_of_range}");
            assert_eq!(playback.arrangement().packed_seed, None);
        }

        for seed_scheme in [SeedScheme::Lr2, SeedScheme::Unknown] {
            let playback = seed_playback(seed_scheme);
            assert_eq!(playback.arrangement().packed_seed, None);
            assert_eq!(playback.arrangement().arrange, ArrangeOption::Random);
            let BattleTargetPlayback::Seed { packed_seed, seed_scheme: kept, .. } = playback else {
                panic!("expected seed playback");
            };
            assert_eq!(packed_seed, Some(123));
            assert_eq!(kept, seed_scheme);
        }
    }

    #[test]
    fn seed_scheme_reads_ir_values_with_fallback() {
        for (value, expected) in [
            ("beatoraja", SeedScheme::Beatoraja24),
            ("beatoraja_24bit_v1", SeedScheme::Beatoraja24),
            (" Beatoraja ", SeedScheme::Beatoraja24),
            ("lr2", SeedScheme::Lr2),
            ("LR2", SeedScheme::Lr2),
            ("", SeedScheme::Beatoraja24),
            ("  ", SeedScheme::Beatoraja24),
            ("legacy_shared_v3", SeedScheme::Unknown),
        ] {
            assert_eq!(
                SeedScheme::from_ir_value(Some(value), SeedScheme::Beatoraja24),
                expected,
                "{value:?}"
            );
        }
        assert_eq!(
            SeedScheme::from_ir_value(None, SeedScheme::Beatoraja24),
            SeedScheme::Beatoraja24
        );
        assert_eq!(SeedScheme::from_ir_value(None, SeedScheme::Unknown), SeedScheme::Unknown);
        assert_eq!(SeedScheme::from_ir_value(Some(""), SeedScheme::Unknown), SeedScheme::Unknown);
    }

    /// OpenLR2's placement draws the 2P S-RANDOM of a single play from the LR2 seed, so the
    /// record needs no 2P arrangement seed.
    #[test]
    fn a_single_play_replay_with_an_s_random_second_side_needs_no_second_seed() {
        for second in [ArrangeOption::SRandom, ArrangeOption::SRandomEx] {
            for (lr2_seed, scheme_2p, accepted) in [
                (Some(1), None, true),
                (Some(1), Some(SRandomScheme::NoThresholdV1), true),
                (None, None, false),
            ] {
                let mut replay = ReplayFile::new(
                    [1; 32],
                    1,
                    None,
                    ArrangeOption::SRandom,
                    None,
                    None,
                    Vec::new(),
                )
                .with_s_random_schemes(SRandomScheme::OpenLr2V1, scheme_2p);
                replay.arrange_2p = second.to_persistent_str().to_string();
                replay.lr2_seed = lr2_seed;
                replay.ready_holds = vec![bmz_core::replay::ReplayReadyHold {
                    lane: bmz_core::lane::Lane::Key1,
                    started_at: TimeUs(-100_000),
                    alternate_scratch: false,
                    scratch_direction: None,
                }];
                assert_eq!(
                    normalize_battle_replay_for_key_mode(&mut replay, SourceKeyMode::K7).is_ok(),
                    accepted,
                    "{second:?} {lr2_seed:?} {scheme_2p:?}"
                );
            }
        }
    }

    #[test]
    fn battle_replay_accepts_ready_holds_only_on_playable_lanes() {
        use bmz_core::lane::Lane;
        let mut replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new());
        let hold = |lane| bmz_core::replay::ReplayReadyHold {
            lane,
            started_at: TimeUs(-100_000),
            alternate_scratch: false,
            scratch_direction: None,
        };
        replay.ready_holds = vec![hold(Lane::Key8), hold(Lane::Key1)];
        normalize_battle_replay_for_key_mode(&mut replay, bmz_core::key_mode::SourceKeyMode::K7)
            .unwrap();
        assert_eq!(replay.ready_holds, [hold(Lane::Key1)]);
        replay.ready_holds = vec![hold(Lane::Key8)];
        assert!(
            normalize_battle_replay_for_key_mode(
                &mut replay,
                bmz_core::key_mode::SourceKeyMode::K7
            )
            .is_err()
        );
    }

    #[test]
    fn battle_replay_normalization_keeps_source_lanes_and_stably_orders_them() {
        use bmz_core::input::{InputDeviceKind, InputKind};
        use bmz_core::lane::Lane;
        use bmz_core::replay::ReplayEvent;

        let event = |lane, time, kind| ReplayEvent {
            applied_after: None,
            lane,
            kind,
            time: TimeUs(time),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        };
        let mut replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new())
                .with_seed_scheme(crate::storage::replay::SEED_SCHEME_LEGACY_SHARED_V3);
        // Assign directly to model a replay loaded from an older, unsorted file.
        replay.events = vec![
            event(Lane::Key1, 30, InputKind::Release),
            event(Lane::Key8, 10, InputKind::Press),
            event(Lane::Key1, 20, InputKind::Press),
            event(Lane::Key2, 20, InputKind::Release),
        ];

        normalize_battle_replay_for_key_mode(&mut replay, bmz_core::key_mode::SourceKeyMode::K7)
            .unwrap();

        assert_eq!(replay.events.len(), 3);
        assert!(replay.events.iter().all(|event| event.lane != Lane::Key8));
        assert_eq!(
            replay.events.iter().map(|event| event.time.0).collect::<Vec<_>>(),
            vec![20, 20, 30]
        );
        assert_eq!(replay.events[0].lane, Lane::Key1);
        assert_eq!(replay.events[1].lane, Lane::Key2);
    }

    #[test]
    fn play_session_options_carry_battle_legacy_seed_scheme() {
        let replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Random, Some(42), None, Vec::new())
                .with_seed_scheme(crate::storage::replay::SEED_SCHEME_LEGACY_SHARED_V3)
                .with_freq_semitones(12);
        let target = BattleTarget {
            provider: "local".to_string(),
            score_id: "1".to_string(),
            player_id: "self".to_string(),
            player_name: "SELF".to_string(),
            rank: 0,
            ex_score: 0,
            gauge: None,
            playback: BattleTargetPlayback::Replay(Box::new(replay)),
        };

        let options = play_session_options_from_start(
            &AppConfig::default(),
            PlayStartOptions { battle_target: Some(target), ..Default::default() },
        );

        let opponent = options.battle_opponent.expect("battle opponent");
        assert!(opponent.legacy_arrange_seed);
        assert_eq!(opponent.replay_judge_rate_percent, 200);
    }

    #[test]
    fn play_session_options_give_an_lr2_seed_only_to_the_opponent() {
        let target = BattleTarget {
            provider: "lr2ir".to_string(),
            score_id: "1".to_string(),
            player_id: "rival".to_string(),
            player_name: "RIVAL".to_string(),
            rank: 1,
            ex_score: 0,
            gauge: None,
            playback: BattleTargetPlayback::Seed {
                arrange: ArrangeOption::Random,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                packed_seed: Some(2179),
                seed_scheme: SeedScheme::Lr2,
            },
        };

        let options = play_session_options_from_start(
            &AppConfig::default(),
            PlayStartOptions { battle_target: Some(target), ..Default::default() },
        );

        let opponent = options.battle_opponent.expect("battle opponent");
        assert_eq!(opponent.lr2_seed, Some(2179));
        assert_eq!(opponent.packed_seed, None);
        assert_eq!(options.lr2_seed, None);
    }

    #[test]
    fn play_session_options_use_audio_sample_rate() {
        let mut app_config = AppConfig::default();
        app_config.audio.sample_rate = 96_000;

        let options = play_session_options_from_start(
            &app_config,
            PlayStartOptions {
                autoplay: true,
                random_trainer_seed: Some(322),
                ..Default::default()
            },
        );

        assert!(options.autoplay);
        assert_eq!(options.sample_rate, 96_000);
        assert_eq!(options.random_trainer_seed, Some(322));
        assert_eq!(options.s_random_scheme, SRandomScheme::Lm120HzV1);
        assert!(options.replay_player.is_none());
    }

    #[test]
    fn replay_restores_both_sides_without_overriding_course_constraints() {
        let mut replay = ReplayFile::new(
            [1; 32],
            1,
            None,
            ArrangeOption::Random,
            Some(42),
            Some(vec![1, 0]),
            vec![],
        )
        .with_randomization(Some(24), vec![3], vec![7])
        .with_playback_metadata(DoubleOption::Flip, GaugeType::Hard, Some(120))
        .with_s_random_schemes(SRandomScheme::Legacy40MsV1, Some(SRandomScheme::Lm120HzV1));
        replay.arrange_2p = ArrangeOption::Mirror.to_persistent_str().into();
        replay.lr2_seed = Some(31);
        let mut options = PlayStartOptions { autoplay: true, ..Default::default() };
        apply_course_constraints(
            &mut options,
            &CourseConstraints {
                judge: CourseJudgeConstraint::NoGood,
                speed: CourseSpeedConstraint::NoSpeed,
                ..default_constraints()
            },
        );
        apply_replay(&mut options, &replay).unwrap();

        assert!(!options.autoplay);
        assert!(options.replay_player.is_some());
        assert_eq!(
            (options.arrange, options.arrange_2p),
            (ArrangeOption::Random, ArrangeOption::Mirror)
        );
        assert_eq!(options.double_option, DoubleOption::Flip);
        assert_eq!((options.arrange_seed, options.arrange_seed_2p), (Some(42), Some(24)));
        assert_eq!(options.s_random_scheme, SRandomScheme::Legacy40MsV1);
        assert_eq!(options.s_random_scheme_2p, Some(SRandomScheme::Lm120HzV1));
        assert_eq!(options.h_random_threshold_ms, Some(120));
        assert_eq!(options.bms_random_choices, Some(vec![3]));
        assert_eq!(options.bms_switch_choices, Some(vec![7]));
        assert_eq!(options.lr2_seed, Some(31));
        assert_eq!(options.arrange_pattern, Some(vec![1, 0]));
        assert_eq!(options.replay_gauge_override, Some(GaugeType::Hard));
        let session = play_session_options_from_start(&AppConfig::default(), options);
        assert_eq!(session.gauge_override, Some(GaugeType::Class));
        assert_eq!(session.judge_constraint, CourseJudgeConstraint::NoGood);
        assert_eq!(session.speed_constraint, CourseSpeedConstraint::NoSpeed);
    }

    #[test]
    fn invalid_second_side_leaves_start_options_untouched() {
        let mut replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Random, Some(42), None, vec![]);
        replay.s_random_scheme_2p = "future".into();
        let mut options = PlayStartOptions { autoplay: true, ..Default::default() };
        let error = apply_replay(&mut options, &replay).unwrap_err();
        assert!(error.is::<crate::screens::play_session::UnsupportedSRandomScheme>());
        assert!(options.autoplay);
        assert!(options.replay_player.is_none());
        assert_eq!(options.arrange_seed, None);
    }

    #[test]
    fn apply_queued_replay_carries_legacy_s_random_scheme() {
        let mut replay = crate::storage::replay::ReplayFile::new(
            [1; 32],
            1,
            Some(42),
            ArrangeOption::SRandom,
            Some(42),
            None,
            Vec::new(),
        );
        replay.version = 4;
        replay.s_random_scheme.clear();
        let queued = crate::storage::replay::QueuedCourseReplay {
            position: 0,
            chart_id: 1,
            chart_sha256: [1; 32],
            replay,
        };
        let mut options = PlayStartOptions {
            key_mode_conversion: KeyModeConversionConfig::SevenToNine,
            seven_to_nine_rule_mode: SevenToNineRuleMode::Keys7,
            ..Default::default()
        };

        apply_queued_replay(&mut options, &queued).unwrap();

        assert_eq!(options.arrange, ArrangeOption::SRandom);
        assert_eq!(options.s_random_scheme, SRandomScheme::Legacy40MsV1);
        assert_eq!(options.s_random_scheme_2p, Some(SRandomScheme::Legacy40MsV1));
        assert!(options.replay_player.is_some());
        assert_eq!(options.key_mode_conversion, KeyModeConversionConfig::SevenToNine);
        assert_eq!(options.seven_to_nine_rule_mode, SevenToNineRuleMode::Keys7);
    }

    #[test]
    fn queued_replay_carries_the_conditional_clock_of_its_revision() {
        use bmz_chart::import::Lr2ReadVersion::{BeforeConditionalClock, BeforeNineKeys, Current};
        for (revision, expected) in
            [(7, BeforeConditionalClock), (8, BeforeNineKeys), (9, BeforeNineKeys), (10, Current)]
        {
            let mut replay =
                ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new());
            replay.judge_revision = revision;
            let queued = crate::storage::replay::QueuedCourseReplay {
                position: 0,
                chart_id: 1,
                chart_sha256: [1; 32],
                replay,
            };
            let mut options = PlayStartOptions::default();
            apply_queued_replay(&mut options, &queued).unwrap();
            assert_eq!(options.lr2_read_version, expected, "revision {revision}");
            let session = play_session_options_from_start(&AppConfig::default(), options);
            assert_eq!(session.lr2_read_version, expected, "revision {revision}");
        }
    }

    #[test]
    fn battle_opponent_takes_the_conditional_clock_of_its_own_replay() {
        let target = |playback| BattleTarget {
            provider: String::new(),
            score_id: String::new(),
            player_id: String::new(),
            player_name: String::new(),
            rank: 1,
            ex_score: 0,
            gauge: None,
            playback,
        };
        let replay = |revision| {
            let mut replay =
                ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new());
            replay.judge_revision = revision;
            BattleTargetPlayback::Replay(Box::new(replay))
        };
        use bmz_chart::import::Lr2ReadVersion::{BeforeConditionalClock, BeforeNineKeys, Current};
        for (host, revision, opponent_expected) in [
            (Current, 7, BeforeConditionalClock),
            (BeforeConditionalClock, 8, BeforeNineKeys),
            (Current, 9, BeforeNineKeys),
            (BeforeNineKeys, 10, Current),
        ] {
            let options = PlayStartOptions {
                lr2_read_version: host,
                battle_target: Some(target(replay(revision))),
                ..Default::default()
            };
            let session = play_session_options_from_start(&AppConfig::default(), options);
            assert_eq!(session.lr2_read_version, host);
            let opponent = session.battle_opponent.unwrap();
            assert_eq!(opponent.lr2_read_version, opponent_expected, "{revision}");
        }
        let seed = BattleTargetPlayback::Seed {
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOption::Off,
            packed_seed: None,
            seed_scheme: SeedScheme::Beatoraja24,
        };
        let ghost = BattleTargetPlayback::Ghost {
            arrangement: BattleTargetArrangement {
                chart: None,
                arrange: ArrangeOption::Normal,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                arrange_seed: None,
                arrange_seed_2p: None,
                packed_seed: None,
                lr2_seed: None,
                arrange_pattern: None,
                legacy_arrange_seed: false,
                s_random_scheme: SRandomScheme::default(),
                s_random_scheme_2p: None,
                h_random_threshold_ms: None,
            },
            judges: std::sync::Arc::from(Vec::new()),
        };
        for playback in [seed, ghost] {
            let options = PlayStartOptions {
                lr2_read_version: BeforeConditionalClock,
                battle_target: Some(target(playback)),
                ..Default::default()
            };
            let session = play_session_options_from_start(&AppConfig::default(), options);
            assert_eq!(session.lr2_read_version, BeforeConditionalClock);
            assert_eq!(session.battle_opponent.unwrap().lr2_read_version, Current);
        }
    }

    fn default_constraints() -> CourseConstraints {
        CourseConstraints {
            gauge: CourseGaugeConstraint::Default,
            judge: CourseJudgeConstraint::Normal,
            ln: CourseLnConstraint::Default,
            speed: CourseSpeedConstraint::Free,
            class: CourseClassConstraint::None,
            source_constraints: Vec::new(),
        }
    }

    #[test]
    fn negative_freq_disables_score_saving_at_option_assembly() {
        for (semitones, rate, disabled) in
            [(-12, 50, true), (-3, 84, true), (0, 100, false), (3, 119, false), (12, 200, false)]
        {
            let mut options = PlayStartOptions::default();
            apply_freq_option(&mut options, semitones);

            let session = play_session_options_from_start(&AppConfig::default(), options);

            assert_eq!(session.freq_semitones, semitones);
            assert_eq!(session.playback_rate_percent, rate, "{semitones}");
            assert_eq!(session.score_save_disabled, disabled, "{semitones}");
        }

        // A positive FREQ never clears a save-disable flag set by another option.
        let mut options = PlayStartOptions { score_save_disabled: true, ..Default::default() };
        apply_freq_option(&mut options, 3);
        assert!(options.score_save_disabled);
    }

    #[test]
    fn dan_course_start_forces_freq_zero_while_normal_course_keeps_it() {
        for (kind, freq, rate, disabled) in
            [(CourseKind::Dan, 0, 100, false), (CourseKind::Course, -3, 84, true)]
        {
            let mut options = PlayStartOptions::default();
            apply_freq_option(&mut options, course_freq_semitones(kind, -3));
            apply_course_constraints(&mut options, &default_constraints());

            assert_eq!(options.freq_semitones, freq, "{kind:?}");
            assert_eq!(options.playback_rate_percent, rate, "{kind:?}");
            assert_eq!(options.score_save_disabled, disabled, "{kind:?}");
        }
        assert_eq!(course_freq_semitones(CourseKind::Dan, 5), 0);
        assert_eq!(course_freq_semitones(CourseKind::Course, 5), 5);
    }

    #[test]
    fn queued_course_replay_plays_at_its_recorded_freq() {
        use bmz_core::freq::FreqAudioMode;

        let mut replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new())
                .with_freq_semitones(4);
        replay.freq_audio_mode = FreqAudioMode::Speed;
        let queued = crate::storage::replay::QueuedCourseReplay {
            position: 0,
            chart_id: 1,
            chart_sha256: [1; 32],
            replay,
        };
        // The current profile FREQ must not leak into the replay.
        let mut options = PlayStartOptions::default();
        apply_freq_option(&mut options, -2);
        options.freq_audio_mode = FreqAudioMode::Unprocessed;

        apply_queued_replay(&mut options, &queued).unwrap();

        assert_eq!(options.freq_semitones, 4);
        assert_eq!(options.playback_rate_percent, 126);
        assert_eq!(options.freq_audio_mode, FreqAudioMode::Speed);
    }

    #[test]
    fn lr2_course_gauge_mapping() {
        use GaugeType::{Easy, Hard, Hazard, Normal};
        for (selected, grade, other) in [
            (GaugeTypeConfig::AssistEasy, Normal, Easy),
            (GaugeTypeConfig::Easy, Normal, Easy),
            (GaugeTypeConfig::Normal, Normal, Normal),
            (GaugeTypeConfig::Hard, Hard, Hard),
            (GaugeTypeConfig::ExHard, Hard, Hard),
            (GaugeTypeConfig::Hazard, Hazard, Hazard),
            (GaugeTypeConfig::AutoShift, Hard, Hard),
        ] {
            assert_eq!(lr2_course_gauge_for(selected, true), grade, "{selected:?}");
            assert_eq!(lr2_course_gauge_for(selected, false), other, "{selected:?}");
        }
    }

    #[test]
    fn course_constraints_set_lr2_course() {
        for (class, course, gauge) in [
            (CourseClassConstraint::Grade, LegacyCourseType::Grade, GaugeType::Normal),
            (CourseClassConstraint::GradeMirrorAllowed, LegacyCourseType::Grade, GaugeType::Normal),
            (CourseClassConstraint::GradeRandomAllowed, LegacyCourseType::Grade, GaugeType::Normal),
            (CourseClassConstraint::None, LegacyCourseType::Other, GaugeType::Easy),
        ] {
            let mut options =
                PlayStartOptions { gauge: Some(GaugeTypeConfig::Easy), ..Default::default() };
            apply_course_constraints(
                &mut options,
                &CourseConstraints { class, ..default_constraints() },
            );
            assert_eq!(options.lr2_course, Some(Lr2CourseGauge { course, gauge }));
            assert_eq!(options.course_gauge_override, Some(GaugeType::Class));
        }
    }

    #[test]
    fn course_constraints_pick_class_gauge_for_groove_selections() {
        for (selected, expected) in [
            (GaugeTypeConfig::AssistEasy, GaugeType::Class),
            (GaugeTypeConfig::Easy, GaugeType::Class),
            (GaugeTypeConfig::Normal, GaugeType::Class),
            (GaugeTypeConfig::Hard, GaugeType::ExClass),
            (GaugeTypeConfig::ExHard, GaugeType::ExHardClass),
            (GaugeTypeConfig::Hazard, GaugeType::ExHardClass),
            (GaugeTypeConfig::AutoShift, GaugeType::ExHardClass),
        ] {
            let mut options = PlayStartOptions { gauge: Some(selected), ..Default::default() };
            apply_course_constraints(&mut options, &default_constraints());
            assert_eq!(
                options.course_gauge_override,
                Some(expected),
                "selected {selected:?} should map to {expected:?}"
            );
        }
    }

    #[test]
    fn comparison_scoring_allows_single_chart_play_and_replays_but_not_courses() {
        let app = AppConfig::default();
        let options = |start| play_session_options_from_start(&app, start);
        assert!(options(PlayStartOptions::default()).compare_rules);
        for mode in [
            SessionMode::Practice,
            SessionMode::Autoplay,
            SessionMode::AutoplayBattle,
            SessionMode::GBattle,
        ] {
            assert!(
                !options(PlayStartOptions { session_mode: mode, ..Default::default() })
                    .compare_rules
            );
        }
        assert!(!options(PlayStartOptions { autoplay: true, ..Default::default() }).compare_rules);
        assert!(
            !options(PlayStartOptions {
                course_gauge_override: Some(GaugeType::Class),
                ..Default::default()
            })
            .compare_rules
        );
        let replay =
            PlayStartOptions { replay_player: Some(Default::default()), ..Default::default() };
        assert!(options(replay.clone()).compare_rules);
        assert!(
            !options(PlayStartOptions { course_gauge_override: Some(GaugeType::Class), ..replay })
                .compare_rules
        );
    }

    #[test]
    fn course_gauge_override_keeps_auto_shift_in_session_options() {
        let app_config = AppConfig::default();
        let mut options =
            PlayStartOptions { gauge: Some(GaugeTypeConfig::AutoShift), ..Default::default() };
        apply_course_constraints(&mut options, &default_constraints());

        let session = play_session_options_from_start(&app_config, options);

        assert_eq!(session.gauge_override, Some(GaugeType::ExHardClass));
        assert_eq!(session.gauge_auto_shift, GaugeAutoShiftMode::BestClear);
    }

    fn replay_with_gauge(
        start: GaugeType,
        auto_shift: Option<RecordedGaugeAutoShift>,
    ) -> ReplayFile {
        let replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new())
                .with_playback_metadata(DoubleOption::Off, start, None);
        match auto_shift {
            Some(auto_shift) => replay.with_gauge_auto_shift(auto_shift),
            None => replay,
        }
    }

    /// The select screen's gauge settings after the replay was recorded.
    fn options_after_changing_gauge_settings() -> PlayStartOptions {
        PlayStartOptions {
            // The legacy AUTO SHIFT gauge implies BEST CLEAR.
            gauge: Some(GaugeTypeConfig::AutoShift),
            gauge_auto_shift: GaugeAutoShiftConfig::HardToGroove,
            bottom_shiftable_gauge: BottomShiftableGaugeConfig::Normal,
            ..Default::default()
        }
    }

    #[test]
    fn replay_plays_back_with_its_recorded_gauge_auto_shift() {
        let app_config = AppConfig::default();
        for recorded in [
            RecordedGaugeAutoShift::default(),
            RecordedGaugeAutoShift {
                mode: GaugeAutoShiftMode::SelectToUnder,
                bottom_shiftable_gauge: GaugeType::Easy,
            },
        ] {
            let replay = replay_with_gauge(GaugeType::Hard, Some(recorded));
            let mut options = options_after_changing_gauge_settings();

            apply_replay(&mut options, &replay).unwrap();
            let session = play_session_options_from_start(&app_config, options);

            assert_eq!(session.gauge_override, Some(GaugeType::Hard));
            assert_eq!(session.gauge_auto_shift, recorded.mode);
            assert_eq!(session.bottom_shiftable_gauge, recorded.bottom_shiftable_gauge);
        }
    }

    #[test]
    fn replay_without_recorded_auto_shift_keeps_the_current_selection() {
        let replay = replay_with_gauge(GaugeType::Hard, None);
        let mut options = options_after_changing_gauge_settings();

        apply_replay(&mut options, &replay).unwrap();
        let session = play_session_options_from_start(&AppConfig::default(), options);

        assert_eq!(session.gauge_override, Some(GaugeType::Hard));
        assert_eq!(session.gauge_auto_shift, GaugeAutoShiftMode::BestClear);
        assert_eq!(session.bottom_shiftable_gauge, GaugeType::Normal);
    }

    #[test]
    fn course_replay_stage_plays_back_with_its_recorded_gauge_auto_shift() {
        let recorded = RecordedGaugeAutoShift {
            mode: GaugeAutoShiftMode::Continue,
            bottom_shiftable_gauge: GaugeType::Easy,
        };
        let queued = crate::storage::replay::QueuedCourseReplay {
            position: 0,
            chart_id: 1,
            chart_sha256: [1; 32],
            replay: replay_with_gauge(GaugeType::Class, Some(recorded)),
        };
        let mut options = options_after_changing_gauge_settings();
        apply_course_constraints(&mut options, &default_constraints());

        apply_queued_replay(&mut options, &queued).unwrap();
        let session = play_session_options_from_start(&AppConfig::default(), options);

        assert_eq!(session.gauge_auto_shift, GaugeAutoShiftMode::Continue);
        assert_eq!(session.bottom_shiftable_gauge, GaugeType::Easy);
    }

    #[test]
    fn course_gauge_constraint_maps_to_gauge_property() {
        let cases = [
            (CourseGaugeConstraint::Default, None),
            (CourseGaugeConstraint::Lr2, Some(GaugeProperty::Lr2)),
            (CourseGaugeConstraint::Keys5, Some(GaugeProperty::FiveKeys)),
            (CourseGaugeConstraint::Keys7, Some(GaugeProperty::SevenKeys)),
            (CourseGaugeConstraint::Keys9, Some(GaugeProperty::Pms)),
            (CourseGaugeConstraint::Keys24, Some(GaugeProperty::Keyboard)),
        ];
        for (constraint, expected_property) in cases {
            let mut options =
                PlayStartOptions { gauge: Some(GaugeTypeConfig::Hard), ..Default::default() };
            let mut constraints = default_constraints();
            constraints.gauge = constraint;
            apply_course_constraints(&mut options, &constraints);
            // 段位ゲージ自体は CourseGaugeConstraint に依存しない（プレイヤー選択ゲージから決定）。
            assert_eq!(options.course_gauge_override, Some(GaugeType::ExClass));
            // CourseGaugeConstraint からは GaugeProperty が決まる。
            assert_eq!(options.course_gauge_property_override, expected_property, "{constraint:?}",);
        }
    }

    #[test]
    fn course_gauge_property_override_reaches_session_options() {
        let app_config = AppConfig::default();
        let mut options =
            PlayStartOptions { gauge: Some(GaugeTypeConfig::Hard), ..Default::default() };
        let mut constraints = default_constraints();
        constraints.gauge = CourseGaugeConstraint::Lr2;
        apply_course_constraints(&mut options, &constraints);

        let session = play_session_options_from_start(&app_config, options);

        assert_eq!(session.gauge_property, Some(GaugeProperty::Lr2));
    }

    #[test]
    fn course_speed_constraint_reaches_session_options() {
        let app_config = AppConfig::default();
        let mut options = PlayStartOptions::default();
        let mut constraints = default_constraints();
        constraints.speed = CourseSpeedConstraint::NoSpeed;

        apply_course_constraints(&mut options, &constraints);
        assert_eq!(options.speed_constraint, CourseSpeedConstraint::NoSpeed);

        let session = play_session_options_from_start(&app_config, options);
        assert_eq!(session.speed_constraint, CourseSpeedConstraint::NoSpeed);
    }

    #[test]
    fn winit_input_clone_can_feed_session_backend() {
        let event_source = SharedInputBackend::default();
        let mut session_backend = event_source.clone();

        crate::input::winit::handle_key_parts(
            &event_source,
            PhysicalKey::Code(KeyCode::KeyZ),
            ElementState::Pressed,
            false,
        );

        assert_eq!(session_backend.drain_events().len(), 1);
    }
}
