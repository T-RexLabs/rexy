-- Verification events can be rare even in a long conversation. Keep the
-- workspace and single-session lookups in timestamp and implicit rowid order.
CREATE INDEX history_verification_time ON events(at_ms) WHERE kind = 'verification';
CREATE INDEX session_verification_time ON events(session_id, at_ms) WHERE kind = 'verification';
