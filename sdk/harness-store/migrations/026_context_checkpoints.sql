INSERT INTO event_kinds (name) VALUES ('context_compacted'), ('context_overflow');

CREATE INDEX session_context_checkpoints ON events(session_id, sequence DESC)
    WHERE kind = 'context_compacted';
