-- The old upsert kept the first submitted play on an exact tie. Only
-- re-select sources for existing keys with multiple accepted plays.
WITH repeated AS (
  SELECT player_id, chart_sha256, ln_policy, double_option, rule_mode, scoring
  FROM scores
  WHERE accepted = 1
  GROUP BY player_id, chart_sha256, ln_policy, double_option, rule_mode, scoring
  HAVING count(*) > 1
), ranked AS (
  SELECT b.id AS best_id, s.id,
    row_number() OVER (score_key ORDER BY s.ex_score DESC, s.clear_rank DESC, s.min_bp,
      s.min_cb, s.max_combo DESC, coalesce(s.played_at, s.server_received_at), s.id) AS position,
    first_value(s.id) OVER (score_key ORDER BY s.clear_rank DESC,
      coalesce(s.played_at, s.server_received_at), s.ex_score DESC, s.id) AS lamp_id,
    first_value(s.id) OVER (score_key ORDER BY s.max_combo DESC, s.server_received_at, s.id) AS combo_id,
    first_value(s.id) OVER (score_key ORDER BY s.min_bp, s.server_received_at, s.id) AS bp_id,
    first_value(s.id) OVER (score_key ORDER BY s.min_cb, s.server_received_at, s.id) AS cb_id
  FROM repeated
  JOIN scores s USING (player_id, chart_sha256, ln_policy, double_option, rule_mode, scoring)
  JOIN best_scores b USING (player_id, chart_sha256, ln_policy, double_option, rule_mode, scoring)
  WHERE s.accepted = 1
  WINDOW score_key AS (PARTITION BY b.id)
)
UPDATE best_scores AS b
SET score_id = r.id, best_ex_score_id = r.id, best_clear_score_id = r.lamp_id,
    best_max_combo_score_id = r.combo_id, best_min_bp_score_id = r.bp_id, best_min_cb_score_id = r.cb_id,
    device_type = winner.device_type, gauge = winner.gauge, effective_ln_mode = winner.effective_ln_mode,
    played_at = winner.played_at, server_received_at = winner.server_received_at,
    verification = winner.verification, clear_type = lamp.clear_type,
    updated_at = unixepoch('subsec') * 1000
FROM ranked r
JOIN scores winner ON winner.id = r.id
JOIN scores lamp ON lamp.id = r.lamp_id
JOIN scores combo ON combo.id = r.combo_id
JOIN scores bp ON bp.id = r.bp_id
JOIN scores cb ON cb.id = r.cb_id
WHERE b.id = r.best_id AND r.position = 1
  AND (b.ex_score, b.clear_rank, b.max_combo, b.min_bp, b.min_cb)
    = (winner.ex_score, lamp.clear_rank, combo.max_combo, bp.min_bp, cb.min_cb)
  AND (b.score_id, b.best_ex_score_id, b.best_clear_score_id, b.best_max_combo_score_id,
       b.best_min_bp_score_id, b.best_min_cb_score_id)
    IS NOT (r.id, r.id, r.lamp_id, r.combo_id, r.bp_id, r.cb_id);
