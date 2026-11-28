CREATE TABLE IF NOT EXISTS commands (
    id INTEGER PRIMARY KEY,
    action TEXT UNIQUE NOT NULL,
    session TEXT NOT NULL,
    argv TEXT NOT NULL,
    directory TEXT NOT NULL,
    snapshot TEXT NOT NULL CHECK(length(snapshot) = 64),
    policy TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN (
        'pending', 'approved', 'running', 'rejected', 'stale',
        'succeeded', 'failed', 'cancelled', 'interrupted'
    )),
    decision TEXT CHECK(decision IN ('approve', 'reject')),
    cancel_requested INTEGER NOT NULL DEFAULT 0 CHECK(cancel_requested IN (0,1)),
    output TEXT,
    created_at INTEGER NOT NULL,
    decided_at INTEGER,
    started_at INTEGER,
    resolved_at INTEGER,
    edit_id INTEGER
) STRICT;

CREATE INDEX IF NOT EXISTS commands_by_session ON commands(session, id);
CREATE INDEX IF NOT EXISTS due_commands ON commands(id) WHERE state = 'approved';

CREATE TRIGGER IF NOT EXISTS command_intent_immutable
BEFORE UPDATE OF action, session, argv, directory, snapshot, policy ON commands
BEGIN
    SELECT RAISE(ABORT, 'command intent is immutable');
END;
