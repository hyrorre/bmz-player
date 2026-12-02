CREATE TABLE IF NOT EXISTS imported_lr2_player (
    id INTEGER PRIMARY KEY CHECK(id=1), plays INTEGER NOT NULL, clears INTEGER NOT NULL,
    fails INTEGER NOT NULL, seconds INTEGER NOT NULL, maxcombo INTEGER NOT NULL,
    perfect INTEGER NOT NULL, great INTEGER NOT NULL, good INTEGER NOT NULL, bad INTEGER NOT NULL, poor INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS imported_daily_stats (
    day INTEGER PRIMARY KEY, plays INTEGER NOT NULL, clears INTEGER NOT NULL, seconds INTEGER NOT NULL,
    maxcombo INTEGER NOT NULL, epg INTEGER NOT NULL, lpg INTEGER NOT NULL, egr INTEGER NOT NULL, lgr INTEGER NOT NULL,
    egd INTEGER NOT NULL, lgd INTEGER NOT NULL, ebd INTEGER NOT NULL, lbd INTEGER NOT NULL,
    epr INTEGER NOT NULL, lpr INTEGER NOT NULL, ems INTEGER NOT NULL, lms INTEGER NOT NULL
);
CREATE VIEW IF NOT EXISTS imported_daily_deltas AS SELECT day,
    MAX(0, plays-LAG(plays,1,plays) OVER (ORDER BY day)) AS plays,
    MAX(0, clears-LAG(clears,1,clears) OVER (ORDER BY day)) AS clears,
    MAX(0, seconds-LAG(seconds,1,seconds) OVER (ORDER BY day)) AS seconds,
    MAX(0, epg-LAG(epg,1,epg) OVER (ORDER BY day)) AS epg,
    MAX(0, lpg-LAG(lpg,1,lpg) OVER (ORDER BY day)) AS lpg,
    MAX(0, egr-LAG(egr,1,egr) OVER (ORDER BY day)) AS egr,
    MAX(0, lgr-LAG(lgr,1,lgr) OVER (ORDER BY day)) AS lgr,
    MAX(0, egd-LAG(egd,1,egd) OVER (ORDER BY day)) AS egd,
    MAX(0, lgd-LAG(lgd,1,lgd) OVER (ORDER BY day)) AS lgd,
    MAX(0, ebd-LAG(ebd,1,ebd) OVER (ORDER BY day)) AS ebd,
    MAX(0, lbd-LAG(lbd,1,lbd) OVER (ORDER BY day)) AS lbd,
    MAX(0, epr-LAG(epr,1,epr) OVER (ORDER BY day)) AS epr,
    MAX(0, lpr-LAG(lpr,1,lpr) OVER (ORDER BY day)) AS lpr,
    MAX(0, ems-LAG(ems,1,ems) OVER (ORDER BY day)) AS ems,
    MAX(0, lms-LAG(lms,1,lms) OVER (ORDER BY day)) AS lms
FROM imported_daily_stats;
CREATE TABLE IF NOT EXISTS imported_best_updates (
    target_kind TEXT NOT NULL, target_hash TEXT NOT NULL, source_kind TEXT NOT NULL,
    source_mode INTEGER NOT NULL, ln_policy TEXT NOT NULL, rule_mode TEXT NOT NULL, played_at INTEGER NOT NULL,
    old_clear INTEGER NOT NULL, new_clear INTEGER NOT NULL, old_ex INTEGER NOT NULL, new_ex INTEGER NOT NULL,
    old_combo INTEGER NOT NULL, new_combo INTEGER NOT NULL, old_bp INTEGER, new_bp INTEGER,
    old_avg_us INTEGER, new_avg_us INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_imported_update_identity ON imported_best_updates(
    target_kind,target_hash,source_kind,source_mode,played_at,old_clear,new_clear,old_ex,new_ex,old_combo,new_combo,
    coalesce(old_bp,-1),coalesce(new_bp,-1),coalesce(old_avg_us,-1),coalesce(new_avg_us,-1));
CREATE INDEX IF NOT EXISTS idx_imported_update_date ON imported_best_updates(target_kind,played_at,target_hash);
CREATE TABLE IF NOT EXISTS imported_chart_details (
    history_id INTEGER NOT NULL REFERENCES score_history(id) ON DELETE CASCADE, mode INTEGER NOT NULL,
    aggregate_row INTEGER NOT NULL, date INTEGER NOT NULL, avg_us INTEGER, trophy TEXT,
    op_history INTEGER, best_gauge INTEGER, clear_db INTEGER, clear_sd INTEGER, clear_ex INTEGER,
    PRIMARY KEY(history_id,mode,aggregate_row,date)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS imported_course_details (
    course_score_id INTEGER PRIMARY KEY REFERENCES course_scores(id) ON DELETE CASCADE,
    judges TEXT NOT NULL, split INTEGER NOT NULL, avg_us INTEGER, trophy TEXT,
    op_history INTEGER, best_gauge INTEGER, clear_db INTEGER, clear_sd INTEGER, clear_ex INTEGER
);
-- A scoredatalog counter is only a fallback until a score table supplies the same source key.
CREATE TABLE IF NOT EXISTS imported_log_count_origins (
    target_kind TEXT NOT NULL, target_hash TEXT NOT NULL, source_kind TEXT NOT NULL, source_key TEXT NOT NULL,
    source_mode INTEGER NOT NULL, PRIMARY KEY(target_kind,target_hash,source_kind,source_key,source_mode),
    FOREIGN KEY(target_kind,target_hash,source_kind,source_key,source_mode) REFERENCES imported_play_counts
      (target_kind,target_hash,source_kind,source_key,source_mode) ON DELETE CASCADE
) WITHOUT ROWID;
