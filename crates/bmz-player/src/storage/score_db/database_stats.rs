use super::*;

const PLAYER_STATS_COLUMNS: &str = "play_count, clear_count, playtime_seconds, max_combo,
    fast_pgreat, slow_pgreat, fast_great, slow_great, fast_good, slow_good, fast_bad, slow_bad,
    fast_poor, slow_poor, fast_empty_poor, slow_empty_poor, updated_at";

impl ScoreDatabase {
    /// Returns local-calendar day ranges, newest first.
    ///
    /// Unlike `current_daily_statistics_range`, these ranges intentionally do
    /// not honor the manual daily-statistics reset marker: virtual folders
    /// describe calendar history rather than the resettable stats panel.
    pub fn recent_local_day_ranges(&self, day_count: usize) -> Result<Vec<(i64, i64)>> {
        let mut ranges = Vec::with_capacity(day_count);
        for offset in 0..day_count {
            let modifier = format!("-{offset} days");
            let range = self.conn.query_row(
                "SELECT
                    CAST(strftime('%s', date('now', 'localtime', ?1), 'utc') AS INTEGER),
                    CAST(strftime(
                        '%s', date('now', 'localtime', ?1), '+1 day', 'utc'
                    ) AS INTEGER)",
                params![modifier],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            ranges.push(range);
        }
        Ok(ranges)
    }

    /// Finds local play improvements and dated external scorelog improvements.
    pub fn chart_update_times_since(
        &self,
        keys: &[ScoreKey],
        start_at: i64,
    ) -> Result<HashMap<ScoreKey, ChartUpdateTimes>> {
        if keys.is_empty() {
            return Ok(HashMap::new());
        }
        let accepted: HashSet<ScoreKey> = keys.iter().copied().collect();
        let mut updates = HashMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT
                chart_sha256, ln_policy, double_option, rule_mode, played_at,
                clear_type, old_clear_type, ex_score, old_ex_score
             FROM score_history
             WHERE source_kind = 'Local'
               AND autoplay = 0
               AND played_at >= ?1
             ORDER BY played_at ASC, id ASC",
        )?;
        let mut rows = stmt.query(params![start_at])?;
        while let Some(row) = rows.next()? {
            let chart_sha256 = hex_to_hash::<32>(&row.get::<_, String>(0)?)?;
            let Some(ln_policy) = LnScorePolicy::from_str_opt(&row.get::<_, String>(1)?) else {
                continue;
            };
            let double_option = DoubleOptionScoreBucket::from_str_or_off(&row.get::<_, String>(2)?);
            let rule_mode =
                RuleMode::from_str_opt(&row.get::<_, String>(3)?).unwrap_or(RuleMode::Beatoraja);
            let key = ScoreKey::with_options(chart_sha256, ln_policy, double_option, rule_mode);
            if !accepted.contains(&key) {
                continue;
            }

            let played_at: i64 = row.get(4)?;
            let clear_type: String = row.get(5)?;
            let old_clear_type: Option<String> = row.get(6)?;
            let ex_score: u32 = row.get(7)?;
            let old_ex_score: Option<u32> = row.get(8)?;
            let entry = updates.entry(key).or_insert_with(ChartUpdateTimes::default);
            if old_clear_type.as_deref().is_none_or(|old| {
                ClearType::rank_from_label(&clear_type) > ClearType::rank_from_label(old)
            }) {
                entry.lamp.push(played_at);
            }
            if old_ex_score.is_none_or(|old| ex_score > old) {
                entry.score.push(played_at);
            }
        }
        if crate::storage::migration::table_exists(&self.conn, "imported_best_updates")? {
            // The source logs a chart/mode, without an individual DP option.
            let mut stmt = self.conn.prepare_cached(
                "SELECT target_hash, ln_policy, rule_mode, played_at, new_clear>old_clear, new_ex>old_ex
                 FROM imported_best_updates
                 WHERE target_kind='chart' AND played_at>=?1 AND (new_clear>old_clear OR new_ex>old_ex)
                 ORDER BY played_at"
            )?;
            let mut rows = stmt.query([start_at])?;
            while let Some(row) = rows.next()? {
                let hash = hex_to_hash::<32>(row.get_ref(0)?.as_str()?)?;
                let Some(ln) = LnScorePolicy::from_str_opt(row.get_ref(1)?.as_str()?) else {
                    continue;
                };
                let Some(rule) = RuleMode::from_str_opt(row.get_ref(2)?.as_str()?) else {
                    continue;
                };
                for bucket in [
                    DoubleOptionScoreBucket::Off,
                    DoubleOptionScoreBucket::Battle,
                    DoubleOptionScoreBucket::BattleAutoScratch,
                ] {
                    let key = ScoreKey::with_options(hash, ln, bucket, rule);
                    if accepted.contains(&key) {
                        let entry = updates.entry(key).or_default();
                        if row.get::<_, bool>(4)? {
                            entry.lamp.push(row.get(3)?);
                        }
                        if row.get::<_, bool>(5)? {
                            entry.score.push(row.get(3)?);
                        }
                    }
                }
            }
        }
        Ok(updates)
    }

    pub fn player_info(&self) -> Result<PlayerInfo> {
        self.conn
            .query_row(
                "SELECT player_uuid, display_name, created_at, updated_at
                 FROM player_info
                 WHERE id = 1",
                [],
                |row| {
                    Ok(PlayerInfo {
                        player_uuid: row.get(0)?,
                        display_name: row.get(1)?,
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                    })
                },
            )
            .map_err(Into::into)
    }

    pub fn set_player_display_name(&mut self, display_name: &str, updated_at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE player_info
             SET display_name = ?1, updated_at = ?2
             WHERE id = 1",
            params![display_name, updated_at],
        )?;
        Ok(())
    }

    pub fn player_stats(&self) -> Result<PlayerStats> {
        // Read the counters and both sides of the replacement in one SQLite
        // snapshot. Without LR2 player totals, two destination copies of the
        // same LR2 result still contribute only one play.
        let lr2 = if crate::storage::migration::table_exists(&self.conn, "imported_lr2_player")? {
            " UNION ALL SELECT plays,clears,seconds,maxcombo,perfect,0,great,0,good,0,bad,0,poor,0,0,0,0,'lr2' FROM imported_lr2_player"
        } else {
            ""
        };
        let duplicates = if lr2.is_empty() {
            ""
        } else {
            " UNION ALL SELECT 0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,'duplicates'
              WHERE NOT EXISTS (SELECT 1 FROM imported_lr2_player)
                AND EXISTS (SELECT 1 FROM score_history WHERE source_kind='Lr2' AND rule_mode='Lr2')"
        };
        let mut stmt = self.conn.prepare_cached(&format!(
            "WITH baselines AS (SELECT {PLAYER_STATS_COLUMNS}, 'raja' AS family FROM imported_player_stats WHERE id=1 {lr2} {duplicates}),
             families(source_kind,family) AS (VALUES ('Beatoraja','raja'),('Lr2Oraja','raja'),('Lr2OrajaDx','raja'),('Lr2','lr2'))
             SELECT {PLAYER_STATS_COLUMNS}, 0 AS part FROM player_stats WHERE id = 1
             UNION ALL
             SELECT SUM(play_count),SUM(clear_count),SUM(playtime_seconds),MAX(max_combo),
               SUM(fast_pgreat),SUM(slow_pgreat),SUM(fast_great),SUM(slow_great),SUM(fast_good),SUM(slow_good),
               SUM(fast_bad),SUM(slow_bad),SUM(fast_poor),SUM(slow_poor),SUM(fast_empty_poor),SUM(slow_empty_poor),MAX(updated_at),1
             FROM baselines HAVING COUNT(*)>0
             UNION ALL
             SELECT COUNT(*),
                    COUNT(CASE WHEN clear_type NOT IN ('NoPlay', 'Failed') THEN 1 END),
                    0, 0,
                    COALESCE(SUM(fast_pgreat), 0), COALESCE(SUM(slow_pgreat), 0),
                    COALESCE(SUM(fast_great), 0), COALESCE(SUM(slow_great), 0),
                    COALESCE(SUM(fast_good), 0), COALESCE(SUM(slow_good), 0),
                    COALESCE(SUM(fast_bad), 0), COALESCE(SUM(slow_bad), 0),
                    COALESCE(SUM(fast_poor), 0), COALESCE(SUM(slow_poor), 0),
                    COALESCE(SUM(fast_empty_poor), 0), COALESCE(SUM(slow_empty_poor), 0),
                    0, 2
             FROM score_history h
             WHERE h.normal_best_eligible=1 AND EXISTS (SELECT 1 FROM baselines)
               AND (source_kind IN (SELECT source_kind FROM families JOIN baselines USING (family))
                 OR (h.source_kind='Lr2' AND h.rule_mode='Lr2'
                     AND EXISTS (SELECT 1 FROM baselines WHERE family='duplicates')
                     AND EXISTS (SELECT 1 FROM score_history r
                       WHERE r.source_kind='Lr2' AND r.rule_mode='Lr2Oraja' AND r.normal_best_eligible=1
                         AND r.chart_sha256=h.chart_sha256 AND r.ln_policy=h.ln_policy
                         -- LR2 does not store a gauge percentage or a separate gauge
                         -- option. IR may represent both differently on download.
                         AND r.random_seed IS h.random_seed
                         AND (r.double_option,r.clear_type,r.gauge_type,r.total_notes,r.ex_score,r.bp,r.cb,r.max_combo,
                              r.fast_pgreat,r.slow_pgreat,r.fast_great,r.slow_great,r.fast_good,r.slow_good,
                              r.fast_bad,r.slow_bad,r.fast_poor,r.slow_poor,r.fast_empty_poor,r.slow_empty_poor,
                              r.arrange,r.arrange_2p,r.applied_double_option,r.assist_mask,r.autoplay,r.seed_scheme)
                           = (h.double_option,h.clear_type,h.gauge_type,h.total_notes,h.ex_score,h.bp,h.cb,h.max_combo,
                              h.fast_pgreat,h.slow_pgreat,h.fast_great,h.slow_great,h.fast_good,h.slow_good,
                              h.fast_bad,h.slow_bad,h.fast_poor,h.slow_poor,h.fast_empty_poor,h.slow_empty_poor,
                              h.arrange,h.arrange_2p,h.applied_double_option,h.assist_mask,h.autoplay,h.seed_scheme))))
             HAVING EXISTS (SELECT 1 FROM baselines)
             ORDER BY part"
        ))?;
        let mut rows = stmt.query_map([], player_stats_from_row)?;
        let mut stats = rows.next().ok_or(rusqlite::Error::QueryReturnedNoRows)??;
        if let Some(imported) = rows.next() {
            let imported = imported?;
            let covered = rows.next().ok_or(rusqlite::Error::QueryReturnedNoRows)??;
            stats.apply_imported_totals(&imported, &covered);
        }
        Ok(stats)
    }

    pub(in crate::storage) fn store_imported_player_stats(
        conn: &Connection,
        stats: &PlayerStats,
    ) -> Result<()> {
        conn.execute(
            &format!(
                "INSERT OR REPLACE INTO imported_player_stats (id, {PLAYER_STATS_COLUMNS})
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)"
            ),
            params![
                stats.play_count, stats.clear_count, stats.playtime_seconds, stats.max_combo,
                stats.fast_pgreat, stats.slow_pgreat, stats.fast_great, stats.slow_great,
                stats.fast_good, stats.slow_good, stats.fast_bad, stats.slow_bad,
                stats.fast_poor, stats.slow_poor, stats.fast_empty_poor, stats.slow_empty_poor,
                stats.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Combine local play history, full imported calendar days and dated best updates.
    pub fn daily_player_stats_between(
        &self,
        start_at: i64,
        end_at: i64,
    ) -> Result<DailyPlayerStats> {
        let mut stats = self.conn.query_row(
            "SELECT
                    COUNT(*),
                    COALESCE(SUM(CASE
                        WHEN clear_type NOT IN ('NoPlay', 'Failed') THEN 1 ELSE 0
                    END), 0),
                    COALESCE(SUM(fast_pgreat + slow_pgreat), 0),
                    COALESCE(SUM(fast_great + slow_great), 0),
                    COALESCE(SUM(fast_good + slow_good), 0),
                    COALESCE(SUM(fast_bad + slow_bad), 0),
                    COALESCE(SUM(fast_poor + slow_poor), 0),
                    COALESCE(SUM(fast_empty_poor + slow_empty_poor), 0),
                    COALESCE(SUM(CASE
                        WHEN old_ex_score IS NULL OR ex_score > old_ex_score THEN 1 ELSE 0
                    END), 0),
                    COALESCE(SUM(CASE WHEN old_clear_type IS NULL OR
                        CASE clear_type
                            WHEN 'Failed' THEN 1 WHEN 'AssistEasy' THEN 2
                            WHEN 'LightAssistEasy' THEN 3 WHEN 'Easy' THEN 4
                            WHEN 'Normal' THEN 5 WHEN 'Hard' THEN 6
                            WHEN 'ExHard' THEN 7 WHEN 'FullCombo' THEN 8
                            WHEN 'Perfect' THEN 9 WHEN 'Max' THEN 10 ELSE 0 END
                        > CASE old_clear_type
                            WHEN 'Failed' THEN 1 WHEN 'AssistEasy' THEN 2
                            WHEN 'LightAssistEasy' THEN 3 WHEN 'Easy' THEN 4
                            WHEN 'Normal' THEN 5 WHEN 'Hard' THEN 6
                            WHEN 'ExHard' THEN 7 WHEN 'FullCombo' THEN 8
                            WHEN 'Perfect' THEN 9 WHEN 'Max' THEN 10 ELSE 0 END
                        THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE
                        WHEN old_bp IS NULL OR fast_bad + slow_bad + fast_poor + slow_poor < old_bp
                        THEN 1 ELSE 0 END), 0)
                 FROM score_history
                 WHERE source_kind = 'Local'
                   AND autoplay = 0
                   AND played_at >= ?1
                   AND played_at < ?2",
            params![start_at, end_at],
            daily_player_stats_from_row,
        )?;
        if crate::storage::migration::table_exists(&self.conn, "imported_daily_stats")? {
            let daily = self.conn.query_row(
                "SELECT coalesce(sum(plays),0),coalesce(sum(clears),0),
                coalesce(sum(epg+lpg),0),coalesce(sum(egr+lgr),0),coalesce(sum(egd+lgd),0),coalesce(sum(ebd+lbd),0),
                coalesce(sum(epr+lpr),0),coalesce(sum(ems+lms),0),0,0,0 FROM imported_daily_deltas
                WHERE day>0 AND day>=?1 AND unixepoch(day,'unixepoch','localtime','start of day','+1 day','utc')<=?2",
                params![start_at,end_at],
                daily_player_stats_from_row,
            )?;
            stats.play_count += daily.play_count;
            stats.clear_count += daily.clear_count;
            stats.pgreat += daily.pgreat;
            stats.great += daily.great;
            stats.good += daily.good;
            stats.bad += daily.bad;
            stats.poor += daily.poor;
            stats.empty_poor += daily.empty_poor;
            let (ex, lamp, bp): (u64, u64, u64) = self.conn.query_row(
                "SELECT coalesce(sum(new_ex>old_ex),0), coalesce(sum(new_clear>old_clear),0),
                        coalesce(sum(new_bp IS NOT NULL AND (old_bp IS NULL OR new_bp<old_bp)),0)
                 FROM (SELECT DISTINCT target_hash,source_mode,played_at,old_clear,new_clear,old_ex,new_ex,
                                       old_combo,new_combo,old_bp,new_bp,old_avg_us,new_avg_us
                       FROM imported_best_updates WHERE target_kind='chart' AND played_at>=?1 AND played_at<?2)",
                params![start_at,end_at],
                |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
            )?;
            stats.score_update_count += ex;
            stats.clear_update_count += lamp;
            stats.miss_count_update_count += bp;
        }
        Ok(stats)
    }

    /// Aggregate the current calendar day using the host's local timezone.
    pub fn current_local_day_player_stats(&self) -> Result<DailyPlayerStats> {
        self.current_local_day_player_stats_with_start_hour(0)
    }

    pub fn current_local_day_player_stats_with_start_hour(
        &self,
        day_start_hour: u8,
    ) -> Result<DailyPlayerStats> {
        let (start_at, end_at) = self.current_daily_statistics_range(day_start_hour)?;
        self.daily_player_stats_between(start_at, end_at)
    }

    pub fn current_daily_statistics_range(&self, day_start_hour: u8) -> Result<(i64, i64)> {
        let hour = day_start_hour.min(23);
        let shift_to_day = format!("-{hour} hours");
        let shift_from_day = format!("+{hour} hours");
        let (calendar_start, end_at): (i64, i64) = self.conn.query_row(
            "SELECT
                CAST(strftime('%s', date('now', 'localtime', ?1), ?2, 'utc') AS INTEGER),
                CAST(strftime('%s', date('now', 'localtime', ?1), '+1 day', ?2, 'utc') AS INTEGER)",
            params![shift_to_day, shift_from_day],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let reset_at: i64 = self.conn.query_row(
            "SELECT reset_at FROM daily_statistics_state WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        Ok((calendar_start.max(reset_at).min(end_at), end_at))
    }

    pub fn reset_daily_statistics(&self, reset_at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE daily_statistics_state SET reset_at = ?1 WHERE id = 1",
            params![reset_at],
        )?;
        Ok(())
    }

    pub fn daily_recent_chart_sha256s_between(
        &self,
        start_at: i64,
        end_at: i64,
        limit: usize,
    ) -> Result<Vec<[u8; 32]>> {
        let mut stmt = self.conn.prepare(
            "SELECT chart_sha256
             FROM score_history
             WHERE source_kind = 'Local'
               AND autoplay = 0
               AND played_at >= ?1
               AND played_at < ?2
             ORDER BY played_at DESC, id DESC",
        )?;
        let mut rows = stmt.query(params![start_at, end_at])?;
        let mut hashes = Vec::with_capacity(limit);
        let mut previous_hex = None;
        while hashes.len() < limit {
            let Some(row) = rows.next()? else { break };
            let hex: String = row.get(0)?;
            if previous_hex.as_deref() == Some(hex.as_str()) {
                continue;
            }
            previous_hex = Some(hex.clone());
            hashes.push(hex_to_hash::<32>(&hex)?);
        }
        Ok(hashes)
    }
}

impl PlayerStats {
    fn apply_imported_totals(&mut self, imported: &Self, covered: &Self) {
        fn replace(total: &mut u64, covered: u64, imported: u64) {
            *total = total.saturating_sub(covered).saturating_add(imported);
        }

        replace(&mut self.play_count, covered.play_count, imported.play_count);
        replace(&mut self.clear_count, covered.clear_count, imported.clear_count);
        replace(&mut self.fast_pgreat, covered.fast_pgreat, imported.fast_pgreat);
        replace(&mut self.slow_pgreat, covered.slow_pgreat, imported.slow_pgreat);
        replace(&mut self.fast_great, covered.fast_great, imported.fast_great);
        replace(&mut self.slow_great, covered.slow_great, imported.slow_great);
        replace(&mut self.fast_good, covered.fast_good, imported.fast_good);
        replace(&mut self.slow_good, covered.slow_good, imported.slow_good);
        replace(&mut self.fast_bad, covered.fast_bad, imported.fast_bad);
        replace(&mut self.slow_bad, covered.slow_bad, imported.slow_bad);
        replace(&mut self.fast_poor, covered.fast_poor, imported.fast_poor);
        replace(&mut self.slow_poor, covered.slow_poor, imported.slow_poor);
        replace(&mut self.fast_empty_poor, covered.fast_empty_poor, imported.fast_empty_poor);
        replace(&mut self.slow_empty_poor, covered.slow_empty_poor, imported.slow_empty_poor);
        // File imports of individual scores have never added play time. A BMZ
        // maximum may belong to a clear-only play without its own history row.
        self.playtime_seconds = self.playtime_seconds.saturating_add(imported.playtime_seconds);
        self.max_combo = self.max_combo.max(imported.max_combo);
        self.updated_at = self.updated_at.max(imported.updated_at);
    }
}
