INSERT INTO event_kinds (name) VALUES ('memory_captured');

CREATE UNIQUE INDEX memory_capture_once ON events(session_id, payload_digest)
    WHERE kind = 'memory_captured';
