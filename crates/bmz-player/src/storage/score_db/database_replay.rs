use super::*;
use crate::storage::course_score_db;

pub(in crate::storage) enum ReplaySlotHistory {
    Existing(i64),
    Pending(i64),
}

pub(in crate::storage) struct CourseStageReplay {
    pub history: ReplaySlotHistory,
    pub played_at: i64,
    pub record: CourseReplayRecord,
}

/// A manual save can follow a stage save of the same attempt. Never replace
/// an existing history file or change a best earned by a different play.
fn check_or_link_history_replay(
    conn: &Connection,
    history: &ReplaySlotHistory,
    chart_sha256: &[u8; 32],
    played_at: i64,
    path: &str,
) -> Result<()> {
    let history_id = match *history {
        ReplaySlotHistory::Pending(id) => id,
        ReplaySlotHistory::Existing(id) => {
            // Deletion can commit after the file hash was checked and before
            // unlink. Do not restore a reference to a file now due for removal.
            let present: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM score_history
                 WHERE id = ?1 AND chart_sha256 = ?2 AND played_at = ?3 AND replay_path = ?4)",
                params![id, hash_to_hex(chart_sha256), played_at, path],
                |row| row.get(0),
            )?;
            if !present {
                bail!("play history unavailable or changed for replay save (id={id})");
            }
            return Ok(());
        }
    };
    let linked = conn.execute(
        "UPDATE score_history SET replay_path = ?4
         WHERE id = ?1 AND chart_sha256 = ?2 AND played_at = ?3
           AND replay_path IN ('', ?4)",
        params![history_id, hash_to_hex(chart_sha256), played_at, path],
    )?;
    if linked != 1 {
        bail!("play history unavailable or changed for replay save (id={history_id})");
    }
    conn.execute(
        "UPDATE score_best SET replay_path = ?2
         WHERE best_score_history_id = ?1 AND replay_path = ''",
        params![history_id, path],
    )?;
    Ok(())
}

impl ScoreDatabase {
    /// Decide, replace and identify the displaced file under one write lock.
    pub(in crate::storage) fn save_local_replay_slot(
        &mut self,
        history: ReplaySlotHistory,
        record: &ReplaySlotRecord,
        should_save: impl FnOnce(Option<&ReplaySlotRecord>) -> bool,
        before_commit: impl FnOnce(&ReplaySlotRecord),
    ) -> Result<bool> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let previous = replay_slot_on(&tx, record.score_key(), record.slot)?;
        if !should_save(previous.as_ref()) {
            return Ok(false);
        }
        check_or_link_history_replay(
            &tx,
            &history,
            &record.chart_sha256,
            record.played_at,
            &record.replay_path,
        )?;
        upsert_replay_slot_on(&tx, record)?;
        if let Some(previous) = &previous {
            before_commit(previous);
        }
        tx.commit()?;
        Ok(true)
    }

    pub(in crate::storage) fn save_local_course_replay_slot(
        &mut self,
        record: &CourseReplaySlotRecord,
        stages: &[CourseStageReplay],
        should_save: impl FnOnce(Option<&CourseReplaySlotRecord>) -> bool,
        verify: impl FnOnce(&[CourseReplayRecord]) -> Result<()>,
        before_commit: impl FnOnce(&[CourseReplayRecord]),
    ) -> Result<bool> {
        // Use one snapshot for the rule, stage links and retirement decision.
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let previous = course_score_db::course_replay_slot(
            &tx,
            &record.course_hash,
            record.ln_policy,
            record.rule_mode,
            record.slot,
        )?;
        if !should_save(previous.as_ref()) {
            return Ok(false);
        }
        // Incomplete attempts are omitted from rule evaluation, but can
        // still own imported stage files.
        let source = course_score_db::course_replay_slot_source(
            &tx,
            &record.course_hash,
            record.ln_policy,
            record.rule_mode,
            record.slot,
        )?;
        for stage in stages {
            check_or_link_history_replay(
                &tx,
                &stage.history,
                &stage.record.chart_sha256,
                stage.played_at,
                &stage.record.replay_path,
            )?;
            course_score_db::insert_course_replay(&tx, record.course_score_id, &stage.record)?;
        }
        // Check the files referenced by this transaction, including newly
        // linked manual stages, before retiring the previous recording.
        verify(&course_score_db::list_course_replays(&tx, record.course_score_id)?)?;
        // Also validates that every played stage has a matching replay.
        course_score_db::upsert_course_replay_slot(&tx, record)?;
        if let Some(old) = source.filter(|s| s.replay_only) {
            let files = course_score_db::list_course_replays(&tx, old.course_score_id)?;
            if course_score_db::retire_course_import(&tx, old.course_score_id)? {
                before_commit(&files);
            }
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn replay_slots_for_charts(&self, keys: &[ScoreKey]) -> Result<Vec<ReplaySlotSummary>> {
        let mut seen = HashSet::with_capacity(keys.len());
        let unique_keys = keys.iter().copied().filter(|key| seen.insert(*key)).collect::<Vec<_>>();
        let mut found: HashMap<ScoreKey, [bool; 4]> = HashMap::with_capacity(unique_keys.len());

        for chunk in unique_keys.chunks(SCORE_KEY_LOOKUP_BATCH_SIZE) {
            let placeholders =
                std::iter::repeat_n("(?, ?, ?, ?)", chunk.len()).collect::<Vec<_>>().join(", ");
            let sql = format!(
                "SELECT chart_sha256, ln_policy, double_option, rule_mode, slot
                 FROM replay_slots
                 WHERE (chart_sha256, ln_policy, double_option, rule_mode)
                    IN ({placeholders})"
            );
            let mut stmt = self.conn.prepare_cached(&sql)?;
            let rows = stmt.query_map(params_from_iter(score_key_query_params(chunk)), |row| {
                let sha256_hex: String = row.get(0)?;
                let key = ScoreKey::with_options(
                    hex_to_hash::<32>(&sha256_hex)?,
                    ln_policy_from_row(row, 1)?,
                    double_option_from_row(row, 2)?,
                    rule_mode_from_row(row, 3)?,
                );
                Ok((key, row.get::<_, u8>(4)?))
            })?;
            for row in rows {
                let (key, slot) = row?;
                let replay_slots = found.entry(key).or_default();
                if (slot as usize) < 4 {
                    replay_slots[slot as usize] = true;
                }
            }
        }

        Ok(keys
            .iter()
            .filter_map(|key| {
                found.get(key).copied().map(|replay_slots| ReplaySlotSummary {
                    chart_sha256: key.chart_sha256,
                    ln_policy: key.ln_policy,
                    double_option: key.double_option,
                    rule_mode: key.rule_mode,
                    replay_slots,
                })
            })
            .collect())
    }

    pub fn replay_slot(&self, key: ScoreKey, slot: u8) -> Result<Option<ReplaySlotRecord>> {
        replay_slot_on(&self.conn, key, slot)
    }

    pub fn replay_slots_for_chart(&self, key: ScoreKey) -> Result<[Option<ReplaySlotRecord>; 4]> {
        let mut stmt = self.conn.prepare(
            "SELECT chart_sha256, ln_policy, double_option, rule_mode, slot, rule, replay_path, played_at, ex_score, bp, cb, max_combo, clear_rank, source_kind, source_path, source_fingerprint
             FROM replay_slots
             WHERE chart_sha256 = ?1 AND ln_policy = ?2 AND double_option = ?3
               AND rule_mode = ?4",
        )?;
        let rows = stmt
            .query_map(
                params![
                    hash_to_hex(&key.chart_sha256),
                    key.ln_policy.as_str(),
                    key.double_option.as_str(),
                    key.rule_mode.as_str(),
                ],
                replay_slot_record_from_row,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out: [Option<ReplaySlotRecord>; 4] = [None, None, None, None];
        for record in rows {
            let slot = record.slot as usize;
            if slot < out.len() {
                out[slot] = Some(record);
            }
        }
        Ok(out)
    }

    pub fn upsert_replay_slot(&mut self, record: &ReplaySlotRecord) -> Result<()> {
        upsert_replay_slot_on(&self.conn, record)
    }

    pub fn upsert_replay_slots(&mut self, records: &[ReplaySlotRecord]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for record in records {
            upsert_replay_slot_on(&tx, record)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Validate the entire read set before the first write. A new import can
    /// change device selection even when the source kind remains Beatoraja.
    pub(in crate::storage) fn import_replay_slots<'a>(
        &mut self,
        slots: impl IntoIterator<Item = &'a ReplaySlotImport>,
        unchanged: impl IntoIterator<Item = &'a ReplaySlotRecord>,
        overwrite_protected: bool,
        before_commit: impl FnOnce(&[ReplaySlotRecord]) -> Result<()>,
    ) -> Result<SlotChanges> {
        let mut slots = slots.into_iter().peekable();
        let tx = if slots.peek().is_some() {
            self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?
        } else {
            self.conn.transaction()?
        };
        let mut changes = SlotChanges::default();
        for observed in unchanged {
            let key = observed.score_key();
            if replay_slot_on(&tx, key, observed.slot)?.as_ref() != Some(observed) {
                changes.conflicts.push((key, observed.slot));
            }
        }
        let mut accepted = Vec::new();
        'validate: for import in slots {
            let record = &import.record;
            let key = record.score_key();
            let current = replay_slot_on(&tx, key, record.slot)?;
            if current != import.previous
                || (!overwrite_protected
                    && current
                        .as_ref()
                        .is_some_and(|row| row.source_kind != ScoreSourceKind::Beatoraja))
            {
                changes.conflicts.push((key, record.slot));
                continue;
            }
            for old in &import.obsolete {
                if replay_slot_on(&tx, old.score_key(), old.slot)?.as_ref() != Some(old) {
                    changes.conflicts.push((key, record.slot));
                    continue 'validate;
                }
            }
            if let Some(current) = current {
                changes.replaced += 1;
                changes.superseded.push(current);
            }
            accepted.push(import);
        }
        for import in &accepted {
            upsert_replay_slot_on(&tx, &import.record)?;
        }
        // Slots in the batch are distinct. A legacy recording can occupy
        // another input's destination. Count replacements before retiring
        // those legacy rows, regardless of the order of the inputs.
        for old in accepted.into_iter().flat_map(|import| &import.obsolete) {
            if tx.execute(
                "DELETE FROM replay_slots
                     WHERE chart_sha256=?1 AND ln_policy=?2 AND double_option=?3 AND rule_mode=?4
                       AND slot=?5 AND replay_path=?6 AND source_kind=?7 AND source_path=?8
                       AND source_fingerprint=?9",
                params![
                    hash_to_hex(&old.chart_sha256),
                    old.ln_policy.as_str(),
                    old.double_option.as_str(),
                    old.rule_mode.as_str(),
                    old.slot,
                    old.replay_path,
                    ScoreSourceKind::Beatoraja.as_str(),
                    old.source_path,
                    old.source_fingerprint,
                ],
            )? == 1
            {
                changes.superseded.push(old.clone());
            }
        }
        before_commit(&changes.superseded)?;
        tx.commit()?;
        Ok(changes)
    }
}

pub(in crate::storage) struct ReplaySlotImport {
    pub record: ReplaySlotRecord,
    pub previous: Option<ReplaySlotRecord>,
    pub obsolete: Vec<ReplaySlotRecord>,
}

#[derive(Default)]
pub(in crate::storage) struct SlotChanges {
    pub replaced: usize,
    pub conflicts: Vec<(ScoreKey, u8)>,
    pub superseded: Vec<ReplaySlotRecord>,
}

impl ReplaySlotRecord {
    pub(in crate::storage) fn score_key(&self) -> ScoreKey {
        ScoreKey::with_options(
            self.chart_sha256,
            self.ln_policy,
            self.double_option,
            self.rule_mode,
        )
    }
}

fn replay_slot_on(conn: &Connection, key: ScoreKey, slot: u8) -> Result<Option<ReplaySlotRecord>> {
    conn.prepare_cached(
            "SELECT chart_sha256, ln_policy, double_option, rule_mode, slot, rule, replay_path, played_at, ex_score, bp, cb, max_combo, clear_rank, source_kind, source_path, source_fingerprint
             FROM replay_slots
             WHERE chart_sha256 = ?1 AND ln_policy = ?2 AND double_option = ?3
               AND rule_mode = ?4 AND slot = ?5",
        )?
        .query_row(
            params![
                hash_to_hex(&key.chart_sha256),
                key.ln_policy.as_str(),
                key.double_option.as_str(),
                key.rule_mode.as_str(),
                slot,
            ],
            replay_slot_record_from_row,
        )
        .optional()
        .map_err(Into::into)
}

fn upsert_replay_slot_on(conn: &Connection, record: &ReplaySlotRecord) -> Result<()> {
    if record.slot > 3 {
        bail!("replay slot must be in 0..=3 (got {})", record.slot);
    }
    conn.execute(
            "INSERT INTO replay_slots (
                chart_sha256, ln_policy, double_option, rule_mode, slot, rule, replay_path, played_at,
                ex_score, bp, cb, max_combo, clear_rank, source_kind, source_path, source_fingerprint
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
            ON CONFLICT(chart_sha256, ln_policy, double_option, rule_mode, slot) DO UPDATE SET
                rule = excluded.rule,
                replay_path = excluded.replay_path,
                played_at = excluded.played_at,
                ex_score = excluded.ex_score,
                bp = excluded.bp,
                cb = excluded.cb,
                max_combo = excluded.max_combo,
                clear_rank = excluded.clear_rank,
                source_kind = excluded.source_kind,
                source_path = excluded.source_path,
                source_fingerprint = excluded.source_fingerprint",
            params![
                hash_to_hex(&record.chart_sha256),
                record.ln_policy.as_str(),
                record.double_option.as_str(),
                record.rule_mode.as_str(),
                record.slot,
                record.rule.as_str(),
                record.replay_path,
                record.played_at,
                record.ex_score,
                record.bp,
                record.cb,
                record.max_combo,
                record.clear_rank,
                record.source_kind.as_str(),
                record.source_path,
                record.source_fingerprint,
            ],
        )?;
    Ok(())
}
