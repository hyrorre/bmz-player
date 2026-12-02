-- Keep the two Select lists indexed without changing score_best's history counters.
CREATE TABLE IF NOT EXISTS chart_select_counts (
    chart_sha256 TEXT NOT NULL, ln_policy TEXT NOT NULL, double_option TEXT NOT NULL, rule_mode TEXT NOT NULL,
    clear_type TEXT NOT NULL, play_count INTEGER NOT NULL, clear_count INTEGER NOT NULL,
    extra_plays INTEGER NOT NULL DEFAULT 0, extra_clears INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (chart_sha256, ln_policy, double_option, rule_mode)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_chart_select_most_played
    ON chart_select_counts(rule_mode, double_option, play_count DESC, chart_sha256, clear_type);

INSERT OR IGNORE INTO chart_select_counts
    (chart_sha256, ln_policy, double_option, rule_mode, clear_type, play_count, clear_count)
SELECT chart_sha256, ln_policy, double_option, rule_mode, clear_type, play_count, clear_count FROM score_best;

CREATE TRIGGER IF NOT EXISTS chart_counts_insert AFTER INSERT ON score_best BEGIN
    INSERT INTO chart_select_counts
        (chart_sha256, ln_policy, double_option, rule_mode, clear_type, play_count, clear_count)
    VALUES (NEW.chart_sha256, NEW.ln_policy, NEW.double_option, NEW.rule_mode, NEW.clear_type, NEW.play_count, NEW.clear_count);
END;
CREATE TRIGGER IF NOT EXISTS chart_counts_update AFTER UPDATE OF play_count, clear_count, clear_type ON score_best BEGIN
    UPDATE chart_select_counts SET play_count=MAX(0, MIN(4294967295, NEW.play_count + extra_plays)),
        clear_count=MAX(0, MIN(4294967295, NEW.play_count + extra_plays, NEW.clear_count + extra_clears)), clear_type=NEW.clear_type
    WHERE (chart_sha256, ln_policy, double_option, rule_mode) = (NEW.chart_sha256, NEW.ln_policy, NEW.double_option, NEW.rule_mode);
END;
CREATE TRIGGER IF NOT EXISTS chart_counts_delete AFTER DELETE ON score_best BEGIN
    DELETE FROM chart_select_counts
    WHERE (chart_sha256, ln_policy, double_option, rule_mode) = (OLD.chart_sha256, OLD.ln_policy, OLD.double_option, OLD.rule_mode);
END;
