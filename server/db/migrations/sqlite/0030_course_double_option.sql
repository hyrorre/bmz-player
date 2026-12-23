-- Older submissions did not identify battle play. Keep their scores and best references intact.
ALTER TABLE course_scores ADD COLUMN double_option text NOT NULL DEFAULT 'off';
--> statement-breakpoint
ALTER TABLE best_course_scores ADD COLUMN double_option text NOT NULL DEFAULT 'off';
--> statement-breakpoint
DROP INDEX idx_best_course_scores_player_course_rule;
--> statement-breakpoint
DROP INDEX idx_best_course_scores_ranking;
--> statement-breakpoint
CREATE UNIQUE INDEX idx_best_course_scores_player_course_rule
  ON best_course_scores (player_id, course_hash, gauge, ln_policy, double_option, rule_mode, scoring);
--> statement-breakpoint
CREATE INDEX idx_best_course_scores_ranking
  ON best_course_scores (course_hash, double_option, gauge, ln_policy, rule_mode, scoring, ex_score);
