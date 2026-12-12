use bmz_core::lane::KeyMode;

/// 比較対象として採用した表示名と EX SCORE。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTarget {
    pub name: String,
    pub ex_score: u32,
    ranking_fallback: bool,
}

impl ResolvedTarget {
    /// 比較対象のスコアと表示名から解決結果を作る。
    pub fn new(name: impl Into<String>, ex_score: u32) -> Self {
        Self { name: name.into(), ex_score, ranking_fallback: false }
    }

    pub(crate) fn from_ranking(name: &str, ex_score: u32) -> Self {
        Self::new(if name.is_empty() { "YOU" } else { name }, ex_score)
    }

    /// 未取得のランキングが後から届くまで使う 0 点の比較対象。
    pub(crate) fn ranking_fallback(option: TargetOption, rival_count: usize) -> Option<Self> {
        let name = match option {
            TargetOption::IrTop | TargetOption::IrNext => "NO DATA",
            TargetOption::RivalTop | TargetOption::RivalNext if rival_count > 0 => "NO DATA",
            TargetOption::RivalIndex(index) if usize::from(index.max(1)) <= rival_count => {
                "NO DATA"
            }
            TargetOption::RivalTop | TargetOption::RivalNext | TargetOption::RivalIndex(_) => {
                "NO RIVAL"
            }
            _ => return None,
        };
        Some(Self { name: name.to_string(), ex_score: 0, ranking_fallback: true })
    }

    pub(crate) fn has_adopted_score(&self) -> bool {
        !self.ranking_fallback
    }

    pub(crate) fn display_name(&self) -> &str {
        if self.name.is_empty() { "TARGET" } else { &self.name }
    }

    /// 譜面の準備時点ではランキング・ライバルの解決結果を優先する。
    pub(crate) fn for_prepared_chart(
        resolved: Option<&Self>,
        option: TargetOption,
        total_notes: u32,
    ) -> Option<Self> {
        resolved
            .cloned()
            .or_else(|| {
                option.target_ex_score(total_notes).map(|score| Self::from_setting(option, score))
            })
            .or_else(|| Self::ranking_fallback(option, 0))
    }

    /// 固定目標と NEXT RANK は EX SCORE の計算前に名前が決まる。
    pub(crate) fn prepared_chart_name(
        resolved: Option<&Self>,
        option: TargetOption,
    ) -> Option<String> {
        if let Some(target) = resolved {
            Some(target.display_name().to_string())
        } else if option == TargetOption::RankNext || option.fixed_rank_eighteenths().is_some() {
            Some(bmz_render::skin::target_setting_name(&option.as_string()))
        } else {
            Self::ranking_fallback(option, 0).map(|target| target.name)
        }
    }

    fn from_setting(option: TargetOption, ex_score: u32) -> Self {
        Self::new(bmz_render::skin::target_setting_name(&option.as_string()), ex_score)
    }

    pub(crate) fn apply_to_snapshot(
        target: Option<&Self>,
        snapshot: &mut bmz_render::snapshot::RenderSnapshot,
    ) {
        snapshot.target_ex_score = target.map(|target| target.ex_score);
        snapshot.effective_target_name = target.map(|target| target.display_name().to_string());
    }

    /// Playのロード中は、EX SCOREの確定を待つ間も既知のターゲット名を表示する。
    pub(crate) fn apply_to_loading_snapshot(
        resolved: Option<&Self>,
        option: TargetOption,
        snapshot: &mut bmz_render::snapshot::RenderSnapshot,
    ) {
        let target = Self::for_prepared_chart(resolved, option, snapshot.total_notes);
        Self::apply_to_snapshot(target.as_ref(), snapshot);
        if target.is_none() {
            snapshot.effective_target_name = Self::prepared_chart_name(resolved, option);
        }
        snapshot.target = option.as_string();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum ArrangeOption {
    #[default]
    Normal,
    Mirror,
    Random,
    RRandom,
    SRandom,
    Spiral,
    HRandom,
    AllScratch,
    RandomEx,
    SRandomEx,
    FRandom,
    MFRandom,
}

impl ArrangeOption {
    pub const VALUES: [Self; 12] = [
        Self::Normal,
        Self::Mirror,
        Self::Random,
        Self::RRandom,
        Self::SRandom,
        Self::Spiral,
        Self::HRandom,
        Self::AllScratch,
        Self::RandomEx,
        Self::SRandomEx,
        Self::FRandom,
        Self::MFRandom,
    ];

    pub fn cycle(self) -> Self {
        let index = Self::VALUES.iter().position(|&value| value == self).unwrap_or(0);
        Self::VALUES[(index + 1) % Self::VALUES.len()]
    }

    pub fn cycle_prev(self) -> Self {
        let index = Self::VALUES.iter().position(|&value| value == self).unwrap_or(0);
        Self::VALUES[(index + Self::VALUES.len() - 1) % Self::VALUES.len()]
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Mirror => "MIRROR",
            Self::Random => "RANDOM",
            Self::RRandom => "R-RANDOM",
            Self::SRandom => "S-RANDOM",
            Self::Spiral => "SPIRAL",
            Self::HRandom => "H-RANDOM",
            Self::AllScratch => "ALL-SCR",
            Self::RandomEx => "RANDOM-EX",
            Self::SRandomEx => "S-RANDOM-EX",
            Self::FRandom => "F-RANDOM",
            Self::MFRandom => "MF-RANDOM",
        }
    }

    pub fn to_persistent_str(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Mirror => "Mirror",
            Self::Random => "Random",
            Self::RRandom => "RRandom",
            Self::SRandom => "SRandom",
            Self::Spiral => "Spiral",
            Self::HRandom => "HRandom",
            Self::AllScratch => "AllScratch",
            Self::RandomEx => "RandomEx",
            Self::SRandomEx => "SRandomEx",
            Self::FRandom => "FRandom",
            Self::MFRandom => "MFRandom",
        }
    }

    pub fn from_persistent_str(value: &str) -> Self {
        match value {
            "Mirror" => Self::Mirror,
            "Random" => Self::Random,
            "RRandom" => Self::RRandom,
            "SRandom" => Self::SRandom,
            "Spiral" => Self::Spiral,
            "HRandom" => Self::HRandom,
            "AllScratch" => Self::AllScratch,
            "RandomEx" => Self::RandomEx,
            "SRandomEx" => Self::SRandomEx,
            "FRandom" => Self::FRandom,
            "MFRandom" => Self::MFRandom,
            _ => Self::Normal,
        }
    }

    pub fn uses_seed(self) -> bool {
        !matches!(self, Self::Normal | Self::Mirror)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TargetOption {
    #[default]
    None,
    RankA,
    RankAaMinus,
    RankAa,
    RankAaaMinus,
    RankAaa,
    RankMaxMinus,
    Max,
    RankNext,
    IrTop,
    IrNext,
    RivalTop,
    RivalNext,
    RivalIndex(u8),
}

impl TargetOption {
    pub fn cycle(self) -> Self {
        match self {
            Self::None => Self::RankA,
            Self::RankA => Self::RankAaMinus,
            Self::RankAaMinus => Self::RankAa,
            Self::RankAa => Self::RankAaaMinus,
            Self::RankAaaMinus => Self::RankAaa,
            Self::RankAaa => Self::RankMaxMinus,
            Self::RankMaxMinus => Self::Max,
            Self::Max => Self::RankNext,
            Self::RankNext => Self::IrTop,
            Self::IrTop => Self::IrNext,
            Self::IrNext => Self::RivalTop,
            Self::RivalTop => Self::RivalNext,
            Self::RivalNext => Self::None,
            Self::RivalIndex(_) => Self::None,
        }
    }

    pub fn cycle_prev(self) -> Self {
        match self {
            Self::None => Self::RivalNext,
            Self::RankA => Self::None,
            Self::RankAaMinus => Self::RankA,
            Self::RankAa => Self::RankAaMinus,
            Self::RankAaaMinus => Self::RankAa,
            Self::RankAaa => Self::RankAaaMinus,
            Self::RankMaxMinus => Self::RankAaa,
            Self::Max => Self::RankMaxMinus,
            Self::RankNext => Self::Max,
            Self::IrTop => Self::RankNext,
            Self::IrNext => Self::IrTop,
            Self::RivalTop => Self::IrNext,
            Self::RivalNext => Self::RivalTop,
            Self::RivalIndex(_) => Self::RivalNext,
        }
    }

    pub fn as_string(self) -> String {
        match self {
            Self::None => "NONE".to_string(),
            Self::RankA => "RANK_A".to_string(),
            Self::RankAaMinus => "RANK_AA-".to_string(),
            Self::RankAa => "RANK_AA".to_string(),
            Self::RankAaaMinus => "RANK_AAA-".to_string(),
            Self::RankAaa => "RANK_AAA".to_string(),
            Self::RankMaxMinus => "RANK_MAX-".to_string(),
            Self::Max => "MAX".to_string(),
            Self::RankNext => "RANK_NEXT".to_string(),
            Self::IrTop => "IR_TOP".to_string(),
            Self::IrNext => "IR_NEXT".to_string(),
            Self::RivalTop => "RIVAL TOP".to_string(),
            Self::RivalNext => "RIVAL NEXT".to_string(),
            Self::RivalIndex(index) => format!("RIVAL_{index}"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::RankA => "RANK_A",
            Self::RankAaMinus => "RANK_AA-",
            Self::RankAa => "RANK_AA",
            Self::RankAaaMinus => "RANK_AAA-",
            Self::RankAaa => "RANK_AAA",
            Self::RankMaxMinus => "RANK_MAX-",
            Self::Max => "MAX",
            Self::RankNext => "RANK_NEXT",
            Self::IrTop => "IR_TOP",
            Self::IrNext => "IR_NEXT",
            Self::RivalTop => "RIVAL TOP",
            Self::RivalNext => "RIVAL NEXT",
            Self::RivalIndex(_) => "RIVAL",
        }
    }

    fn fixed_rank_eighteenths(self) -> Option<u32> {
        match self {
            Self::None => None,
            Self::RankA => Some(12),
            Self::RankAaMinus => Some(13),
            Self::RankAa => Some(14),
            Self::RankAaaMinus => Some(15),
            Self::RankAaa => Some(16),
            Self::RankMaxMinus => Some(17),
            Self::Max => Some(18),
            Self::RankNext
            | Self::IrTop
            | Self::IrNext
            | Self::RivalTop
            | Self::RivalNext
            | Self::RivalIndex(_) => None,
        }
    }

    pub fn target_ex_score(self, total_notes: u32) -> Option<u32> {
        let max = total_notes.saturating_mul(2);
        self.fixed_rank_eighteenths()
            .map(|rank| if rank == 18 { max } else { rank_threshold(max, rank) })
    }

    pub const fn uses_ir_ranking(self) -> bool {
        matches!(
            self,
            Self::IrTop | Self::IrNext | Self::RivalTop | Self::RivalNext | Self::RivalIndex(_)
        )
    }

    pub fn rank_next_ex_score(total_notes: u32, current_ex_score: u32) -> u32 {
        let max = total_notes.saturating_mul(2);
        for eighteenths in 12..=17 {
            let target = rank_threshold(max, eighteenths);
            if current_ex_score < target {
                return target;
            }
        }
        max
    }

    pub fn target_ex_score_with_best(
        self,
        total_notes: u32,
        local_best_ex_score: Option<u32>,
    ) -> Option<u32> {
        match self {
            Self::RankNext => {
                Some(Self::rank_next_ex_score(total_notes, local_best_ex_score.unwrap_or(0)))
            }
            Self::IrTop | Self::IrNext | Self::RivalTop | Self::RivalNext | Self::RivalIndex(_) => {
                None
            }
            _ => self.target_ex_score(total_notes),
        }
    }

    pub(crate) fn resolve_local_target(
        self,
        total_notes: u32,
        local_best_ex_score: Option<u32>,
    ) -> Option<ResolvedTarget> {
        self.target_ex_score_with_best(total_notes, local_best_ex_score)
            .map(|score| ResolvedTarget::from_setting(self, score))
    }
}

fn rank_threshold(max_ex_score: u32, eighteenths: u32) -> u32 {
    max_ex_score.saturating_mul(eighteenths).div_ceil(18)
}

/// 1曲のプレイセッション全体を決めるモード。
///
/// `AUTOPLAY` のような入力補助だけでなく、2P側の表示主体やスコア保存可否まで
/// 含むため、従来の `AssistOption` とは分けて扱う。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum SessionMode {
    #[default]
    #[serde(alias = "GhostBattle")]
    Normal,
    Practice,
    Autoplay,
    AutoplayBattle,
    GBattle,
    LocalBattle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum DoubleOption {
    #[default]
    Off,
    Flip,
    Battle,
    BattleAutoScratch,
}

impl DoubleOption {
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::Flip,
            Self::Flip => Self::Battle,
            Self::Battle => Self::BattleAutoScratch,
            Self::BattleAutoScratch => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Flip => "FLIP",
            Self::Battle => "BATTLE",
            Self::BattleAutoScratch => "BATTLE AS",
        }
    }

    /// DB/replay metadata that records the option actually applied to the
    /// chart.  This intentionally differs from [`Self::score_bucket`]: FLIP
    /// shares the Off score bucket but must remain distinguishable in history.
    pub const fn to_persistent_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Flip => "Flip",
            Self::Battle => "Battle",
            Self::BattleAutoScratch => "BattleAutoScratch",
        }
    }

    pub fn from_persistent_str(value: &str) -> Self {
        match value {
            "Flip" => Self::Flip,
            "Battle" => Self::Battle,
            "BattleAutoScratch" | "BattleAssist" => Self::BattleAutoScratch,
            _ => Self::Off,
        }
    }

    pub const fn ir_value(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Flip => "flip",
            Self::Battle => "battle",
            Self::BattleAutoScratch => "battle_auto_scratch",
        }
    }

    /// BATTLE / BATTLE AS を AUTO SCRATCH の有無に合わせる。それ以外は変えない。
    pub const fn with_auto_scratch(self, auto_scratch: bool) -> Self {
        match self {
            Self::Battle | Self::BattleAutoScratch if auto_scratch => Self::BattleAutoScratch,
            Self::Battle | Self::BattleAutoScratch => Self::Battle,
            other => other,
        }
    }

    pub const fn is_battle(self) -> bool {
        matches!(self, Self::Battle | Self::BattleAutoScratch)
    }

    pub fn normalize_for_key_mode(self, key_mode: KeyMode) -> Self {
        match self {
            Self::Off => Self::Off,
            Self::Flip if matches!(key_mode, KeyMode::K10 | KeyMode::K14) => Self::Flip,
            Self::Flip => Self::Off,
            Self::Battle | Self::BattleAutoScratch
                if matches!(key_mode, KeyMode::K5 | KeyMode::K7) =>
            {
                self
            }
            Self::Battle | Self::BattleAutoScratch => Self::Off,
        }
    }

    /// Key mode that BATTLE plays a 5K/7K chart in. Other modes are not doubled.
    pub const fn battle_key_mode(source: KeyMode) -> KeyMode {
        match source {
            KeyMode::K5 => KeyMode::K10,
            KeyMode::K7 => KeyMode::K14,
            _ => source,
        }
    }

    /// Source chart mode of a BATTLE-doubled 10K/14K chart.
    pub const fn battle_source_key_mode(doubled: KeyMode) -> Option<KeyMode> {
        match doubled {
            KeyMode::K10 => Some(KeyMode::K5),
            KeyMode::K14 => Some(KeyMode::K7),
            _ => None,
        }
    }

    pub fn score_bucket(self) -> DoubleOptionScoreBucket {
        match self {
            Self::Off | Self::Flip => DoubleOptionScoreBucket::Off,
            Self::Battle => DoubleOptionScoreBucket::Battle,
            Self::BattleAutoScratch => DoubleOptionScoreBucket::BattleAutoScratch,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DoubleOptionScoreBucket {
    #[default]
    Off,
    Battle,
    BattleAutoScratch,
}

impl DoubleOptionScoreBucket {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Battle => "Battle",
            Self::BattleAutoScratch => "BattleAutoScratch",
        }
    }

    pub const fn as_double_option(self) -> DoubleOption {
        match self {
            Self::Off => DoubleOption::Off,
            Self::Battle => DoubleOption::Battle,
            Self::BattleAutoScratch => DoubleOption::BattleAutoScratch,
        }
    }

    pub fn from_str_or_off(value: &str) -> Self {
        match value {
            "Battle" => Self::Battle,
            "BattleAutoScratch" | "BattleAssist" => Self::BattleAutoScratch,
            _ => Self::Off,
        }
    }

    pub fn ir_query_value(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Battle => Some("battle"),
            Self::BattleAutoScratch => Some("battle_auto_scratch"),
        }
    }

    pub fn ir_value(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Battle => "battle",
            Self::BattleAutoScratch => "battle_auto_scratch",
        }
    }

    pub fn from_ir_query_or_off(value: Option<&str>) -> Self {
        match value {
            Some("battle") => Self::Battle,
            Some("battle_auto_scratch") | Some("battle_assist") => Self::BattleAutoScratch,
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HsFixOption {
    #[default]
    Off,
    StartBpm,
    MinBpm,
    MaxBpm,
    MainBpm,
}

impl From<crate::config::profile_config::HsFixConfig> for HsFixOption {
    fn from(hs_fix: crate::config::profile_config::HsFixConfig) -> Self {
        use crate::config::profile_config::HsFixConfig;
        match hs_fix {
            HsFixConfig::Off => Self::Off,
            HsFixConfig::StartBpm => Self::StartBpm,
            HsFixConfig::MinBpm => Self::MinBpm,
            HsFixConfig::MaxBpm => Self::MaxBpm,
            HsFixConfig::MainBpm => Self::MainBpm,
        }
    }
}

impl HsFixOption {
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::StartBpm,
            Self::StartBpm => Self::MaxBpm,
            Self::MaxBpm => Self::MainBpm,
            Self::MainBpm => Self::MinBpm,
            Self::MinBpm => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::StartBpm => "START BPM",
            Self::MinBpm => "MIN BPM",
            Self::MaxBpm => "MAX BPM",
            Self::MainBpm => "MAIN BPM",
        }
    }
}

#[cfg(test)]
mod rival_target_tests {
    use super::*;

    #[test]
    fn rank_next_target_uses_source_total_and_actual_best() {
        assert_eq!(
            TargetOption::RankNext.target_ex_score_with_best(1000, Some(1500)),
            Some(TargetOption::rank_next_ex_score(1000, 1500))
        );
        assert_eq!(TargetOption::RivalTop.target_ex_score_with_best(1000, Some(1500)), None);
        assert_eq!(TargetOption::Max.target_ex_score_with_best(1000, Some(1)), Some(2000));
    }

    #[test]
    fn rival_targets_cycle_after_ir_targets() {
        assert_eq!(TargetOption::IrNext.cycle(), TargetOption::RivalTop);
        assert_eq!(TargetOption::RivalTop.cycle(), TargetOption::RivalNext);
        assert_eq!(TargetOption::RivalNext.cycle(), TargetOption::None);
        assert_eq!(TargetOption::None.cycle_prev(), TargetOption::RivalNext);
        assert_eq!(TargetOption::RivalIndex(1).cycle(), TargetOption::None);
        assert_eq!(TargetOption::RivalIndex(2).as_string(), "RIVAL_2");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_targets_resolve_from_total_notes() {
        assert_eq!(TargetOption::None.target_ex_score(900), None);
        assert_eq!(TargetOption::Max.target_ex_score(900), Some(1800));
        assert_eq!(TargetOption::RankA.target_ex_score(900), Some(1200));
        assert_eq!(TargetOption::RankAaMinus.target_ex_score(900), Some(1300));
        assert_eq!(TargetOption::RankAa.target_ex_score(900), Some(1400));
        assert_eq!(TargetOption::RankAaaMinus.target_ex_score(900), Some(1500));
        assert_eq!(TargetOption::RankAaa.target_ex_score(900), Some(1600));
        assert_eq!(TargetOption::RankMaxMinus.target_ex_score(900), Some(1700));
    }

    #[test]
    fn fixed_targets_round_up_to_rank_threshold() {
        assert_eq!(TargetOption::RankA.target_ex_score(1), Some(2));
        assert_eq!(TargetOption::RankAa.target_ex_score(1), Some(2));
        assert_eq!(TargetOption::RankAaa.target_ex_score(1), Some(2));
    }

    #[test]
    fn rank_next_uses_same_thresholds_as_fixed_rank_targets() {
        assert_eq!(TargetOption::rank_next_ex_score(900, 1199), 1200);
        assert_eq!(TargetOption::rank_next_ex_score(900, 1200), 1300);
        assert_eq!(TargetOption::rank_next_ex_score(900, 1700), 1800);
    }

    #[test]
    fn double_option_normalizes_for_supported_key_modes() {
        assert_eq!(DoubleOption::Flip.normalize_for_key_mode(KeyMode::K7), DoubleOption::Off);
        assert_eq!(DoubleOption::Flip.normalize_for_key_mode(KeyMode::K14), DoubleOption::Flip);
        assert_eq!(DoubleOption::Battle.normalize_for_key_mode(KeyMode::K7), DoubleOption::Battle);
        assert_eq!(
            DoubleOption::BattleAutoScratch.normalize_for_key_mode(KeyMode::K5),
            DoubleOption::BattleAutoScratch
        );
        assert_eq!(DoubleOption::Battle.normalize_for_key_mode(KeyMode::K14), DoubleOption::Off);
    }

    #[test]
    fn double_option_score_bucket_groups_off_and_flip() {
        assert_eq!(DoubleOption::Off.score_bucket(), DoubleOptionScoreBucket::Off);
        assert_eq!(DoubleOption::Flip.score_bucket(), DoubleOptionScoreBucket::Off);
        assert_eq!(DoubleOption::Battle.score_bucket(), DoubleOptionScoreBucket::Battle);
        assert_eq!(
            DoubleOption::BattleAutoScratch.score_bucket(),
            DoubleOptionScoreBucket::BattleAutoScratch
        );
    }

    #[test]
    fn double_option_persistent_value_keeps_flip_distinct_from_off() {
        assert_eq!(DoubleOption::Flip.to_persistent_str(), "Flip");
        assert_eq!(DoubleOption::from_persistent_str("Flip"), DoubleOption::Flip);
        assert_eq!(DoubleOption::from_persistent_str("Off"), DoubleOption::Off);
        assert_eq!(DoubleOption::Flip.score_bucket(), DoubleOption::Off.score_bucket());
        assert_eq!(DoubleOption::Flip.ir_value(), "flip");
    }

    #[test]
    fn hs_fix_cycles_in_beatoraja_order() {
        assert_eq!(HsFixOption::Off.cycle(), HsFixOption::StartBpm);
        assert_eq!(HsFixOption::StartBpm.cycle(), HsFixOption::MaxBpm);
        assert_eq!(HsFixOption::MaxBpm.cycle(), HsFixOption::MainBpm);
        assert_eq!(HsFixOption::MainBpm.cycle(), HsFixOption::MinBpm);
        assert_eq!(HsFixOption::MinBpm.cycle(), HsFixOption::Off);
    }

    #[test]
    fn session_mode_cycles_in_select_order() {
        assert_eq!(SessionMode::Normal.cycle(), SessionMode::Practice);
        assert_eq!(SessionMode::Practice.cycle(), SessionMode::Autoplay);
        assert_eq!(SessionMode::Autoplay.cycle(), SessionMode::AutoplayBattle);
        assert_eq!(SessionMode::AutoplayBattle.cycle(), SessionMode::GBattle);
        assert_eq!(SessionMode::GBattle.cycle(), SessionMode::LocalBattle);
        assert_eq!(SessionMode::LocalBattle.cycle(), SessionMode::Normal);
        assert!(!SessionMode::LocalBattle.score_save_enabled());
        assert!(!SessionMode::LocalBattle.primary_autoplay());
        assert!(SessionMode::LocalBattle.uses_battle_skin());
        assert!(SessionMode::Practice.is_practice());
        assert!(!SessionMode::Practice.primary_autoplay());
        assert!(!SessionMode::Practice.score_save_enabled());
        assert!(SessionMode::AutoplayBattle.primary_autoplay());
        assert!(!SessionMode::AutoplayBattle.score_save_enabled());
        assert!(!SessionMode::GBattle.primary_autoplay());
        assert!(SessionMode::GBattle.is_battle());
        assert!(SessionMode::GBattle.score_save_enabled());
    }

    #[test]
    fn session_mode_cycles_backwards_in_select_order() {
        let modes = [
            SessionMode::Normal,
            SessionMode::Practice,
            SessionMode::Autoplay,
            SessionMode::AutoplayBattle,
            SessionMode::GBattle,
            SessionMode::LocalBattle,
        ];
        assert_eq!(SessionMode::VALUES, modes);
        for (index, mode) in modes.into_iter().enumerate() {
            assert_eq!(mode.cycle(), modes[(index + 1) % modes.len()]);
            assert_eq!(mode.cycle_prev(), modes[(index + modes.len() - 1) % modes.len()]);
            assert_eq!(mode.cycle().cycle_prev(), mode);
        }
    }

    #[test]
    fn legacy_ghost_battle_profile_value_migrates_to_normal() {
        #[derive(serde::Deserialize)]
        struct LegacyProfile {
            session_mode: SessionMode,
        }

        let profile: LegacyProfile = toml::from_str(r#"session_mode = "GhostBattle""#).unwrap();
        assert_eq!(profile.session_mode, SessionMode::Normal);
    }
}

impl SessionMode {
    pub const VALUES: [Self; 6] = [
        Self::Normal,
        Self::Practice,
        Self::Autoplay,
        Self::AutoplayBattle,
        Self::GBattle,
        Self::LocalBattle,
    ];

    pub fn cycle(self) -> Self {
        match self {
            Self::Normal => Self::Practice,
            Self::Practice => Self::Autoplay,
            Self::Autoplay => Self::AutoplayBattle,
            Self::AutoplayBattle => Self::GBattle,
            Self::GBattle => Self::LocalBattle,
            Self::LocalBattle => Self::Normal,
        }
    }

    pub fn cycle_prev(self) -> Self {
        match self {
            Self::Normal => Self::LocalBattle,
            Self::LocalBattle => Self::GBattle,
            Self::Practice => Self::Normal,
            Self::Autoplay => Self::Practice,
            Self::AutoplayBattle => Self::Autoplay,
            Self::GBattle => Self::AutoplayBattle,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Practice => "PRACTICE",
            Self::Autoplay => "AUTOPLAY",
            Self::AutoplayBattle => "AUTOPLAY BATTLE",
            Self::GBattle => "G-BATTLE",
            Self::LocalBattle => "LOCAL BATTLE",
        }
    }

    pub const fn is_practice(self) -> bool {
        matches!(self, Self::Practice)
    }

    pub const fn primary_autoplay(self) -> bool {
        matches!(self, Self::Autoplay | Self::AutoplayBattle)
    }

    pub const fn uses_battle_skin(self) -> bool {
        matches!(self, Self::AutoplayBattle | Self::GBattle | Self::LocalBattle)
    }

    pub const fn is_battle(self) -> bool {
        self.uses_battle_skin()
    }

    pub const fn score_save_enabled(self) -> bool {
        matches!(self, Self::Normal | Self::GBattle)
    }
}
