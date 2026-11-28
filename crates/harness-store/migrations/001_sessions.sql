CREATE TABLE sessions (
    id TEXT PRIMARY KEY NOT NULL
) STRICT;

CREATE TABLE payloads (
    digest TEXT PRIMARY KEY NOT NULL,
    bytes BLOB NOT NULL
) STRICT;

CREATE TABLE requests (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    actor TEXT NOT NULL,
    source TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    payload_digest TEXT NOT NULL REFERENCES payloads(digest),
    created_at_ms INTEGER NOT NULL,
    UNIQUE (actor, idempotency_key)
) STRICT;

CREATE TABLE goals (
    id INTEGER PRIMARY KEY,
    request_id INTEGER NOT NULL UNIQUE REFERENCES requests(id),
    kind TEXT NOT NULL CHECK (kind IN ('case', 'service', 'conversation')),
    contract_id TEXT NOT NULL,
    contract_digest TEXT NOT NULL,
    status TEXT NOT NULL
) STRICT;

CREATE TABLE activations (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(id),
    ready_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE runs (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    token TEXT NOT NULL UNIQUE,
    started_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    ended_at_ms INTEGER,
    status TEXT NOT NULL CHECK (status IN ('leased', 'suspended', 'succeeded', 'failed', 'cancelled')),
    CHECK ((status = 'leased') = (ended_at_ms IS NULL)),
    CHECK (expires_at_ms > started_at_ms),
    CHECK (ended_at_ms IS NULL OR ended_at_ms >= started_at_ms),
    UNIQUE (session_id, id)
) STRICT;

CREATE UNIQUE INDEX one_leased_run_per_session ON runs(session_id) WHERE status = 'leased';
CREATE INDEX leased_run_expiry ON runs(expires_at_ms) WHERE status = 'leased';

CREATE TABLE events (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    sequence INTEGER NOT NULL,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    run_id INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('request', 'message', 'timer', 'model_input', 'model_output')),
    actor TEXT,
    message_id TEXT,
    inbox_ordinal INTEGER UNIQUE REFERENCES inbox(ordinal),
    at_ms INTEGER NOT NULL,
    payload_digest TEXT NOT NULL REFERENCES payloads(digest),
    CHECK (sequence > 0),
    PRIMARY KEY (session_id, sequence),
    FOREIGN KEY (session_id, run_id) REFERENCES runs(session_id, id)
) STRICT;

CREATE TABLE inbox (
    ordinal INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    kind TEXT NOT NULL CHECK (kind IN ('request', 'message', 'timer')),
    message_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    payload_digest TEXT NOT NULL REFERENCES payloads(digest),
    arrived_at_ms INTEGER NOT NULL,
    consumed_sequence INTEGER,
    UNIQUE (session_id, kind, message_id),
    UNIQUE (session_id, consumed_sequence),
    FOREIGN KEY (session_id, consumed_sequence) REFERENCES events(session_id, sequence)
) STRICT;

CREATE INDEX pending_inbox ON inbox(session_id, ordinal) WHERE consumed_sequence IS NULL;

CREATE TABLE timers (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    id TEXT NOT NULL,
    first_due_ms INTEGER NOT NULL,
    next_due_ms INTEGER,
    interval_ms INTEGER CHECK (interval_ms > 0),
    payload_digest TEXT NOT NULL REFERENCES payloads(digest),
    PRIMARY KEY (session_id, id)
) STRICT;

CREATE INDEX due_timers ON timers(next_due_ms) WHERE next_due_ms IS NOT NULL;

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

CREATE TRIGGER payloads_no_update BEFORE UPDATE ON payloads
BEGIN
    SELECT RAISE(ABORT, 'payloads are immutable');
END;

CREATE TRIGGER payloads_no_replace
BEFORE INSERT ON payloads
WHEN EXISTS (SELECT 1 FROM payloads WHERE digest = NEW.digest AND bytes <> NEW.bytes)
BEGIN
    SELECT RAISE(ABORT, 'payload digest refers to different bytes');
END;

CREATE TRIGGER payloads_no_delete BEFORE DELETE ON payloads
BEGIN
    SELECT RAISE(ABORT, 'payloads are immutable');
END;
