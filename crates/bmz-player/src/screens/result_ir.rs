//! リザルト画面用の IR 送信・ランキング表示状態。
//!
//! 通常プレイ終了時またはリザルト遷移時に [`spawn_result_ir_task`] で
//! バックグラウンドタスクを起動し、pending スコアジョブの即時送信と、
//! 設定に応じたランキング prefetch を行う。
//! タブ切り替えで未取得 scope を選んだ場合は [`ResultIrState::request_scope`]
//! で遅延取得する。スレッド間は mpsc channel で結果だけ受け渡す。

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use bmz_gameplay::rule::RuleMode;

use crate::config::profile_config::IrConfig;
use crate::ir::sync::{
    IR_SYNC_BATCH_LIMIT, IrSyncJobFilter, IrSyncReport, IrSyncThrottle,
    sync_pending_ir_jobs_batched, sync_pending_ir_jobs_filtered,
};
use crate::ir::types::{IrCourseRankingResult, IrRankingResult, IrRankingScope, IrSubmitResponse};
use crate::ln_policy::LnScorePolicy;
use crate::select_options::DoubleOptionScoreBucket;
use crate::storage::network_db::{IrJobKind, IrScoreJobRecord, IrScoreJobStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultRankingTab {
    Global,
    SelfAndRivals,
}

#[derive(Debug, Clone)]
pub enum RankingLoadState {
    NotRequested,
    Loading,
    Loaded(ResultIrRanking),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrSubmitState {
    Sending,
    Done { submitted: u32, failed: u32, message: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultIrProviderSubmission {
    pub provider_key: String,
    pub display_name: String,
    pub primary: bool,
    pub state: IrSubmitState,
    /// プレイ終了時に、providerの受入条件で送信しなかった理由。
    ineligible_reason: Option<String>,
}

impl ResultIrProviderSubmission {
    /// 受入条件で送信しなかった理由。送信結果が届いた場合は、その結果を優先する。
    pub fn ineligible_reason(&self) -> Option<&str> {
        match &self.state {
            IrSubmitState::Done { submitted, failed, .. } if *submitted > 0 || *failed > 0 => None,
            _ => self.ineligible_reason.as_deref(),
        }
    }
}

/// 送信ポリシーではなく、providerの受入条件（譜面・オプション・ルール等）で
/// ジョブを作らなかったprovider。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultIrIneligibleProvider {
    pub provider_key: String,
    pub reason: String,
}

#[derive(Debug)]
pub enum ResultIrEvent {
    Submit { provider: String, submitted: u32, failed: u32, message: Option<String> },
    Ranking { provider: String, scope: IrRankingScope, result: Result<ResultIrRanking, String> },
}

#[derive(Debug, Clone)]
pub struct ResultIrRanking {
    pub all_rules: Option<crate::ir::types::IrRankingView>,
    pub scope: IrRankingScope,
    pub entries: Vec<ResultIrRankingEntry>,
    pub clear_rate: Option<u32>,
    pub clear_counts: Option<[u32; 11]>,
    pub self_rank: Option<u32>,
    pub previous_rank: Option<u32>,
    pub total: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct ResultIrRankingEntry {
    pub origin: Option<String>,
    pub rank: u32,
    pub player_name: String,
    pub ex_score: u32,
    pub clear: String,
    pub bp: u32,
    pub max_combo: u32,
}

#[derive(Debug, Clone)]
pub struct ResultIrLoadedChartRanking {
    pub(crate) bms_ir_session: Option<crate::ir::bms_ir::RankingSession>,
    pub(crate) bms_ir_filter: Option<crate::ir::ranking::BmsIrChartFilter>,
    pub chart_sha256_hex: String,
    pub ranking: ResultIrRanking,
}

pub use crate::ir::ranking::ChartRankingQuery as ResultIrQuery;

#[derive(Debug, Clone)]
pub enum ResultIrTarget {
    Chart {
        local_score_id: i64,
        played_kaleid: Option<bmz_chart::kaleid::KaleidProvenance>,
        chart_sha256_hex: String,
        chart_md5_hex: Option<String>,
        total_notes: Option<u32>,
        ln_policy: LnScorePolicy,
        double_option: DoubleOptionScoreBucket,
        rule_mode: RuleMode,
    },
    Course {
        target: crate::ir::ranking::CourseRankingTarget,
        entry_kaleid: Vec<bmz_chart::kaleid::KaleidProvenance>,
    },
}

impl ResultIrTarget {
    fn supports_scope(&self, scope: IrRankingScope) -> bool {
        match self {
            Self::Chart { .. } => {
                matches!(scope, IrRankingScope::Global | IrRankingScope::SelfAndRivals)
            }
            Self::Course { .. } => matches!(scope, IrRankingScope::Global),
        }
    }

    fn rule_mode(&self) -> RuleMode {
        match self {
            Self::Chart { rule_mode, .. } => *rule_mode,
            Self::Course { target, .. } => target.rule_mode,
        }
    }

    fn submission_job(&self) -> (IrJobKind, i64) {
        match self {
            Self::Chart { local_score_id, .. } => (IrJobKind::Score, *local_score_id),
            Self::Course { target, .. } => {
                (IrJobKind::Course, target.local_course_score_id.unwrap_or_default())
            }
        }
    }

    fn matches_chart_result(
        &self,
        local_score_id: i64,
        chart_sha256_hex: &str,
        ln_policy: LnScorePolicy,
        double_option: DoubleOptionScoreBucket,
        rule_mode: RuleMode,
    ) -> bool {
        matches!(
            self,
            Self::Chart {
                local_score_id: state_score_id,
                chart_sha256_hex: state_chart_sha256,
                ln_policy: state_ln_policy,
                double_option: state_double_option,
                rule_mode: state_rule_mode,
                ..
            } if *state_score_id == local_score_id
                && state_chart_sha256 == chart_sha256_hex
                && *state_ln_policy == ln_policy
                && *state_double_option == double_option
                && *state_rule_mode == rule_mode
        )
    }
}

impl ResultIrTaskQuery {
    // /score cannot request all_rules or its total_notes filter. Even a saved
    // receipt with view metadata cannot establish the same previous_rank.
    fn accepts_included_ranking(&self, ranking: &IrRankingResult) -> bool {
        !crate::ir::bms_ir::is_bms_ir_provider(&self.provider)
            || (self.bms_ir_session.as_ref().and_then(|session| session.all_rules()) == Some(false)
                && ranking.all_rules.is_none())
    }

    fn supports_scope(&self, scope: IrRankingScope) -> bool {
        // LR2 rankings are local only: nothing is requested, so nothing can fail.
        if self.target.rule_mode() == RuleMode::Lr2 {
            return false;
        }
        self.target.supports_scope(scope)
            && (!crate::ir::rian_ir::is_rian_ir_provider(&self.provider)
                || scope == IrRankingScope::Global)
    }
}

#[derive(Debug, Clone)]
struct ResultIrTaskQuery {
    bms_ir_session: Option<crate::ir::bms_ir::RankingSession>,
    profile_root: PathBuf,
    provider: String,
    account_id: String,
    base_url: String,
    target: ResultIrTarget,
}

#[derive(Debug, Clone)]
struct ResultIrSubmissionTarget {
    provider: String,
    account_id: String,
}

/// Result IR state の取得元。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResultIrSource {
    /// 通常プレイ: 今回分を送信してからランキングを取得する。
    Submission,
    /// オートプレイ・リプレイ再生: 送信せず、選曲キャッシュのランキングを表示する。
    /// `resolved` は Global ranking の取得元が確定した (キャッシュから反映した、
    /// または自前の取得を始めた) こと。
    SelectCache { resolved: bool },
}

pub struct ResultIrState {
    pub local_submission_notice: Option<String>,
    pub submit: IrSubmitState,
    pub provider_submissions: Vec<ResultIrProviderSubmission>,
    pub global: RankingLoadState,
    pub self_and_rivals: RankingLoadState,
    pub active_tab: ResultRankingTab,
    /// primary provider が譜面の非公開・ブロックを理由に送信を拒否した。
    chart_restricted: bool,
    ir_connect_begin_at: Option<Instant>,
    ir_connect_success_at: Option<Instant>,
    ir_connect_fail_at: Option<Instant>,
    provider_name: bmz_render::scene::ResultIrRankingName,
    user_name: bmz_render::scene::ResultIrRankingName,
    global_skin_scroll_offset: usize,
    self_and_rivals_skin_scroll_offset: usize,
    source: ResultIrSource,
    query: ResultIrTaskQuery,
    sender: Sender<ResultIrEvent>,
    receiver: Receiver<ResultIrEvent>,
}

impl ResultIrState {
    /// 選曲キャッシュの反映を待っているか。
    pub fn awaiting_select_cache(&self) -> bool {
        self.source == ResultIrSource::SelectCache { resolved: false }
    }

    /// 選曲キャッシュの参照結果を Global ranking へ反映する。
    ///
    /// キャッシュの条件が今回のプレイと異なる (`Unavailable`) 場合は、選曲キャッシュを
    /// 汚さないよう、この Result だけの取得を1回行う。
    pub fn apply_select_cache(&mut self, lookup: crate::screens::select_ir::SelectIrResultLookup) {
        use crate::screens::select_ir::SelectIrResultLookup;
        if !self.awaiting_select_cache() {
            return;
        }
        if !self.supports_tab(ResultRankingTab::Global) {
            self.source = ResultIrSource::SelectCache { resolved: true };
            return;
        }
        match lookup {
            SelectIrResultLookup::Loading => return,
            SelectIrResultLookup::Loaded(rankings) => {
                let rankings = *rankings;
                self.store_ranking(IrRankingScope::Global, rankings.global);
                if let Some(ranking) = rankings.self_and_rivals
                    && self.query.supports_scope(IrRankingScope::SelfAndRivals)
                {
                    self.store_ranking(IrRankingScope::SelfAndRivals, ranking);
                }
            }
            SelectIrResultLookup::Failed => {
                self.global = RankingLoadState::Failed("select IR ranking fetch failed".into());
            }
            SelectIrResultLookup::Unavailable => self.request_scope(IrRankingScope::Global),
        }
        self.source = ResultIrSource::SelectCache { resolved: true };
    }

    fn store_ranking(&mut self, scope: IrRankingScope, ranking: ResultIrRanking) {
        // The two requests can straddle a change to the Web ranking settings.
        // Keep Global authoritative regardless of which request finishes first.
        if self.query.bms_ir_session.is_some() {
            let mismatched = |other: &RankingLoadState| matches!(other, RankingLoadState::Loaded(value) if value.all_rules != ranking.all_rules);
            let changed = || RankingLoadState::Failed("BMS-IR ranking settings changed".into());
            match scope {
                IrRankingScope::Global if mismatched(&self.self_and_rivals) => {
                    self.self_and_rivals = changed();
                }
                IrRankingScope::SelfAndRivals if mismatched(&self.global) => {
                    self.self_and_rivals = changed();
                    return;
                }
                _ => {}
            }
        }
        let Some(slot) = self.scope_slot(scope) else {
            return;
        };
        let initialize_position = !matches!(slot, RankingLoadState::Loaded(_));
        let offset = initial_skin_scroll_offset(&ranking);
        *slot = RankingLoadState::Loaded(ranking);
        if initialize_position {
            match scope {
                IrRankingScope::Global => self.global_skin_scroll_offset = offset,
                IrRankingScope::SelfAndRivals => self.self_and_rivals_skin_scroll_offset = offset,
                _ => {}
            }
        }
    }

    /// この state が指定された単曲リザルトのために作られたものかを返す。
    ///
    /// 同じ譜面をクイックリトライしても chart hash は変わらないため、保存された
    /// score history ID まで照合して旧試行の state を再利用しない。
    pub fn matches_chart_result(
        &self,
        local_score_id: i64,
        chart_sha256_hex: &str,
        ln_policy: LnScorePolicy,
        double_option: DoubleOptionScoreBucket,
        rule_mode: RuleMode,
    ) -> bool {
        self.query.target.matches_chart_result(
            local_score_id,
            chart_sha256_hex,
            ln_policy,
            double_option,
            rule_mode,
        )
    }

    /// プレイ終了時のジョブ作成の結果を反映する。
    ///
    /// 受入条件で送信しなかったproviderは、その行に理由を付ける。primaryでも
    /// `submit` とIR接続timerは変えない (ジョブが無いため、従来どおり送信なしとして扱う)。
    /// 表示行の無いproviderの理由は、上部の注記へ回す。
    pub fn apply_local_submission_outcome(
        &mut self,
        notice: Option<String>,
        ineligible: &[ResultIrIneligibleProvider],
    ) {
        self.local_submission_notice = notice;
        for entry in ineligible {
            match self
                .provider_submissions
                .iter_mut()
                .find(|submission| submission.provider_key == entry.provider_key)
            {
                Some(submission) => submission.ineligible_reason = Some(entry.reason.clone()),
                None => match &mut self.local_submission_notice {
                    Some(notice) => {
                        notice.push('\n');
                        notice.push_str(&entry.reason);
                    }
                    None => self.local_submission_notice = Some(entry.reason.clone()),
                },
            }
        }
    }

    /// 受信済みイベントを状態へ反映する。毎フレーム呼ぶ。
    pub fn poll(&mut self) -> Vec<ResultIrLoadedChartRanking> {
        let mut loaded_chart_rankings = Vec::new();
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                ResultIrEvent::Submit { provider, submitted, failed, message } => {
                    let restricted_chart = failed > 0
                        && message
                            .as_deref()
                            .and_then(crate::ir::IrModerationCode::from_error_message)
                            .is_some_and(|code| !code.is_account_level());
                    let state = IrSubmitState::Done { submitted, failed, message };
                    if let Some(provider_state) = self
                        .provider_submissions
                        .iter_mut()
                        .find(|entry| entry.provider_key == provider)
                    {
                        provider_state.state = state.clone();
                    }
                    if provider == self.query.provider {
                        if self.submit == state {
                            continue;
                        }
                        // 譜面の非公開・ブロックで拒否された場合、ランキングは取得できない。
                        // スキンには取得失敗ではなく制限中 (LR2 IRstatus 605) として渡す。
                        self.chart_restricted = restricted_chart;
                        self.submit = state;
                        self.update_submit_timer(submitted, failed, self.submit_message_is_error());
                    }
                }
                ResultIrEvent::Ranking { provider, scope, result } => {
                    if provider != self.query.provider {
                        tracing::warn!(
                            event_provider = provider,
                            primary_provider = self.query.provider,
                            "ignored Result ranking from a non-primary IR provider",
                        );
                        continue;
                    }
                    match result {
                        Ok(ranking) => {
                            // 選曲キャッシュ由来の Result は、自前で取得した ranking を
                            // 選曲キャッシュへ書き戻さない (条件の異なる取得で汚さず、
                            // 選曲復帰時の再取得も起こさない)。
                            if self.source == ResultIrSource::Submission
                                && let Some(loaded) = self.loaded_chart_ranking(&ranking)
                            {
                                loaded_chart_rankings.push(loaded);
                            }
                            self.store_ranking(scope, ranking);
                        }
                        Err(error) => {
                            if let Some(slot) = self.scope_slot(scope) {
                                *slot = RankingLoadState::Failed(error);
                            }
                        }
                    }
                }
            }
        }
        loaded_chart_rankings
    }

    fn submit_message_is_error(&self) -> bool {
        matches!(
            &self.submit,
            IrSubmitState::Done { submitted: 0, failed: 0, message: Some(_), .. }
        )
    }

    fn update_submit_timer(&mut self, submitted: u32, failed: u32, error: bool) {
        let attempted = submitted > 0 || failed > 0 || error;
        if !attempted {
            self.ir_connect_begin_at = None;
            self.ir_connect_success_at = None;
            self.ir_connect_fail_at = None;
            return;
        }

        let now = Instant::now();
        self.ir_connect_begin_at.get_or_insert(now);
        if failed > 0 || error {
            self.ir_connect_fail_at = Some(now);
            self.ir_connect_success_at = None;
        } else {
            self.ir_connect_success_at = Some(now);
            self.ir_connect_fail_at = None;
        }
    }

    /// タブ選択を切り替え、未取得ならその scope の取得タスクを起動する。
    pub fn select_tab(&mut self, tab: ResultRankingTab) {
        if !self.supports_tab(tab) {
            return;
        }
        self.active_tab = tab;
        let scope = scope_for_tab(tab);
        if matches!(self.scope_slot(scope), Some(RankingLoadState::NotRequested)) {
            self.request_scope(scope);
        }
    }

    pub fn request_scope(&mut self, scope: IrRankingScope) {
        if !self.query.supports_scope(scope) {
            return;
        }
        if let Some(slot) = self.scope_slot(scope) {
            *slot = RankingLoadState::Loading;
        }
        spawn_ranking_fetch(self.query.clone(), scope, self.sender.clone());
    }

    pub fn supports_tab(&self, tab: ResultRankingTab) -> bool {
        self.query.supports_scope(scope_for_tab(tab))
    }

    /// LR2 results keep their rankings local: no ranking is requested from an IR.
    pub fn is_lr2_local_only(&self) -> bool {
        self.query.target.rule_mode() == RuleMode::Lr2
    }

    pub fn is_course(&self) -> bool {
        matches!(self.query.target, ResultIrTarget::Course { .. })
    }

    /// 既存スキン互換の global ranking snapshot を作る。
    pub fn skin_snapshot(&self) -> bmz_render::scene::ResultIrSnapshot {
        self.skin_snapshot_for_binding(bmz_render::skin::ResultIrScopeBinding::Global)
    }

    /// Result スキンの scope binding に従う snapshot を作る。
    ///
    /// `Global` は beatoraja 互換の既存 ref を常に全体ランキングへ束縛する。
    /// `Active` は BMZ 拡張を宣言したスキンだけが選択中タブを受け取る。
    pub fn skin_snapshot_for_binding(
        &self,
        binding: bmz_render::skin::ResultIrScopeBinding,
    ) -> bmz_render::scene::ResultIrSnapshot {
        use bmz_render::scene::{ResultIrSnapshot, ResultIrState as SkinIrState};
        let tab = match binding {
            bmz_render::skin::ResultIrScopeBinding::Global => ResultRankingTab::Global,
            bmz_render::skin::ResultIrScopeBinding::Active => self.active_tab,
        };
        if !self.supports_tab(tab) {
            return self.with_connect_timers(ResultIrSnapshot::default(), tab);
        }
        let snapshot = match self.state_for_tab(tab) {
            RankingLoadState::NotRequested | RankingLoadState::Loading => {
                ResultIrSnapshot { state: SkinIrState::Loading, ..Default::default() }
            }
            RankingLoadState::Failed(_) if self.chart_restricted => {
                ResultIrSnapshot { state: SkinIrState::Restricted, ..Default::default() }
            }
            RankingLoadState::Failed(_) => {
                ResultIrSnapshot { state: SkinIrState::Failed, ..Default::default() }
            }
            RankingLoadState::Loaded(ranking) => {
                result_ir_ranking_to_skin_snapshot_at(ranking, self.skin_scroll_offset_for(tab))
            }
        };
        self.with_connect_timers(snapshot, tab)
    }

    fn with_connect_timers(
        &self,
        mut snapshot: bmz_render::scene::ResultIrSnapshot,
        tab: ResultRankingTab,
    ) -> bmz_render::scene::ResultIrSnapshot {
        snapshot.connect_begin_ms = self.ir_connect_begin_at.map(elapsed_since_ms);
        snapshot.connect_success_ms = self.ir_connect_success_at.map(elapsed_since_ms);
        snapshot.connect_fail_ms = self.ir_connect_fail_at.map(elapsed_since_ms);
        snapshot.online = true;
        snapshot.provider_name = self.provider_name;
        snapshot.user_name = self.user_name;
        snapshot.scope = match tab {
            ResultRankingTab::Global => bmz_render::scene::ResultIrScope::Global,
            ResultRankingTab::SelfAndRivals => bmz_render::scene::ResultIrScope::Rival,
        };
        snapshot.global_scope_supported = self.supports_tab(ResultRankingTab::Global);
        snapshot.rival_scope_supported = self.supports_tab(ResultRankingTab::SelfAndRivals);
        snapshot
    }

    pub fn active_state(&self) -> &RankingLoadState {
        self.state_for_tab(self.active_tab)
    }

    fn state_for_tab(&self, tab: ResultRankingTab) -> &RankingLoadState {
        match tab {
            ResultRankingTab::Global => &self.global,
            ResultRankingTab::SelfAndRivals => &self.self_and_rivals,
        }
    }

    pub fn set_skin_scroll_rate(&mut self, value: f32) {
        let max = self.skin_scroll_max();
        let offset = ((value.clamp(0.0, 1.0) * max as f32).round() as usize).min(max);
        self.set_skin_scroll_offset(offset);
    }

    /// 表示中の Result IR ランキングを行単位で相対移動する。
    ///
    /// 正は末尾方向、負は先頭方向。実際に表示位置が変わった場合だけ true を返す。
    pub fn scroll_skin_rows(&mut self, rows: i32) -> bool {
        let max = self.skin_scroll_max();
        let stored = self.skin_scroll_offset_for(self.active_tab);
        let current = stored.min(max);
        let next = if rows >= 0 {
            current.saturating_add(rows as usize).min(max)
        } else {
            current.saturating_sub(rows.unsigned_abs() as usize)
        };
        if next == current {
            if stored != current {
                self.set_skin_scroll_offset(current);
            }
            return false;
        }
        self.set_skin_scroll_offset(next);
        true
    }

    fn skin_scroll_max(&self) -> usize {
        match self.active_state() {
            RankingLoadState::Loaded(ranking) => {
                ranking.entries.len().saturating_sub(bmz_render::scene::IR_RANKING_ENTRY_SLOTS)
            }
            _ => 0,
        }
    }

    fn skin_scroll_offset_for(&self, tab: ResultRankingTab) -> usize {
        match tab {
            ResultRankingTab::Global => self.global_skin_scroll_offset,
            ResultRankingTab::SelfAndRivals => self.self_and_rivals_skin_scroll_offset,
        }
    }

    fn set_skin_scroll_offset(&mut self, offset: usize) {
        match self.active_tab {
            ResultRankingTab::Global => self.global_skin_scroll_offset = offset,
            ResultRankingTab::SelfAndRivals => self.self_and_rivals_skin_scroll_offset = offset,
        }
    }

    fn scope_slot(&mut self, scope: IrRankingScope) -> Option<&mut RankingLoadState> {
        match scope {
            IrRankingScope::Global => Some(&mut self.global),
            IrRankingScope::SelfAndRivals => Some(&mut self.self_and_rivals),
            _ => None,
        }
    }

    fn loaded_chart_ranking(
        &self,
        ranking: &ResultIrRanking,
    ) -> Option<ResultIrLoadedChartRanking> {
        let ResultIrTarget::Chart {
            chart_sha256_hex,
            chart_md5_hex,
            total_notes,
            ln_policy,
            double_option,
            rule_mode,
            ..
        } = &self.query.target
        else {
            return None;
        };
        let bms_ir_filter = if self.query.bms_ir_session.is_some() {
            Some(crate::ir::ranking::BmsIrChartFilter {
                md5: chart_md5_hex
                    .as_deref()
                    .map(crate::storage::common::hex_to_hash::<16>)
                    .transpose()
                    .ok()?,
                total_notes: *total_notes,
                ln_policy: *ln_policy,
                double_option: *double_option,
                rule_mode: *rule_mode,
            })
        } else {
            None
        };
        Some(ResultIrLoadedChartRanking {
            bms_ir_session: self.query.bms_ir_session.clone(),
            bms_ir_filter,
            chart_sha256_hex: chart_sha256_hex.clone(),
            ranking: ranking.clone(),
        })
    }
}

mod snapshot;
mod task;

pub use snapshot::ranking_to_ir_snapshot;
pub(crate) use snapshot::{
    chart_ranking_to_result_ir_ranking, course_ranking_to_result_ir_ranking,
    result_ir_ranking_to_skin_snapshot, result_ir_ranking_to_skin_snapshot_at,
};
pub use task::{cached_result_ir_state, spawn_course_result_ir_task, spawn_result_ir_task};

use crate::ir::ranking::fetch_ranking;
#[cfg(test)]
use crate::ir::ranking::result_ranking_limit;
use snapshot::*;
use task::*;
#[cfg(test)]
mod tests {
    /// O16-5: LR2 rankings are local only. A Result of an LR2 chart or course requests no ranking
    /// and shows no failed connection: the skin sees a row without a ranking target.
    #[test]
    fn an_lr2_result_requests_no_ranking_and_shows_no_failure() {
        let targets = [
            ResultIrTarget::Chart {
                played_kaleid: None,
                local_score_id: 1,
                chart_sha256_hex: "chart".to_string(),
                chart_md5_hex: None,
                total_notes: None,
                ln_policy: LnScorePolicy::AutoLn,
                double_option: DoubleOptionScoreBucket::Off,
                rule_mode: RuleMode::Lr2,
            },
            ResultIrTarget::Course {
                entry_kaleid: Vec::new(),
                target: crate::ir::ranking::CourseRankingTarget {
                    library_course_id: None,
                    local_course_score_id: Some(1),
                    double_option: Default::default(),
                    course_hash: "course".to_string(),
                    rian_course_hash_v1: "course".to_string(),
                    bms_ir_course_key: None,
                    gauge: "Class".to_string(),
                    ln_policy: "auto".to_string(),
                    rule_mode: RuleMode::Lr2,
                },
            },
        ];
        for target in targets {
            let (sender, receiver) = channel::<ResultIrEvent>();
            let mut state = ResultIrState {
                local_submission_notice: None,
                submit: IrSubmitState::Sending,
                provider_submissions: Vec::new(),
                global: RankingLoadState::NotRequested,
                self_and_rivals: RankingLoadState::NotRequested,
                active_tab: ResultRankingTab::Global,
                chart_restricted: false,
                ir_connect_begin_at: None,
                ir_connect_success_at: None,
                ir_connect_fail_at: None,
                provider_name: bmz_render::scene::ResultIrRankingName::default(),
                user_name: bmz_render::scene::ResultIrRankingName::default(),
                global_skin_scroll_offset: 0,
                self_and_rivals_skin_scroll_offset: 0,
                source: super::ResultIrSource::Submission,
                query: ResultIrTaskQuery {
                    bms_ir_session: None,
                    profile_root: PathBuf::new(),
                    provider: "bmz-official".to_string(),
                    account_id: "account-1".to_string(),
                    base_url: "https://ir.example.test".to_string(),
                    target,
                },
                sender,
                receiver,
            };
            assert!(state.is_lr2_local_only());
            assert!(!state.supports_tab(ResultRankingTab::Global));
            assert!(!state.supports_tab(ResultRankingTab::SelfAndRivals));
            state.request_scope(IrRankingScope::Global);
            assert!(matches!(state.global, RankingLoadState::NotRequested));
            let snapshot = state.skin_snapshot();
            assert_eq!(snapshot.state, bmz_render::scene::ResultIrState::Offline);
            assert_eq!(snapshot.connect_fail_ms, None);
        }
    }

    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::mpsc::channel;

    use bmz_gameplay::rule::RuleMode;

    use crate::ir::sync::{IrIncludedRanking, IrSyncReport};
    use crate::ir::types::{
        IrCourseRankingBody, IrCourseRankingCourseRef, IrCourseRankingEntry, IrCourseRankingResult,
        IrCourseRankingScore, IrRankingBody, IrRankingChartRef, IrRankingEntry,
        IrRankingPagination, IrRankingPlayer, IrRankingResult, IrRankingScope, IrRankingScore,
        IrRankingSelfRef, IrScopedRankingResponse, IrSubmitResponse,
    };
    use crate::ln_policy::LnScorePolicy;
    use crate::select_options::DoubleOptionScoreBucket;
    use crate::storage::network_db::IrJobKind;

    use super::{
        Instant, IrSubmitState, RankingLoadState, ResultIrEvent, ResultIrIneligibleProvider,
        ResultIrProviderSubmission, ResultIrRanking, ResultIrRankingEntry, ResultIrSource,
        ResultIrState, ResultIrTarget, ResultIrTaskQuery, ResultRankingTab,
        course_ranking_to_result_ir_ranking, included_global_ranking_for_query,
        included_global_ranking_from_response, ranking_to_ir_snapshot,
        result_ir_ranking_to_skin_snapshot_at, result_ranking_limit,
    };

    #[test]
    fn chart_result_ranking_limits_default_to_one_hundred() {
        assert_eq!(result_ranking_limit("bmz-official"), 100);
        assert_eq!(result_ranking_limit(crate::ir::rian_ir::RIAN_IR_PROVIDER), 100);
    }

    #[test]
    fn ranking_snapshot_carries_skin_ranking_rows() {
        let ranking = IrRankingResult {
            all_rules: None,
            chart: IrRankingChartRef { sha256: "abc".to_string() },
            ranking: IrRankingBody {
                scope: IrRankingScope::Global,
                entries: vec![IrRankingEntry {
                    name_prefix: String::new(),
                    record: None,
                    rank: 1,
                    scope_rank: None,
                    player: IrRankingPlayer {
                        id: "player-1".to_string(),
                        display_name: "hyrorre".to_string(),
                    },
                    score: IrRankingScore {
                        score_id: Some("score-1".to_string()),
                        clear: "Perfect".to_string(),
                        ex_score: 46,
                        max_combo: 28,
                        min_bp: 0,
                        min_cb: 0,
                        gauge: Some("Groove".to_string()),
                        arrange_1p: Some("Normal".to_string()),
                        arrange_2p: None,
                        random_seed: None,
                        seed_scheme: None,
                        double_option: None,
                        verification: Some("verified_play".to_string()),
                        judges: None,
                        device_type: None,
                        played_at: None,
                    },
                }],
                clear_rate: Some(100),
                self_summary: Some(IrRankingSelfRef { rank: 1, score_id: None }),
                pagination: Some(IrRankingPagination {
                    limit: 20,
                    offset: 0,
                    total: Some(1),
                    has_more: false,
                }),
            },
        };

        let snapshot = ranking_to_ir_snapshot(&ranking);
        assert_eq!(snapshot.rank, Some(1));
        assert_eq!(snapshot.total_player, Some(1));
        assert_eq!(snapshot.clear_rate, Some(100));
        assert_eq!(snapshot.entries[0].rank, Some(1));
        assert_eq!(snapshot.entries[0].ex_score, Some(46));
        assert_eq!(
            snapshot.entries[0].clear_index,
            Some(i64::from(bmz_core::clear::ClearType::Perfect as u8))
        );
        assert_eq!(snapshot.entries[0].player_name.as_str(), "hyrorre");
    }

    #[test]
    fn course_ranking_snapshot_uses_course_score_fields() {
        let ranking = IrCourseRankingResult {
            all_rules: None,
            course: IrCourseRankingCourseRef { course_hash: "ab".repeat(32) },
            rule: None,
            ranking: IrCourseRankingBody {
                scope: IrRankingScope::Global,
                entries: vec![IrCourseRankingEntry {
                    name_prefix: String::new(),
                    record: None,
                    rank: 2,
                    player: IrRankingPlayer {
                        id: "player-2".to_string(),
                        display_name: "course-player".to_string(),
                    },
                    score: IrCourseRankingScore {
                        course_score_id: "course-score-1".to_string(),
                        clear: "Normal".to_string(),
                        course_clear: true,
                        ex_score: 1234,
                        max_combo: 456,
                        bp: 7,
                        device_type: Some("keyboard".to_string()),
                        played_at: None,
                        verification: Some("signed".to_string()),
                    },
                }],
                self_summary: None,
                pagination: None,
            },
        };

        let display = course_ranking_to_result_ir_ranking(&ranking);

        // Without self / pagination (old servers), the total falls back to the entries.
        assert_eq!((display.self_rank, display.total), (None, Some(1)));
        assert_eq!(display.entries[0].rank, 2);
        assert_eq!(display.entries[0].player_name, "course-player");
        assert_eq!(display.entries[0].ex_score, 1234);
        assert_eq!(display.entries[0].bp, 7);

        let mut ranking = ranking;
        ranking.ranking.entries[0].name_prefix = "[N/s]".into();
        ranking.ranking.entries[0].record = Some(
            serde_json::from_str(r#"{"client_kind":"bmz-lr2","rule_mode":"Lr2Oraja"}"#).unwrap(),
        );
        ranking.ranking.self_summary = Some(IrRankingSelfRef { rank: 31, score_id: None });
        ranking.ranking.pagination =
            Some(IrRankingPagination { limit: 20, offset: 0, total: Some(45), has_more: true });
        let display = course_ranking_to_result_ir_ranking(&ranking);
        assert_eq!((display.self_rank, display.total), (Some(31), Some(45)));
        assert_eq!(display.entries[0].player_name, "[N/s]course-player");
        assert_eq!(display.entries[0].origin.as_deref(), Some("BMZ / LR2oraja"));
    }

    #[test]
    fn ranking_snapshot_scrolls_the_ten_visible_skin_rows() {
        let ranking = ResultIrRanking {
            all_rules: None,
            scope: IrRankingScope::Global,
            entries: (1..=15)
                .map(|rank| ResultIrRankingEntry {
                    origin: None,
                    rank,
                    player_name: format!("player-{rank}"),
                    ex_score: rank * 10,
                    clear: "Normal".to_string(),
                    bp: 0,
                    max_combo: 0,
                })
                .collect(),
            clear_rate: None,
            clear_counts: None,
            self_rank: None,
            previous_rank: Some(18),
            total: Some(15),
        };

        let snapshot = result_ir_ranking_to_skin_snapshot_at(&ranking, 3);

        assert_eq!(snapshot.scroll_offset, 3);
        assert_eq!(snapshot.scroll_max, 5);
        assert_eq!(snapshot.previous_rank, Some(18));
        assert_eq!(snapshot.entries[0].rank, Some(4));
        assert_eq!(snapshot.entries[9].rank, Some(13));
    }

    #[test]
    fn active_tab_uses_its_own_skin_rows_and_scroll_offset() {
        let ranking = |scope, first_rank, count| ResultIrRanking {
            all_rules: None,
            scope,
            entries: (first_rank..first_rank + count)
                .map(|rank| ResultIrRankingEntry {
                    origin: None,
                    rank,
                    player_name: format!("player-{rank}"),
                    ex_score: rank * 10,
                    clear: "Normal".to_string(),
                    bp: 0,
                    max_combo: 0,
                })
                .collect(),
            clear_rate: None,
            clear_counts: None,
            self_rank: None,
            previous_rank: None,
            total: Some(count),
        };
        let (sender, receiver) = channel::<ResultIrEvent>();
        let event_sender = sender.clone();
        let mut state = ResultIrState {
            local_submission_notice: None,
            submit: IrSubmitState::Sending,
            provider_submissions: vec![
                ResultIrProviderSubmission {
                    provider_key: "bmz-official".to_string(),
                    display_name: "BMZ IR".to_string(),
                    primary: true,
                    state: IrSubmitState::Sending,
                    ineligible_reason: None,
                },
                ResultIrProviderSubmission {
                    provider_key: crate::ir::rian_ir::RIAN_IR_PROVIDER.to_string(),
                    display_name: "rianIR".to_string(),
                    primary: false,
                    state: IrSubmitState::Sending,
                    ineligible_reason: None,
                },
            ],
            global: RankingLoadState::Loaded(ranking(IrRankingScope::Global, 1, 15)),
            self_and_rivals: RankingLoadState::Loaded(ranking(
                IrRankingScope::SelfAndRivals,
                101,
                12,
            )),
            active_tab: ResultRankingTab::Global,
            chart_restricted: false,
            ir_connect_begin_at: None,
            ir_connect_success_at: None,
            ir_connect_fail_at: None,
            provider_name: bmz_render::scene::ResultIrRankingName::default(),
            user_name: bmz_render::scene::ResultIrRankingName::default(),
            global_skin_scroll_offset: 3,
            self_and_rivals_skin_scroll_offset: 1,
            source: super::ResultIrSource::Submission,
            query: ResultIrTaskQuery {
                bms_ir_session: None,
                profile_root: PathBuf::new(),
                provider: "bmz-official".to_string(),
                account_id: "account-1".to_string(),
                base_url: "https://ir.example.test".to_string(),
                target: ResultIrTarget::Chart {
                    played_kaleid: None,
                    local_score_id: 1,
                    chart_sha256_hex: "chart".to_string(),
                    chart_md5_hex: None,
                    total_notes: None,
                    ln_policy: LnScorePolicy::AutoLn,
                    double_option: DoubleOptionScoreBucket::Off,
                    rule_mode: RuleMode::Beatoraja,
                },
            },
            sender,
            receiver,
        };

        assert_eq!(state.skin_snapshot().entries[0].rank, Some(4));

        state.active_tab = ResultRankingTab::SelfAndRivals;
        // 既存スキンの standard ref は active tab が変わっても global のまま。
        assert_eq!(state.skin_snapshot().entries[0].rank, Some(4));
        assert_eq!(
            state.skin_snapshot_for_binding(bmz_render::skin::ResultIrScopeBinding::Active).entries
                [0]
            .rank,
            Some(102)
        );

        state.set_skin_scroll_rate(1.0);
        assert_eq!(
            state
                .skin_snapshot_for_binding(bmz_render::skin::ResultIrScopeBinding::Active)
                .scroll_offset,
            2
        );
        state.active_tab = ResultRankingTab::Global;
        assert_eq!(state.skin_snapshot().scroll_offset, 3);

        assert!(state.scroll_skin_rows(1));
        assert_eq!(state.skin_snapshot().scroll_offset, 4);
        assert!(state.scroll_skin_rows(-100));
        assert_eq!(state.skin_snapshot().scroll_offset, 0);
        assert!(!state.scroll_skin_rows(-1));

        state.global = RankingLoadState::Loading;
        assert!(!state.scroll_skin_rows(1));
        assert_eq!(state.skin_snapshot().scroll_offset, 0);

        event_sender
            .send(ResultIrEvent::Ranking {
                provider: crate::ir::rian_ir::RIAN_IR_PROVIDER.to_string(),
                scope: IrRankingScope::Global,
                result: Ok(ranking(IrRankingScope::Global, 201, 1)),
            })
            .unwrap();
        event_sender
            .send(ResultIrEvent::Submit {
                provider: crate::ir::rian_ir::RIAN_IR_PROVIDER.to_string(),
                submitted: 1,
                failed: 0,
                message: None,
            })
            .unwrap();

        assert!(state.poll().is_empty());
        assert!(matches!(state.global, RankingLoadState::Loading));
        assert_eq!(state.submit, IrSubmitState::Sending);
        assert_eq!(
            state.provider_submissions[1].state,
            IrSubmitState::Done { submitted: 1, failed: 0, message: None }
        );

        event_sender
            .send(ResultIrEvent::Ranking {
                provider: "bmz-official".to_string(),
                scope: IrRankingScope::Global,
                result: Ok(ResultIrRanking {
                    all_rules: None,
                    self_rank: Some(100),
                    ..ranking(IrRankingScope::Global, 1, 100)
                }),
            })
            .unwrap();
        let loaded = state.poll();
        assert_eq!(loaded.len(), 1);
        assert!(matches!(state.global, RankingLoadState::Loaded(_)));
        assert_eq!(state.skin_snapshot().entries[0].rank, Some(91));
        assert_eq!(state.skin_snapshot().entries[9].rank, Some(100));

        state.scroll_skin_rows(-1);
        event_sender
            .send(ResultIrEvent::Ranking {
                provider: "bmz-official".to_string(),
                scope: IrRankingScope::Global,
                result: Ok(ResultIrRanking {
                    all_rules: None,
                    self_rank: Some(50),
                    ..ranking(IrRankingScope::Global, 1, 100)
                }),
            })
            .unwrap();
        state.poll();
        assert_eq!(state.skin_snapshot().scroll_offset, 89);

        // 譜面のブロックで送信が拒否されると、ランキング取得失敗は制限中として渡す。
        let send_rejection = |code: &str| {
            event_sender
                .send(ResultIrEvent::Submit {
                    provider: "bmz-official".to_string(),
                    submitted: 0,
                    failed: 1,
                    message: Some(format!("job 1: BMZ IR score submission failed: 403 [{code}]")),
                })
                .unwrap();
            event_sender
                .send(ResultIrEvent::Ranking {
                    provider: "bmz-official".to_string(),
                    scope: IrRankingScope::Global,
                    result: Err("BMZ IR ranking failed: 404".to_string()),
                })
                .unwrap();
        };
        send_rejection("CHART_BLOCKED");
        state.poll();
        assert_eq!(state.skin_snapshot().state, bmz_render::scene::ResultIrState::Restricted);
        // アカウント単位の制限は譜面のBANではないため、従来どおり取得失敗。
        send_rejection("ACCOUNT_SUSPENDED");
        state.poll();
        assert_eq!(state.skin_snapshot().state, bmz_render::scene::ResultIrState::Failed);
    }

    fn cached_state() -> ResultIrState {
        use crate::config::profile_config::{
            IrConfig, IrProviderConfig, IrProviderRoleConfig, IrSendPolicyConfig,
        };
        let ir_config = IrConfig {
            primary_provider: "bmz-official".to_string(),
            providers: vec![IrProviderConfig {
                provider: "bmz-official".to_string(),
                provider_key: "bmz-official".to_string(),
                base_url: "http://localhost:0".to_string(),
                enabled: true,
                account_display_name: "Player".to_string(),
                account_id: "account-1".to_string(),
                send_policy: IrSendPolicyConfig::default(),
                role: IrProviderRoleConfig::default(),
                last_login_at: None,
                last_success_at: None,
            }],
            ..IrConfig::default()
        };
        super::cached_result_ir_state(
            PathBuf::new(),
            &ir_config,
            "chart".to_string(),
            None,
            None,
            LnScorePolicy::AutoLn,
            DoubleOptionScoreBucket::Off,
            RuleMode::Beatoraja,
            bmz_chart::kaleid::KaleidProvenance::imported(),
        )
        .unwrap()
    }

    /// 送信を待っている通常プレイのResult IR state。primaryは `bmz-official`。
    fn submission_state(rows: &[(&str, bool)]) -> ResultIrState {
        let mut state = cached_state();
        state.source = ResultIrSource::Submission;
        state.submit = IrSubmitState::Sending;
        state.global = RankingLoadState::NotRequested;
        state.ir_connect_begin_at = Some(Instant::now());
        state.provider_submissions = rows
            .iter()
            .map(|(provider_key, primary)| ResultIrProviderSubmission {
                provider_key: provider_key.to_string(),
                display_name: provider_key.to_string(),
                primary: *primary,
                state: IrSubmitState::Sending,
                ineligible_reason: None,
            })
            .collect();
        state
    }

    fn ineligible(provider_key: &str, reason: &str) -> ResultIrIneligibleProvider {
        ResultIrIneligibleProvider {
            provider_key: provider_key.to_string(),
            reason: reason.to_string(),
        }
    }

    fn send_submit(state: &ResultIrState, provider: &str, failed: u32, message: Option<&str>) {
        state
            .sender
            .send(ResultIrEvent::Submit {
                provider: provider.to_string(),
                submitted: 0,
                failed,
                message: message.map(str::to_string),
            })
            .unwrap();
    }

    #[test]
    fn ineligible_reasons_survive_jobless_results_without_changing_primary_timers() {
        let rian = crate::ir::rian_ir::RIAN_IR_PROVIDER;
        let rows = [("bmz-official", true), (rian, false), ("bms-ir", false)];
        let mut with_reasons = submission_state(&rows);
        let mut without_reasons = submission_state(&rows);
        with_reasons.apply_local_submission_outcome(
            None,
            &[ineligible("bmz-official", "primary reason"), ineligible(rian, "rian reason")],
        );
        without_reasons.apply_local_submission_outcome(None, &[]);

        let reasons = |state: &ResultIrState| {
            state
                .provider_submissions
                .iter()
                .map(|submission| submission.ineligible_reason().map(str::to_string))
                .collect::<Vec<_>>()
        };
        let expected =
            vec![Some("primary reason".to_string()), Some("rian reason".to_string()), None];
        assert_eq!(reasons(&with_reasons), expected);
        assert_eq!(with_reasons.local_submission_notice, None);
        assert_eq!(with_reasons.submit, IrSubmitState::Sending);
        assert!(with_reasons.ir_connect_begin_at.is_some());

        // jobの無いproviderは 0/0 で終わる。状態の読み取りに失敗した場合はメッセージが付く。
        // BMS-IRは送信ポリシーで送らなかった想定で、理由は付かない（送信対象なし）。
        for state in [&mut with_reasons, &mut without_reasons] {
            send_submit(state, "bmz-official", 0, None);
            send_submit(state, rian, 0, Some("failed to read IR submission status: locked"));
            send_submit(state, "bms-ir", 0, None);
            state.poll();
        }
        assert_eq!(reasons(&with_reasons), expected);
        assert!(reasons(&without_reasons).iter().all(Option::is_none));

        // primaryのスキン向けの送信状態とIR接続timerは、理由の有無で変わらない。
        assert_eq!(with_reasons.submit, without_reasons.submit);
        assert_eq!(
            with_reasons.submit,
            IrSubmitState::Done { submitted: 0, failed: 0, message: None }
        );
        let timers = |state: &ResultIrState| {
            let snapshot = state.skin_snapshot();
            [
                snapshot.connect_begin_ms.is_some(),
                snapshot.connect_success_ms.is_some(),
                snapshot.connect_fail_ms.is_some(),
            ]
        };
        assert_eq!(timers(&with_reasons), timers(&without_reasons));
        assert_eq!(timers(&with_reasons), [false; 3]);
    }

    #[test]
    fn job_results_replace_ineligible_reasons_and_unlisted_providers_use_the_notice() {
        let rian = crate::ir::rian_ir::RIAN_IR_PROVIDER;
        let mut state = submission_state(&[("bmz-official", true), (rian, false)]);
        state.apply_local_submission_outcome(
            Some("local error".to_string()),
            &[
                ineligible(rian, "rian reason"),
                ineligible("bms-ir", "bms reason"),
                ineligible("custom", "custom reason"),
            ],
        );
        assert_eq!(
            state.local_submission_notice.as_deref(),
            Some(
                "local error
bms reason
custom reason"
            )
        );
        assert_eq!(state.provider_submissions[1].ineligible_reason(), Some("rian reason"));

        // 実際の送信結果が届いた場合は、その結果を表示する。
        send_submit(&state, rian, 1, Some("HTTP 500"));
        state.poll();
        assert_eq!(state.provider_submissions[1].ineligible_reason(), None);
        assert_eq!(state.submit, IrSubmitState::Sending);

        let mut state = submission_state(&[("bmz-official", true)]);
        state.apply_local_submission_outcome(None, &[ineligible("bms-ir", "bms reason")]);
        assert_eq!(state.local_submission_notice.as_deref(), Some("bms reason"));
        assert!(state.provider_submissions[0].ineligible_reason().is_none());
    }

    fn ranking_with_rank(scope: IrRankingScope, rank: u32, count: u32) -> ResultIrRanking {
        ResultIrRanking {
            all_rules: None,
            scope,
            entries: (1..=count)
                .map(|rank| ResultIrRankingEntry {
                    origin: None,
                    rank,
                    player_name: format!("player-{rank}"),
                    ex_score: 1000 - rank,
                    clear: "Normal".to_string(),
                    bp: 0,
                    max_combo: 0,
                })
                .collect(),
            clear_rate: None,
            clear_counts: None,
            self_rank: Some(rank),
            previous_rank: None,
            total: Some(count),
        }
    }

    #[test]
    fn bms_ir_result_keeps_global_when_rival_view_changes_in_either_order() {
        for global_first in [true, false] {
            let mut state = cached_state();
            state.query.bms_ir_session = Some(Default::default());
            let mut global = ranking_with_rank(IrRankingScope::Global, 5, 9);
            global.all_rules = Some(serde_json::from_str(r#"{"applied":true}"#).unwrap());
            let mut rivals = ranking_with_rank(IrRankingScope::SelfAndRivals, 1, 2);
            rivals.all_rules = Some(serde_json::from_str(r#"{"applied":false}"#).unwrap());
            let mut rows = [global, rivals];
            if !global_first {
                rows.reverse();
            }
            for row in rows {
                state.store_ranking(row.scope, row);
            }
            assert!(matches!(state.global, RankingLoadState::Loaded(_)));
            assert!(matches!(state.self_and_rivals, RankingLoadState::Failed(_)));
        }
    }

    #[test]
    fn cached_result_shows_select_ranking_without_submitting() {
        use crate::screens::select_ir::SelectIrResultLookup;
        let mut state = cached_state();
        assert!(state.awaiting_select_cache());
        assert!(state.provider_submissions.is_empty());
        let snapshot = state.skin_snapshot();
        assert_eq!(snapshot.state, bmz_render::scene::ResultIrState::Loading);
        assert_eq!(snapshot.connect_begin_ms, None);

        // 選曲側の取得中は待ち続ける。
        state.apply_select_cache(SelectIrResultLookup::Loading);
        assert!(state.awaiting_select_cache());

        state.apply_select_cache(SelectIrResultLookup::Loaded(Box::new(
            crate::screens::select_ir::SelectIrResultRankings {
                global: ranking_with_rank(IrRankingScope::Global, 20, 30),
                self_and_rivals: Some(ranking_with_rank(IrRankingScope::SelfAndRivals, 2, 3)),
            },
        )));
        assert!(!state.awaiting_select_cache());
        let snapshot = state.skin_snapshot();
        assert_eq!(snapshot.state, bmz_render::scene::ResultIrState::Loaded);
        assert_eq!(snapshot.rank, Some(20));
        // 通常のリザルトと同じく、自分の順位が見える位置から表示する。
        assert_eq!(snapshot.scroll_offset, 15);
        assert_eq!(
            (snapshot.connect_begin_ms, snapshot.connect_success_ms, snapshot.connect_fail_ms),
            (None, None, None)
        );
        assert!(matches!(state.self_and_rivals, RankingLoadState::Loaded(_)));

        // 確定後に届いた参照結果では上書きしない。
        state.apply_select_cache(SelectIrResultLookup::Failed);
        assert!(matches!(state.global, RankingLoadState::Loaded(_)));

        let mut failed = cached_state();
        failed.apply_select_cache(SelectIrResultLookup::Failed);
        assert_eq!(failed.skin_snapshot().state, bmz_render::scene::ResultIrState::Failed);
    }

    #[tokio::test]
    async fn unsaved_bms_ir_result_checks_the_played_chart_on_cache_miss() {
        use std::time::Duration;

        use crate::config::profile_config::{IrConfig, IrProviderConfig};
        use crate::screens::select_ir::SelectIrResultLookup;

        let profile = tempfile::tempdir().unwrap();
        let mut provider = IrProviderConfig::bms_ir();
        provider.provider_key.clone_from(&provider.provider);
        provider.enabled = true;
        let config = IrConfig {
            primary_provider: provider.provider_key.clone(),
            providers: vec![provider],
            ..IrConfig::default()
        };
        for has_hln in [false, true] {
            let mut provenance = bmz_chart::kaleid::KaleidProvenance::imported();
            provenance.source.hln = has_hln;
            let mut state = super::cached_result_ir_state(
                profile.path().to_path_buf(),
                &config,
                "ab".repeat(32),
                None,
                None,
                LnScorePolicy::AutoLn,
                DoubleOptionScoreBucket::Off,
                RuleMode::Beatoraja,
                provenance,
            )
            .unwrap();
            state.apply_select_cache(SelectIrResultLookup::Unavailable);
            let event = tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    match state.receiver.try_recv() {
                        Ok(event) => break event,
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        Err(error) => panic!("{error}"),
                    }
                }
            })
            .await
            .unwrap();
            let ResultIrEvent::Ranking { result, .. } = event else {
                panic!("expected a ranking response");
            };
            let error = result.unwrap_err();
            if has_hln {
                assert!(error.contains("HLN"), "{error}");
            } else {
                // Eligibility passed and the request reached the normal auth path.
                assert!(error.contains("not signed in"), "{error}");
            }
            assert!(!profile.path().join("score.db").exists());
        }
    }

    #[test]
    fn cached_result_does_not_write_its_own_fetch_back_to_select_cache() {
        let mut state = cached_state();
        state.source = super::ResultIrSource::SelectCache { resolved: true };
        state
            .sender
            .send(ResultIrEvent::Ranking {
                provider: "bmz-official".to_string(),
                scope: IrRankingScope::Global,
                result: Ok(ranking_with_rank(IrRankingScope::Global, 1, 3)),
            })
            .unwrap();

        assert!(state.poll().is_empty());
        assert!(matches!(state.global, RankingLoadState::Loaded(_)));
    }

    #[test]
    fn included_global_ranking_uses_only_current_result_attempt() {
        let query = ResultIrTaskQuery {
            bms_ir_session: None,
            profile_root: PathBuf::new(),
            provider: "bmz-official".to_string(),
            account_id: "account-1".to_string(),
            base_url: "https://ir.example.test".to_string(),
            target: ResultIrTarget::Chart {
                played_kaleid: None,
                local_score_id: 2,
                chart_sha256_hex: "current".to_string(),
                chart_md5_hex: None,
                total_notes: None,
                ln_policy: LnScorePolicy::AutoLn,
                double_option: DoubleOptionScoreBucket::Off,
                rule_mode: RuleMode::Beatoraja,
            },
        };
        let report = IrSyncReport {
            processed: 1,
            folder_held: 0,
            folder_held_before_send: 0,
            submitted: 1,
            failed: 0,
            messages: Vec::new(),
            failures: Vec::new(),
            included_rankings: vec![
                IrIncludedRanking {
                    provider: "bmz-official".to_string(),
                    account_id: "account-1".to_string(),
                    kind: IrJobKind::Score,
                    local_score_id: 1,
                    previous_rank: None,
                    ranking: IrRankingResult {
                        all_rules: None,
                        chart: IrRankingChartRef { sha256: "current".to_string() },
                        ranking: IrRankingBody {
                            scope: IrRankingScope::Global,
                            entries: Vec::new(),
                            clear_rate: Some(25),
                            self_summary: None,
                            pagination: None,
                        },
                    },
                },
                IrIncludedRanking {
                    provider: "bmz-official".to_string(),
                    account_id: "account-1".to_string(),
                    kind: IrJobKind::Course,
                    local_score_id: 2,
                    previous_rank: None,
                    ranking: IrRankingResult {
                        all_rules: None,
                        chart: IrRankingChartRef { sha256: "current".to_string() },
                        ranking: IrRankingBody {
                            scope: IrRankingScope::Global,
                            entries: Vec::new(),
                            clear_rate: Some(50),
                            self_summary: None,
                            pagination: None,
                        },
                    },
                },
                IrIncludedRanking {
                    provider: "bmz-official".to_string(),
                    account_id: "account-1".to_string(),
                    kind: IrJobKind::Score,
                    local_score_id: 2,
                    previous_rank: Some(9),
                    ranking: IrRankingResult {
                        all_rules: None,
                        chart: IrRankingChartRef { sha256: "current".to_string() },
                        ranking: IrRankingBody {
                            scope: IrRankingScope::Global,
                            entries: Vec::new(),
                            clear_rate: Some(75),
                            self_summary: None,
                            pagination: Some(IrRankingPagination {
                                limit: 20,
                                offset: 0,
                                total: Some(2),
                                has_more: false,
                            }),
                        },
                    },
                },
            ],
        };

        let ranking = included_global_ranking_for_query(&query, &report).unwrap();

        assert_eq!(ranking.scope, IrRankingScope::Global);
        assert_eq!(ranking.clear_rate, Some(75));
        assert_eq!(ranking.previous_rank, Some(9));
        assert_eq!(ranking.total, Some(2));

        let mut query = query;
        let mut report = report;
        query.provider = "bms-ir".into();
        report.included_rankings.last_mut().unwrap().provider = query.provider.clone();
        assert!(included_global_ranking_for_query(&query, &report).is_none());
        let url = "https://result-ranking.test";
        crate::ir::bms_ir::RankingSession::logged_in(&url.parse().unwrap(), 123, true);
        query.bms_ir_session = crate::ir::bms_ir::RankingSession::current(url, "123");
        assert!(included_global_ranking_for_query(&query, &report).is_none());
        report.included_rankings.last_mut().unwrap().ranking.all_rules =
            Some(serde_json::from_str(r#"{"applied":false}"#).unwrap());
        assert!(included_global_ranking_for_query(&query, &report).is_none());
    }

    #[test]
    fn stored_submission_response_restores_previous_rank_for_current_attempt() {
        let query = ResultIrTaskQuery {
            bms_ir_session: None,
            profile_root: PathBuf::new(),
            provider: "bmz-official".to_string(),
            account_id: "account-1".to_string(),
            base_url: "https://ir.example.test".to_string(),
            target: ResultIrTarget::Chart {
                played_kaleid: None,
                local_score_id: 2,
                chart_sha256_hex: "current".to_string(),
                chart_md5_hex: None,
                total_notes: None,
                ln_policy: LnScorePolicy::AutoLn,
                double_option: DoubleOptionScoreBucket::Off,
                rule_mode: RuleMode::Beatoraja,
            },
        };
        let response = IrSubmitResponse {
            accepted: true,
            score_id: Some("remote-2".to_string()),
            best_updated: true,
            previous_best: None,
            rankings: BTreeMap::from([(
                IrRankingScope::Global,
                IrScopedRankingResponse {
                    succeeded: true,
                    previous_rank: Some(9),
                    data: Some(IrRankingResult {
                        all_rules: None,
                        chart: IrRankingChartRef { sha256: "current".to_string() },
                        ranking: IrRankingBody {
                            scope: IrRankingScope::Global,
                            entries: Vec::new(),
                            clear_rate: Some(75),
                            self_summary: None,
                            pagination: None,
                        },
                    }),
                    error: None,
                },
            )]),
        };

        let ranking = included_global_ranking_from_response(&query, &response).unwrap();

        assert_eq!(ranking.previous_rank, Some(9));
        assert_eq!(ranking.clear_rate, Some(75));

        let mut query = query;
        query.provider = "bms-ir".into();
        let url = "https://stored-ranking.test";
        for all_rules in [true, false] {
            crate::ir::bms_ir::RankingSession::logged_in(&url.parse().unwrap(), 123, all_rules);
            query.bms_ir_session = crate::ir::bms_ir::RankingSession::current(url, "123");
            assert_eq!(
                included_global_ranking_from_response(&query, &response).is_some(),
                !all_rules
            );
        }
    }

    #[test]
    fn chart_result_target_rejects_previous_retry_with_same_chart_hash() {
        let target = ResultIrTarget::Chart {
            played_kaleid: None,
            local_score_id: 42,
            chart_sha256_hex: "same-chart".to_string(),
            chart_md5_hex: None,
            total_notes: None,
            ln_policy: LnScorePolicy::AutoLn,
            double_option: DoubleOptionScoreBucket::Off,
            rule_mode: RuleMode::Beatoraja,
        };

        assert!(target.matches_chart_result(
            42,
            "same-chart",
            LnScorePolicy::AutoLn,
            DoubleOptionScoreBucket::Off,
            RuleMode::Beatoraja,
        ));
        assert!(!target.matches_chart_result(
            41,
            "same-chart",
            LnScorePolicy::AutoLn,
            DoubleOptionScoreBucket::Off,
            RuleMode::Beatoraja,
        ));
    }
}
