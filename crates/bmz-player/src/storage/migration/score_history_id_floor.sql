-- score_history.id is an INTEGER PRIMARY KEY without AUTOINCREMENT, so SQLite gives a new row
-- MAX(id) + 1 and reuses the ids of deleted rows at the end of the table. network.db keeps
-- IR state by local score id (ir_deleted_local_scores, ir_score_success_ledger, ir_score_jobs),
-- so a reused id would make a new play look deleted or already submitted.
-- insert_score_history allocates ids above the largest id ever deleted, kept here.
-- migrate_score_db also raises it to every id network.db still refers to, which covers
-- rows deleted before this migration.
CREATE TABLE IF NOT EXISTS score_history_id_floor (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    max_deleted_id INTEGER NOT NULL
);
INSERT OR IGNORE INTO score_history_id_floor (id, max_deleted_id)
SELECT 1, MAX(
    COALESCE((SELECT MAX(id) FROM score_history), 0),
    COALESCE((SELECT MAX(local_score_id) FROM deleted_score_history_ids), 0)
);
CREATE TRIGGER IF NOT EXISTS score_history_record_deleted_id AFTER DELETE ON score_history
BEGIN
    UPDATE score_history_id_floor
    SET max_deleted_id = MAX(max_deleted_id, OLD.id)
    WHERE id = 1;
END;
