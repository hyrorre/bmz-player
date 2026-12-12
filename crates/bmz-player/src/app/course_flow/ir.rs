use super::*;

pub(super) struct EnqueueIrCourseJobRequest<'a> {
    pub(super) bokutachi_dan: &'a anyhow::Result<crate::ir::bokutachi::dan::DanPlay>,
    pub(super) course_id: i64,
    pub(super) course_score_id: i64,
    pub(super) course_result: &'a crate::screens::course_session::CourseResultSummary,
    pub(super) rule_mode: bmz_gameplay::rule::RuleMode,
    pub(super) device_type: Option<bmz_core::input::InputDeviceKind>,
    pub(super) gauge: &'a str,
    pub(super) played_at: i64,
    pub(super) arrange: &'a str,
    pub(super) random_seed: Option<i64>,
}

impl WinitApp {
    pub(super) fn course_folder_ir_disabled(
        &self,
        charts: &[crate::ir::folder_privacy::CourseIrChart],
    ) -> bool {
        crate::ir::folder_privacy::FolderPrivacy::load(&self.boot.profile_paths.root_dir)
            .and_then(|policy| policy.blocks_course(&self.boot.library_db, charts))
            .unwrap_or(true)
    }

    pub(super) fn course_kaleid_provenance(
        &self,
        result: &crate::screens::course_session::CourseResultSummary,
    ) -> Vec<bmz_chart::kaleid::KaleidProvenance> {
        let Some((_, identity)) = self.course_identity_with_stored(result.course_id) else {
            return Vec::new();
        };
        identity
            .chart_sha256s
            .iter()
            .enumerate()
            .map(|(index, _hash)| {
                if let Some(summary) = result.entry_summaries.get(index) {
                    return self
                        .boot
                        .score_db
                        .kaleid_evidence(summary.score_history_id)
                        .ok()
                        .flatten()
                        .map(|evidence| evidence.provenance)
                        .unwrap_or_default();
                }
                // Library scans can select another static RANDOM branch. Only the
                // source import with this attempt's seed establishes IR eligibility.
                result
                    .stage_charts
                    .get(index)
                    .and_then(|stage| stage.kaleid.clone())
                    .unwrap_or_else(|| bmz_chart::kaleid::KaleidProvenance {
                        diagnostics: vec!["unplayed course stage provenance unavailable".into()],
                        ..Default::default()
                    })
            })
            .collect()
    }

    /// コース定義から IR / score.db 用の identity (course_hash + charts sha256 +
    /// canonical constraints) を解決する。未解決の譜面 (sha256 不明) がある
    /// コースは score 保存 / IR 送信対象外。
    pub(super) fn course_identity_with_stored(
        &self,
        course_id: i64,
    ) -> Option<(
        crate::storage::library_db::StoredCourse,
        crate::ir::course_payload::IrCourseIdentity,
    )> {
        let stored = self
            .boot
            .library_db
            .list_courses()
            .ok()?
            .into_iter()
            .find(|course| course.id == course_id)?;
        let identity =
            crate::ir::course_payload::course_identity_from_stored(&self.boot.library_db, &stored)?;
        Some((stored, identity))
    }

    pub(super) fn course_result_ir_target(
        &self,
    ) -> Option<(String, String, Option<String>, String, String, bmz_gameplay::rule::RuleMode)>
    {
        let course = self.result.finished_course.as_ref()?;
        if course.folder_ir_disabled {
            return None;
        }
        let course_hash = self.result.finished_course_hash.clone()?;
        let rian_course_hash_v1 = self.result.finished_course_rian_hash_v1.clone()?;
        let bms_ir_course_key = self.result.finished_course_bms_ir_key.clone();
        let gauge = course.final_gauge_type.as_str().to_string();
        let ln_policy = course.ln_policy.as_str().to_string();
        Some((
            course_hash,
            rian_course_hash_v1,
            bms_ir_course_key,
            gauge,
            ln_policy,
            course.rule_mode,
        ))
    }

    pub(super) fn start_result_ir_for_finished_play(&mut self, finished: &FinishedPlaySession) {
        if finished.summary.folder_ir_disabled || finished.stored.score_history_id <= 0 {
            return;
        }
        let chart_sha256_hex = crate::storage::common::hash_to_hex(&finished.result.chart_sha256);
        if self.result.result_ir.as_ref().is_some_and(|state| {
            state.matches_chart_result(
                finished.stored.score_history_id,
                &chart_sha256_hex,
                finished.ln_policy,
                finished.double_option,
                finished.rule_mode,
            )
        }) {
            return;
        }
        self.result.result_ir = crate::screens::result_ir::spawn_result_ir_task(
            &self.boot.profile_paths,
            self.boot.app_paths.logs_dir.clone(),
            &self.boot.profile_config.ir,
            finished.stored.score_history_id,
            chart_sha256_hex,
            finished.summary.chart_md5.as_ref().map(|md5| crate::storage::common::hash_to_hex(md5)),
            finished.ln_policy,
            finished.double_option,
            finished.rule_mode,
            self.bokutachi_result_ranking_game(finished),
        );
        if let Some(state) = self.result.result_ir.as_mut() {
            state.apply_local_submission_outcome(
                finished.summary.ir_last_error.clone(),
                &finished.summary.ir_ineligible,
            );
        }
    }

    /// コーススコアの IR 送信ジョブを enqueue する。IR 未設定 / 定義未解決なら no-op。
    ///
    /// providerの受入条件で送信しなかったproviderと理由を返す。Result IRの表示に使う。
    pub(super) fn enqueue_ir_course_job(
        &mut self,
        request: EnqueueIrCourseJobRequest<'_>,
    ) -> Vec<crate::screens::result_ir::ResultIrIneligibleProvider> {
        let EnqueueIrCourseJobRequest {
            bokutachi_dan,
            course_id,
            course_score_id,
            course_result,
            rule_mode,
            device_type,
            gauge,
            played_at,
            arrange,
            random_seed,
        } = request;
        if rule_mode == bmz_gameplay::rule::RuleMode::Lr2 {
            return Vec::new();
        }
        // Independent of every single-score policy and of other providers'
        // generic course payloads. Use the captured attempt, not a library reread.
        for provider in
            self.boot.profile_config.ir.providers.iter().filter(|p| {
                p.enabled && !p.base_url.is_empty() && crate::ir::bokutachi::is_config(p)
            })
        {
            let outcome = (|| -> anyhow::Result<()> {
                let provider_key = crate::ir::provider_key::configured_provider_key(provider)
                    .context("Bokutachi dan: missing configured provider key")?;
                let Some(payload) = crate::ir::bokutachi::dan::DanJob::new(
                    provider,
                    course_score_id,
                    bokutachi_dan,
                )?
                else {
                    return Ok(());
                };
                self.boot.network_db.enqueue_ir_score_job(
                    &crate::storage::network_db::NewIrScoreJob {
                        provider: provider_key.to_string(),
                        account_id: provider.account_id.clone(),
                        kind: crate::storage::network_db::IrJobKind::Course,
                        local_score_id: course_score_id,
                        chart_sha256: course_result
                            .entry_summaries
                            .first()
                            .and_then(|s| s.chart_sha256)
                            .unwrap_or([0; 32]),
                        ln_policy: course_result.ln_policy,
                        payload_json: serde_json::to_string(&payload)?,
                        now: played_at,
                    },
                )?;
                Ok(())
            })();
            if let Err(error) = outcome {
                tracing::warn!(%error, course_score_id, "failed to enqueue Bokutachi class update");
            }
        }
        let mut ineligible = Vec::new();
        let mut record_ineligible = |provider: &crate::config::profile_config::IrProviderConfig,
                                     reason: String| {
            if let Some(provider_key) = crate::ir::provider_key::configured_provider_key(provider) {
                ineligible.push(crate::screens::result_ir::ResultIrIneligibleProvider {
                    provider_key: provider_key.to_string(),
                    reason,
                });
            }
        };
        let mut enabled = Vec::new();
        for provider in self.boot.profile_config.ir.providers.iter().filter(|provider| {
            provider.enabled
                && !provider.base_url.is_empty()
                && !crate::ir::bokutachi::is_config(provider)
        }) {
            match course_provider_block_reason(
                provider,
                self.boot.profile_config.play.ln_mode_policy,
                self.select.double_option,
                rule_mode,
            ) {
                Some(reason) => record_ineligible(provider, reason.to_string()),
                None => enabled.push(provider.clone()),
            }
        }
        if enabled.is_empty() {
            return ineligible;
        }
        let Some((stored, identity)) = self.course_identity_with_stored(course_id) else {
            tracing::info!(course_id, "course has unresolved charts; skipping IR submission");
            return ineligible;
        };
        if !stored.definition.release {
            tracing::info!(course_id, "course IR submission is disabled");
            for provider in &enabled {
                record_ineligible(
                    provider,
                    "course IR submission is disabled for this course".to_string(),
                );
            }
            return ineligible;
        }
        // A local course score ID can be reused by another profile or machine.
        // Generate once per attempt. The queued payload owns the key for retries.
        let idempotency_key = match crate::ir::payload::new_course_idempotency_key() {
            Ok(key) => key,
            Err(error) => {
                tracing::error!(%error, course_score_id, "failed to create IR course submission");
                for provider in &enabled {
                    record_ineligible(provider, error.to_string());
                }
                return ineligible;
            }
        };
        let definition = &identity.definition;
        let ln_policy = course_result.ln_policy.as_str().to_string();
        let mut payload = crate::ir::course_payload::build_course_submission(
            definition,
            course_result,
            &crate::ir::course_payload::IrCourseSubmissionContext {
                played_at,
                ln_policy: ln_policy.clone(),
                rule_mode: rule_mode.as_str().to_string(),
                gauge: gauge.to_string(),
                device_type: device_type.unwrap_or(bmz_core::input::InputDeviceKind::Keyboard),
                arrange: arrange.to_string(),
                random_seed,
                idempotency_key,
                bms_ir_course_key: identity.bms_ir_course_key.clone(),
            },
        );
        let provenance = self.course_kaleid_provenance(course_result);
        payload["play_options"]["entry_kaleid"] = serde_json::json!(provenance);
        let Ok(payload_json) = serde_json::to_string(&payload) else {
            return ineligible;
        };
        let first_chart = definition
            .charts
            .first()
            .and_then(|sha| crate::storage::common::hex_to_hash::<32>(sha).ok())
            .unwrap_or([0; 32]);
        let ln_policy = course_result.ln_policy;
        for provider in enabled {
            if let Err(error) = crate::ir::kaleid::ensure_course_supported(&provider, &payload) {
                tracing::info!(provider = %provider.provider, %error, "course IR unavailable; local result retained");
                record_ineligible(&provider, error.to_string());
                continue;
            }
            let Some(provider_key) = crate::ir::provider_key::configured_provider_key(&provider)
            else {
                tracing::warn!(
                    provider = provider.provider,
                    "skipping IR course job because provider_key is missing; log in again"
                );
                continue;
            };
            if let Err(error) = self.boot.network_db.enqueue_ir_score_job(
                &crate::storage::network_db::NewIrScoreJob {
                    provider: provider_key.to_string(),
                    account_id: provider.account_id.clone(),
                    kind: crate::storage::network_db::IrJobKind::Course,
                    local_score_id: course_score_id,
                    chart_sha256: first_chart,
                    ln_policy,
                    payload_json: payload_json.clone(),
                    now: played_at,
                },
            ) {
                tracing::warn!(provider = provider.provider, provider_key, %error, "failed to enqueue IR course job");
            }
        }
        ineligible
    }

    pub(super) fn update_course_replay_slots(
        &mut self,
        course_hash: &str,
        ln_policy: crate::ln_policy::LnScorePolicy,
        rule_mode: bmz_gameplay::rule::RuleMode,
        course_score_id: i64,
        played_at: i64,
        ex_score: u32,
        bp: u32,
        max_combo: u32,
        clear_rank: u8,
    ) -> [bool; 4] {
        let slot_rules = self.boot.profile_config.replay.slot_rules;
        let candidate = crate::storage::play_result::CandidateMetrics {
            ex_score,
            bp,
            cb: bp,
            max_combo,
            clear_rank,
        };
        let mut saved_slots = [false; 4];
        for (slot_index, &rule) in slot_rules.iter().enumerate() {
            let slot = slot_index as u8;
            let prev = match self.boot.score_db.course_replay_slot(
                course_hash,
                ln_policy,
                rule_mode,
                slot,
            ) {
                Ok(record) => record,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        course_hash,
                        rule_mode = rule_mode.as_str(),
                        slot,
                        "failed to read course_replay_slot; skipping rule eval"
                    );
                    continue;
                }
            };
            let prev_metrics = prev.as_ref().map(|p| (p.ex_score, p.bp, p.max_combo, p.clear_rank));
            if !crate::storage::play_result::slot_rule_passes(rule, prev_metrics, &candidate) {
                continue;
            }
            let record = crate::storage::score_db::CourseReplaySlotRecord {
                course_hash: course_hash.to_string(),
                ln_policy,
                rule_mode,
                slot,
                rule: rule.as_str().to_string(),
                course_score_id,
                played_at,
                ex_score,
                bp,
                max_combo,
                clear_rank,
            };
            match self.boot.score_db.upsert_course_replay_slot(&record) {
                Ok(()) => saved_slots[slot_index] = true,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        course_hash,
                        slot,
                        "failed to upsert course_replay_slot"
                    );
                }
            }
        }
        saved_slots
    }
}

/// コーススコアを、providerの受入条件（オプション・ルール）で送れない理由。
/// 送信ポリシーとは別に判定し、送れる場合は `None`。
fn course_provider_block_reason(
    provider: &crate::config::profile_config::IrProviderConfig,
    ln_mode_policy: crate::ln_policy::LnPolicySetting,
    double_option: crate::select_options::DoubleOption,
    rule_mode: bmz_gameplay::rule::RuleMode,
) -> Option<&'static str> {
    if crate::ir::rian_ir::is_rian_ir_config(provider)
        && !crate::ir::rian_ir::course_submission_supported(ln_mode_policy, double_option)
    {
        Some("rianIR does not accept BATTLE / BATTLE AS scores")
    } else if crate::ir::bms_ir::is_bms_ir_config(provider)
        && !matches!(
            rule_mode,
            bmz_gameplay::rule::RuleMode::Beatoraja | bmz_gameplay::rule::RuleMode::Lr2Oraja
        )
    {
        Some("BMS-IR rule mode is not supported")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use bmz_gameplay::rule::RuleMode;

    use super::course_provider_block_reason;
    use crate::config::profile_config::IrProviderConfig;
    use crate::ln_policy::LnPolicySetting;
    use crate::select_options::DoubleOption;

    #[test]
    fn course_provider_block_reasons_name_the_incompatible_option() {
        let check = |provider: &IrProviderConfig, double, rule| {
            course_provider_block_reason(provider, LnPolicySetting::AutoLn, double, rule)
        };
        let (bmz, rian, bms) =
            (IrProviderConfig::bmz_ir(), IrProviderConfig::rian_ir(), IrProviderConfig::bms_ir());
        for provider in [&bmz, &rian, &bms] {
            assert_eq!(check(provider, DoubleOption::Off, RuleMode::Beatoraja), None);
            assert_eq!(check(provider, DoubleOption::Flip, RuleMode::Lr2Oraja), None);
        }
        for double in [DoubleOption::Battle, DoubleOption::BattleAutoScratch] {
            assert_eq!(
                check(&rian, double, RuleMode::Beatoraja),
                Some("rianIR does not accept BATTLE / BATTLE AS scores")
            );
            assert_eq!(check(&bmz, double, RuleMode::Beatoraja), None);
        }
        assert_eq!(
            check(&bms, DoubleOption::Off, RuleMode::Dx),
            Some("BMS-IR rule mode is not supported")
        );
        assert_eq!(check(&bmz, DoubleOption::Off, RuleMode::Dx), None);
        assert_eq!(check(&rian, DoubleOption::Off, RuleMode::Dx), None);
    }
}
