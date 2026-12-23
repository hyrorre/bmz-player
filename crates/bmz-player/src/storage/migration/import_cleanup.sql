-- Only the best assisted lamp and the surviving representative's ghost are
-- needed. Do not recreate a full play history for clear-only plays.
CREATE TABLE assisted_best (
    chart_sha256 TEXT NOT NULL, ln_policy TEXT NOT NULL, double_option TEXT NOT NULL, rule_mode TEXT NOT NULL,
    clear_type TEXT NOT NULL, gauge_type TEXT NOT NULL, gauge_value REAL,
    played_at INTEGER NOT NULL, device_type TEXT NOT NULL,
    PRIMARY KEY(chart_sha256,ln_policy,double_option,rule_mode)
) WITHOUT ROWID;
CREATE TABLE surviving_ghost (
    history_id INTEGER PRIMARY KEY REFERENCES score_history(id) ON DELETE CASCADE,
    ghost TEXT NOT NULL
);
INSERT INTO surviving_ghost
SELECT h.id, b.ghost FROM score_best b JOIN score_history h ON h.id=b.best_score_history_id
WHERE b.ghost<>'' AND (h.source_kind='Local' OR EXISTS (
    SELECT 1 FROM score_history_sources s WHERE s.score_history_id=h.id AND s.source='bmz_ir'));

-- A deleted chart can retain course history for course playback. Exclude
-- those stages from future single-chart bests without changing IR eligibility.
CREATE TABLE hidden_course_stages (
    history_id INTEGER PRIMARY KEY REFERENCES score_history(id) ON DELETE CASCADE
);
-- Match the same fallback rule bucket as the best-score queries without
-- changing the raw rule recorded for an old play.
CREATE TEMP VIEW cleanup_v53_history AS
SELECT id,chart_sha256,ln_policy,double_option,source_kind,course_score_id,normal_best_eligible,
    clear_type,ex_score,old_ex_score,old_clear_type,
    CASE WHEN rule_mode IN ('Lr2Oraja','Dx','Lr2') THEN rule_mode ELSE 'Beatoraja' END AS rule_mode
FROM score_history;
-- Any surviving clear-only timestamp proves at least one play outside
-- numeric history. A stage beating the current best also predates the reset.
WITH ranks(lamp,rank) AS (VALUES ('NoPlay',0),('Failed',1),('AssistEasy',2),('LightAssistEasy',3),
    ('Easy',4),('Normal',5),('Hard',6),('ExHard',7),('FullCombo',8),('Perfect',9),('Max',10))
INSERT INTO hidden_course_stages
SELECT h.id FROM cleanup_v53_history h LEFT JOIN score_best b USING(chart_sha256,ln_policy,double_option,rule_mode)
LEFT JOIN score_unrecorded_plays u USING(chart_sha256,ln_policy,double_option,rule_mode)
WHERE h.course_score_id IS NOT NULL AND (b.play_count IS NULL OR h.ex_score>b.ex_score
    OR (SELECT rank FROM ranks WHERE lamp=h.clear_type)>(SELECT rank FROM ranks WHERE lamp=b.clear_type)
    -- A later play whose previous best is already lower proves a reset,
    -- including when several assisted plays have filled the count gap.
    OR EXISTS (SELECT 1 FROM cleanup_v53_history n WHERE n.id>h.id AND n.normal_best_eligible=1
        AND (n.chart_sha256,n.ln_policy,n.double_option,n.rule_mode) =
            (h.chart_sha256,h.ln_policy,h.double_option,h.rule_mode)
        AND (n.old_ex_score<h.ex_score OR
            (SELECT rank FROM ranks WHERE lamp=n.old_clear_type)<(SELECT rank FROM ranks WHERE lamp=h.clear_type)))
    OR b.play_count - (u.played_at IS NOT NULL) <= (SELECT COUNT(*) FROM cleanup_v53_history n WHERE n.id>h.id AND n.normal_best_eligible=1
        AND (n.chart_sha256,n.ln_policy,n.double_option,n.rule_mode) =
            (h.chart_sha256,h.ln_policy,h.double_option,h.rule_mode)));

-- Before v53 the first external row's old lamp can still identify a BMZ
-- clear. If no such snapshot exists, only a lower bound is known.
WITH evidence AS (
    SELECT b.*,COALESCE(u.played_at,b.played_at) AS assisted_at,
        COUNT(h.id) AS plays, COUNT(CASE WHEN h.clear_type NOT IN ('NoPlay','Failed') THEN 1 END) AS clears,
        MAX(h.clear_type=b.clear_type) AS recorded_lamp,
        MIN(CASE WHEN h.source_kind<>'Local' THEN h.id END) AS first_import
    FROM score_best b LEFT JOIN score_unrecorded_plays u USING(chart_sha256,ln_policy,double_option,rule_mode)
    LEFT JOIN cleanup_v53_history h ON (h.chart_sha256,h.ln_policy,h.double_option,h.rule_mode) =
        (b.chart_sha256,b.ln_policy,b.double_option,b.rule_mode) AND h.normal_best_eligible=1
        AND h.id NOT IN (SELECT history_id FROM hidden_course_stages)
    GROUP BY b.chart_sha256,b.ln_policy,b.double_option,b.rule_mode
)
INSERT INTO assisted_best
SELECT e.chart_sha256,e.ln_policy,e.double_option,e.rule_mode,
    CASE WHEN e.clear_count<=e.clears THEN 'Failed'
         WHEN NOT COALESCE(e.recorded_lamp,0) THEN e.clear_type
         WHEN first.old_clear_type NOT IN ('NoPlay','Failed') AND NOT EXISTS (
             SELECT 1 FROM cleanup_v53_history h WHERE h.id<first.id AND h.normal_best_eligible=1
             AND (h.chart_sha256,h.ln_policy,h.double_option,h.rule_mode) =
                 (e.chart_sha256,e.ln_policy,e.double_option,e.rule_mode)
             AND h.clear_type=first.old_clear_type AND h.id NOT IN (SELECT history_id FROM hidden_course_stages)
         ) THEN first.old_clear_type
         ELSE 'AssistEasy' END,
    CASE WHEN e.recorded_lamp THEN 'Normal' ELSE e.gauge_type END,
    CASE WHEN NOT COALESCE(e.recorded_lamp,0) THEN e.gauge_value END,
    e.assisted_at,e.device_type
FROM evidence e LEFT JOIN cleanup_v53_history first ON first.id=e.first_import
WHERE e.play_count>e.plays;
DROP VIEW cleanup_v53_history;

-- Maximum outside numeric history (assisted plays and deleted BMZ plays).
CREATE TABLE retained_player_max (id INTEGER PRIMARY KEY CHECK(id=1), max_combo INTEGER NOT NULL);
INSERT INTO retained_player_max SELECT 1, CASE WHEN max_combo > COALESCE(
    (SELECT MAX(max_combo) FROM score_history WHERE normal_best_eligible=1),0)
    OR play_count > (SELECT COUNT(*) FROM score_history)
    THEN max_combo ELSE 0 END FROM player_stats;
-- v41 excluded old auto-scratch plays from chart bests only.
UPDATE retained_player_max SET max_combo=MAX(max_combo,COALESCE((
    SELECT MAX(max_combo) FROM score_history WHERE normal_best_eligible=0
        AND source_kind='Local' AND double_option IN ('BattleAutoScratch','BattleAssist')),0));

-- v37 moved proven LR2 empty POORs in history but not in player_stats.
-- Move only the deficit backed by both LR2 history and surplus POORs.
WITH delta AS (SELECT MAX(0, MIN(
    SUM(h.fast_empty_poor) - p.fast_empty_poor, p.fast_poor - SUM(h.fast_poor),
    SUM(CASE WHEN h.source_kind='Lr2' THEN h.fast_empty_poor ELSE 0 END))) AS n
    FROM score_history h CROSS JOIN player_stats p WHERE h.normal_best_eligible=1
        OR (h.source_kind='Local' AND h.double_option IN ('BattleAutoScratch','BattleAssist')))
UPDATE player_stats SET fast_poor=fast_poor-n, fast_empty_poor=fast_empty_poor+n FROM delta WHERE n>0;

-- Individual chart deletion keeps BMZ lifetime totals. An external play,
-- however, must stop contributing when its covering history disappears.
CREATE TRIGGER remove_import_contribution AFTER DELETE ON score_history
WHEN OLD.source_kind IN ('Lr2','Beatoraja','Lr2Oraja','Lr2OrajaDx') AND OLD.normal_best_eligible=1
BEGIN
    UPDATE player_stats SET play_count=MAX(0,play_count-1),
        clear_count=MAX(0,clear_count-(OLD.clear_type NOT IN ('NoPlay','Failed'))),
        fast_pgreat=MAX(0,fast_pgreat-OLD.fast_pgreat),
        slow_pgreat=MAX(0,slow_pgreat-OLD.slow_pgreat),
        fast_great=MAX(0,fast_great-OLD.fast_great),
        slow_great=MAX(0,slow_great-OLD.slow_great),
        fast_good=MAX(0,fast_good-OLD.fast_good),
        slow_good=MAX(0,slow_good-OLD.slow_good),
        fast_bad=MAX(0,fast_bad-OLD.fast_bad),
        slow_bad=MAX(0,slow_bad-OLD.slow_bad),
        fast_poor=MAX(0,fast_poor-OLD.fast_poor),
        slow_poor=MAX(0,slow_poor-OLD.slow_poor),
        fast_empty_poor=MAX(0,fast_empty_poor-OLD.fast_empty_poor),
        slow_empty_poor=MAX(0,slow_empty_poor-OLD.slow_empty_poor);
END;

-- Keep only a content digest and a random submission key, never the deleted
-- history id or payload. Re-import must not create a second remote score.
CREATE TABLE imported_ir_keys (
    fingerprint BLOB PRIMARY KEY, idempotency_key TEXT NOT NULL UNIQUE
) WITHOUT ROWID;
