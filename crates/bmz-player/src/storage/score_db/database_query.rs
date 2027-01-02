use super::*;

/// All options must come from the EX representative, including the gauge
/// (the best lamp and its gauge can belong to a different attempt).
pub(crate) struct BestBattleGhost {
    pub ex_score: u32,
    pub total_notes: u32,
    pub gauge: String,
    pub arrange: crate::select_options::ArrangeOption,
    pub arrange_2p: crate::select_options::ArrangeOption,
    pub double_option: crate::select_options::DoubleOption,
    pub random_seed: Option<i64>,
    pub seed_scheme: String,
    pub encoded: String,
    pub local_lr2: bool,
    pub lr2_layout: Option<Lr2HistoryLayout>,
}

pub(super) fn count_table(conn: &Connection) -> Result<&'static str> {
    // Older read-only profiles can be browsed before the next writable migration.
    Ok(if crate::storage::migration::table_exists(conn, "chart_select_counts")? {
        "chart_select_counts"
    } else {
        "score_best"
    })
}

impl ScoreDatabase {
    /// Read a single row on opening the battle list. Do not load compressed
    /// histories in the normal select list or apply pacemaker padding here.
    pub(crate) fn best_battle_ghost(&self, key: ScoreKey) -> Result<Option<BestBattleGhost>> {
        use crate::select_options::{ArrangeOption, DoubleOption};
        // A read-only profile can still be at the previous schema version.
        let (pms_columns, pms_join) = if key.rule_mode == RuleMode::Lr2
            && crate::storage::migration::table_exists(&self.conn, "score_history_lr2_pms")?
        {
            (
                "p.lr2_seed, p.lane_shuffle_pattern",
                "LEFT JOIN score_history_lr2_pms p ON p.score_history_id = h.id AND h.source_kind = 'Local'",
            )
        } else {
            ("NULL, NULL", "")
        };
        let (layout_column, layout_join) = if key.rule_mode == RuleMode::Lr2
            && crate::storage::migration::table_exists(&self.conn, "score_history_lr2_s_random")?
        {
            (
                "s.layout_json",
                "LEFT JOIN score_history_lr2_s_random s ON s.score_history_id = h.id AND h.source_kind = 'Local'",
            )
        } else {
            ("NULL", "")
        };
        self.conn
            .query_row(
                &format!("SELECT b.ex_score, h.total_notes, h.gauge_type, h.arrange, h.arrange_2p,
                    h.applied_double_option, h.random_seed,
                    CASE WHEN h.source_kind = 'Lr2' THEN 'lr2' ELSE h.seed_scheme END, b.ghost,
                    {pms_columns}, {layout_column}, h.source_kind IS 'Local'
             FROM score_best b JOIN score_history h ON h.id = b.best_score_history_id
             {pms_join} {layout_join}
             WHERE b.chart_sha256 = ?1 AND b.ln_policy = ?2 AND b.double_option = ?3
               AND b.rule_mode = ?4 AND b.ghost <> '' AND b.replay_path = ''
               AND h.chart_sha256 = b.chart_sha256 AND h.ex_score = b.ex_score
               AND h.ln_policy = b.ln_policy AND h.double_option = b.double_option
               AND CASE h.rule_mode WHEN 'Lr2Oraja' THEN 'Lr2Oraja'
                   WHEN 'Dx' THEN 'Dx' WHEN 'Lr2' THEN 'Lr2' ELSE 'Beatoraja' END = b.rule_mode"),
                params![
                    hash_to_hex(&key.chart_sha256),
                    key.ln_policy.as_str(),
                    key.double_option.as_str(),
                    key.rule_mode.as_str()
                ],
                |row| {
                    Ok(BestBattleGhost {
                        ex_score: row.get(0)?,
                        total_notes: row.get(1)?,
                        gauge: row.get(2)?,
                        arrange: ArrangeOption::from_persistent_str(&row.get::<_, String>(3)?),
                        arrange_2p: ArrangeOption::from_persistent_str(&row.get::<_, String>(4)?),
                        double_option: DoubleOption::from_persistent_str(&row.get::<_, String>(5)?),
                        random_seed: row.get(6)?,
                        seed_scheme: row.get(7)?,
                        encoded: row.get(8)?,
                        local_lr2: key.rule_mode == RuleMode::Lr2 && row.get(12)?,
                        lr2_layout: match (row.get(9)?, row.get_ref(11)?.as_str().ok()) {
                            (_, Some(json)) => match serde_json::from_str(json) {
                                Ok(layout) => Some(Lr2HistoryLayout::Placement(layout)),
                                Err(error) => {
                                    tracing::warn!(%error, "ignoring unreadable LR2 history layout");
                                    None
                                }
                            },
                            (Some(seed), None) => Some(Lr2HistoryLayout::Pms(Lr2PmsLayout {
                                seed,
                                pattern: row.get(10)?,
                            })),
                            (None, None) => None,
                        },
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Any score key omitted from this window has at most the returned play count.
    pub(crate) fn top_played_chart_hashes(
        &self,
        rule_mode: RuleMode,
        window: usize,
    ) -> Result<(Vec<String>, Option<u32>)> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT chart_sha256, play_count FROM {}
             WHERE rule_mode = ?1 AND double_option = ?2 AND play_count > 0
             ORDER BY play_count DESC LIMIT ?3",
            count_table(&self.conn)?
        ))?;
        let mut rows = stmt.query(params![
            rule_mode.as_str(),
            DoubleOptionScoreBucket::Off.as_str(),
            window + 1
        ])?;
        let mut hashes = Vec::new();
        while let Some(row) = rows.next()? {
            if hashes.len() == window {
                return Ok((hashes, Some(row.get(1)?)));
            }
            hashes.push(row.get(0)?);
        }
        Ok((hashes, None))
    }

    /// The caller checks the resolved LN policy and the complete folder predicate.
    pub(crate) fn scored_chart_hashes(
        &self,
        rule_mode: RuleMode,
        played_only: bool,
        clear_filter: Option<impl Fn(&str) -> bool>,
    ) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT chart_sha256, clear_type FROM {}
             WHERE rule_mode = ?1 AND double_option = ?2 AND (NOT ?3 OR play_count > 0)",
            count_table(&self.conn)?
        ))?;
        let mut rows = stmt.query(params![
            rule_mode.as_str(),
            DoubleOptionScoreBucket::Off.as_str(),
            played_only
        ])?;
        let mut hashes = Vec::new();
        while let Some(row) = rows.next()? {
            if let Some(filter) = &clear_filter
                && !filter(row.get_ref(1)?.as_str()?)
            {
                continue;
            }
            hashes.push(row.get(0)?);
        }
        Ok(hashes)
    }

    pub(crate) fn update_candidate_hashes_between(
        &self,
        start: i64,
        end: i64,
    ) -> Result<Vec<String>> {
        let imported = if crate::storage::migration::table_exists(
            &self.conn,
            "imported_best_updates",
        )? {
            "UNION SELECT target_hash FROM imported_best_updates WHERE target_kind='chart' AND played_at>=?1 AND played_at<?2"
        } else {
            ""
        };
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT DISTINCT lower(chart_sha256) FROM score_history
             WHERE source_kind = 'Local' AND autoplay = 0 AND played_at >= ?1 AND played_at < ?2 {imported}"
        ))?;
        let rows = stmt.query_map(params![start, end], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Read a consistent snapshot for local rivals without modifying the source DB.
    pub fn all_best_scores(&self) -> Result<Vec<BestScoreSummary>> {
        let transaction = self.conn.unchecked_transaction()?;
        let keys = {
            let mut statement = transaction.prepare(
                "SELECT chart_sha256, ln_policy, double_option, rule_mode FROM score_best",
            )?;
            statement
                .query_map([], |row| {
                    Ok(ScoreKey::with_options(
                        hex_to_hash::<32>(&row.get::<_, String>(0)?)?,
                        ln_policy_from_row(row, 1)?,
                        double_option_from_row(row, 2)?,
                        rule_mode_from_row(row, 3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let scores = self.best_scores_for_charts(&keys)?;
        transaction.commit()?;
        Ok(scores)
    }

    /// Latest saved attempt, independent of the EX-score source. Batch this at
    /// list loading time; callbacks/rendering must never query score.db.
    pub fn last_played_times_for_charts(
        &self,
        keys: &[ScoreKey],
    ) -> Result<HashMap<ScoreKey, i64>> {
        let mut found = HashMap::new();
        let mut seen = HashSet::new();
        let keys: Vec<_> = keys.iter().copied().filter(|key| seen.insert(*key)).collect();
        for chunk in keys.chunks(SCORE_KEY_LOOKUP_BATCH_SIZE) {
            let placeholders =
                std::iter::repeat_n("(?, ?, ?, ?)", chunk.len()).collect::<Vec<_>>().join(", ");
            let sql = format!(
                "WITH requested(chart_sha256, ln_policy, double_option, rule_mode) AS (VALUES {placeholders})
                 SELECT r.chart_sha256, r.ln_policy, r.double_option, r.rule_mode,
                    MAX(COALESCE((SELECT MAX(h.played_at) FROM score_history h
                        WHERE h.chart_sha256 = r.chart_sha256 AND h.ln_policy = r.ln_policy
                          AND h.double_option = r.double_option
                          AND CASE h.rule_mode WHEN 'Lr2Oraja' THEN 'Lr2Oraja'
                              WHEN 'Dx' THEN 'Dx' WHEN 'Lr2' THEN 'Lr2' ELSE 'Beatoraja' END = r.rule_mode
                          AND h.autoplay = 0), 0), COALESCE(u.played_at, 0))
                 FROM requested r LEFT JOIN score_unrecorded_plays u
                 ON u.chart_sha256 = r.chart_sha256 AND u.ln_policy = r.ln_policy
                    AND u.double_option = r.double_option AND u.rule_mode = r.rule_mode"
            );
            let mut stmt = self.conn.prepare_cached(&sql)?;
            let rows = stmt.query_map(params_from_iter(score_key_query_params(chunk)), |row| {
                let key = ScoreKey::with_options(
                    hex_to_hash::<32>(&row.get::<_, String>(0)?)?,
                    ln_policy_from_row(row, 1)?,
                    double_option_from_row(row, 2)?,
                    rule_mode_from_row(row, 3)?,
                );
                Ok((key, row.get::<_, i64>(4)?))
            })?;
            for row in rows {
                let (key, date) = row?;
                if date > 0 {
                    found.insert(key, date);
                }
            }
        }
        Ok(found)
    }

    pub fn best_ex_score(&self, key: ScoreKey) -> Result<Option<u32>> {
        self.conn
            .query_row(
                "SELECT ex_score FROM score_best
                 WHERE chart_sha256 = ?1 AND ln_policy = ?2 AND double_option = ?3
                   AND rule_mode = ?4",
                params![
                    hash_to_hex(&key.chart_sha256),
                    key.ln_policy.as_str(),
                    key.double_option.as_str(),
                    key.rule_mode.as_str(),
                ],
                |row| row.get::<_, u32>(0),
            )
            .optional()
            .map_err(Into::into)
    }

    /// Clear type, gauge type, arrange and assist mask of every non-autoplay clear
    /// of `key`, for LR2's clear-option history (select option 118..145).
    pub fn clear_option_history(&self, key: ScoreKey) -> Result<Vec<ClearOptionHistoryRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT clear_type, gauge_type, arrange, assist_mask FROM score_history
             WHERE chart_sha256 = ?1 AND ln_policy = ?2 AND double_option = ?3
               AND CASE rule_mode WHEN 'Lr2Oraja' THEN 'Lr2Oraja'
                   WHEN 'Dx' THEN 'Dx' WHEN 'Lr2' THEN 'Lr2' ELSE 'Beatoraja' END = ?4
               AND autoplay = 0 AND normal_best_eligible = 1
               AND clear_type NOT IN ('NoPlay', 'Failed')",
        )?;
        let rows = stmt.query_map(
            params![
                hash_to_hex(&key.chart_sha256),
                key.ln_policy.as_str(),
                key.double_option.as_str(),
                key.rule_mode.as_str(),
            ],
            |row| {
                Ok(ClearOptionHistoryRow {
                    clear_type: row.get(0)?,
                    gauge_type: row.get(1)?,
                    arrange: row.get(2)?,
                    assist_mask: row.get(3)?,
                })
            },
        )?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    pub fn best_ghost(&self, key: ScoreKey, total_notes: u32) -> Result<Option<Vec<u8>>> {
        self.encoded_best_ghost(key)?
            .map(|ghost| decode_beatoraja_ghost(&ghost, total_notes))
            .transpose()
    }

    pub(crate) fn best_ghost_events(&self, key: ScoreKey) -> Result<Option<Vec<u8>>> {
        self.encoded_best_ghost(key)?.as_deref().map(codec::decode_ghost_events).transpose()
    }

    fn encoded_best_ghost(&self, key: ScoreKey) -> Result<Option<String>> {
        let ghost = self
            .conn
            .query_row(
                "SELECT ghost FROM score_best
                 WHERE chart_sha256 = ?1 AND ln_policy = ?2 AND double_option = ?3
                   AND rule_mode = ?4",
                params![
                    hash_to_hex(&key.chart_sha256),
                    key.ln_policy.as_str(),
                    key.double_option.as_str(),
                    key.rule_mode.as_str(),
                ],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(ghost.filter(|value| !value.is_empty()))
    }

    pub fn best_scores_for_charts(&self, keys: &[ScoreKey]) -> Result<Vec<BestScoreSummary>> {
        let found = self.best_score_map_for_charts(keys)?;
        Ok(keys.iter().filter_map(|key| found.get(key).cloned()).collect())
    }

    pub(crate) fn best_score_map_for_charts(
        &self,
        keys: &[ScoreKey],
    ) -> Result<HashMap<ScoreKey, BestScoreSummary>> {
        let mut seen = HashSet::with_capacity(keys.len());
        let unique_keys = keys.iter().copied().filter(|key| seen.insert(*key)).collect::<Vec<_>>();
        let mut found = HashMap::new();
        let counts = count_table(&self.conn)?;
        let (count_join, count_alias) = if counts == "score_best" {
            ("", "b")
        } else {
            (
                "JOIN chart_select_counts c USING (chart_sha256, ln_policy, double_option, rule_mode)",
                "c",
            )
        };

        // Play-only exports can open pre-v22 profiles read-only. They have
        // chart records but no link to the representative play or its options.
        let (history_id, play_options) = if counts == "score_best"
            && self
                .conn
                .prepare_cached("SELECT best_score_history_id FROM score_best LIMIT 0")
                .is_err()
        {
            ("NULL", "NULL, NULL, NULL")
        } else {
            ("b.best_score_history_id", "h.arrange, h.arrange_2p, h.applied_double_option")
        };

        for chunk in unique_keys.chunks(SCORE_KEY_LOOKUP_BATCH_SIZE) {
            let placeholders =
                std::iter::repeat_n("(?, ?, ?, ?)", chunk.len()).collect::<Vec<_>>().join(", ");
            let eligible_prior = eligible_prior_condition(&self.conn);
            let sql = format!(
                "SELECT
                    b.chart_sha256,
                    b.ln_policy,
                    b.double_option,
                    b.rule_mode,
                    b.clear_type,
                    b.gauge_type,
                    b.gauge_value,
                    b.ex_score,
                    b.bp,
                    b.cb,
                    b.max_combo,
                    b.fast_pgreat,
                    b.slow_pgreat,
                    b.fast_great,
                    b.slow_great,
                    b.fast_good,
                    b.slow_good,
                    b.fast_bad,
                    b.slow_bad,
                    b.fast_poor,
                    b.slow_poor,
                    b.fast_empty_poor,
                    b.slow_empty_poor,
                    {count_alias}.play_count,
                    {count_alias}.clear_count,
                    b.device_type,
                    b.played_at,
                    b.replay_path,
                    {play_options},
                    CASE WHEN {history_id} IS NOT NULL
                    OR b.ex_score != 0 OR b.bp != 0 OR b.cb != 0 OR b.max_combo != 0
                    THEN 1 ELSE EXISTS (
                        SELECT 1 FROM score_history AS prior
                        WHERE prior.chart_sha256 = b.chart_sha256
                          AND prior.ln_policy = b.ln_policy
                          AND prior.double_option = b.double_option
                          AND CASE prior.rule_mode WHEN 'Lr2Oraja' THEN 'Lr2Oraja'
                              WHEN 'Dx' THEN 'Dx' WHEN 'Lr2' THEN 'Lr2' ELSE 'Beatoraja' END = b.rule_mode
                          {eligible_prior}
                    ) END
                FROM score_best b {count_join}
                LEFT JOIN score_history h ON h.id = {history_id}
                WHERE (b.chart_sha256, b.ln_policy, b.double_option, b.rule_mode)
                    IN ({placeholders})"
            );
            let mut stmt = self.conn.prepare_cached(&sql)?;
            let rows = stmt.query_map(
                params_from_iter(score_key_query_params(chunk)),
                best_score_summary_from_row,
            )?;
            for row in rows {
                let summary = row?;
                let key = ScoreKey::with_options(
                    summary.chart_sha256,
                    summary.ln_policy,
                    summary.double_option,
                    summary.rule_mode,
                );
                found.insert(key, summary);
            }
        }

        Ok(found)
    }
}
