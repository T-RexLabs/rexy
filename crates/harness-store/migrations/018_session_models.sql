CREATE TABLE session_models (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    PRIMARY KEY (session_id, provider)
) STRICT;
