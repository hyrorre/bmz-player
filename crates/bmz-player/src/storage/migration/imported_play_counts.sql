-- One source row can move between BMZ score buckets when its best option changes.
CREATE TABLE IF NOT EXISTS imported_play_counts (
    target_kind TEXT NOT NULL,
    target_hash TEXT NOT NULL,
    source_kind TEXT NOT NULL,
    source_key TEXT NOT NULL,
    source_mode INTEGER NOT NULL,
    ln_policy TEXT NOT NULL,
    rule_mode TEXT NOT NULL,
    double_option TEXT NOT NULL,
    play_count INTEGER NOT NULL,
    clear_count INTEGER NOT NULL,
    played_at INTEGER NOT NULL,
    chart_history_id INTEGER REFERENCES score_history(id) ON DELETE CASCADE,
    course_score_id INTEGER REFERENCES course_scores(id) ON DELETE CASCADE,
    CHECK ((target_kind='chart' AND chart_history_id IS NOT NULL AND course_score_id IS NULL)
        OR (target_kind='course' AND course_score_id IS NOT NULL AND chart_history_id IS NULL)),
    PRIMARY KEY (target_kind, target_hash, source_kind, source_key, source_mode)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_import_counts_chart_history ON imported_play_counts(chart_history_id)
    WHERE chart_history_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_import_counts_course_history ON imported_play_counts(course_score_id)
    WHERE course_score_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS imported_chart_modes (
    history_id INTEGER NOT NULL REFERENCES score_history(id) ON DELETE CASCADE,
    source_mode INTEGER NOT NULL,
    PRIMARY KEY (history_id, source_mode)
) WITHOUT ROWID;
