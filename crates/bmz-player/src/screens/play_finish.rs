use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use bmz_chart::model::PlayableChart;
use bmz_core::clear::{ClearType, GaugeType};
use bmz_core::ids::NoteId;
use bmz_core::input::InputDeviceKind;
#[cfg(test)]
use bmz_core::lane::KeyMode;
use bmz_core::lane::LANE_COUNT;
use bmz_core::replay::ReplayEvent;
use bmz_core::time::TimeUs;
use bmz_gameplay::gauge::{GaugeCarryValue, GaugeState};
use bmz_gameplay::judge::model::JudgeAlgorithm;
#[cfg(test)]
use bmz_gameplay::judge::model::JudgeWindows;
use bmz_gameplay::result::PlayResult;
use bmz_gameplay::rule::RuleMode;
use bmz_gameplay::session::{
    AssistLevel, AssistRuntime, GameSession, PlayState, ResultJudgementDetail,
};

use crate::config::profile_config::{IrConfig, ReplayConfig};
use crate::ir::payload::{IrSubmissionContext, build_score_submission};
use crate::ln_policy::ChartLnProfile;
use crate::paths::ProfilePaths;
use crate::screens::play_session::AppliedArrange;
use crate::screens::result_model::{ResultGraphCollector, ResultLaneDetails, ResultSummary};
use crate::storage::network_db::{IrJobKind, NetworkDatabase, NewIrScoreJob};
use crate::storage::play_result::{
    StorePlayResultMode, StorePlayResultRequest, StoredPlayResult, course_stage_clear_type,
    store_play_result,
};
use crate::storage::replay::RecordedGaugeAutoShift;
use crate::storage::score_db::{ScoreDatabase, ScoreKey};

#[derive(Debug, Clone)]
pub struct ComparisonResult {
    pub rule: bmz_gameplay::rule::RuleMode,
    pub summary: ResultSummary,
    pub lanes: ResultLaneDetails,
    pub interrupted: bool,
}

#[derive(Debug, Clone)]
pub struct FinishedPlaySession {
    /// The actual file or archive entry loaded for this play, before later rescans.
    pub(crate) chart_path: Option<std::path::PathBuf>,
    pub comparisons: Vec<ComparisonResult>,
    pub display_index: usize,
    /// Initial DEFAULT count, for replacing this stage's course-wide estimate.
    pub conditional_reference_total: Option<u32>,
    pub kaleid: bmz_chart::kaleid::KaleidProvenance,
    pub result: PlayResult,
    pub stored: StoredPlayResult,
    pub summary: ResultSummary,
    pub lane_details: Option<Arc<ResultLaneDetails>>,
    pub gauge_carry: Vec<GaugeCarryValue>,
    /// LR2 courses only: the gauge in play ended below HP 2, which auto shift
    /// plays on past. See [`Self::ends_course`].
    pub lr2_course_hp_dead: bool,
    pub course_combo: u32,
    pub course_max_combo: u32,
    pub replay_playback: bool,
    /// The gauge closed the play. A course ends there, whatever the lamp says: under LR2 a closed
    /// full combo is FULL COMBO.
    pub closed: bool,
    pub arrange: crate::select_options::ArrangeOption,
    pub applied_arrange: AppliedArrange,
    /// IR ランキング照会に使うスコア分離キー。
    pub ln_policy: crate::ln_policy::LnScorePolicy,
    pub double_option: crate::select_options::DoubleOptionScoreBucket,
    pub rule_mode: bmz_gameplay::rule::RuleMode,
    pub assist: AssistRuntime,
    /// score_best、履歴、またはclear-only集計のいずれかを永続化した。
    pub score_data_changed: bool,
    pub(crate) saved_best_score: Option<Arc<crate::storage::score_db::BestScoreSummary>>,
}

impl FinishedPlaySession {
    /// No further course stage is played. A stage whose gauge closed the play or
    /// that is Failed ends the course; so does an LR2 course gauge below 2, even on a full combo, as
    /// OpenLR2 checks the raw HP of the gauge in play before the next stage.
    pub fn ends_course(&self) -> bool {
        self.closed || self.result.clear_type == ClearType::Failed || self.lr2_course_hp_dead
    }

    pub(crate) fn ranking_total_notes(&self) -> Option<u32> {
        crate::ir::ranking::play_total_notes(
            &self.assist,
            self.applied_arrange.key_mode_conversion,
            self.result.total_notes,
        )
    }

    pub(crate) fn summaries_mut(&mut self) -> impl Iterator<Item = &mut ResultSummary> {
        std::iter::once(&mut self.summary)
            .chain(self.comparisons.iter_mut().map(|c| &mut c.summary))
    }

    fn set_result_target(
        &mut self,
        target: crate::select_options::TargetOption,
        effective: Option<&crate::select_options::ResolvedTarget>,
    ) {
        for summary in self.summaries_mut() {
            summary.target = target;
            summary.apply_effective_target(effective);
        }
    }

    /// Index zero is the saved primary attempt. A skin argument selects direction only.
    pub(crate) fn cycle_displayed_rule(&mut self, direction: i32) -> bool {
        if self.comparisons.is_empty() {
            return false;
        }
        let count = self.comparisons.len() + 1;
        let step = if direction < 0 { count - 1 } else { 1 };
        self.display_index = (self.display_index + step) % count;
        true
    }

    pub fn comparison(&self) -> Option<&ComparisonResult> {
        self.display_index.checked_sub(1).and_then(|i| self.comparisons.get(i))
    }
    pub fn displayed_summary(&self) -> &ResultSummary {
        self.comparison().map_or(&self.summary, |c| &c.summary)
    }
    pub fn displayed_skin_attempt(&self) -> bmz_render::snapshot::SkinAttemptState {
        let mut attempt = self.summary.skin_attempt;
        if let Some(comparison) = self.comparison() {
            attempt.best_score_options = comparison.summary.skin_attempt.best_score_options;
            attempt.display_rule_index =
                Some(crate::skin_extension::rule_mode_index(comparison.rule));
        }
        attempt
    }
    pub fn displayed_lanes(&self) -> Option<&ResultLaneDetails> {
        self.comparison().map(|c| &c.lanes).or(self.lane_details.as_deref())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishResultMode {
    Normal,
    CourseStage,
}

/// Result persistence accepts either a local test/prepared session or the
/// immutable result captured by the dedicated gameplay owner.
pub trait FinishSessionSource {
    fn capture_graph(&self, collector: &ResultGraphCollector) -> ResultGraphCollector {
        collector.clone()
    }
    fn capture_result(
        &self,
        profile: ChartLnProfile,
        arrange: &AppliedArrange,
    ) -> Result<FinishSessionSnapshot>;
    fn ensure_result_ready(&self, settled_at: Option<TimeUs>) -> Result<()>;
    fn result_graph(
        &self,
        collector: &ResultGraphCollector,
    ) -> bmz_render::snapshot::ResultGraphSnapshot;
}

impl FinishSessionSource for GameSession {
    /// The worker path records the end point in the gameplay owner. A directly
    /// owned session records the same end point from the state it captures.
    fn capture_graph(&self, collector: &ResultGraphCollector) -> ResultGraphCollector {
        collector.captured_for_session(self)
    }
    fn capture_result(
        &self,
        profile: ChartLnProfile,
        arrange: &AppliedArrange,
    ) -> Result<FinishSessionSnapshot> {
        Ok(FinishSessionSnapshot::from_session(self, profile, arrange))
    }
    fn ensure_result_ready(&self, settled_at: Option<TimeUs>) -> Result<()> {
        ensure_storable_session(
            self,
            settled_at.map_or(FinishSessionReadiness::Terminal, FinishSessionReadiness::SettledAt),
        )
    }
    fn result_graph(
        &self,
        collector: &ResultGraphCollector,
    ) -> bmz_render::snapshot::ResultGraphSnapshot {
        collector.snapshot_for_session(self)
    }
}

impl FinishSessionSource for crate::gameplay_runtime::GameplayClient {
    fn capture_graph(&self, collector: &ResultGraphCollector) -> ResultGraphCollector {
        if let Some(result) = &self.result {
            return result.graph.clone();
        }
        self.prepared_session()
            .map_or_else(|| collector.clone(), |session| collector.captured_for_session(session))
    }
    fn capture_result(
        &self,
        profile: ChartLnProfile,
        arrange: &AppliedArrange,
    ) -> Result<FinishSessionSnapshot> {
        if let Some(result) = &self.result {
            return Ok(result.snapshot.clone());
        }
        self.prepared_session()
            .ok_or_else(|| anyhow::anyhow!("gameplay result is pending"))?
            .capture_result(profile, arrange)
    }
    fn ensure_result_ready(&self, settled_at: Option<TimeUs>) -> Result<()> {
        if self.result.is_some() {
            return Ok(());
        }
        self.prepared_session()
            .ok_or_else(|| anyhow::anyhow!("gameplay result is pending"))?
            .ensure_result_ready(settled_at)
    }
    fn result_graph(
        &self,
        collector: &ResultGraphCollector,
    ) -> bmz_render::snapshot::ResultGraphSnapshot {
        if let Some(result) = &self.result {
            return result.graph.snapshot_for_result_parts(
                &result.snapshot.chart,
                &result.snapshot.result_judgements,
                result.snapshot.failed_gauge.as_ref(),
            );
        }
        self.prepared_session()
            .map_or_else(|| collector.snapshot(), |session| collector.snapshot_for_session(session))
    }
}

impl FinishResultMode {
    fn store_mode(self) -> StorePlayResultMode {
        match self {
            Self::Normal => StorePlayResultMode::Normal,
            Self::CourseStage => StorePlayResultMode::CourseStage,
        }
    }

    fn summary_clear_type(self, clear_type: ClearType) -> ClearType {
        match self {
            Self::Normal => clear_type,
            Self::CourseStage => course_stage_clear_type(clear_type),
        }
    }

    fn enqueue_score_ir(self) -> bool {
        match self {
            Self::Normal | Self::CourseStage => true,
        }
    }
}

pub fn play_result_from_session(session: &GameSession) -> PlayResult {
    let mut result = PlayResult::from_states_with_total_notes(
        &session.chart,
        &session.score,
        &session.gauge,
        session.scored_total_notes,
        if (session.opponent.local.is_some() || session.opponent.local_secondary)
            && session.gauge.current_closes_play_on_zero()
        {
            PlayState::Failed
        } else {
            session.state
        },
        session.autoplay.as_ref().is_some_and(|autoplay| autoplay.is_full()),
        session.rule_mode,
    );
    if !matches!(result.clear_type, ClearType::NoPlay | ClearType::Failed) {
        result.clear_type = match session.result_assist().level {
            AssistLevel::None => result.clear_type,
            AssistLevel::LightAssist => ClearType::LightAssistEasy,
            AssistLevel::Assist => ClearType::AssistEasy,
        };
    }
    result
}

pub fn store_session_result(
    score_db: &mut ScoreDatabase,
    network_db: &mut NetworkDatabase,
    profile_paths: &ProfilePaths,
    replay_config: &ReplayConfig,
    ir_config: &IrConfig,
    session: &GameSession,
    played_at: i64,
    applied_arrange: &AppliedArrange,
    score_key: ScoreKey,
    practice_mode: bool,
) -> Result<StoredPlayResult> {
    Ok(finish_session_result(
        score_db,
        network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths,
            replay_config,
            ir_config,
            session,
            played_at,
            applied_arrange,
            source_ln_profile: ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            target_ex_score: None,
            score_key,
            practice_mode,
            finish_mode: FinishResultMode::Normal,
        },
    )?
    .stored)
}

pub struct FinishSessionResultRequest<'a> {
    pub(crate) ir_privacy: Option<&'a crate::ir::folder_privacy::PlayIrPrivacy>,
    pub profile_paths: &'a ProfilePaths,
    pub replay_config: &'a ReplayConfig,
    pub ir_config: &'a IrConfig,
    pub session: &'a dyn FinishSessionSource,
    pub played_at: i64,
    pub applied_arrange: &'a AppliedArrange,
    pub source_ln_profile: ChartLnProfile,
    pub chart_length_ms: Option<u64>,
    pub play_duration_ms: Option<u64>,
    pub target_ex_score: Option<u32>,
    pub score_key: ScoreKey,
    pub practice_mode: bool,
    pub finish_mode: FinishResultMode,
}

#[derive(Debug, Clone)]
pub struct FinishSessionSnapshot {
    comparisons: Vec<ComparisonResult>,
    chart: Arc<PlayableChart>,
    playtime_seconds: u32,
    skin_attempt: bmz_render::snapshot::SkinAttemptState,
    result: PlayResult,
    auto_scratch_lanes: [bool; LANE_COUNT],
    replay_events: Vec<ReplayEvent>,
    late_batch_starts: Vec<usize>,
    input_grace: Vec<bmz_core::replay::ReplayScorePosition>,
    post_settlement_events: Vec<ReplayEvent>,
    ready_holds: Vec<bmz_core::replay::ReplayReadyHold>,
    judge_algorithm: JudgeAlgorithm,
    judge_window_rates: Option<bmz_gameplay::judge::window::JudgeWindowRates>,
    configured_judge_window_rates: Option<bmz_gameplay::judge::window::JudgeWindowRates>,
    branch_decisions: Option<Vec<bmz_core::replay::BranchDecision>>,
    reference_total: Option<u32>,
    kaleid: bmz_chart::kaleid::KaleidPlayEvidence,
    pub(crate) replay_playback: bool,
    /// CONSTANT was on while the play was scored, even if it was turned off again. In a replay
    /// playback this is the viewer's setting, not the recorded play's.
    constant_used: bool,
    replay_lane_mask: bool,
    rule_mode: bmz_gameplay::rule::RuleMode,
    judge_percent: i32,
    note_judge_window: bmz_gameplay::judge::model::JudgeWindow,
    gauge_carry: Vec<GaugeCarryValue>,
    /// Gauge selected for the play; `result.gauge_type` may differ after auto-shift.
    start_gauge: GaugeType,
    gauge_auto_shift: RecordedGaugeAutoShift,
    lr2_course_gauge: Option<bmz_gameplay::gauge::LegacyCourseType>,
    lr2_course_hp_dead: bool,
    assist_easy_equal_damage: bool,
    course_combo: u32,
    course_max_combo: u32,
    result_judgements: HashMap<NoteId, ResultJudgementDetail>,
    failed_gauge: Option<GaugeState>,
    /// プレイヤーの操作で曲の途中に止めたか。IR の `complete_song` 判定に使う。
    manually_stopped: bool,
    assist: AssistRuntime,
    battle_opponent: Option<bmz_render::snapshot::OpponentRenderSnapshot>,
}

impl FinishSessionSnapshot {
    /// The settled values, for showing them elsewhere. Saving goes through the finish request.
    pub(crate) fn play_result(&self) -> &PlayResult {
        &self.result
    }

    /// Whether the player stopped the play before every note was handled.
    pub(crate) fn manually_stopped(&self) -> bool {
        self.manually_stopped
    }

    fn key_modes(&self) -> bmz_core::key_mode::PlayKeyModes {
        self.chart.metadata.key_modes
    }

    pub(crate) fn helper_result(&self) -> &PlayResult {
        &self.result
    }

    pub(crate) fn score_update_enabled(&self) -> bool {
        self.assist.score_update_enabled()
    }

    pub(crate) fn rule_mode(&self) -> RuleMode {
        self.rule_mode
    }

    pub(crate) fn from_session(
        session: &GameSession,
        source_ln_profile: ChartLnProfile,
        applied_arrange: &AppliedArrange,
    ) -> Self {
        Self::from_session_with_graphs(session, source_ln_profile, applied_arrange, &[], None)
    }

    pub(crate) fn from_session_with_graphs(
        session: &GameSession,
        source_ln_profile: ChartLnProfile,
        applied_arrange: &AppliedArrange,
        graphs: &[ResultGraphCollector],
        local_graph: Option<&ResultGraphCollector>,
    ) -> Self {
        let session_mode_index = usize::from(session.session_mode_index);
        let chart = Arc::clone(&session.chart);
        // End the presentation at the recorded audio time, even if scoring lagged behind it.
        let recorded_stop = session.finished_early || session.manually_stopped;
        let settled_time = session.result_settled_at();
        let ended_at = settled_time
            .filter(|_| recorded_stop)
            .unwrap_or_else(|| session.audio_clock.now().max(TimeUs(0)));
        let playtime_end = if recorded_stop || session.state == PlayState::Failed {
            settled_time.unwrap_or(ended_at).min(chart.end_time)
        } else {
            chart.end_time
        };
        let chart_us_per_second =
            1_000_000 * i64::from(session.audio_clock.playback_rate_percent()) / 100;
        let playtime_seconds = playtime_end.0.max(0) / chart_us_per_second;
        Self {
            comparisons: session
                .comparisons
                .iter()
                .enumerate()
                .map(|(i, comparison)| {
                    let other = &comparison.session;
                    let result = play_result_from_session(other);
                    let mut summary = ResultSummary::from_play_result(
                        &result,
                        &StoredPlayResult::default(),
                        &other.chart,
                        other.skin_judge_percent(),
                    );
                    summary.note_judge_window = Some(other.judge.core.window_set.note);
                    summary.total_gauge = bmz_gameplay::gauge::gauge_total_for_comparison(
                        &other.chart,
                        other.conditional.reference_total.unwrap_or(result.total_notes),
                        other.rule_mode,
                    ) as f32;
                    summary.arrange = applied_arrange.arrange.as_str().to_owned();
                    summary.arrange_2p = applied_arrange.arrange_2p.as_str().to_owned();
                    summary.lane_shuffle_pattern =
                        applied_arrange.pattern.clone().unwrap_or_default();
                    let fallback;
                    let graph = if let Some(graph) = graphs.get(i) {
                        graph
                    } else {
                        fallback = ResultGraphCollector::for_runtime(&other.chart);
                        &fallback
                    };
                    summary.graph = Arc::new(graph.snapshot_for_session(other));
                    ComparisonResult {
                        rule: other.rule_mode,
                        summary,
                        lanes: ResultLaneDetails::new(
                            &other.chart,
                            &result,
                            applied_arrange,
                            &other.auto_scratch_lanes,
                        ),
                        interrupted: comparison.interrupted,
                    }
                })
                .collect(),
            chart,
            playtime_seconds: playtime_seconds.min(i64::from(u32::MAX)) as u32,
            skin_attempt: bmz_render::snapshot::SkinAttemptState {
                ghost_display: 0,
                display_rule_index: None,
                best_score_options: None,
                chart_records: Default::default(),
                keys: applied_arrange.skin_keys(session.key_modes()),
                source_ln_profile_bits: Some(crate::skin_extension::source_ln_profile_bits(
                    source_ln_profile,
                )),
                session_mode_index: Some(session_mode_index),
                hsfix_index: usize::try_from(session.hsfix_index).ok(),
                gauge_auto_shift_index: Some(crate::skin_extension::gauge_auto_shift_index(
                    session.gauge.auto_shift_mode,
                )),
                bottom_shiftable_gauge_index: Some(
                    crate::skin_extension::bottom_shiftable_gauge_index(
                        session.gauge.bottom_shiftable_gauge,
                    ),
                ),
                judge_algorithm_index: Some(crate::skin_extension::judge_algorithm_index(
                    session.judge.core.algorithm,
                )),
                ln_mode_index: Some(crate::skin_extension::long_note_mode_index(
                    session.chart.metadata.long_note_mode,
                )),
                has_bga: Some(session.chart.metadata.has_bga),
                has_random_sequence: Some(session.chart.metadata.has_bms_random),
            },
            constant_used: session.constant_used,
            result: play_result_from_session(session),
            auto_scratch_lanes: session.auto_scratch_lanes,
            replay_events: session.replay_recorder.events.clone(),
            late_batch_starts: session.replay_recorder.late_batch_starts.clone(),
            input_grace: session.replay_recorder.input_grace.clone(),
            post_settlement_events: session.replay_recorder.post_settlement_events.clone(),
            ready_holds: session.replay_recorder.ready_holds.clone(),
            judge_algorithm: session.judge.core.algorithm,
            judge_window_rates: Some(session.judge.core.window_rates),
            configured_judge_window_rates: session.replay_recorder.configured_judge_window_rates,
            branch_decisions: session
                .chart
                .metadata
                .conditional
                .as_ref()
                .map(|_| session.conditional.decisions.clone()),
            reference_total: session.conditional.reference_total,
            kaleid: bmz_chart::kaleid::KaleidPlayEvidence {
                provenance: session.chart.metadata.kaleid.clone(),
                reference_total: session
                    .conditional
                    .reference_total
                    .unwrap_or(session.scored_total_notes),
                actual_total: session.scored_total_notes,
                preplay_lamp: session.conditional.best_lamp,
                branches: session.conditional.decisions.clone(),
                evaluations: session.conditional.evaluations.clone(),
                ended_at,
                scored_through: session.replay_stop_scored_through(),
                manually_stopped: session.manually_stopped,
                finished_early: session.finished_early,
                options: std::collections::BTreeMap::from([
                    ("judge_windows".into(), serde_json::json!(session.base_judge_windows)),
                    ("rule_mode".into(), serde_json::json!(session.rule_mode.as_str())),
                    (
                        "autoplay".into(),
                        serde_json::json!(
                            session.autoplay.as_ref().is_some_and(|auto| auto.is_full())
                        ),
                    ),
                    ("input_offset_us".into(), serde_json::json!(session.offsets.input_offset_us)),
                    ("assist_mask".into(), serde_json::json!(session.assist.effective_mask)),
                    ("session_mode".into(), serde_json::json!(session.session_mode_index)),
                ]),
            },
            replay_playback: session.replay_player.is_some() && session.replay_lane_mask.is_none(),
            replay_lane_mask: session.replay_lane_mask.is_some(),
            rule_mode: session.rule_mode,
            judge_percent: session.skin_judge_percent(),
            note_judge_window: session.judge.core.window_set.note,
            gauge_carry: session.gauge.carry_values(),
            start_gauge: session.gauge.original,
            gauge_auto_shift: RecordedGaugeAutoShift {
                mode: session.gauge.auto_shift_mode,
                bottom_shiftable_gauge: session.gauge.bottom_shiftable_gauge,
            },
            lr2_course_gauge: session.gauge.legacy_course,
            lr2_course_hp_dead: session.gauge.legacy_course.is_some()
                && session.gauge.current().legacy_hp.is_some_and(|hp| hp < 2.0),
            assist_easy_equal_damage: session.gauge.configured_assist_easy_equal_damage,
            course_combo: session.display_combo(),
            course_max_combo: session.display_max_combo(),
            result_judgements: session.result_judgements.clone(),
            failed_gauge: (session.state == PlayState::Failed).then(|| session.gauge.clone()),
            manually_stopped: session.manually_stopped,
            assist: session.result_assist(),
            battle_opponent: {
                let mut snapshot =
                    crate::screens::play_snapshot::final_opponent_render_snapshot(session);
                if let (Some(other), Some(opponent)) = (session.local_player(), snapshot.as_mut())
                    && let Some(local) = &mut opponent.local
                {
                    let result = play_result_from_session(other);
                    let gauge = other.gauge.result_gauge();
                    opponent.gauge = result.gauge_value;
                    opponent.gauge_type = result.gauge_type as i32;
                    opponent.gauge_max = gauge.definition.max;
                    opponent.gauge_border = gauge.definition.border;
                    local.gauge_type = opponent.gauge_type;
                    local.clear = Some(result.clear_type);
                    local.graph =
                        local_graph.map(|graph| Arc::new(graph.snapshot_for_session(other)));
                }
                snapshot
            },
        }
    }
}

struct FinishSessionSnapshotResultRequest<'a> {
    ir_privacy: Option<&'a crate::ir::folder_privacy::PlayIrPrivacy>,
    profile_paths: &'a ProfilePaths,
    replay_config: &'a ReplayConfig,
    ir_config: &'a IrConfig,
    snapshot: &'a FinishSessionSnapshot,
    played_at: i64,
    applied_arrange: &'a AppliedArrange,
    source_ln_profile: ChartLnProfile,
    chart_length_ms: Option<u64>,
    play_duration_ms: Option<u64>,
    target_ex_score: Option<u32>,
    score_key: ScoreKey,
    practice_mode: bool,
    finish_mode: FinishResultMode,
}

pub fn finish_session_result(
    score_db: &mut ScoreDatabase,
    network_db: &mut NetworkDatabase,
    request: FinishSessionResultRequest<'_>,
) -> Result<FinishedPlaySession> {
    finish_session_result_when(score_db, network_db, request, FinishSessionReadiness::Terminal)
}

fn finish_session_result_when(
    score_db: &mut ScoreDatabase,
    network_db: &mut NetworkDatabase,
    request: FinishSessionResultRequest<'_>,
    readiness: FinishSessionReadiness,
) -> Result<FinishedPlaySession> {
    let FinishSessionResultRequest {
        ir_privacy,
        profile_paths,
        replay_config,
        ir_config,
        session,
        played_at,
        applied_arrange,
        source_ln_profile,
        chart_length_ms,
        play_duration_ms,
        target_ex_score,
        score_key,
        practice_mode,
        finish_mode,
    } = request;
    let settled_at = match readiness {
        FinishSessionReadiness::Terminal => None,
        FinishSessionReadiness::SettledAt(at) => Some(at),
    };
    session.ensure_result_ready(settled_at)?;
    let snapshot = session.capture_result(source_ln_profile, applied_arrange)?;
    finish_session_snapshot_result(
        score_db,
        network_db,
        FinishSessionSnapshotResultRequest {
            ir_privacy,
            profile_paths,
            replay_config,
            ir_config,
            snapshot: &snapshot,
            played_at,
            applied_arrange,
            source_ln_profile,
            chart_length_ms,
            play_duration_ms,
            target_ex_score,
            score_key,
            practice_mode,
            finish_mode,
        },
    )
}

impl FinishSessionSnapshot {
    /// Shared result data, independent of database updates and IR submission.
    pub(crate) fn summary(
        &self,
        stored: &StoredPlayResult,
        applied_arrange: &AppliedArrange,
    ) -> ResultSummary {
        let snapshot = self;
        let result = &self.result;
        let mut summary =
            ResultSummary::from_play_result(result, stored, &self.chart, snapshot.judge_percent);
        summary.total_gauge = bmz_gameplay::gauge::gauge_total_for_play(
            &snapshot.chart.metadata,
            snapshot.reference_total.unwrap_or(result.total_notes),
            snapshot.rule_mode,
        ) as f32;
        summary.skin_attempt = snapshot.skin_attempt;
        summary.note_judge_window = Some(snapshot.note_judge_window);
        summary.arrange = applied_arrange.arrange.as_str().to_string();
        summary.arrange_2p = applied_arrange.arrange_2p.as_str().to_string();
        summary.lane_shuffle_pattern = applied_arrange.display_pattern().to_vec();
        summary.battle_opponent = snapshot.battle_opponent.clone();
        summary
    }

    pub(crate) fn lane_details(&self, applied_arrange: &AppliedArrange) -> ResultLaneDetails {
        ResultLaneDetails::new(&self.chart, &self.result, applied_arrange, &self.auto_scratch_lanes)
    }
}

fn finish_session_snapshot_result(
    score_db: &mut ScoreDatabase,
    network_db: &mut NetworkDatabase,
    request: FinishSessionSnapshotResultRequest<'_>,
) -> Result<FinishedPlaySession> {
    let FinishSessionSnapshotResultRequest {
        ir_privacy,
        profile_paths,
        replay_config,
        ir_config,
        snapshot,
        played_at,
        applied_arrange,
        source_ln_profile,
        chart_length_ms,
        play_duration_ms,
        target_ex_score,
        score_key,
        practice_mode,
        finish_mode,
    } = request;
    // Skin and same-layout retry can show a duplicate of the player's arrangement
    // on 2P. Only independent scoring sides belong in history, replays and IR.
    // The 2P option OpenLR2 drew for belongs to the placement of 1P: it is kept, as in a play
    // without an opponent.
    let mut recorded_arrange = applied_arrange.clone();
    if snapshot.key_modes().has_display_only_opponent() && !applied_arrange.draws_for_2p {
        recorded_arrange.arrange_2p = crate::select_options::ArrangeOption::Normal;
        recorded_arrange.seed_2p = None;
        recorded_arrange.s_random_scheme_2p = None;
    }
    // The history row, previous best and manual replay slots must all use
    // the rule that actually judged this attempt.
    let score_key = score_key.with_rule_mode(snapshot.rule_mode);
    let mut ir_privacy = ir_privacy.cloned().unwrap_or_default();
    let sha256 = crate::storage::common::hash_to_hex(&snapshot.result.chart_sha256);
    ir_privacy.disabled |=
        crate::ir::folder_privacy::check_play(&profile_paths.root_dir, &ir_privacy, &sha256)
            .is_err();
    let result = snapshot.result.clone();
    let summary_clear_type = finish_mode.summary_clear_type(result.clear_type);
    let replay_playback = snapshot.replay_playback;
    let attempt_persistence_disabled = applied_arrange.score_persistence_disabled()
        || crate::cli::latency_validation_enabled()
        || snapshot.battle_opponent.as_ref().is_some_and(|opponent| opponent.local.is_some());
    let previous_best = (!attempt_persistence_disabled)
        .then(|| score_db.best_scores_for_charts(&[score_key]).ok())
        .flatten()
        .and_then(|mut bests| bests.pop());
    // 比較結果は表示専用。将来、複数ルールの同時保存に対応しても、
    // LR2主→他ルール、他ルール主→LR2の比較成績は保存・IR送信の対象外とする。
    // 主ルールの譜面を共有するため、比較側の単独プレイと時刻や配置が異なり得る。
    // 主ルール自身の保存条件は比較ルールの有無に左右されない。
    let comparison_keys: Vec<_> =
        snapshot.comparisons.iter().map(|c| score_key.with_rule_mode(c.rule)).collect();
    let comparison_bests = if attempt_persistence_disabled || comparison_keys.is_empty() {
        HashMap::new()
    } else {
        score_db.best_score_map_for_charts(&comparison_keys).unwrap_or_else(|error| {
            tracing::warn!(%error, "failed to load comparison rule bests");
            HashMap::new()
        })
    };
    // オートプレイ / リプレイ再生 / プラクティス / ローカル対戦時はスコア・リプレイをDBに保存しない
    // （リザルト画面の表示のみ行う）。
    let full_autoplay = result.autoplay;
    let display_only = full_autoplay
        || replay_playback
        || practice_mode
        || attempt_persistence_disabled
        || lr2_play_is_unrecorded(snapshot, finish_mode);
    let score_data_changed = !display_only;
    let stored = if display_only {
        StoredPlayResult {
            score_history_id: 0,
            played_at,
            replay_path: String::new(),
            replay_sha256: None,
            replay_sizes: Default::default(),
            replay_save_failed: false,
            pending_replay: None,
            slot_paths: [None, None, None, None],
            device_type: InputDeviceKind::Keyboard,
        }
    } else {
        let arrange = recorded_arrange.arrange;
        let arrange_seed = recorded_arrange.seed;
        let random_seed = recorded_arrange.packed_beatoraja_seed(snapshot.key_modes().rule());
        let arrange_pattern = recorded_arrange.pattern.clone();
        store_play_result(
            score_db,
            profile_paths,
            replay_config,
            &result,
            StorePlayResultRequest {
                ir_privacy: ir_privacy.clone(),
                source_key_mode: recorded_arrange.source_key_mode,
                played_at,
                playtime_seconds: snapshot.playtime_seconds,
                ln_policy: score_key.ln_policy,
                double_option: score_key.double_option,
                applied_double_option: recorded_arrange.double_option,
                random_seed,
                gauge_option: String::new(),
                start_gauge: snapshot.start_gauge,
                gauge_auto_shift: snapshot.gauge_auto_shift,
                lr2_course_gauge: snapshot.lr2_course_gauge,
                assist_easy_equal_damage: snapshot.assist_easy_equal_damage,
                bmz_chart_modifiers: recorded_arrange.bmz_chart_modifiers,
                rule_mode: snapshot.rule_mode.as_str().to_string(),
                assist_mask: crate::assist::recorded_mask(snapshot.assist),
                replay_events: snapshot.replay_events.clone(),
                late_batch_starts: snapshot.late_batch_starts.clone(),
                input_grace: snapshot.input_grace.clone(),
                post_settlement_events: snapshot.post_settlement_events.clone(),
                ready_holds: snapshot.ready_holds.clone(),
                judge_algorithm: snapshot.judge_algorithm,
                judge_window_rates: snapshot.judge_window_rates,
                configured_judge_window_rates: snapshot.configured_judge_window_rates,
                branch_decisions: snapshot.branch_decisions.clone(),
                kaleid: Some(snapshot.kaleid.clone()),
                arrange,
                arrange_2p: recorded_arrange.arrange_2p,
                arrange_seed,
                arrange_seed_2p: recorded_arrange.seed_2p,
                lr2_seed: recorded_arrange.lr2_seed,
                bms_random_choices: recorded_arrange.bms_random_choices.clone(),
                bms_switch_choices: recorded_arrange.bms_switch_choices.clone(),
                seed_scheme: if recorded_arrange.legacy_seed {
                    crate::storage::replay::SEED_SCHEME_LEGACY_SHARED_V3.to_string()
                } else {
                    crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1.to_string()
                },
                s_random_scheme: recorded_arrange.s_random_scheme,
                s_random_scheme_2p: recorded_arrange.s_random_scheme_2p,
                h_random_threshold_ms: recorded_arrange.h_random_threshold_ms,
                freq_semitones: recorded_arrange.freq_semitones,
                freq_audio_mode: recorded_arrange.freq_audio_mode,
                arrange_pattern,
                update_score: snapshot.score_update_enabled(),
                mode: finish_mode.store_mode(),
            },
        )?
    };
    let mut summary = snapshot.summary(&stored, applied_arrange);
    summary.folder_ir_disabled = ir_privacy.disabled;
    summary.last_played_at =
        score_data_changed.then_some(stored.played_at).filter(|date| *date > 0);
    // Result refers to the same pre-save record as its MYBEST score display.
    summary.skin_attempt.best_score_options =
        previous_best.as_ref().and_then(|best| best.play_options);
    summary.clear_type = summary_clear_type;
    summary.target_ex_score = target_ex_score;
    summary.saved_replay_slots = stored.slot_paths.each_ref().map(Option::is_some);
    if let Some(best) = &previous_best {
        summary.previous_best_ex_score = Some(best.ex_score);
        summary.previous_best_clear_type = clear_type_from_name(&best.clear_type);
        summary.previous_best_max_combo = Some(best.max_combo);
        summary.previous_best_bp = Some(best.bp);
    }
    // 過去ベストスコア・ベストコンボを ResultSummary にフィルする。
    // 今回のスコアが直前に upsert_score_best されているので、`best_*` は
    // 「現在の最高記録」を返す。差分表示は `current - best` として 0 になり得る。
    let mut saved_best_score = None;
    if !attempt_persistence_disabled
        && let Ok(bests) = score_db.best_scores_for_charts(&[score_key])
        && let Some(best) = bests.into_iter().next()
    {
        summary.best_ex_score = Some(best.ex_score);
        summary.best_clear_type = clear_type_from_name(&best.clear_type);
        summary.best_max_combo = Some(best.max_combo);
        summary.best_bp = Some(best.bp);
        if score_data_changed {
            saved_best_score = Some(Arc::new(best));
        }
    }
    if !attempt_persistence_disabled && let Ok(slots) = score_db.replay_slots_for_chart(score_key) {
        summary.replay_slots = slots.each_ref().map(Option::is_some);
        for (index, saved) in summary.saved_replay_slots.iter().enumerate() {
            if *saved {
                summary.replay_slots[index] = true;
            }
        }
    }
    if !ir_privacy.disabled
        && finish_mode.enqueue_score_ir()
        && snapshot.score_update_enabled()
        && !attempt_persistence_disabled
    {
        enqueue_ir_jobs(
            network_db,
            ir_config,
            EnqueueIrJobsRequest {
                snapshot,
                stored: &stored,
                played_at,
                score_key,
                applied_arrange: &recorded_arrange,
                source_ln_profile,
                finish_mode,
                practice_mode,
                chart_length_ms,
                play_duration_ms,
                summary: &mut summary,
                previous_best: previous_best.as_ref(),
            },
        );
    }

    let lane_details = snapshot.lane_details(applied_arrange);
    let mut comparisons = snapshot.comparisons.clone();
    for (comparison, key) in comparisons.iter_mut().zip(comparison_keys) {
        let other = &mut comparison.summary;
        other.skin_attempt.display_rule_index =
            Some(crate::skin_extension::rule_mode_index(comparison.rule));
        other.target_ex_score = summary.target_ex_score;
        other.target_bp = summary.target_bp;
        other.target_max_combo = summary.target_max_combo;
        other.target_clear_type = summary.target_clear_type;
        other.replay_slots = summary.replay_slots;
        other.saved_replay_slots = summary.saved_replay_slots;
        if let Some(best) = comparison_bests.get(&key) {
            other.best_clear_type = clear_type_from_name(&best.clear_type);
            other.previous_best_clear_type = other.best_clear_type;
            other.skin_attempt.best_score_options = best.play_options;
            if best.numeric_score_available {
                other.best_ex_score = Some(best.ex_score);
                other.best_max_combo = Some(best.max_combo);
                other.best_bp = Some(best.bp);
                other.previous_best_ex_score = other.best_ex_score;
                other.previous_best_max_combo = other.best_max_combo;
                other.previous_best_bp = other.best_bp;
            }
        }
    }
    Ok(FinishedPlaySession {
        chart_path: ir_privacy.source,
        comparisons,
        display_index: 0,
        conditional_reference_total: snapshot.reference_total,
        kaleid: snapshot.kaleid.provenance.clone(),
        result,
        stored,
        summary,
        lane_details: Some(Arc::new(lane_details)),
        gauge_carry: snapshot.gauge_carry.clone(),
        lr2_course_hp_dead: snapshot.lr2_course_hp_dead,
        course_combo: snapshot.course_combo,
        course_max_combo: snapshot.course_max_combo,
        replay_playback,
        closed: snapshot.failed_gauge.is_some(),
        arrange: recorded_arrange.arrange,
        applied_arrange: recorded_arrange,
        ln_policy: score_key.ln_policy,
        double_option: score_key.double_option,
        rule_mode: score_key.rule_mode,
        assist: snapshot.assist,
        score_data_changed,
        saved_best_score,
    })
}

/// OpenLR2 calls `SaveResult` only for a play with at least one GOOD or better: nothing else of the
/// play is kept, not even a play count. Only single LR2 plays are dropped, not course stages.
pub(crate) fn lr2_play_is_unrecorded(
    snapshot: &FinishSessionSnapshot,
    finish_mode: FinishResultMode,
) -> bool {
    if snapshot.rule_mode != RuleMode::Lr2 || finish_mode != FinishResultMode::Normal {
        return false;
    }
    let score = &snapshot.result.score;
    let judges = &score.judges;
    let good_or_better = judges.fast_pgreat
        + judges.slow_pgreat
        + judges.fast_great
        + judges.slow_great
        + judges.fast_good
        + judges.slow_good;
    good_or_better == 0 || score.past_notes == 0
}

pub(crate) fn clear_type_from_name(name: &str) -> Option<ClearType> {
    match name {
        "NoPlay" => Some(ClearType::NoPlay),
        "Failed" => Some(ClearType::Failed),
        "AssistEasy" => Some(ClearType::AssistEasy),
        "LightAssistEasy" => Some(ClearType::LightAssistEasy),
        "Easy" => Some(ClearType::Easy),
        "Normal" => Some(ClearType::Normal),
        "Hard" => Some(ClearType::Hard),
        "ExHard" => Some(ClearType::ExHard),
        "FullCombo" => Some(ClearType::FullCombo),
        "Perfect" => Some(ClearType::Perfect),
        "Max" => Some(ClearType::Max),
        _ => None,
    }
}

/// 1 プレイの IR 送信値の組み立てに使う入力。
pub(crate) struct PlayScoreSubmissionRequest<'a> {
    pub(crate) snapshot: &'a FinishSessionSnapshot,
    pub(crate) played_at: i64,
    pub(crate) score_key: ScoreKey,
    pub(crate) applied_arrange: &'a AppliedArrange,
    pub(crate) source_ln_profile: ChartLnProfile,
    pub(crate) finish_mode: FinishResultMode,
    pub(crate) chart_length_ms: Option<u64>,
    pub(crate) play_duration_ms: Option<u64>,
    pub(crate) device_type: InputDeviceKind,
    pub(crate) idempotency_key: String,
    pub(crate) replay_hash: Option<String>,
}

/// 1 プレイの IR 送信値を組み立てる。OpenLR2 との比較 (`scripts/legacy-compare`) も
/// この関数を通すので、比較する値は実際に queue へ入る値と同じになる。
pub(crate) fn play_score_submission(
    request: PlayScoreSubmissionRequest<'_>,
) -> crate::ir::types::IrScoreSubmission {
    let PlayScoreSubmissionRequest {
        snapshot,
        played_at,
        score_key,
        applied_arrange,
        source_ln_profile,
        finish_mode,
        chart_length_ms,
        play_duration_ms,
        device_type,
        idempotency_key,
        replay_hash,
    } = request;
    let result = &snapshot.result;
    // LR2 takes its one seed as it is, never BMZ's packed option seeds.
    let lr2 = snapshot.rule_mode == RuleMode::Lr2;
    let packed_seed = (!lr2)
        .then(|| applied_arrange.packed_beatoraja_seed(snapshot.key_modes().rule()))
        .flatten();
    let (random_seed, seed_scheme) = if lr2 {
        match applied_arrange.lr2_seed {
            Some(seed) => (Some(i64::from(seed)), "lr2"),
            None => (None, ""),
        }
    } else if applied_arrange.legacy_seed {
        (packed_seed, crate::storage::replay::SEED_SCHEME_LEGACY_SHARED_V3)
    } else {
        (packed_seed, crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1)
    };
    let mut payload = build_score_submission(
        &snapshot.chart,
        result,
        IrSubmissionContext {
            played_at,
            play_duration_ms,
            chart_length_ms,
            ln_policy: score_key.ln_policy,
            source_ln_profile,
            gauge_option: result.gauge_type.as_str().to_string(),
            device_type,
            idempotency_key,
            arrange: applied_arrange.arrange,
            // LR2 single plays send "normal": the 2P option left from a DP places nothing on 1P,
            // and a play where it would is refused.
            arrange_2p: if snapshot.replay_lane_mask
                || (snapshot.rule_mode == RuleMode::Lr2
                    && !snapshot.chart.source_key_mode().is_double())
            {
                crate::select_options::ArrangeOption::Normal
            } else {
                applied_arrange.arrange_2p
            },
            double_option: score_key.double_option,
            applied_double_option: applied_arrange.double_option,
            arrange_seed: packed_seed,
            random_seed,
            seed_scheme: seed_scheme.to_string(),
            bms_random_choices: applied_arrange.bms_random_choices.clone(),
            bms_switch_choices: applied_arrange.bms_switch_choices.clone(),
            rule_mode: snapshot.rule_mode.as_str().to_string(),
            course_stage: finish_mode == FinishResultMode::CourseStage,
            replay_hash,
        },
    );
    // play_options is signed and persisted; `evidence` is reserved for the signature envelope.
    payload.play_options.insert("kaleid".into(), serde_json::json!(snapshot.kaleid));
    if snapshot.rule_mode == RuleMode::Lr2 {
        let options = [
            // A play with FREQ or CONSTANT is not queued. A caller that builds its submission
            // without asking still shows both, and the payload check refuses them.
            ("freq_semitones", serde_json::json!(applied_arrange.freq_semitones)),
            (
                "constant_used",
                serde_json::json!(snapshot.constant_used && !snapshot.replay_playback),
            ),
            ("g_battle", serde_json::json!(is_g_battle(snapshot))),
            ("gauge_auto_shift", serde_json::json!(snapshot.gauge_auto_shift.mode.as_str())),
        ];
        payload.play_options.extend(options.map(|(key, value)| (key.to_string(), value)));
    }
    payload
}

fn is_g_battle(snapshot: &FinishSessionSnapshot) -> bool {
    let g_battle =
        crate::skin_extension::session_mode_index(crate::select_options::SessionMode::GBattle);
    snapshot.skin_attempt.session_mode_index == Some(g_battle)
}

/// Why BMS-IR does not get this LR2 rule play, or `None` when it does.
pub(crate) fn lr2_refusal(
    snapshot: &FinishSessionSnapshot,
    applied_arrange: &AppliedArrange,
    source_ln_profile: ChartLnProfile,
    ln_policy: crate::ln_policy::LnScorePolicy,
    finish_mode: FinishResultMode,
    practice_mode: bool,
) -> Option<&'static str> {
    let judges = &snapshot.result.score.judges;
    crate::ir::bms_ir::lr2_gate::lr2_submit_refusal(&crate::ir::bms_ir::lr2_gate::Lr2SubmitFacts {
        normal_finish: finish_mode == FinishResultMode::Normal,
        practice_mode,
        autoplay: snapshot.result.autoplay,
        replay_playback: snapshot.replay_playback,
        persistence_disabled: applied_arrange.score_persistence_disabled(),
        assist: snapshot.assist,
        judge_window_rates: snapshot.judge_window_rates.unwrap_or_default(),
        chart: &snapshot.chart,
        source_ln_profile,
        ln_policy,
        applied_arrange,
        start_gauge: snapshot.start_gauge,
        result_gauge: snapshot.result.gauge_type,
        g_battle: is_g_battle(snapshot),
        good_or_better: judges.fast_pgreat
            + judges.slow_pgreat
            + judges.fast_great
            + judges.slow_great
            + judges.fast_good
            + judges.slow_good,
        past_notes: snapshot.result.score.past_notes,
    })
}

struct EnqueueIrJobsRequest<'a> {
    snapshot: &'a FinishSessionSnapshot,
    stored: &'a StoredPlayResult,
    played_at: i64,
    score_key: ScoreKey,
    applied_arrange: &'a AppliedArrange,
    source_ln_profile: ChartLnProfile,
    finish_mode: FinishResultMode,
    practice_mode: bool,
    chart_length_ms: Option<u64>,
    play_duration_ms: Option<u64>,
    summary: &'a mut ResultSummary,
    previous_best: Option<&'a crate::storage::score_db::BestScoreSummary>,
}

fn enqueue_ir_jobs(
    network_db: &mut NetworkDatabase,
    ir_config: &IrConfig,
    request: EnqueueIrJobsRequest<'_>,
) {
    let EnqueueIrJobsRequest {
        snapshot,
        stored,
        played_at,
        score_key,
        applied_arrange,
        source_ln_profile,
        finish_mode,
        practice_mode,
        chart_length_ms,
        play_duration_ms,
        summary,
        previous_best,
    } = request;
    if stored.score_history_id <= 0 {
        return;
    }
    let lr2 = snapshot.rule_mode == RuleMode::Lr2;
    let result = &snapshot.result;
    let enabled: Vec<_> = ir_config
        .providers
        .iter()
        .filter(|provider| {
            provider.enabled
                // Until a BMS-IR login says it takes LR2 rule scores, nothing about an LR2
                // play is queued or recorded.
                && (!lr2
                    || crate::ir::bms_ir::RankingSession::for_provider(provider)
                        .is_some_and(|session| session.lr2_rule_submit()))
                && should_send_ir_score(
                    provider.send_policy,
                    result,
                    summary.clear_type,
                    !snapshot.manually_stopped,
                    previous_best,
                )
        })
        .collect();
    if enabled.is_empty() {
        return;
    }
    if lr2
        && let Some(reason) = lr2_refusal(
            snapshot,
            applied_arrange,
            source_ln_profile,
            score_key.ln_policy,
            finish_mode,
            practice_mode,
        )
    {
        for provider in enabled {
            record_ir_ineligible(summary, provider, reason.to_string());
        }
        tracing::info!(reason, "IR submission unavailable; local result retained");
        return;
    }
    let idempotency_key = match crate::ir::payload::new_score_idempotency_key() {
        Ok(key) => key,
        Err(error) => {
            summary.ir_last_error = Some(error.to_string());
            tracing::error!(%error, "failed to create IR submission");
            return;
        }
    };
    // Use the serialized byte count and hash from the save. Keep the full
    // local replay and avoid reading it again on the result frame.
    let replay_hash = match crate::ir::bmz_official::check_replay_size(
        stored.replay_sizes.file.max(stored.replay_sizes.toml) as u64,
    ) {
        Ok(()) => stored.replay_sha256.clone(),
        Err(error) => {
            tracing::warn!(%error, score_id = stored.score_history_id, "sending score without replay");
            None
        }
    };
    let payload = play_score_submission(PlayScoreSubmissionRequest {
        snapshot,
        played_at,
        score_key,
        applied_arrange,
        source_ln_profile,
        finish_mode,
        chart_length_ms,
        play_duration_ms,
        device_type: stored.device_type,
        idempotency_key,
        replay_hash,
    });
    let Ok(payload_json) = serde_json::to_string(&payload) else {
        summary.ir_last_error = Some("failed to serialize IR payload".to_string());
        return;
    };
    for provider in enabled {
        if let Some(reason) =
            crate::ir::kaleid::block_reason(provider, &snapshot.chart.metadata.kaleid)
        {
            record_ir_ineligible(summary, provider, reason.to_string());
            tracing::info!(provider = %provider.provider, reason, "IR submission unavailable; local result retained");
            continue;
        }
        let eligibility = if crate::ir::bms_ir::is_bms_ir_config(provider) {
            crate::ir::bms_ir::ensure_score_payload_supported(&payload)
        } else if crate::ir::rian_ir::is_rian_ir_config(provider) {
            crate::ir::rian_ir::ensure_score_payload_supported(&payload)
        } else {
            Ok(())
        };
        if let Err(error) = eligibility {
            record_ir_ineligible(summary, provider, error.to_string());
            tracing::info!(provider = %provider.provider, %error, "IR submission unavailable; local result retained");
            continue;
        }
        if crate::ir::rian_ir::is_rian_ir_config(provider)
            && !crate::ir::rian_ir::score_duration_plausible(
                &payload.result.clear,
                chart_length_ms,
                play_duration_ms,
                snapshot.chart.metadata.has_bms_random
                    || snapshot.chart.metadata.kaleid.source.conditional,
            )
        {
            let error = format!(
                "rianIR duration check rejected locally: length_ms={}, play_duration_ms={}",
                chart_length_ms.unwrap_or_default(),
                play_duration_ms.unwrap_or_default()
            );
            tracing::warn!(%error, "skipped implausible rianIR score job");
            record_ir_ineligible(summary, provider, error);
            continue;
        }
        let Some(provider_key) = crate::ir::provider_key::configured_provider_key(provider) else {
            summary.ir_last_error = Some(format!(
                "IR provider '{}' is missing provider_key; log in again",
                provider.provider
            ));
            continue;
        };
        match network_db.enqueue_ir_score_job(&NewIrScoreJob {
            provider: provider_key.to_string(),
            account_id: provider.account_id.clone(),
            kind: IrJobKind::Score,
            local_score_id: stored.score_history_id,
            chart_sha256: result.chart_sha256,
            ln_policy: score_key.ln_policy,
            payload_json: payload_json.clone(),
            now: played_at,
        }) {
            Ok(_) => summary.ir_queued_jobs += 1,
            Err(error) => {
                summary.ir_last_error = Some(error.to_string());
                tracing::warn!(provider = provider.provider, provider_key, %error, "failed to enqueue IR score job");
            }
        }
    }
}

/// providerの受入条件で送信しなかったことを記録する。
///
/// Result IRの表示行はprovider_keyで照合する。provider_keyが無いproviderは行が無いため、
/// 従来どおり上部の注記へ回す。
fn record_ir_ineligible(
    summary: &mut ResultSummary,
    provider: &crate::config::profile_config::IrProviderConfig,
    reason: String,
) {
    match crate::ir::provider_key::configured_provider_key(provider) {
        Some(provider_key) => {
            summary.ir_ineligible.push(crate::screens::result_ir::ResultIrIneligibleProvider {
                provider_key: provider_key.to_string(),
                reason,
            })
        }
        None => summary.ir_last_error = Some(reason),
    }
}

/// 送信ポリシーによる IR ジョブ作成可否。
///
/// - `Always`: 常に送る
/// - `CompleteSong`: `complete_song` が真で、最終ゲージが 0 より大きい場合だけ送る。
///   呼び出し側は手動中断していないことを渡す。
///   ASSIST EASY / EASY / NORMAL はゲージ下限が 2% で 0 にならないため、
///   ゲージだけでは Esc などによる中断を区別できない
/// - `UpdateScore`: EX / clear / max combo / BP / CB のいずれかが
///   ローカルベストから改善した場合 (または初プレイ) だけ送る。
///   clear は記録するランプ `recorded_lamp` (コース中の単曲では丸めたランプ) で比べ、
///   BP / CB は途中FAILEDの未処理ノーツを含む `result` の記録値で比べる
///
/// サーバー側でも best 更新判定は別途行われるため、これはクライアント側の
/// 送信量制御にすぎない。
fn should_send_ir_score(
    policy: crate::config::profile_config::IrSendPolicyConfig,
    result: &PlayResult,
    recorded_lamp: ClearType,
    complete_song: bool,
    previous_best: Option<&crate::storage::score_db::BestScoreSummary>,
) -> bool {
    use crate::config::profile_config::IrSendPolicyConfig;
    match policy {
        IrSendPolicyConfig::Always => true,
        IrSendPolicyConfig::CompleteSong => complete_song && result.gauge_value > 0.0,
        IrSendPolicyConfig::UpdateScore => {
            let Some(best) = previous_best else {
                return true;
            };
            let best_clear_rank =
                clear_type_from_name(&best.clear_type).map(|clear| clear as i32).unwrap_or(0);
            result.score.ex_score() > best.ex_score
                || (recorded_lamp as i32) > best_clear_rank
                || result.score.max_combo > best.max_combo
                || result.record_bp() < best.bp
                || result.record_cb() < best.cb
        }
    }
}

pub fn finish_session_result_once(
    cached: &mut Option<FinishedPlaySession>,
    score_db: &mut ScoreDatabase,
    network_db: &mut NetworkDatabase,
    request: FinishSessionResultOnceRequest<'_>,
) -> Result<FinishedPlaySession> {
    finish_session_result_once_when(
        cached,
        score_db,
        network_db,
        request,
        FinishSessionReadiness::Terminal,
    )
}

/// 判定結果が確定済みなら、Play の終了演出を待たずに結果を一度だけ保存する。
pub fn finish_settled_session_result_once(
    cached: &mut Option<FinishedPlaySession>,
    score_db: &mut ScoreDatabase,
    network_db: &mut NetworkDatabase,
    request: FinishSessionResultOnceRequest<'_>,
    settled_at: TimeUs,
) -> Result<FinishedPlaySession> {
    finish_session_result_once_when(
        cached,
        score_db,
        network_db,
        request,
        FinishSessionReadiness::SettledAt(settled_at),
    )
}

fn finish_session_result_once_when(
    cached: &mut Option<FinishedPlaySession>,
    score_db: &mut ScoreDatabase,
    network_db: &mut NetworkDatabase,
    request: FinishSessionResultOnceRequest<'_>,
    readiness: FinishSessionReadiness,
) -> Result<FinishedPlaySession> {
    if let Some(finished) = cached.clone() {
        return Ok(finished);
    }

    let mut finished = finish_session_result_when(
        score_db,
        network_db,
        FinishSessionResultRequest {
            ir_privacy: request.ir_privacy,
            profile_paths: request.profile_paths,
            replay_config: request.replay_config,
            ir_config: request.ir_config,
            session: request.session,
            played_at: request.played_at,
            applied_arrange: request.applied_arrange,
            source_ln_profile: request.source_ln_profile,
            chart_length_ms: request.chart_length_ms,
            play_duration_ms: request.play_duration_ms,
            target_ex_score: request.effective_target.map(|target| target.ex_score),
            score_key: request.score_key,
            practice_mode: request.practice_mode,
            finish_mode: request.finish_mode,
        },
        readiness,
    )?;
    finished.set_result_target(request.target, request.effective_target);
    *cached = Some(finished.clone());
    Ok(finished)
}

pub struct FinishSessionResultOnceRequest<'a> {
    pub(crate) ir_privacy: Option<&'a crate::ir::folder_privacy::PlayIrPrivacy>,
    pub profile_paths: &'a ProfilePaths,
    pub replay_config: &'a ReplayConfig,
    pub ir_config: &'a IrConfig,
    pub session: &'a dyn FinishSessionSource,
    pub played_at: i64,
    pub applied_arrange: &'a AppliedArrange,
    pub source_ln_profile: ChartLnProfile,
    pub chart_length_ms: Option<u64>,
    pub play_duration_ms: Option<u64>,
    pub effective_target: Option<&'a crate::select_options::ResolvedTarget>,
    pub target: crate::select_options::TargetOption,
    pub score_key: ScoreKey,
    pub practice_mode: bool,
    pub finish_mode: FinishResultMode,
}

struct FinishSessionResultJob {
    ir_privacy: Option<crate::ir::folder_privacy::PlayIrPrivacy>,
    profile_paths: ProfilePaths,
    replay_config: ReplayConfig,
    ir_config: IrConfig,
    snapshot: FinishSessionSnapshot,
    played_at: i64,
    applied_arrange: AppliedArrange,
    source_ln_profile: ChartLnProfile,
    chart_length_ms: Option<u64>,
    play_duration_ms: Option<u64>,
    effective_target: Option<crate::select_options::ResolvedTarget>,
    target: crate::select_options::TargetOption,
    score_key: ScoreKey,
    practice_mode: bool,
    finish_mode: FinishResultMode,
    result_graph: ResultGraphCollector,
}

pub struct PendingFinishedPlaySession {
    receiver: Receiver<Result<FinishedPlaySession>>,
    worker: Option<JoinHandle<()>>,
    started_at: Instant,
}

impl PendingFinishedPlaySession {
    pub fn try_recv(&self) -> Result<Option<FinishedPlaySession>> {
        match self.receiver.try_recv() {
            Ok(result) => result.map(Some),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => bail!("play result save worker disconnected"),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started_at.elapsed()
    }

    /// アプリ終了時に保存ワーカーの副作用を完了させる。
    pub fn wait_for_completion(mut self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| anyhow::anyhow!("play result save worker panicked"))?;
        }
        match self.receiver.try_recv() {
            Ok(result) => result.map(|_| ()),
            Err(TryRecvError::Empty) => bail!("play result save worker completed without a result"),
            Err(TryRecvError::Disconnected) => bail!("play result save worker disconnected"),
        }
    }
}

// Only the Windows-only renderer recovery tests (`app/tests/renderer_recovery.rs`) use this.
#[cfg(all(test, target_os = "windows"))]
impl PendingFinishedPlaySession {
    /// A save worker that runs `job`, for tests of what keeps or waits for it.
    pub(crate) fn spawn_for_test(
        job: impl FnOnce() -> Result<FinishedPlaySession> + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _ = sender.send(job());
        });
        Self { receiver, worker: Some(worker), started_at: Instant::now() }
    }
}

/// 判定確定済みのセッションを不変スナップショット化し、結果保存を別スレッドで開始する。
pub fn spawn_settled_session_result(
    request: FinishSessionResultOnceRequest<'_>,
    settled_at: TimeUs,
    result_graph: ResultGraphCollector,
) -> Result<PendingFinishedPlaySession> {
    request.session.ensure_result_ready(Some(settled_at))?;
    let job = FinishSessionResultJob {
        ir_privacy: request.ir_privacy.cloned(),
        profile_paths: request.profile_paths.clone(),
        replay_config: request.replay_config.clone(),
        ir_config: request.ir_config.clone(),
        snapshot: request
            .session
            .capture_result(request.source_ln_profile, request.applied_arrange)?,
        played_at: request.played_at,
        applied_arrange: request.applied_arrange.clone(),
        source_ln_profile: request.source_ln_profile,
        chart_length_ms: request.chart_length_ms,
        play_duration_ms: request.play_duration_ms,
        effective_target: request.effective_target.cloned(),
        target: request.target,
        score_key: request.score_key,
        practice_mode: request.practice_mode,
        finish_mode: request.finish_mode,
        result_graph: request.session.capture_graph(&result_graph),
    };
    let (sender, receiver) = mpsc::channel();
    let worker =
        thread::Builder::new().name("bmz-play-result-save".to_string()).spawn(move || {
            let result = finish_session_result_job(job);
            let _ = sender.send(result);
        })?;
    Ok(PendingFinishedPlaySession { receiver, worker: Some(worker), started_at: Instant::now() })
}

fn finish_session_result_job(job: FinishSessionResultJob) -> Result<FinishedPlaySession> {
    let mut score_db = ScoreDatabase::open(&job.profile_paths.score_db)?;
    let mut network_db = NetworkDatabase::open(&job.profile_paths.network_db)?;
    let mut finished = finish_session_snapshot_result(
        &mut score_db,
        &mut network_db,
        FinishSessionSnapshotResultRequest {
            ir_privacy: job.ir_privacy.as_ref(),
            profile_paths: &job.profile_paths,
            replay_config: &job.replay_config,
            ir_config: &job.ir_config,
            snapshot: &job.snapshot,
            played_at: job.played_at,
            applied_arrange: &job.applied_arrange,
            source_ln_profile: job.source_ln_profile,
            chart_length_ms: job.chart_length_ms,
            play_duration_ms: job.play_duration_ms,
            target_ex_score: job.effective_target.as_ref().map(|target| target.ex_score),
            score_key: job.score_key,
            practice_mode: job.practice_mode,
            finish_mode: job.finish_mode,
        },
    )?;
    finished.summary.graph = Arc::new(job.result_graph.snapshot_for_result_parts(
        &job.snapshot.chart,
        &job.snapshot.result_judgements,
        job.snapshot.failed_gauge.as_ref(),
    ));
    finished.set_result_target(job.target, job.effective_target.as_ref());
    Ok(finished)
}

#[derive(Debug, Clone, Copy)]
enum FinishSessionReadiness {
    Terminal,
    SettledAt(TimeUs),
}

fn ensure_storable_session(session: &GameSession, readiness: FinishSessionReadiness) -> Result<()> {
    if matches!(session.play_state(), PlayState::Finished | PlayState::Failed) {
        return Ok(());
    }
    match readiness {
        FinishSessionReadiness::SettledAt(now)
            if session.play_state() == PlayState::Playing
                && bmz_gameplay::session::result_is_settled(session, now) =>
        {
            Ok(())
        }
        FinishSessionReadiness::SettledAt(_) => bail!("play session result is not settled yet"),
        FinishSessionReadiness::Terminal => bail!("play session is not finished yet"),
    }
}

#[cfg(test)]
#[path = "play_finish/tests.rs"]
pub(crate) mod tests;
#[cfg(test)]
pub(crate) use tests::session as fixture_finished_session;
