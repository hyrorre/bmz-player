-- Only uncovered history contributes on top of the latest source totals.
WITH covered_chart_plays AS NOT MATERIALIZED (
    SELECT h.chart_sha256, h.ln_policy, h.rule_mode, h.double_option, h.clear_type
    FROM score_history h
    WHERE h.normal_best_eligible = 1 AND EXISTS (
        SELECT 1 FROM imported_play_counts i
        WHERE i.target_kind = 'chart' AND i.target_hash = h.chart_sha256
          AND i.source_kind = h.source_kind AND i.rule_mode = h.rule_mode
          AND (EXISTS (SELECT 1 FROM imported_chart_modes m
                       WHERE m.history_id = h.id AND m.source_mode = i.source_mode)
               OR (i.ln_policy = h.ln_policy
                   AND NOT EXISTS (SELECT 1 FROM imported_chart_modes m WHERE m.history_id = h.id)
                   AND (NOT EXISTS (SELECT 1 FROM score_history_sources s
                                    WHERE s.score_history_id = h.id AND s.source = 'bmz_ir')
                        OR EXISTS (SELECT 1 FROM score_history_sources s
                                   WHERE s.score_history_id = h.id AND s.source = 'score_db_aggregate'))))
          AND (i.played_at = 0 OR h.played_at <= i.played_at OR EXISTS (
              SELECT 1 FROM score_history_sources s
              WHERE s.score_history_id = h.id AND s.source = 'score_db_aggregate'))
    )
), counted_score_best AS (
    SELECT b.*,
        MIN(4294967295, b.play_count + COALESCE((
            SELECT SUM(i.play_count) FROM imported_play_counts i
            WHERE i.target_kind = 'chart' AND
                (i.target_hash, i.ln_policy, i.rule_mode, i.double_option) =
                (b.chart_sha256, b.ln_policy, b.rule_mode, b.double_option)
        ), 0) - (SELECT COUNT(*) FROM covered_chart_plays h WHERE
            (h.chart_sha256, h.ln_policy, h.rule_mode, h.double_option) =
            (b.chart_sha256, b.ln_policy, b.rule_mode, b.double_option))) AS total_plays,
        MIN(4294967295, b.clear_count + COALESCE((
            SELECT SUM(i.clear_count) FROM imported_play_counts i
            WHERE i.target_kind = 'chart' AND
                (i.target_hash, i.ln_policy, i.rule_mode, i.double_option) =
                (b.chart_sha256, b.ln_policy, b.rule_mode, b.double_option)
        ), 0) - (SELECT COUNT(*) FROM covered_chart_plays h WHERE
            (h.chart_sha256, h.ln_policy, h.rule_mode, h.double_option) =
            (b.chart_sha256, b.ln_policy, b.rule_mode, b.double_option)
            AND h.clear_type NOT IN ('NoPlay', 'Failed'))) AS total_clears
    FROM score_best b
)
