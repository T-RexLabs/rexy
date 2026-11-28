ALTER TABLE goals ADD COLUMN cancel_requested_at_ms INTEGER;

CREATE TABLE actions (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL,
    goal_id INTEGER NOT NULL REFERENCES goals(id),
    dispatched_run_id INTEGER NOT NULL,
    actor TEXT NOT NULL,
    tool TEXT NOT NULL,
    tool_version TEXT NOT NULL,
    input_digest TEXT NOT NULL REFERENCES payloads(digest),
    state TEXT NOT NULL CHECK (state IN ('dispatched', 'succeeded', 'failed', 'unknown')),
    result_digest TEXT REFERENCES payloads(digest),
    CHECK ((state = 'dispatched') = (result_digest IS NULL)),
    FOREIGN KEY (session_id, dispatched_run_id) REFERENCES runs(session_id, id)
) STRICT;

CREATE INDEX dispatched_actions ON actions(session_id, goal_id) WHERE state = 'dispatched';

CREATE TABLE event_kinds (name TEXT PRIMARY KEY NOT NULL) STRICT;
INSERT INTO event_kinds (name) VALUES
    ('request'), ('message'), ('timer'), ('model_input'), ('model_output'),
    ('tool_intent'), ('tool_result'), ('goal_cancelled');

CREATE TABLE new_events (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    sequence INTEGER NOT NULL CHECK (sequence > 0),
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    run_id INTEGER NOT NULL,
    kind TEXT NOT NULL REFERENCES event_kinds(name),
    actor TEXT,
    message_id TEXT,
    inbox_ordinal INTEGER UNIQUE REFERENCES inbox(ordinal),
    at_ms INTEGER NOT NULL,
    payload_digest TEXT NOT NULL REFERENCES payloads(digest),
    goal_id INTEGER REFERENCES goals(id),
    action_id TEXT REFERENCES actions(id),
    PRIMARY KEY (session_id, sequence),
    FOREIGN KEY (session_id, run_id) REFERENCES runs(session_id, id)
) STRICT;

INSERT INTO new_events (session_id, sequence, schema_version, run_id, kind, actor,
                        message_id, inbox_ordinal, at_ms, payload_digest)
    SELECT session_id, sequence, schema_version, run_id, kind, actor,
           message_id, inbox_ordinal, at_ms, payload_digest FROM events;
DROP TABLE events;
ALTER TABLE new_events RENAME TO events;

CREATE TRIGGER events_no_overwrite
BEFORE INSERT ON events
WHEN EXISTS (
    SELECT 1 FROM events WHERE session_id = NEW.session_id AND sequence = NEW.sequence
)
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TRIGGER events_no_update BEFORE UPDATE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TRIGGER events_no_delete BEFORE DELETE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;
