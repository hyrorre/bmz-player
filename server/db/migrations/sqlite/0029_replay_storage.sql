ALTER TABLE replay_objects ADD COLUMN storage_encoding TEXT NOT NULL DEFAULT 'identity';
ALTER TABLE replay_objects ADD COLUMN stored_size_bytes INTEGER;
CREATE INDEX idx_replay_storage ON replay_objects(status, format, storage_encoding, id);
CREATE INDEX idx_replay_object_path ON replay_objects(object_path);
