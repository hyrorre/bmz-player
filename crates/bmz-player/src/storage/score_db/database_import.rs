use super::*;
use crate::storage::import_counts::{ChartImportCounts, has_counts, refresh_chart_counts};

fn refresh_source_counts(conn: &Connection, record: &ScoreRecord) -> Result<()> {
    if record.source_kind != ScoreSourceKind::Local && has_counts(conn, "chart")? {
        refresh_chart_counts(conn, &hash_to_hex(&record.chart_sha256))?;
    }
    Ok(())
}

impl ScoreDatabase {
    pub fn ir_submission_idempotency_key_for_history(
        &self,
        score_history_id: i64,
    ) -> Result<String> {
        self.conn
            .query_row(
                "SELECT idempotency_key FROM score_history_ir_identity
                 WHERE score_history_id = ?1",
                params![score_history_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// local backfillで送ったidempotency keyから、送信元の履歴IDを引く。
    pub fn score_history_id_for_ir_idempotency_key(
        &self,
        idempotency_key: &str,
    ) -> Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT score_history_id FROM score_history_ir_identity
                 WHERE idempotency_key = ?1",
                params![idempotency_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn open_read_only(path: &Path) -> Result<Self> {
        Ok(Self {
            conn: Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?,
        })
    }

    /// Limit lock waits for interactive readers without changing import/export timeouts.
    pub(crate) fn open_interactive_read_only(path: &Path) -> Result<Self> {
        let db = Self::open_read_only(path)?;
        db.conn.busy_timeout(std::time::Duration::from_millis(100))?;
        Ok(db)
    }

    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        configure_connection(&conn)?;
        Ok(Self { conn })
    }

    #[cfg(test)]
    pub(crate) fn from_connection(conn: Connection) -> Self {
        Self { conn }
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn insert_score(&mut self, record: &ScoreRecord) -> Result<i64> {
        self.insert_score_with_mode(record, ScoreInsertMode::Full)
    }

    pub fn insert_score_with_mode(
        &mut self,
        record: &ScoreRecord,
        mode: ScoreInsertMode,
    ) -> Result<i64> {
        self.insert_score_with_origin(record, mode, false, None, None, None)
    }

    pub(crate) fn insert_play_score(
        &mut self,
        record: &ScoreRecord,
        mode: ScoreInsertMode,
        evidence: Option<&bmz_chart::kaleid::KaleidPlayEvidence>,
        privacy: &crate::ir::folder_privacy::PlayIrPrivacy,
        layout: Option<Lr2HistoryLayout>,
    ) -> Result<i64> {
        self.insert_score_with_origin(record, mode, false, evidence, Some(privacy), layout)
    }

    /// A beatoraja-family score-table snapshot, not an individual attempt.
    pub fn insert_imported_aggregate_score(&mut self, record: &ScoreRecord) -> Result<i64> {
        self.insert_score_with_origin(record, ScoreInsertMode::Full, true, None, None, None)
    }

    fn insert_score_with_origin(
        &mut self,
        record: &ScoreRecord,
        mode: ScoreInsertMode,
        aggregate: bool,
        evidence: Option<&bmz_chart::kaleid::KaleidPlayEvidence>,
        privacy: Option<&crate::ir::folder_privacy::PlayIrPrivacy>,
        layout: Option<Lr2HistoryLayout>,
    ) -> Result<i64> {
        // Another connection can commit this play's key counts while we read
        // the previous best. A deferred WAL snapshot then cannot be upgraded.
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let id = Self::insert_score_rows(&tx, record, mode, aggregate, evidence)?;
        match layout {
            Some(Lr2HistoryLayout::Pms(Lr2PmsLayout { seed, pattern })) => {
                tx.execute(
                    "INSERT INTO score_history_lr2_pms (score_history_id, lr2_seed, lane_shuffle_pattern)
                     VALUES (?1, ?2, ?3)",
                    params![id, seed, pattern],
                )?;
            }
            Some(Lr2HistoryLayout::Placement(layout)) => {
                tx.execute(
                    "INSERT INTO score_history_lr2_s_random (score_history_id, layout_json)
                     VALUES (?1, ?2)",
                    params![id, serde_json::to_string(&layout)?],
                )?;
            }
            None => {}
        }
        if let Some(privacy) = privacy.filter(|privacy| {
            privacy.disabled || privacy.source.is_some() || !privacy.course.is_empty()
        }) {
            tx.execute(
                "INSERT INTO score_history_ir_privacy (score_history_id, chart_path, disabled, course_charts_json)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    id,
                    privacy.source.as_ref().map(|path| path.to_string_lossy()),
                    privacy.disabled,
                    serde_json::to_string(&privacy.course)?,
                ],
            )?;
        }
        refresh_source_counts(&tx, record)?;
        tx.commit()?;
        Ok(id)
    }

    fn insert_score_rows(
        tx: &rusqlite::Transaction<'_>,
        record: &ScoreRecord,
        mode: ScoreInsertMode,
        aggregate: bool,
        evidence: Option<&bmz_chart::kaleid::KaleidPlayEvidence>,
    ) -> Result<i64> {
        if aggregate {
            ensure_beatoraja_aggregate_source(record)?;
        }
        let previous_best = previous_best_snapshot(
            tx,
            ScoreKey::with_options(
                record.chart_sha256,
                record.ln_policy,
                record.double_option,
                record_rule_mode(record),
            ),
        )?;
        insert_score_history(tx, record, previous_best.as_ref())?;
        let history_id = tx.last_insert_rowid();
        match mode {
            ScoreInsertMode::HistoryOnly => {
                tx.execute(
                    "UPDATE score_history SET normal_best_eligible = 0 WHERE id = ?1",
                    [history_id],
                )?;
            }
            ScoreInsertMode::CourseStage => {
                // A later stage can prevent the course from ever being linked.
                // A concurrent upload-local must never see a standalone play.
                tx.execute(
                    "INSERT INTO score_history_course_stages (score_history_id) VALUES (?1)",
                    [history_id],
                )?;
            }
            ScoreInsertMode::Full => {}
        }
        insert_score_history_ir_identity(tx, history_id)?;
        if record.source_kind != ScoreSourceKind::Local && mode == ScoreInsertMode::Full {
            restore_import_key(tx, history_id)?;
        }
        if let Some(evidence) = evidence {
            tx.execute(
                "INSERT INTO score_kaleid_plays(score_history_id, evidence_json) VALUES (?1, ?2)",
                params![history_id, serde_json::to_string(evidence)?],
            )?;
        }
        if aggregate {
            mark_score_history_aggregate(tx, history_id)?;
        }
        if mode != ScoreInsertMode::HistoryOnly {
            upsert_score_best(tx, record, history_id)?;
            update_player_stats(tx, record)?;
        }
        Ok(history_id)
    }

    /// beatoraja の `updateScore=false` 相当。
    ///
    /// score history と数値ベストは更新せず、曲別のプレイ回数・クリア回数・
    /// クリアランプ、および profile 全体のプレイヤー統計を更新する。
    pub fn update_score_clear_only(&mut self, record: &ScoreRecord) -> Result<()> {
        let tx = self.conn.transaction()?;
        upsert_score_best_clear_only(&tx, record)?;
        if !record.autoplay && record.played_at > 0 {
            tx.execute(
                "INSERT INTO score_unrecorded_plays
                 (chart_sha256, ln_policy, double_option, rule_mode, played_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(chart_sha256, ln_policy, double_option, rule_mode)
                 DO UPDATE SET played_at = MAX(played_at, excluded.played_at)",
                params![
                    hash_to_hex(&record.chart_sha256),
                    record.ln_policy.as_str(),
                    record.double_option.as_str(),
                    record_rule_mode(record).as_str(),
                    record.played_at
                ],
            )?;
        }
        update_player_stats(&tx, record)?;
        tx.commit()?;
        Ok(())
    }

    /// Returns whether an imported score with the same persisted score contents
    /// and provenance already exists. `played_at` is intentionally excluded:
    /// LR2 does not retain a per-score timestamp, and re-importing a source
    /// database must not create duplicates merely because the import time changed.
    pub fn has_same_score_from_source(&self, record: &ScoreRecord) -> Result<bool> {
        Ok(source_score_history_match(&self.conn, record)?
            .is_some_and(|existing| existing.device_type == record.device_type))
    }

    /// 同一出所の既存履歴へ、再インポートで得られた補完可能な値を反映する。
    ///
    /// 入力デバイスは履歴を常に補正し、集計側はその履歴がEXスコアの出所である場合だけ
    /// 更新する。ghost は現在のMYBESTに紐づく履歴かつ保存値が空の場合だけ補完し、
    /// 既存ghostや別履歴由来のMYBESTは上書きしない。独立したsource minbpは
    /// 未保存なら補完し、既存値より小さい場合だけ改善する。履歴のBPは変更しない。
    pub fn reconcile_imported_score(
        &mut self,
        record: &ScoreRecord,
    ) -> Result<ImportedScoreReconciliation> {
        self.reconcile_imported_score_with_origin(record, false)
    }

    /// Allow option/seed drift only for proven, uniquely matched score-table
    /// aggregates. History logs and IR downloads keep strict attempt matching.
    pub fn reconcile_imported_aggregate_score(
        &mut self,
        record: &ScoreRecord,
    ) -> Result<ImportedScoreReconciliation> {
        ensure_beatoraja_aggregate_source(record)?;
        self.reconcile_imported_score_with_origin(record, true)
    }

    /// Missing denotes a newly inserted history row for the import report.
    pub(in crate::storage) fn import_chart_score(
        &mut self,
        record: &ScoreRecord,
        aggregate: bool,
        counts: ChartImportCounts<'_>,
        device_correction: DeviceCorrection<'_>,
    ) -> Result<ImportedScoreReconciliation> {
        if aggregate {
            ensure_beatoraja_aggregate_source(record)?;
        }
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let outcome =
            Self::reconcile_score_rows(&tx, record, aggregate, counts, device_correction)?;
        if outcome == ImportedScoreReconciliation::Ambiguous {
            return Ok(outcome);
        }
        if outcome == ImportedScoreReconciliation::Missing {
            let id = Self::insert_score_rows(&tx, record, ScoreInsertMode::Full, aggregate, None)?;
            counts.store(&tx, record, id)?;
        }
        refresh_source_counts(&tx, record)?;
        tx.commit()?;
        Ok(outcome)
    }

    fn reconcile_imported_score_with_origin(
        &mut self,
        record: &ScoreRecord,
        aggregate: bool,
    ) -> Result<ImportedScoreReconciliation> {
        let tx = self.conn.transaction()?;
        let outcome = Self::reconcile_score_rows(
            &tx,
            record,
            aggregate,
            ChartImportCounts::default(),
            DeviceCorrection::Replace,
        )?;
        if aggregate && outcome == ImportedScoreReconciliation::Corrected {
            refresh_source_counts(&tx, record)?;
        }
        tx.commit()?;
        Ok(outcome)
    }

    fn reconcile_score_rows(
        tx: &rusqlite::Transaction<'_>,
        record: &ScoreRecord,
        aggregate: bool,
        counts: ChartImportCounts<'_>,
        device_correction: DeviceCorrection<'_>,
    ) -> Result<ImportedScoreReconciliation> {
        if record.source_kind == ScoreSourceKind::Local {
            return Ok(ImportedScoreReconciliation::Missing);
        }
        let existing = if aggregate {
            match source_aggregate_history_match(tx, record)? {
                SourceScoreHistoryLookup::Found(existing) => existing,
                SourceScoreHistoryLookup::Missing => {
                    return Ok(ImportedScoreReconciliation::Missing);
                }
                SourceScoreHistoryLookup::Ambiguous => {
                    return Ok(ImportedScoreReconciliation::Ambiguous);
                }
            }
        } else {
            let Some(existing) = source_score_history_match(tx, record)? else {
                return Ok(ImportedScoreReconciliation::Missing);
            };
            existing
        };
        let origin_added = aggregate && mark_score_history_aggregate(tx, existing.history_id)?;
        // The aggregate date advances even when its best was set earlier.
        // Before storing the first exact play match for a new aggregate, let
        // that play identify its device. Later ties must not relabel it.
        let allow_device_change = match device_correction {
            DeviceCorrection::Preserve => false,
            DeviceCorrection::RecordedPlay { previous_id, matched } => {
                let first_match = existing.is_aggregate
                    && existing.history_id > previous_id
                    && matched.insert(existing.history_id);
                (counts.log_date == Some(existing.played_at) && existing.played_at > 0)
                    || first_match
            }
            DeviceCorrection::Replace => true,
        };
        let device_changed = allow_device_change && existing.device_type != record.device_type;
        let counts_changed = counts.store(tx, record, existing.history_id)?;
        let source_min_bp = score_record_source_min_bp(record)
            .filter(|&next| existing.source_min_bp.is_none_or(|current| next < current));
        let ghost_needs_backfill = !record.score.ghost.is_empty()
            && tx.query_row(
                "SELECT EXISTS (
                    SELECT 1 FROM score_best
                    WHERE best_score_history_id = ?1 AND ghost = ''
                )",
                params![existing.history_id],
                |row| row.get(0),
            )?;
        if !device_changed
            && !ghost_needs_backfill
            && source_min_bp.is_none()
            && !origin_added
            && !counts_changed
        {
            return Ok(ImportedScoreReconciliation::Unchanged);
        }
        let ghost = ghost_needs_backfill
            .then(|| encode_beatoraja_ghost(&record.score.ghost))
            .transpose()?;

        let mut corrected = origin_added || counts_changed;
        if let Some(source_min_bp) = source_min_bp {
            tx.execute(
                "UPDATE score_history SET source_min_bp = ?1 WHERE id = ?2",
                params![source_min_bp, existing.history_id],
            )?;
            // Update only the independent aggregate, not representative metadata
            // or counters. Retaining the evidence on history makes deletion and
            // cleanup recompute from surviving contributions, even after a later
            // source DB reports a worse value or no value at all.
            refresh_best_bp(tx, existing.history_id)?;
            corrected = true;
        }
        if device_changed {
            tx.execute(
                "UPDATE score_history
                 SET device_type = ?1
                 WHERE id = ?2 AND device_type = ?3",
                params![
                    record.device_type.as_str(),
                    existing.history_id,
                    existing.device_type.as_str()
                ],
            )?;
            update_score_best_device_type_from_history(
                tx,
                existing.history_id,
                record.device_type,
            )?;
            corrected = true;
        }
        if let Some(ghost) = ghost {
            corrected |= tx.execute(
                "UPDATE score_best
                 SET ghost = ?1
                 WHERE best_score_history_id = ?2 AND ghost = ''",
                params![ghost, existing.history_id],
            )? > 0;
        }
        Ok(if corrected {
            ImportedScoreReconciliation::Corrected
        } else {
            ImportedScoreReconciliation::Unchanged
        })
    }

    /// source_kind 導入前に Local として保存された beatoraja import 候補を調べる。
    ///
    /// Local の通常プレイと完全に区別する情報は失われているため、呼び出し側で
    /// dry-run の結果を確認してから [`Self::purge_legacy_beatoraja_imports`] を実行する。
    pub fn legacy_beatoraja_cleanup_plan(&self) -> Result<LegacyBeatorajaCleanupPlan> {
        Ok(LegacyBeatorajaCleanupPlan {
            legacy_history_ids: legacy_beatoraja_matching_history_ids(&self.conn, "legacy")?,
            retained_beatoraja_history_ids: legacy_beatoraja_matching_history_ids(
                &self.conn, "imported",
            )?,
        })
    }

    /// 同じ source_kind 内で、譜面・プレイ日時・スコア内訳・seed が完全一致する
    /// 通常プレイ履歴を返す。course stage は重複整理の対象にしない。
    pub fn same_source_duplicate_history_ids(&self, history_id: i64) -> Result<Vec<i64>> {
        let mut statement = self.conn.prepare(
            "SELECT duplicate.id
             FROM score_history AS target
             JOIN score_history AS duplicate
               ON duplicate.id != target.id
              AND duplicate.source_kind = target.source_kind
              AND duplicate.course_score_id IS NULL
              AND duplicate.chart_sha256 = target.chart_sha256
              AND duplicate.played_at = target.played_at
              AND duplicate.ex_score = target.ex_score
              AND duplicate.bp = target.bp
              AND duplicate.cb = target.cb
              AND duplicate.max_combo = target.max_combo
              AND duplicate.fast_pgreat = target.fast_pgreat
              AND duplicate.slow_pgreat = target.slow_pgreat
              AND duplicate.fast_great = target.fast_great
              AND duplicate.slow_great = target.slow_great
              AND duplicate.fast_good = target.fast_good
              AND duplicate.slow_good = target.slow_good
              AND duplicate.fast_bad = target.fast_bad
              AND duplicate.slow_bad = target.slow_bad
              AND duplicate.fast_poor = target.fast_poor
              AND duplicate.slow_poor = target.slow_poor
              AND duplicate.fast_empty_poor = target.fast_empty_poor
              AND duplicate.slow_empty_poor = target.slow_empty_poor
              AND duplicate.random_seed IS target.random_seed
             WHERE target.id = ?1
               AND target.course_score_id IS NULL
             ORDER BY duplicate.id",
        )?;
        statement
            .query_map(params![history_id], |row| row.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// 指定した通常プレイ履歴を削除し、残存履歴から集計を再構築する。
    pub fn purge_score_history_ids_and_rebuild(&mut self, history_ids: &[i64]) -> Result<u32> {
        if history_ids.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let removed_history = Self::purge_history_in_transaction(&tx, history_ids)?;
        tx.commit()?;
        Ok(removed_history)
    }

    pub(super) fn purge_history_in_transaction(
        tx: &rusqlite::Transaction<'_>,
        history_ids: &[i64],
    ) -> Result<u32> {
        remember_import_keys(tx, history_ids)?;
        preserve_cleanup_aggregates(tx, history_ids)?;
        let affected = if has_counts(tx, "chart")? {
            tx.prepare("SELECT DISTINCT chart_sha256 FROM cleanup_removed")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        let removed_history = delete_score_history_ids(tx, history_ids)?;
        rebuild_score_aggregates(tx)?;
        restore_cleanup_aggregates(tx)?;
        for hash in affected {
            refresh_chart_counts(tx, &hash)?;
        }
        Ok(removed_history)
    }

    /// 指定した旧 Local 候補を削除し、通常譜面の score_best と player_stats を
    /// 残存履歴から再集計し、履歴外の実績とコース stage の実績を保全する。
    pub fn purge_legacy_beatoraja_imports(
        &mut self,
        plan: &LegacyBeatorajaCleanupPlan,
    ) -> Result<LegacyBeatorajaCleanupReport> {
        let legacy_history_ids = &plan.legacy_history_ids;
        if legacy_history_ids.is_empty() {
            return Ok(LegacyBeatorajaCleanupReport {
                retained_beatoraja_history: plan.retained_beatoraja_history_ids.len() as u32,
                ..LegacyBeatorajaCleanupReport::default()
            });
        }

        let removed_legacy_history =
            self.purge_score_history_ids_and_rebuild(legacy_history_ids)?;
        Ok(LegacyBeatorajaCleanupReport {
            removed_legacy_history,
            retained_beatoraja_history: plan.retained_beatoraja_history_ids.len() as u32,
        })
    }

    pub fn score_history_id_for_source(&self, key: &ScoreHistorySourceKey) -> Result<Option<i64>> {
        score_history_id_for_source(&self.conn, key)
    }

    pub fn attach_score_history_source(
        &mut self,
        score_history_id: i64,
        source: &ScoreHistorySourceRecord,
    ) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let inserted = insert_score_history_source(&tx, score_history_id, source, true)?;
        if inserted > 0 && source.key.source == "bmz_ir" {
            tx.execute(
                "INSERT OR IGNORE INTO surviving_ghost SELECT best_score_history_id,ghost
                FROM score_best WHERE best_score_history_id=?1 AND ghost<>''",
                [score_history_id],
            )?;
        }
        if inserted > 0 && has_counts(&tx, "chart")? {
            let hash: String = tx.query_row(
                "SELECT chart_sha256 FROM score_history WHERE id = ?1",
                [score_history_id],
                |r| r.get(0),
            )?;
            refresh_chart_counts(&tx, &hash)?;
        }
        tx.commit()?;
        Ok(inserted > 0)
    }

    pub fn insert_score_with_source(
        &mut self,
        record: &ScoreRecord,
        source: &ScoreHistorySourceRecord,
    ) -> Result<ScoreSourceInsertOutcome> {
        self.insert_downloaded_score(record, source, None)
    }

    pub(crate) fn insert_downloaded_score(
        &mut self,
        record: &ScoreRecord,
        source: &ScoreHistorySourceRecord,
        key: Option<&str>,
    ) -> Result<ScoreSourceInsertOutcome> {
        if let Some(history_id) = self.score_history_id_for_source(&source.key)? {
            return Ok(ScoreSourceInsertOutcome::Duplicate { history_id });
        }

        // IR downloads can overlap the same per-profile key count writer.
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let previous_best = previous_best_snapshot(
            &tx,
            ScoreKey::with_options(
                record.chart_sha256,
                record.ln_policy,
                record.double_option,
                record_rule_mode(record),
            ),
        )?;
        insert_score_history(&tx, record, previous_best.as_ref())?;
        let history_id = tx.last_insert_rowid();
        insert_score_history_ir_identity(&tx, history_id)?;
        if let Some(key) = key
            && record.source_kind != ScoreSourceKind::Local
        {
            tx.execute("UPDATE OR IGNORE score_history_ir_identity SET idempotency_key=?1
                WHERE score_history_id=?2 AND EXISTS (SELECT 1 FROM imported_ir_keys WHERE idempotency_key=?1)",
                params![key,history_id])?;
        }
        upsert_score_best(&tx, record, history_id)?;
        update_player_stats(&tx, record)?;
        insert_score_history_source(&tx, history_id, source, false)?;
        refresh_source_counts(&tx, record)?;
        tx.commit()?;
        Ok(ScoreSourceInsertOutcome::Inserted { history_id })
    }
}
