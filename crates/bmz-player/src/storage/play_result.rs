use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use bmz_core::clear::{ClearType, GaugeType};
use bmz_core::input::{InputDeviceKind, InputKind};
use bmz_core::replay::ReplayEvent;
use bmz_gameplay::judge::model::JudgeAlgorithm;
use bmz_gameplay::result::PlayResult;

use crate::config::profile_config::{ReplayConfig, ReplaySlotRule};
use crate::ln_policy::LnScorePolicy;
use crate::paths::ProfilePaths;
use crate::screens::play_session::{SRandomScheme, is_fixed_lr2_flip, is_lr2_s_random};
use crate::select_options::{ArrangeOption, DoubleOption, DoubleOptionScoreBucket};

use super::replay::{
    RecordedGaugeAutoShift, ReplayFile, ReplayInputs, ReplaySizes, replay_file_name,
    save_replay_with_hash_and_size, saved_replay_info,
};
use super::score_db::{
    CourseReplayRecord, CourseReplaySlotRecord, CourseStageReplay, Lr2BattleLayout,
    Lr2HistoryLayout, Lr2PmsLayout, ReplaySlotHistory, ReplaySlotRecord, ScoreDatabase,
    ScoreInsertMode, ScoreRecord, ScoreRecordMetadata,
};

#[derive(Debug, Clone, Default)]
pub struct StoredPlayResult {
    pub score_history_id: i64,
    pub played_at: i64,
    pub replay_path: String,
    /// 保存したリプレイファイル内容の SHA256 (hex)。保存時に serialize 済み
    /// バイト列から計算するので、IR 送信時にファイルを読み直す必要がない。
    pub replay_sha256: Option<String>,
    /// Lengths of the stored file and original TOML. Zero when no replay has been saved.
    pub(crate) replay_sizes: ReplaySizes,
    pub replay_save_failed: bool,
    /// Share the input log between the stage result and the prepared course result.
    pub(crate) pending_replay: Option<Arc<ReplayFile>>,
    pub slot_paths: [Option<String>; 4],
    pub device_type: InputDeviceKind,
}

#[derive(Debug, Clone)]
pub struct StorePlayResultRequest {
    pub(crate) ir_privacy: crate::ir::folder_privacy::PlayIrPrivacy,
    pub(crate) source_key_mode: Option<bmz_core::key_mode::SourceKeyMode>,
    pub played_at: i64,
    pub playtime_seconds: u32,
    pub ln_policy: LnScorePolicy,
    /// Score aggregation bucket. FLIP deliberately shares the Off bucket.
    pub double_option: DoubleOptionScoreBucket,
    /// DP option actually applied to the chart, retained in score history.
    pub applied_double_option: DoubleOption,
    pub random_seed: Option<i64>,
    pub gauge_option: String,
    /// Gauge the play started with. The result gauge differs after auto-shift.
    pub start_gauge: GaugeType,
    pub gauge_auto_shift: RecordedGaugeAutoShift,
    pub assist_easy_equal_damage: bool,
    pub bmz_chart_modifiers: Option<super::replay::RecordedBmzModifiers>,
    pub rule_mode: String,
    pub assist_mask: u32,
    pub replay_events: Vec<ReplayEvent>,
    pub late_batch_starts: Vec<usize>,
    pub input_grace: Vec<bmz_core::replay::ReplayScorePosition>,
    pub post_settlement_events: Vec<ReplayEvent>,
    pub ready_holds: Vec<bmz_core::replay::ReplayReadyHold>,
    pub judge_algorithm: JudgeAlgorithm,
    pub judge_window_rates: Option<bmz_gameplay::judge::window::JudgeWindowRates>,
    pub configured_judge_window_rates: Option<bmz_gameplay::judge::window::JudgeWindowRates>,
    pub branch_decisions: Option<Vec<bmz_core::replay::BranchDecision>>,
    pub kaleid: Option<bmz_chart::kaleid::KaleidPlayEvidence>,
    pub arrange: ArrangeOption,
    pub arrange_2p: ArrangeOption,
    pub arrange_seed: Option<i64>,
    pub arrange_seed_2p: Option<i64>,
    pub lr2_seed: Option<u32>,
    pub bms_random_choices: Vec<i32>,
    pub bms_switch_choices: Vec<u64>,
    pub seed_scheme: String,
    pub s_random_scheme: SRandomScheme,
    pub s_random_scheme_2p: Option<SRandomScheme>,
    pub h_random_threshold_ms: Option<u32>,
    /// LR2 FREQ semitones applied to the play.
    pub freq_semitones: i8,
    pub freq_audio_mode: bmz_core::freq::FreqAudioMode,
    pub arrange_pattern: Option<Vec<u8>>,
    /// false の場合は beatoraja の `updateScore=false` と同様に、
    /// クリアランプ・回数・profile 全体統計だけを更新する。
    pub update_score: bool,
    pub mode: StorePlayResultMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorePlayResultMode {
    Normal,
    CourseStage,
}

impl StorePlayResultMode {
    fn score_insert_mode(self) -> ScoreInsertMode {
        match self {
            Self::Normal => ScoreInsertMode::Full,
            Self::CourseStage => ScoreInsertMode::CourseStage,
        }
    }

    fn save_replay_slots(self) -> bool {
        match self {
            Self::Normal => true,
            Self::CourseStage => false,
        }
    }

    fn stored_clear_type(self, clear_type: ClearType) -> ClearType {
        match self {
            Self::Normal => clear_type,
            Self::CourseStage => course_stage_clear_type(clear_type),
        }
    }
}

pub fn course_stage_clear_type(clear_type: ClearType) -> ClearType {
    match clear_type {
        ClearType::FullCombo | ClearType::Perfect | ClearType::Max => clear_type,
        _ => ClearType::NoPlay,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CandidateMetrics {
    pub ex_score: u32,
    pub bp: u32,
    pub cb: u32,
    pub max_combo: u32,
    pub clear_rank: u8,
}

impl StorePlayResultRequest {
    /// Capture the resolved play, even if the player chose not to save input
    /// replays. Do not include the display-only second side of a battle.
    fn lr2_history_layout(&self) -> Option<Lr2HistoryLayout> {
        use bmz_core::key_mode::SourceKeyMode;
        let source = self.source_key_mode?;
        let modifiers = self.bmz_chart_modifiers.filter(|m| m.active());
        // Native nine-key tables (including mirrored copies) may have no
        // equivalent 24-bit seed. A modified S-RANDOM needs more than the
        // schema 54 seed and pattern to reconstruct its LN and mine placement.
        if source == SourceKeyMode::K9
            && (matches!(
                self.arrange,
                ArrangeOption::Normal | ArrangeOption::Mirror | ArrangeOption::Random
            ) || (self.arrange == ArrangeOption::SRandom
                && self.s_random_scheme == SRandomScheme::OpenLr2V1
                && modifiers.is_none()))
            && !self.arrange_2p.is_per_note()
            && let Some(seed) = self.lr2_seed
        {
            return Some(Lr2HistoryLayout::Pms(Lr2PmsLayout {
                seed,
                pattern: self.arrange_pattern.clone(),
            }));
        }
        let fixed_flip = source.is_double()
            && is_fixed_lr2_flip(self.applied_double_option, self.arrange, self.arrange_2p);
        if !matches!(
            source,
            SourceKeyMode::K5
                | SourceKeyMode::K7
                | SourceKeyMode::K9
                | SourceKeyMode::K10
                | SourceKeyMode::K14
        ) || self.applied_double_option.is_battle()
            || !(fixed_flip
                || is_lr2_s_random(self.arrange)
                || (source.is_double() && is_lr2_s_random(self.arrange_2p)))
        {
            return None;
        }
        Some(Lr2HistoryLayout::Placement(Lr2BattleLayout {
            source_key_mode: source.raw(),
            lr2_seed: self.lr2_seed,
            arrange_seed: self.arrange_seed,
            arrange_seed_2p: self.arrange_seed_2p,
            s_random_scheme: self.s_random_scheme.as_str().into(),
            s_random_scheme_2p: self.s_random_scheme_2p.map(|scheme| scheme.as_str().into()),
            h_random_threshold_ms: self.h_random_threshold_ms,
            lane_shuffle_pattern: self.arrange_pattern.clone(),
            bms_random_choices: self.bms_random_choices.clone(),
            bms_switch_choices: self.bms_switch_choices.clone(),
            bmz_chart_modifiers: modifiers,
        }))
    }
}

pub fn store_play_result(
    score_db: &mut ScoreDatabase,
    profile_paths: &ProfilePaths,
    replay_config: &ReplayConfig,
    result: &PlayResult,
    request: StorePlayResultRequest,
) -> Result<StoredPlayResult> {
    let arrange = request.arrange;
    let arrange_2p = request.arrange_2p;
    let freq_semitones = bmz_core::freq::clamp_freq_semitones(request.freq_semitones);
    let rule_mode = bmz_gameplay::rule::RuleMode::from_str_opt(&request.rule_mode)
        .unwrap_or(bmz_gameplay::rule::RuleMode::Beatoraja);
    let device_type = classify_replay_device_type(&request.replay_events);
    let mut replay_save_failed = false;
    let mut pending = None;

    let keep_replay = request.update_score && !result.autoplay;
    let layout = if keep_replay && rule_mode == bmz_gameplay::rule::RuleMode::Lr2 {
        request.lr2_history_layout()
    } else {
        None
    };
    let (replay_path, replay_sha256, replay_sizes) = if keep_replay {
        let mut replay = ReplayFile::new_with_policy(
            result.chart_sha256,
            request.ln_policy,
            request.double_option,
            request.played_at,
            request.random_seed,
            arrange,
            arrange_2p,
            request.arrange_seed,
            request.arrange_pattern,
            ReplayInputs {
                events: request.replay_events,
                late_batch_starts: request.late_batch_starts,
                input_grace: request.input_grace,
                post_settlement_events: request.post_settlement_events,
                ready_holds: request.ready_holds,
                kaleid: request.kaleid.clone(),
            },
        )
        .with_branch_decisions(request.branch_decisions)
        .with_judge_window_rates(request.judge_window_rates)
        .with_randomization(
            request.arrange_seed_2p,
            request.bms_random_choices,
            request.bms_switch_choices,
        )
        .with_seed_scheme(request.seed_scheme.clone())
        .with_s_random_schemes(request.s_random_scheme, request.s_random_scheme_2p)
        .with_playback_metadata(
            request.applied_double_option,
            request.start_gauge,
            request.h_random_threshold_ms,
        )
        .with_gauge_auto_shift(request.gauge_auto_shift)
        .with_assist_easy_equal_damage(request.assist_easy_equal_damage)
        .with_freq_semitones(freq_semitones);
        replay.freq_audio_mode = request.freq_audio_mode;
        replay.rule_mode = Some(rule_mode);
        replay.configured_judge_window_rates = request.configured_judge_window_rates;
        if let Some(modifiers) = request.bmz_chart_modifiers {
            replay = replay.with_bmz_modifiers(modifiers);
        }
        replay.lr2_seed = request.lr2_seed;
        replay.judge_algorithm = Some(request.judge_algorithm);
        if replay_config.auto_save_enabled() {
            match save_play_history_replay(profile_paths, &replay, result.chart_sha256) {
                Ok((path, hash, size)) => (path, Some(hash), size),
                Err(error) => {
                    replay_save_failed = true;
                    tracing::warn!(%error, "failed to save play history replay");
                    pending = Some(replay);
                    (String::new(), None, ReplaySizes::default())
                }
            }
        } else {
            pending = Some(replay);
            (String::new(), None, ReplaySizes::default())
        }
    } else {
        (String::new(), None, ReplaySizes::default())
    };

    let mut record = ScoreRecord::from_play_result(
        result,
        ScoreRecordMetadata::new(
            request.ln_policy,
            request.double_option,
            request.played_at,
            request.random_seed,
            arrange.to_persistent_str(),
            request.gauge_option,
            request.rule_mode.clone(),
            request.assist_mask,
            device_type,
            replay_path.clone(),
        )
        .with_applied_double_option(request.applied_double_option)
        .with_arrange_2p(arrange_2p.to_persistent_str())
        .with_seed_scheme(request.seed_scheme.clone())
        .with_playtime_seconds(request.playtime_seconds),
    );
    record.clear_type = request.mode.stored_clear_type(result.clear_type);
    record.freq_semitones = Some(freq_semitones);
    let score_history_id = if request.update_score {
        score_db.insert_play_score(
            &record,
            request.mode.score_insert_mode(),
            request.kaleid.as_ref(),
            &request.ir_privacy,
            layout,
        )?
    } else {
        score_db.update_score_clear_only(&record)?;
        0
    };

    let mut slot_paths: [Option<String>; 4] = [None, None, None, None];
    if !replay_path.is_empty() && request.mode.save_replay_slots() {
        // The finished play's file is immutable. A failed slot update leaves
        // the previous row and its replay intact.
        let candidate = candidate_metrics(result);
        let mut cleanup = super::replay_import::LocalSlotCleanup::default();
        for (slot_index, &rule) in replay_config.slot_rules.iter().enumerate() {
            if rule == ReplaySlotRule::Disabled {
                continue;
            }
            let slot = slot_index as u8;
            let record = ReplaySlotRecord {
                chart_sha256: result.chart_sha256,
                ln_policy: request.ln_policy,
                double_option: request.double_option,
                rule_mode,
                slot,
                rule,
                replay_path: replay_path.clone(),
                played_at: request.played_at,
                ex_score: Some(candidate.ex_score),
                bp: Some(candidate.bp),
                cb: Some(candidate.cb),
                max_combo: Some(candidate.max_combo),
                clear_rank: Some(candidate.clear_rank),
                source_kind: super::score_db::ScoreSourceKind::Local,
                source_path: String::new(),
                source_fingerprint: String::new(),
            };
            match score_db.save_local_replay_slot(
                ReplaySlotHistory::Existing(score_history_id),
                &record,
                |prev| evaluate_slot_update(rule, prev, &candidate),
                |old| cleanup.record(profile_paths, old),
            ) {
                Ok(true) => {
                    slot_paths[slot_index] = Some(replay_path.clone());
                }
                Ok(false) => {}
                Err(error) => {
                    replay_save_failed = true;
                    tracing::warn!(slot, %error, "failed to save automatic replay slot");
                }
            }
        }
        cleanup.finish(score_db, profile_paths);
    }

    Ok(StoredPlayResult {
        score_history_id,
        played_at: request.played_at,
        replay_path,
        replay_sha256,
        replay_sizes,
        replay_save_failed,
        pending_replay: pending.map(Arc::new),
        slot_paths,
        device_type,
    })
}

fn save_play_history_replay(
    paths: &ProfilePaths,
    replay: &ReplayFile,
    chart_sha256: [u8; 32],
) -> Result<(String, String, ReplaySizes)> {
    let mut random = [0; 16];
    getrandom::getrandom(&mut random).map_err(|error| anyhow::anyhow!("replay ID: {error}"))?;
    let id = uuid::Builder::from_random_bytes(random).into_uuid();
    let file_name = replay_file_name(chart_sha256, replay.played_at, id);
    let (hash, size) = save_replay_with_hash_and_size(&paths.replay_dir.join(&file_name), replay)?;
    Ok((format!("replay/{file_name}"), hash, size))
}

/// Only files created by this request are removed when a later write or the
/// SQLite transaction fails. Existing slots and stage replays stay playable.
#[derive(Default)]
struct ManualReplayFiles(Vec<tempfile::TempPath>);

impl ManualReplayFiles {
    /// Prepare a copy of a play. The caller publishes it only after the
    /// complete slot transaction succeeds.
    fn prepare(
        &mut self,
        db: &ScoreDatabase,
        paths: &ProfilePaths,
        play: &mut StoredPlayResult,
    ) -> Result<ReplaySlotHistory> {
        if let Some(file) = play.pending_replay.take() {
            // A stage may have been saved after the course snapshot was taken.
            if let Some(path) = db.replay_path_for_history(play.score_history_id)? {
                play.replay_path = path;
                let (hash, sizes) =
                    saved_replay_info(&paths.root_dir.join(&play.replay_path), &file)?;
                play.replay_sha256 = Some(hash);
                play.replay_sizes = sizes;
                return Ok(ReplaySlotHistory::Existing(play.score_history_id));
            } else {
                let (path, hash, size) =
                    save_play_history_replay(paths, &file, file.chart_sha256_bytes()?)?;
                self.0.push(tempfile::TempPath::try_from_path(paths.root_dir.join(&path))?);
                play.replay_path = path;
                play.replay_sha256 = Some(hash);
                play.replay_sizes = size;
                return Ok(ReplaySlotHistory::Pending(play.score_history_id));
            }
        }
        Ok(ReplaySlotHistory::Existing(play.score_history_id))
    }

    fn commit(mut self) {
        for file in &mut self.0 {
            file.disable_cleanup(true);
        }
    }
}

fn verify_saved_replay(paths: &ProfilePaths, play: &StoredPlayResult) -> Result<()> {
    let path = paths.root_dir.join(&play.replay_path);
    let expected = play.replay_sha256.as_ref().context("missing replay")?;
    ensure!(
        path.is_file() && bmz_updater::manifest::hash_file(&path)? == *expected,
        "missing or changed replay: {}",
        path.display()
    );
    Ok(())
}

pub(crate) fn save_course_replay_to_slot(
    db: &mut ScoreDatabase,
    paths: &ProfilePaths,
    stages: &mut Vec<StoredPlayResult>,
    record: &CourseReplaySlotRecord,
) -> Result<()> {
    ensure!(!stages.is_empty(), "no course replays to save");
    let mut files = ManualReplayFiles::default();
    let mut prepared = stages.clone();
    let mut links = Vec::new();
    for (position, stage) in prepared.iter_mut().enumerate() {
        let history = files.prepare(db, paths, stage)?;
        if let Some(file) = &stages[position].pending_replay {
            links.push(CourseStageReplay {
                history,
                played_at: stage.played_at,
                record: CourseReplayRecord {
                    position: position as i64,
                    chart_sha256: file.chart_sha256_bytes()?,
                    replay_path: stage.replay_path.clone(),
                },
            });
        }
    }
    commit_course_slot(db, paths, record, &links, &prepared, ReplaySlotRule::Always)?;
    files.commit();
    *stages = prepared;
    Ok(())
}

pub(crate) fn save_automatic_course_replay_slot(
    db: &mut ScoreDatabase,
    paths: &ProfilePaths,
    record: &CourseReplaySlotRecord,
    plays: &[StoredPlayResult],
    rule: ReplaySlotRule,
) -> Result<bool> {
    if rule == ReplaySlotRule::Disabled {
        return Ok(false);
    }
    commit_course_slot(db, paths, record, &[], plays, rule)
}

fn commit_course_slot(
    db: &mut ScoreDatabase,
    paths: &ProfilePaths,
    record: &CourseReplaySlotRecord,
    stages: &[CourseStageReplay],
    plays: &[StoredPlayResult],
    rule: ReplaySlotRule,
) -> Result<bool> {
    let candidate = CandidateMetrics {
        ex_score: record.ex_score,
        bp: record.bp,
        cb: record.bp,
        max_combo: record.max_combo,
        clear_rank: record.clear_rank,
    };
    let mut cleanup = super::replay_import::LocalSlotCleanup::default();
    let saved = db.save_local_course_replay_slot(
        record,
        stages,
        |previous| {
            let metrics = previous.map(|p| (p.ex_score, p.bp, p.max_combo, p.clear_rank));
            slot_rule_passes(rule, metrics, &candidate)
        },
        |recordings| {
            ensure!(recordings.len() == plays.len(), "course replay count changed");
            for (index, (recording, play)) in recordings.iter().zip(plays).enumerate() {
                ensure!(
                    recording.position == index as i64 && recording.replay_path == play.replay_path,
                    "replay path changed for course stage {}",
                    index + 1
                );
                verify_saved_replay(paths, play).with_context(|| {
                    format!("cannot save replay for course stage {}", index + 1)
                })?;
            }
            Ok(())
        },
        |files| cleanup.record_course(paths, record, files),
    )?;
    cleanup.finish(db, paths);
    Ok(saved)
}

pub fn save_replay_to_slot(
    score_db: &mut ScoreDatabase,
    profile_paths: &ProfilePaths,
    result: &PlayResult,
    stored: &mut StoredPlayResult,
    ln_policy: LnScorePolicy,
    double_option: DoubleOptionScoreBucket,
    rule_mode: bmz_gameplay::rule::RuleMode,
    slot: u8,
) -> Result<Option<String>> {
    if slot > 3
        || result.autoplay
        || (stored.replay_path.is_empty() && stored.pending_replay.is_none())
    {
        return Ok(None);
    }
    let mut files = ManualReplayFiles::default();
    let mut prepared = stored.clone();
    let history = files.prepare(score_db, profile_paths, &mut prepared)?;
    verify_saved_replay(profile_paths, &prepared)?;
    let rel_path = prepared.replay_path.clone();
    let candidate = candidate_metrics(result);
    let record = ReplaySlotRecord {
        chart_sha256: result.chart_sha256,
        ln_policy,
        double_option,
        rule_mode,
        slot,
        rule: ReplaySlotRule::Always,
        replay_path: rel_path.clone(),
        played_at: stored.played_at,
        ex_score: Some(candidate.ex_score),
        bp: Some(candidate.bp),
        cb: Some(candidate.cb),
        max_combo: Some(candidate.max_combo),
        clear_rank: Some(candidate.clear_rank),
        source_kind: super::score_db::ScoreSourceKind::Local,
        source_path: String::new(),
        source_fingerprint: String::new(),
    };
    let mut cleanup = super::replay_import::LocalSlotCleanup::default();
    score_db.save_local_replay_slot(
        history,
        &record,
        |_| true,
        |old| cleanup.record(profile_paths, old),
    )?;
    files.commit();
    cleanup.finish(score_db, profile_paths);
    *stored = prepared;
    stored.slot_paths[slot as usize] = Some(rel_path.clone());
    Ok(Some(rel_path))
}

pub fn candidate_metrics(result: &PlayResult) -> CandidateMetrics {
    CandidateMetrics {
        ex_score: result.score.ex_score(),
        bp: result.record_bp(),
        cb: result.record_cb(),
        max_combo: result.score.max_combo,
        clear_rank: result.clear_type as u8,
    }
}

pub fn classify_replay_device_type(events: &[ReplayEvent]) -> InputDeviceKind {
    let (mut keyboard, mut controller, mut midi) = (0, 0, 0);
    for event in events.iter().filter(|event| event.kind == InputKind::Press) {
        match event.device_kind {
            InputDeviceKind::Keyboard => keyboard += 1,
            InputDeviceKind::Controller => controller += 1,
            InputDeviceKind::Midi => midi += 1,
        }
    }
    // Keep the existing keyboard/controller tie break for mixed recordings.
    if midi > keyboard.max(controller) {
        InputDeviceKind::Midi
    } else if controller > keyboard {
        InputDeviceKind::Controller
    } else {
        InputDeviceKind::Keyboard
    }
}

fn evaluate_slot_update(
    rule: ReplaySlotRule,
    prev: Option<&ReplaySlotRecord>,
    next: &CandidateMetrics,
) -> bool {
    let prev_metrics = prev.and_then(|p| Some((p.ex_score?, p.bp?, p.max_combo?, p.clear_rank?)));
    slot_rule_passes(rule, prev_metrics, next)
}

/// Rule-only comparison shared by per-chart `replay_slots` and per-course
/// `course_replay_slots`.  `prev` is `(ex_score, bp, max_combo,
/// clear_rank)` of the row currently in the slot, or `None` if the slot is
/// empty (in which case any enabled rule passes — the first record always wins).
pub fn slot_rule_passes(
    rule: ReplaySlotRule,
    prev: Option<(u32, u32, u32, u8)>,
    next: &CandidateMetrics,
) -> bool {
    if matches!(rule, ReplaySlotRule::Disabled) {
        return false;
    }
    if matches!(rule, ReplaySlotRule::Always) {
        return true;
    }
    let Some((prev_ex, prev_bp, prev_combo, prev_clear)) = prev else {
        return true;
    };
    match rule {
        ReplaySlotRule::Disabled => false,
        ReplaySlotRule::Always => true,
        ReplaySlotRule::ScoreUpdate => next.ex_score > prev_ex,
        ReplaySlotRule::BpUpdate => next.bp < prev_bp,
        ReplaySlotRule::MaxComboUpdate => next.max_combo > prev_combo,
        ReplaySlotRule::ClearUpdate => next.clear_rank > prev_clear,
    }
}

#[cfg(test)]
#[path = "play_result/tests.rs"]
mod tests;
