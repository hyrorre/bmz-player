-- Older upserts compared a tied play with the composite lamp/BP/CB/combo.
-- Only replace a representative if an accepted play on the same key beats
-- the actual play at the same EX. Keep independent bests and exact ties intact.
WITH better AS (
  SELECT b.id AS best_id, s.id AS score_id,
    row_number() OVER (
      PARTITION BY b.id
      ORDER BY s.clear_rank DESC, s.min_bp, s.min_cb, s.max_combo DESC,
        coalesce(s.played_at, s.server_received_at), s.id
    ) AS position
  FROM best_scores b
  JOIN scores current_play ON current_play.id = b.score_id
  JOIN scores s ON s.player_id = b.player_id AND s.chart_sha256 = b.chart_sha256
    AND s.ln_policy = b.ln_policy AND s.double_option = b.double_option
    AND s.rule_mode = b.rule_mode AND s.scoring = b.scoring
    AND s.ex_score = b.ex_score AND s.accepted = 1
  WHERE (s.clear_rank, -s.min_bp, -s.min_cb, s.max_combo) >
    (current_play.clear_rank, -current_play.min_bp, -current_play.min_cb, current_play.max_combo)
)
UPDATE best_scores
SET score_id = winner.id,
    best_ex_score_id = winner.id,
    device_type = winner.device_type,
    gauge = winner.gauge,
    effective_ln_mode = winner.effective_ln_mode,
    played_at = winner.played_at,
    server_received_at = winner.server_received_at,
    verification = winner.verification,
    updated_at = unixepoch('subsec') * 1000
FROM better JOIN scores winner ON winner.id = better.score_id
WHERE better.position = 1 AND best_scores.id = better.best_id;
