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

CREATE TABLE IF NOT EXISTS command_git (
    command INTEGER PRIMARY KEY REFERENCES commands(id),
    metadata TEXT NOT NULL CHECK(json_valid(metadata))
) STRICT;

CREATE INDEX IF NOT EXISTS commands_by_session ON commands(session, id);
CREATE INDEX IF NOT EXISTS due_commands ON commands(id) WHERE state = 'approved';

CREATE TABLE IF NOT EXISTS command_resumptions (
    command INTEGER PRIMARY KEY REFERENCES commands(id)
) STRICT;

CREATE INDEX IF NOT EXISTS completed_commands ON commands(argv, directory, policy, resolved_at DESC, id DESC)
    WHERE state IN ('succeeded', 'failed');

CREATE TABLE IF NOT EXISTS improvement_suggestions (
    id INTEGER PRIMARY KEY REFERENCES commands(id),
    first_command INTEGER NOT NULL REFERENCES commands(id),
    second_command INTEGER NOT NULL REFERENCES commands(id),
    argv TEXT NOT NULL,
    directory TEXT NOT NULL,
    policy TEXT NOT NULL,
    dismissed INTEGER NOT NULL DEFAULT 0 CHECK(dismissed IN (0,1)),
    UNIQUE(argv, directory, policy)
) STRICT;
CREATE INDEX IF NOT EXISTS pending_suggestions ON improvement_suggestions(id) WHERE dismissed = 0;

CREATE TRIGGER IF NOT EXISTS command_intent_immutable
BEFORE UPDATE OF action, session, argv, directory, snapshot, policy ON commands
BEGIN
    SELECT RAISE(ABORT, 'command intent is immutable');
END;


CREATE TABLE IF NOT EXISTS command_observations (
    command INTEGER PRIMARY KEY REFERENCES commands(id),
    signature TEXT NOT NULL,
    guidance TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS command_permissions (
    command INTEGER PRIMARY KEY REFERENCES commands(id),
    reason TEXT NOT NULL,
    rules TEXT NOT NULL CHECK(json_valid(rules))
) STRICT;

CREATE TABLE IF NOT EXISTS saved_command_rules (
    rule TEXT PRIMARY KEY,
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS command_background (
    command INTEGER PRIMARY KEY REFERENCES commands(id),
    owner TEXT NOT NULL
) STRICT;

-- Only commands explicitly marked reusable by admission may receive a grant.
CREATE TABLE IF NOT EXISTS command_session_grants (
    command INTEGER PRIMARY KEY REFERENCES commands(id),
    granted INTEGER NOT NULL DEFAULT 0 CHECK(granted IN (0,1))
) STRICT;

-- A prefix can be used only with its parent grant. An exact approval never
-- activates it. Previously saved requests have no prefix offer.
CREATE TABLE IF NOT EXISTS command_prefix_offers (
    command INTEGER PRIMARY KEY REFERENCES command_session_grants(command) ON DELETE CASCADE,
    pattern TEXT NOT NULL,
    binding TEXT NOT NULL CHECK(length(binding) = 64),
    selected INTEGER NOT NULL DEFAULT 0 CHECK(selected IN (0,1))
) STRICT;

-- Explicit approval is separate from session grants and survives session clear.
CREATE TABLE IF NOT EXISTS command_tool_offers (
    command INTEGER PRIMARY KEY REFERENCES commands(id),
    program TEXT NOT NULL,
    binding TEXT NOT NULL CHECK(length(binding) = 64),
    selected INTEGER NOT NULL DEFAULT 0 CHECK(selected IN (0,1))
) STRICT;
CREATE INDEX IF NOT EXISTS trusted_tool_binding ON command_tool_offers(binding) WHERE selected = 1;
