-- When the phone sent its push token, in milliseconds. Apple says since when a token is dead, and
-- a token that was sent after that must be kept.
ALTER TABLE devices ADD COLUMN push_set_at INTEGER NOT NULL DEFAULT 0;
