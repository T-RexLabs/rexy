CREATE TABLE worker_pauses (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(id),
    requested_at_ms INTEGER NOT NULL
) STRICT;
