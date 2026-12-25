use super::*;

/// Extra condition for "an earlier play exists" checks on a best row.
///
/// History excluded from normal bests (BATTLE AS before the auto scratch left
/// scoring) is not an earlier numeric best. Databases below v35 have neither the
/// column nor excluded history; only migration fixtures write to those.
pub(super) fn eligible_prior_condition(conn: &Connection) -> &'static str {
    if conn.prepare_cached("SELECT 1 FROM hidden_course_stages LIMIT 0").is_ok() {
        "AND prior.normal_best_eligible=1 AND prior.id NOT IN (SELECT history_id FROM hidden_course_stages)"
    } else if conn.prepare_cached("SELECT normal_best_eligible FROM score_history LIMIT 0").is_ok()
    {
        "AND prior.normal_best_eligible = 1"
    } else {
        ""
    }
}

pub(super) fn ln_policy_from_row(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<LnScorePolicy> {
    let value: String = row.get(index)?;
    LnScorePolicy::from_str_opt(&value).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            format!("invalid LN score policy: {value}").into(),
        )
    })
}

pub(super) fn double_option_from_row(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<DoubleOptionScoreBucket> {
    let value: String = row.get(index)?;
    Ok(DoubleOptionScoreBucket::from_str_or_off(&value))
}

pub(super) fn applied_double_option_from_row(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<DoubleOption> {
    let value: String = row.get(index)?;
    Ok(DoubleOption::from_persistent_str(&value))
}

pub(super) fn rule_mode_from_row(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<RuleMode> {
    let value: String = row.get(index)?;
    RuleMode::from_str_opt(&value).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            format!("invalid rule mode: {value}").into(),
        )
    })
}

pub(super) fn previous_best_snapshot(
    conn: &Connection,
    key: ScoreKey,
) -> Result<Option<PreviousBestSnapshot>> {
    conn.query_row(
        "SELECT clear_type, ex_score, max_combo, bp, cb
         FROM score_best
         WHERE chart_sha256 = ?1 AND ln_policy = ?2 AND double_option = ?3
           AND rule_mode = ?4",
        params![
            hash_to_hex(&key.chart_sha256),
            key.ln_policy.as_str(),
            key.double_option.as_str(),
            key.rule_mode.as_str(),
        ],
        |row| {
            Ok(PreviousBestSnapshot {
                clear_type: row.get(0)?,
                ex_score: row.get(1)?,
                max_combo: row.get(2)?,
                bp: row.get(3)?,
                cb: row.get(4)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

/// The id for a new `score_history` row. SQLite would give `MAX(id) + 1` and so reuse the
/// ids of deleted rows at the end of the table, but network.db keeps IR state (deletion
/// markers, the success ledger, jobs) by this id: a reused id makes a new play look deleted
/// or already submitted. `score_history_id_floor` (score.db v47) keeps the largest deleted id.
fn next_score_history_id(conn: &Connection) -> Result<i64> {
    let has_floor: bool = conn
        .prepare_cached(
            "SELECT EXISTS(
                SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'score_history_id_floor'
            )",
        )?
        .query_row([], |row| row.get(0))?;
    let sql = if has_floor {
        "SELECT MAX(
            COALESCE((SELECT MAX(id) FROM score_history), 0),
            COALESCE((SELECT max_deleted_id FROM score_history_id_floor WHERE id = 1), 0)
        ) + 1"
    } else {
        "SELECT COALESCE(MAX(id), 0) + 1 FROM score_history"
    };
    Ok(conn.prepare_cached(sql)?.query_row([], |row| row.get(0))?)
}

pub(super) fn insert_score_history(
    conn: &Connection,
    record: &ScoreRecord,
    previous_best: Option<&PreviousBestSnapshot>,
) -> Result<()> {
    let judges = &record.score.judges;
    let bp = score_record_bp(record);
    let cb = score_record_cb(record);
    let id = next_score_history_id(conn)?;
    conn.execute(
        "INSERT INTO score_history (
            id,
            chart_sha256,
            ln_policy,
            double_option,
            played_at,
            clear_type,
            gauge_type,
            gauge_value,
            total_notes,
            ex_score,
            bp,
            cb,
            max_combo,
            fast_pgreat,
            slow_pgreat,
            fast_great,
            slow_great,
            fast_good,
            slow_good,
            fast_bad,
            slow_bad,
            fast_poor,
            slow_poor,
            fast_empty_poor,
            slow_empty_poor,
            random_seed,
            arrange,
            arrange_2p,
            gauge_option,
            rule_mode,
            assist_mask,
            autoplay,
            device_type,
            replay_path,
            source_kind,
            applied_double_option,
            old_clear_type,
            old_ex_score,
            old_max_combo,
            old_bp,
            old_cb,
            seed_scheme
        ) VALUES (
            ?42,
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
            ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30,
            ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38, ?39, ?40, ?41
        )",
        params![
            hash_to_hex(&record.chart_sha256),
            record.ln_policy.as_str(),
            record.double_option.as_str(),
            record.played_at,
            record.clear_type.as_str(),
            gauge_type_str(record.gauge_type),
            record.gauge_value,
            record.total_notes,
            record.score.ex_score(),
            bp,
            cb,
            record.score.max_combo,
            judges.fast_pgreat,
            judges.slow_pgreat,
            judges.fast_great,
            judges.slow_great,
            judges.fast_good,
            judges.slow_good,
            judges.fast_bad,
            judges.slow_bad,
            judges.fast_poor,
            judges.slow_poor,
            judges.fast_empty_poor,
            judges.slow_empty_poor,
            record.random_seed,
            record.arrange.as_str(),
            record.arrange_2p.as_str(),
            record.gauge_option.as_str(),
            record.rule_mode.as_str(),
            record.assist_mask,
            record.autoplay,
            record.device_type.as_str(),
            record.replay_path.as_str(),
            record.source_kind.as_str(),
            record.applied_double_option.to_persistent_str(),
            previous_best.map(|best| best.clear_type.as_str()),
            previous_best.map(|best| best.ex_score),
            previous_best.map(|best| best.max_combo),
            previous_best.map(|best| best.bp),
            previous_best.map(|best| best.cb),
            record.seed_scheme.as_str(),
            id,
        ],
    )?;
    if let Some(freq_semitones) = record.freq_semitones {
        conn.prepare_cached("UPDATE score_history SET freq_semitones = ?1 WHERE id = ?2")?
            .execute(params![freq_semitones, id])?;
    }
    // Only imports carry independent source evidence. Leave ordinary histories
    // at the nullable column's default, without changing their computed BP.
    if let Some(source_min_bp) = score_record_source_min_bp(record) {
        conn.execute(
            "UPDATE score_history SET source_min_bp = ?1 WHERE id = ?2",
            params![source_min_bp, conn.last_insert_rowid()],
        )?;
    }
    Ok(())
}

// Match the persisted source score, not the import timestamp, device choice,
// independent BP minimum, or local row id. Include the destination rule.
fn import_fingerprint(conn: &Connection, id: i64) -> Result<Option<[u8; 32]>> {
    use sha2::{Digest, Sha256};
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT json_array(source_kind,chart_sha256,ln_policy,double_option,
        clear_type,gauge_type,gauge_value,total_notes,ex_score,bp,cb,max_combo,
        fast_pgreat,slow_pgreat,fast_great,slow_great,fast_good,slow_good,fast_bad,slow_bad,
        fast_poor,slow_poor,fast_empty_poor,slow_empty_poor,random_seed,arrange,arrange_2p,
        gauge_option,{HISTORY_RULE_SQL},assist_mask,autoplay,applied_double_option,seed_scheme)
        FROM score_history WHERE id=?1 AND source_kind IN ('Lr2','Beatoraja','Lr2Oraja','Lr2OrajaDx')
        AND course_score_id IS NULL"
    ))?;
    Ok(stmt.query_row([id], |r| Ok(Sha256::digest(r.get_ref(0)?.as_bytes()?).into())).optional()?)
}

pub(super) fn remember_import_keys(conn: &Connection, ids: &[i64]) -> Result<()> {
    let mut save = conn.prepare_cached(
        "INSERT OR IGNORE INTO imported_ir_keys
        SELECT ?1,idempotency_key FROM score_history_ir_identity WHERE score_history_id=?2",
    )?;
    for &id in ids {
        if let Some(hash) = import_fingerprint(conn, id)? {
            save.execute(params![hash, id])?;
        }
    }
    Ok(())
}

pub(super) fn restore_import_key(conn: &Connection, id: i64) -> Result<()> {
    if crate::storage::migration::table_exists(conn, "imported_ir_keys")?
        && let Some(hash) = import_fingerprint(conn, id)?
    {
        conn.prepare_cached(
            "UPDATE OR IGNORE score_history_ir_identity SET idempotency_key=k.idempotency_key
            FROM imported_ir_keys k WHERE k.fingerprint=?1 AND score_history_id=?2",
        )?
        .execute(params![hash, id])?;
    }
    Ok(())
}

pub(super) fn insert_score_history_ir_identity(
    conn: &Connection,
    score_history_id: i64,
) -> Result<()> {
    let idempotency_key = crate::ir::payload::new_score_idempotency_key()?;
    conn.execute(
        "INSERT INTO score_history_ir_identity (score_history_id, idempotency_key)
         VALUES (?1, ?2)",
        params![score_history_id, idempotency_key],
    )?;
    Ok(())
}

pub(super) fn score_history_id_for_source(
    conn: &Connection,
    key: &ScoreHistorySourceKey,
) -> Result<Option<i64>> {
    conn.query_row(
        "SELECT score_history_id
         FROM score_history_sources
         WHERE source = ?1
           AND provider = ?2
           AND account_id = ?3
           AND remote_score_id = ?4",
        params![
            key.source.as_str(),
            key.provider.as_str(),
            key.account_id.as_str(),
            key.remote_score_id.as_str(),
        ],
        |row| row.get(0),
    )
    .optional()
    .map_err(Into::into)
}

pub(super) fn insert_score_history_source(
    conn: &Connection,
    score_history_id: i64,
    source: &ScoreHistorySourceRecord,
    ignore_duplicate: bool,
) -> Result<usize> {
    let insert = if ignore_duplicate { "INSERT OR IGNORE" } else { "INSERT" };
    let sql = format!(
        "{insert} INTO score_history_sources (
            score_history_id, source, provider, account_id, remote_score_id,
            verification, server_received_at, imported_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
    );
    conn.execute(
        &sql,
        params![
            score_history_id,
            source.key.source.as_str(),
            source.key.provider.as_str(),
            source.key.account_id.as_str(),
            source.key.remote_score_id.as_str(),
            source.verification.as_str(),
            source.server_received_at,
            source.imported_at,
        ],
    )
    .map_err(Into::into)
}

pub(super) fn record_rule_mode(record: &ScoreRecord) -> RuleMode {
    RuleMode::from_str_opt(&record.rule_mode).unwrap_or(RuleMode::Beatoraja)
}

pub(super) fn update_player_stats(conn: &Connection, record: &ScoreRecord) -> Result<()> {
    let judges = &record.score.judges;
    let clear_increment = u32::from(is_counted_clear(record.clear_type));
    conn.execute(
        "INSERT INTO player_stats (
            id,
            play_count,
            clear_count,
            playtime_seconds,
            max_combo,
            fast_pgreat,
            slow_pgreat,
            fast_great,
            slow_great,
            fast_good,
            slow_good,
            fast_bad,
            slow_bad,
            fast_poor,
            slow_poor,
            fast_empty_poor,
            slow_empty_poor,
            updated_at
        ) VALUES (
            1, 1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16
        )
        ON CONFLICT(id) DO UPDATE SET
            play_count = play_count + 1,
            clear_count = clear_count + excluded.clear_count,
            playtime_seconds = playtime_seconds + excluded.playtime_seconds,
            max_combo = max(max_combo, excluded.max_combo),
            fast_pgreat = fast_pgreat + excluded.fast_pgreat,
            slow_pgreat = slow_pgreat + excluded.slow_pgreat,
            fast_great = fast_great + excluded.fast_great,
            slow_great = slow_great + excluded.slow_great,
            fast_good = fast_good + excluded.fast_good,
            slow_good = slow_good + excluded.slow_good,
            fast_bad = fast_bad + excluded.fast_bad,
            slow_bad = slow_bad + excluded.slow_bad,
            fast_poor = fast_poor + excluded.fast_poor,
            slow_poor = slow_poor + excluded.slow_poor,
            fast_empty_poor = fast_empty_poor + excluded.fast_empty_poor,
            slow_empty_poor = slow_empty_poor + excluded.slow_empty_poor,
            updated_at = max(updated_at, excluded.updated_at)",
        params![
            clear_increment,
            record.playtime_seconds,
            record.score.max_combo,
            judges.fast_pgreat,
            judges.slow_pgreat,
            judges.fast_great,
            judges.slow_great,
            judges.fast_good,
            judges.slow_good,
            judges.fast_bad,
            judges.slow_bad,
            judges.fast_poor,
            judges.slow_poor,
            judges.fast_empty_poor,
            judges.slow_empty_poor,
            record.played_at,
        ],
    )?;
    Ok(())
}

pub(super) fn upsert_score_best(
    conn: &Connection,
    record: &ScoreRecord,
    history_id: i64,
) -> Result<()> {
    let judges = &record.score.judges;
    let ghost = encode_beatoraja_ghost(&record.score.ghost)?;
    let clear_increment = u32::from(is_counted_clear(record.clear_type));
    let bp = score_record_best_bp(record);
    let cb = score_record_best_cb(record);
    let rule_mode = record_rule_mode(record);
    if !ghost.is_empty()
        && record.source_kind == ScoreSourceKind::Local
        && crate::storage::migration::table_exists(conn, "surviving_ghost")?
    {
        // Save only the best local representative, even when a stronger
        // imported score is already displayed.
        let local = "chart_sha256=?1 AND ln_policy=?2 AND double_option=?3
            AND CASE WHEN rule_mode IN ('Lr2','Lr2Oraja','Dx') THEN rule_mode ELSE 'Beatoraja' END=?4
            AND source_kind='Local'";
        let key = params![
            hash_to_hex(&record.chart_sha256),
            record.ln_policy.as_str(),
            record.double_option.as_str(),
            rule_mode.as_str()
        ];
        let best: i64 = conn.query_row(
            &format!(
                "SELECT id FROM score_history WHERE {local}
             AND normal_best_eligible=1 AND id NOT IN (SELECT history_id FROM hidden_course_stages)
             ORDER BY ex_score DESC,bp,cb,max_combo DESC,id LIMIT 1"
            ),
            key,
            |r| r.get(0),
        )?;
        if best == history_id {
            conn.execute(
                &format!(
                    "DELETE FROM surviving_ghost WHERE history_id IN (
                SELECT id FROM score_history WHERE {local})"
                ),
                key,
            )?;
            conn.execute("INSERT INTO surviving_ghost VALUES (?1,?2)", params![history_id, ghost])?;
        }
    }
    let inserted = conn.execute(
        "INSERT INTO score_best (
            chart_sha256,
            ln_policy,
            double_option,
            rule_mode,
            clear_type,
            gauge_type,
            gauge_value,
            ex_score,
            bp,
            cb,
            max_combo,
            fast_pgreat,
            slow_pgreat,
            fast_great,
            slow_great,
            fast_good,
            slow_good,
            fast_bad,
            slow_bad,
            fast_poor,
            slow_poor,
            fast_empty_poor,
            slow_empty_poor,
            played_at,
            replay_path,
            ghost,
            device_type,
            best_score_history_id,
            play_count,
            clear_count
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
            ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30
        )
        ON CONFLICT(chart_sha256, ln_policy, double_option, rule_mode) DO NOTHING",
        params![
            hash_to_hex(&record.chart_sha256),
            record.ln_policy.as_str(),
            record.double_option.as_str(),
            rule_mode.as_str(),
            record.clear_type.as_str(),
            gauge_type_str(record.gauge_type),
            record.gauge_value,
            record.score.ex_score(),
            bp,
            cb,
            record.score.max_combo,
            judges.fast_pgreat,
            judges.slow_pgreat,
            judges.fast_great,
            judges.slow_great,
            judges.fast_good,
            judges.slow_good,
            judges.fast_bad,
            judges.slow_bad,
            judges.fast_poor,
            judges.slow_poor,
            judges.fast_empty_poor,
            judges.slow_empty_poor,
            record.played_at,
            record.replay_path.as_str(),
            ghost,
            record.device_type.as_str(),
            history_id,
            1_u32,
            clear_increment,
        ],
    )?;
    if inserted > 0 {
        return Ok(());
    }

    let chart_sha256 = hash_to_hex(&record.chart_sha256);
    conn.execute(
        "UPDATE score_best
         SET play_count = play_count + 1,
             clear_count = clear_count + ?2
         WHERE chart_sha256 = ?1 AND ln_policy = ?3 AND double_option = ?4
           AND rule_mode = ?5",
        params![
            chart_sha256,
            clear_increment,
            record.ln_policy.as_str(),
            record.double_option.as_str(),
            rule_mode.as_str(),
        ],
    )?;

    let eligible_prior = eligible_prior_condition(conn);
    let (current_ex_score, current_clear_rank, representative, has_numeric_best) = conn.query_row(
        &format!(
            "SELECT b.ex_score, b.clear_type, h.ex_score, h.bp, h.cb, h.max_combo,
                b.best_score_history_id IS NOT NULL
                OR b.ex_score != 0 OR b.bp != 0 OR b.cb != 0 OR b.max_combo != 0
                OR EXISTS (
                    SELECT 1 FROM score_history AS prior
                    WHERE prior.chart_sha256 = b.chart_sha256
                      AND prior.ln_policy = b.ln_policy
                      AND prior.double_option = b.double_option
                      AND CASE prior.rule_mode
                          WHEN 'Lr2Oraja' THEN 'Lr2Oraja'
                          WHEN 'Dx' THEN 'Dx' WHEN 'Lr2' THEN 'Lr2' ELSE 'Beatoraja' END = b.rule_mode
                      AND prior.id != ?5 {eligible_prior}
                )
         FROM score_best AS b
         LEFT JOIN score_history AS h ON h.id = b.best_score_history_id
           AND h.chart_sha256 = b.chart_sha256 AND h.ln_policy = b.ln_policy
           AND h.double_option = b.double_option
           AND CASE h.rule_mode WHEN 'Lr2Oraja' THEN 'Lr2Oraja'
               WHEN 'Dx' THEN 'Dx' WHEN 'Lr2' THEN 'Lr2' ELSE 'Beatoraja' END = b.rule_mode
         WHERE b.chart_sha256 = ?1 AND b.ln_policy = ?2 AND b.double_option = ?3
           AND b.rule_mode = ?4"
        ),
        params![
            hash_to_hex(&record.chart_sha256),
            record.ln_policy.as_str(),
            record.double_option.as_str(),
            rule_mode.as_str(),
            history_id,
        ],
        |row| {
            let clear_type: String = row.get(1)?;
            let representative = row
                .get::<_, Option<u32>>(2)?
                .map(|ex_score| {
                    Ok::<_, rusqlite::Error>(ScoreRepresentativeRank {
                        ex_score,
                        bp: row.get(3)?,
                        cb: row.get(4)?,
                        max_combo: row.get(5)?,
                    })
                })
                .transpose()?;
            Ok((
                row.get::<_, u32>(0)?,
                clear_rank_from_name(&clear_type),
                representative,
                row.get::<_, bool>(6)?,
            ))
        },
    )?;
    // Aggregate extrema can come from different plays. Only the representative
    // history supplies tie-break metrics. If legacy provenance is missing, keep
    // its metadata on a tie rather than comparing against aggregate values.
    let should_update_representative = representative.map_or_else(
        || !has_numeric_best || record.score.ex_score() > current_ex_score,
        |current| score_best_should_update_representative(record, current),
    );
    let should_update_clear = record.clear_type as u8 > current_clear_rank;
    // A clear-only row has neutral zeroes, not a BP/CB best of zero. Its first
    // numeric play initializes those fields, even if that play has EX = 0.
    conn.execute(
        "UPDATE score_best SET
            bp = CASE WHEN ?8 THEN min(bp, ?2) ELSE ?2 END,
            cb = CASE WHEN ?8 THEN min(cb, ?3) ELSE ?3 END,
            max_combo = max(max_combo, ?4),
            ex_score = max(ex_score, ?9)
         WHERE chart_sha256 = ?1 AND ln_policy = ?5 AND double_option = ?6
           AND rule_mode = ?7",
        params![
            hash_to_hex(&record.chart_sha256),
            bp,
            cb,
            record.score.max_combo,
            record.ln_policy.as_str(),
            record.double_option.as_str(),
            rule_mode.as_str(),
            has_numeric_best,
            record.score.ex_score(),
        ],
    )?;
    if should_update_representative {
        conn.execute(
            "UPDATE score_best SET
                fast_pgreat = ?2,
                slow_pgreat = ?3,
                fast_great = ?4,
                slow_great = ?5,
                fast_good = ?6,
                slow_good = ?7,
                fast_bad = ?8,
                slow_bad = ?9,
                fast_poor = ?10,
                slow_poor = ?11,
                fast_empty_poor = ?12,
                slow_empty_poor = ?13,
                played_at = ?14,
                replay_path = ?15,
                ghost = ?16,
                device_type = ?17,
                best_score_history_id = ?18
             WHERE chart_sha256 = ?1 AND ln_policy = ?19 AND double_option = ?20
               AND rule_mode = ?21",
            params![
                hash_to_hex(&record.chart_sha256),
                judges.fast_pgreat,
                judges.slow_pgreat,
                judges.fast_great,
                judges.slow_great,
                judges.fast_good,
                judges.slow_good,
                judges.fast_bad,
                judges.slow_bad,
                judges.fast_poor,
                judges.slow_poor,
                judges.fast_empty_poor,
                judges.slow_empty_poor,
                record.played_at,
                record.replay_path.as_str(),
                ghost,
                record.device_type.as_str(),
                history_id,
                record.ln_policy.as_str(),
                record.double_option.as_str(),
                rule_mode.as_str(),
            ],
        )?;
    }

    if should_update_clear {
        conn.execute(
            "UPDATE score_best SET
                clear_type = ?2,
                gauge_type = ?3,
                gauge_value = ?4
             WHERE chart_sha256 = ?1 AND ln_policy = ?5 AND double_option = ?6
               AND rule_mode = ?7",
            params![
                hash_to_hex(&record.chart_sha256),
                record.clear_type.as_str(),
                gauge_type_str(record.gauge_type),
                record.gauge_value,
                record.ln_policy.as_str(),
                record.double_option.as_str(),
                rule_mode.as_str(),
            ],
        )?;
    }
    Ok(())
}

/// 数値スコアを無効化したプレイについて、ランプと回数だけを更新する。
///
/// 新規キーには中立値の score_best 行を作る。後から通常プレイが記録されると
/// [`upsert_score_best`] が数値項目と `best_score_history_id` を通常どおり埋める。
pub(super) fn upsert_score_best_clear_only(conn: &Connection, record: &ScoreRecord) -> Result<()> {
    let clear_increment = u32::from(is_counted_clear(record.clear_type));
    let rule_mode = record_rule_mode(record);
    let chart_sha256 = hash_to_hex(&record.chart_sha256);
    if crate::storage::migration::table_exists(conn, "assisted_best")? {
        conn.execute(&format!(
            "INSERT INTO assisted_best VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(chart_sha256,ln_policy,double_option,rule_mode) DO UPDATE SET
                clear_type=excluded.clear_type,gauge_type=excluded.gauge_type,gauge_value=excluded.gauge_value,
                played_at=excluded.played_at,device_type=excluded.device_type
             WHERE {} > {}", clear_rank("excluded.clear_type"),clear_rank("assisted_best.clear_type")),
            params![chart_sha256,record.ln_policy.as_str(),record.double_option.as_str(),rule_mode.as_str(),
            record.clear_type.as_str(),gauge_type_str(record.gauge_type),record.gauge_value,
            record.played_at,record.device_type.as_str()])?;
        conn.execute(
            "UPDATE retained_player_max SET max_combo=MAX(max_combo,?1)",
            [record.score.max_combo],
        )?;
    }
    let inserted = conn.execute(
        "INSERT INTO score_best (
            chart_sha256, ln_policy, double_option, rule_mode,
            clear_type, gauge_type, gauge_value,
            ex_score, bp, cb, max_combo,
            fast_pgreat, slow_pgreat, fast_great, slow_great,
            fast_good, slow_good, fast_bad, slow_bad,
            fast_poor, slow_poor, fast_empty_poor, slow_empty_poor,
            played_at, replay_path, ghost, device_type,
            best_score_history_id, play_count, clear_count
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7,
            0, 0, 0, 0,
            0, 0, 0, 0,
            0, 0, 0, 0,
            0, 0, 0, 0,
            ?8, '', '', ?9,
            NULL, 1, ?10
        )
        ON CONFLICT(chart_sha256, ln_policy, double_option, rule_mode) DO NOTHING",
        params![
            chart_sha256,
            record.ln_policy.as_str(),
            record.double_option.as_str(),
            rule_mode.as_str(),
            record.clear_type.as_str(),
            gauge_type_str(record.gauge_type),
            record.gauge_value,
            record.played_at,
            record.device_type.as_str(),
            clear_increment,
        ],
    )?;
    if inserted > 0 {
        return Ok(());
    }

    conn.execute(
        "UPDATE score_best
         SET play_count = play_count + 1,
             clear_count = clear_count + ?2
         WHERE chart_sha256 = ?1 AND ln_policy = ?3 AND double_option = ?4
           AND rule_mode = ?5",
        params![
            chart_sha256,
            clear_increment,
            record.ln_policy.as_str(),
            record.double_option.as_str(),
            rule_mode.as_str(),
        ],
    )?;

    let current_clear: String = conn.query_row(
        "SELECT clear_type
         FROM score_best
         WHERE chart_sha256 = ?1 AND ln_policy = ?2 AND double_option = ?3
           AND rule_mode = ?4",
        params![
            chart_sha256,
            record.ln_policy.as_str(),
            record.double_option.as_str(),
            rule_mode.as_str(),
        ],
        |row| row.get(0),
    )?;
    if record.clear_type as u8 > clear_rank_from_name(&current_clear) {
        conn.execute(
            "UPDATE score_best
             SET clear_type = ?2,
                 gauge_type = ?3,
                 gauge_value = ?4,
                 played_at = CASE WHEN best_score_history_id IS NULL THEN ?8 ELSE played_at END,
                 device_type = CASE WHEN best_score_history_id IS NULL THEN ?9 ELSE device_type END
             WHERE chart_sha256 = ?1 AND ln_policy = ?5 AND double_option = ?6
               AND rule_mode = ?7",
            params![
                chart_sha256,
                record.clear_type.as_str(),
                gauge_type_str(record.gauge_type),
                record.gauge_value,
                record.ln_policy.as_str(),
                record.double_option.as_str(),
                rule_mode.as_str(),
                record.played_at,
                record.device_type.as_str(),
            ],
        )?;
    }
    Ok(())
}

pub(super) fn gauge_type_str(gauge_type: Option<GaugeType>) -> &'static str {
    gauge_type.map(GaugeType::as_str).unwrap_or("")
}

pub(super) fn is_counted_clear(clear_type: ClearType) -> bool {
    !matches!(clear_type, ClearType::NoPlay | ClearType::Failed)
}

pub(super) fn score_best_should_update_representative(
    record: &ScoreRecord,
    current: ScoreRepresentativeRank,
) -> bool {
    let next = ScoreRepresentativeRank {
        ex_score: record.score.ex_score(),
        bp: score_record_bp(record),
        cb: score_record_cb(record),
        max_combo: record.score.max_combo,
    };
    (next.ex_score, std::cmp::Reverse(next.bp), std::cmp::Reverse(next.cb), next.max_combo)
        > (
            current.ex_score,
            std::cmp::Reverse(current.bp),
            std::cmp::Reverse(current.cb),
            current.max_combo,
        )
}

pub(super) fn score_record_bp(record: &ScoreRecord) -> u32 {
    if record.count_unprocessed_notes {
        record.score.bp_with_unprocessed_notes(record.total_notes)
    } else {
        record.score.bp()
    }
}

pub(super) fn score_record_source_min_bp(record: &ScoreRecord) -> Option<u32> {
    (record.source_kind != ScoreSourceKind::Local).then_some(record.source_min_bp).flatten()
}

pub(super) fn ensure_beatoraja_aggregate_source(record: &ScoreRecord) -> Result<()> {
    anyhow::ensure!(
        matches!(
            record.source_kind,
            ScoreSourceKind::Beatoraja | ScoreSourceKind::Lr2Oraja | ScoreSourceKind::Lr2OrajaDx
        ),
        "aggregate reconciliation requires a beatoraja-family score-table import"
    );
    Ok(())
}

/// The aggregate may use source minbp; representative ranking and history.bp
/// must continue using the BP computed from this record's judgement counts.
pub(super) fn score_record_best_bp(record: &ScoreRecord) -> u32 {
    let bp = score_record_bp(record);
    // LR2 merges Empty Poor into Poor, so its processed-note count is only an
    // upper bound. Do not let that optimistic estimate undercut known minbp.
    if record.source_kind == ScoreSourceKind::Lr2 {
        return record.source_min_bp.unwrap_or(bp);
    }
    score_record_source_min_bp(record).map_or(bp, |source| source.min(bp))
}

/// An imported lamp can prove a zero-CB play independently of the EX judges.
/// Keep history and representative ranking on score_record_cb instead.
pub(super) fn score_record_best_cb(record: &ScoreRecord) -> u32 {
    if record.source_kind != ScoreSourceKind::Local
        && matches!(record.clear_type, ClearType::FullCombo | ClearType::Perfect | ClearType::Max)
    {
        0
    } else {
        score_record_cb(record)
    }
}

pub(super) fn score_record_cb(record: &ScoreRecord) -> u32 {
    if record.count_unprocessed_notes {
        record.score.cb_with_unprocessed_notes(record.total_notes)
    } else {
        record.score.cb()
    }
}

pub(super) fn clear_rank_from_name(value: &str) -> u8 {
    match value {
        "NoPlay" => ClearType::NoPlay as u8,
        "Failed" => ClearType::Failed as u8,
        "AssistEasy" => ClearType::AssistEasy as u8,
        "LightAssistEasy" => ClearType::LightAssistEasy as u8,
        "Easy" => ClearType::Easy as u8,
        "Normal" => ClearType::Normal as u8,
        "Hard" => ClearType::Hard as u8,
        "ExHard" => ClearType::ExHard as u8,
        "FullCombo" => ClearType::FullCombo as u8,
        "Perfect" => ClearType::Perfect as u8,
        "Max" => ClearType::Max as u8,
        _ => ClearType::NoPlay as u8,
    }
}
