use super::*;

pub(super) struct EnqueueIrCourseJobRequest<'a> {
    pub(super) stored: &'a crate::storage::library_db::StoredCourse,
    pub(super) identity: &'a crate::ir::course_payload::IrCourseIdentity,
    pub(super) course_score_id: i64,
    pub(super) course_result: &'a crate::screens::course_session::CourseResultSummary,
    pub(super) device_type: Option<bmz_core::input::InputDeviceKind>,
    pub(super) gauge: &'a str,
    pub(super) played_at: i64,
    pub(super) arrange: &'a str,
    pub(super) random_seed: Option<i64>,
}

/// A reimport can change the definition or revoke release while a course is
/// running. Only the original definition may be submitted for this attempt.
pub(super) fn course_still_released(
    library: &crate::storage::library_db::LibraryDatabase,
    started: &crate::storage::library_db::StoredCourse,
    identity: &crate::ir::course_payload::IrCourseIdentity,
) -> bool {
    if !started.definition.release {
        return false;
    }
    // MD5-only entries also need the chart lookup from the same snapshot.
    let released = library.with_course_by_id(started.id, |current| {
        current.definition.release
            && current.source == started.source
            && current.definition.key == started.definition.key
            && current.definition.title == started.definition.title
            && current.definition.kind == started.definition.kind
            // The course hash excludes trophies, but the payload includes earned names.
            && current.definition.trophies == started.definition.trophies
            && crate::ir::course_payload::course_identity_from_stored(library, &current)
                .is_some_and(|found| found.course_hash == identity.course_hash)
    });
    matches!(released, Ok(Some(true)))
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
        (0..result.total_entries)
            .map(|index| {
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
        course: &crate::screens::course_session::CourseResultSummary,
    ) -> Option<crate::ir::ranking::CourseRankingTarget> {
        if course.folder_ir_disabled {
            return None;
        }
        Some(crate::ir::ranking::CourseRankingTarget {
            library_course_id: Some(course.course_id),
            local_course_score_id: course.course_score_id,
            course_hash: self.result.finished_course_hash.clone()?,
            rian_course_hash_v1: self.result.finished_course_rian_hash_v1.clone()?,
            bms_ir_course_key: self.result.finished_course_bms_ir_key.clone(),
            double_option: course.battle_option().score_bucket(),
            gauge: course.final_gauge_type.as_str().to_string(),
            ln_policy: course.ln_policy.as_str().to_string(),
            rule_mode: course.rule_mode,
        })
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
            finished.ranking_total_notes(),
            finished.ln_policy,
            finished.double_option,
            finished.rule_mode,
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
            stored,
            identity,
            course_score_id,
            course_result,
            device_type,
            gauge,
            played_at,
            arrange,
            random_seed,
        } = request;
        let course_id = stored.id;
        let rule_mode = course_result.rule_mode;
        if rule_mode == bmz_gameplay::rule::RuleMode::Lr2 {
            return Vec::new();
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
        for provider in self
            .boot
            .profile_config
            .ir
            .providers
            .iter()
            .filter(|provider| provider.enabled && !provider.base_url.is_empty())
        {
            match course_provider_block_reason(
                provider,
                course_result.ln_policy_setting,
                course_result.battle_option(),
                rule_mode,
            ) {
                Some(reason) => record_ineligible(provider, reason.to_string()),
                None => enabled.push(provider.clone()),
            }
        }
        if enabled.is_empty() {
            return ineligible;
        }
        if !course_still_released(&self.boot.library_db, stored, identity) {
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
        score: &crate::storage::score_db::CourseScoreInsert,
        course_score_id: i64,
        plays: &[crate::storage::play_result::StoredPlayResult],
        clear_rank: u8,
    ) -> ([bool; 4], bool) {
        let slot_rules = self.boot.profile_config.replay.slot_rules;
        let mut saved_slots = [false; 4];
        let mut save_failed = false;
        for (slot_index, &rule) in slot_rules.iter().enumerate() {
            let slot = slot_index as u8;
            let record = crate::storage::score_db::CourseReplaySlotRecord {
                course_hash: score.course_hash.clone(),
                ln_policy: score.ln_policy,
                rule_mode: score.rule_mode,
                slot,
                rule: rule.as_str().to_string(),
                course_score_id,
                played_at: score.played_at,
                ex_score: score.ex_score,
                bp: score.bp,
                max_combo: score.max_combo,
                clear_rank,
            };
            match crate::storage::play_result::save_automatic_course_replay_slot(
                &mut self.boot.score_db,
                &self.boot.profile_paths,
                &record,
                plays,
                rule,
            ) {
                Ok(saved) => saved_slots[slot_index] = saved,
                Err(error) => {
                    save_failed = true;
                    tracing::warn!(
                        %error,
                        course_hash = %score.course_hash,
                        slot,
                        "failed to upsert course_replay_slot"
                    );
                }
            }
        }
        (saved_slots, save_failed)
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
    fn course_provider_eligibility_accepts_automatic_and_forced_ln_settings() {
        let rian = IrProviderConfig::rian_ir();
        for setting in [LnPolicySetting::AutoHcn, LnPolicySetting::ForceCn] {
            assert_eq!(
                course_provider_block_reason(&rian, setting, DoubleOption::Off, RuleMode::Dx),
                None
            );
            assert_eq!(
                course_provider_block_reason(&rian, setting, DoubleOption::Battle, RuleMode::Dx),
                Some("rianIR does not accept BATTLE / BATTLE AS scores")
            );
        }
    }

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
            assert_eq!(check(&bms, double, RuleMode::Beatoraja), None);
        }
        assert_eq!(
            check(&bms, DoubleOption::Off, RuleMode::Dx),
            Some("BMS-IR rule mode is not supported")
        );
        assert_eq!(check(&bmz, DoubleOption::Off, RuleMode::Dx), None);
        assert_eq!(check(&rian, DoubleOption::Off, RuleMode::Dx), None);
    }
}
