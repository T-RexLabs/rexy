CREATE TABLE IF NOT EXISTS edit_identity (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    token TEXT NOT NULL CHECK(length(token) = 32)
) STRICT;
INSERT OR IGNORE INTO edit_identity(id, token) VALUES(1, lower(hex(randomblob(16))));

CREATE TABLE IF NOT EXISTS edits (
    id INTEGER PRIMARY KEY,
    action TEXT UNIQUE NOT NULL,
    session TEXT NOT NULL,
    path TEXT NOT NULL,
    patch TEXT NOT NULL,
    digest TEXT NOT NULL CHECK(length(digest) = 64),
    state TEXT NOT NULL CHECK(state IN ('pending','applying','applied','rejected','stale','interrupted')),
    decision INTEGER CHECK(decision IN (0,1)),
    detail TEXT,
    created_at INTEGER NOT NULL,
    decided_at INTEGER,
    resolved_at INTEGER
) STRICT;

CREATE INDEX IF NOT EXISTS edits_by_session ON edits(session,id);

CREATE TRIGGER IF NOT EXISTS edit_intent_immutable
BEFORE UPDATE OF action, session, path, patch, digest ON edits
BEGIN
    SELECT RAISE(ABORT, 'edit intent is immutable');
END;

CREATE TABLE IF NOT EXISTS edit_git (
    edit INTEGER PRIMARY KEY REFERENCES edits(id),
    metadata TEXT NOT NULL CHECK(json_valid(metadata))
) STRICT;

-- Keep the proposal base separate from the Git observation made at apply time.
CREATE TABLE IF NOT EXISTS edit_review_base (
    edit INTEGER PRIMARY KEY REFERENCES edits(id),
    metadata TEXT NOT NULL CHECK(json_valid(metadata))
) STRICT;
