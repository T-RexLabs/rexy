CREATE TABLE IF NOT EXISTS session_preferences (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    name TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (session_id, name)
) STRICT;
