-- The caller supplies targets(hash): one chart on import, affected charts on deletion, all snapshots on upgrade.
snapshots AS MATERIALIZED (
    SELECT i.* FROM targets t CROSS JOIN imported_play_counts i
      ON i.target_kind = 'chart' AND i.target_hash = t.hash
),
covered AS (
    SELECT i.target_hash, i.ln_policy, i.double_option, i.rule_mode, h.clear_type,
           ROW_NUMBER() OVER (PARTITION BY h.id ORDER BY
               (i.chart_history_id = h.id) DESC, (i.double_option = h.double_option) DESC,
               i.source_mode, i.source_key) AS match_rank
    FROM snapshots i CROSS JOIN score_history h
      ON h.chart_sha256 = i.target_hash AND h.source_kind = i.source_kind AND h.rule_mode = i.rule_mode
    WHERE h.normal_best_eligible = 1
      AND (EXISTS (SELECT 1 FROM imported_chart_modes m WHERE m.history_id = h.id AND m.source_mode = i.source_mode)
           OR (i.ln_policy = h.ln_policy
               AND NOT EXISTS (SELECT 1 FROM imported_chart_modes m WHERE m.history_id = h.id)
               AND (NOT EXISTS (SELECT 1 FROM score_history_sources s WHERE s.score_history_id=h.id AND s.source='bmz_ir')
                    OR EXISTS (SELECT 1 FROM score_history_sources s WHERE s.score_history_id=h.id AND s.source='score_db_aggregate'))))
      AND (i.played_at = 0 OR h.played_at <= i.played_at OR EXISTS
           (SELECT 1 FROM score_history_sources s WHERE s.score_history_id=h.id AND s.source='score_db_aggregate'))
),
deltas AS (
    -- Include old buckets even when their last source row moved or was deleted.
    SELECT chart_sha256 AS target_hash, ln_policy, double_option, rule_mode, 0 AS plays, 0 AS clears
    FROM chart_select_counts WHERE chart_sha256 IN (SELECT hash FROM targets)
    UNION ALL
    SELECT target_hash, ln_policy, double_option, rule_mode, play_count, clear_count FROM snapshots
    UNION ALL
    SELECT target_hash, ln_policy, double_option, rule_mode, -1, -(clear_type NOT IN ('NoPlay','Failed'))
    FROM covered WHERE match_rank = 1
),
totals AS MATERIALIZED (
    SELECT target_hash, ln_policy, double_option, rule_mode, SUM(plays) AS plays, SUM(clears) AS clears
    FROM deltas GROUP BY target_hash, ln_policy, double_option, rule_mode
)
UPDATE chart_select_counts AS c SET extra_plays = t.plays, extra_clears = t.clears,
    play_count = MAX(0, MIN(4294967295, b.play_count + t.plays)),
    clear_count = MAX(0, MIN(4294967295, b.play_count + t.plays, b.clear_count + t.clears))
FROM totals t JOIN score_best b ON
    (b.chart_sha256,b.ln_policy,b.double_option,b.rule_mode) = (t.target_hash,t.ln_policy,t.double_option,t.rule_mode)
WHERE (c.chart_sha256,c.ln_policy,c.double_option,c.rule_mode) = (t.target_hash,t.ln_policy,t.double_option,t.rule_mode)
  AND (c.extra_plays,c.extra_clears) <> (t.plays,t.clears);
