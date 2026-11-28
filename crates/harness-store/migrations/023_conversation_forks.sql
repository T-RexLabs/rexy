CREATE TABLE conversation_forks (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(id),
    source_session TEXT NOT NULL REFERENCES sessions(id),
    through_sequence INTEGER NOT NULL CHECK (through_sequence > 0),
    CHECK (session_id <> source_session)
) STRICT;

CREATE TABLE conversation_prefix (
    session_id TEXT NOT NULL REFERENCES conversation_forks(session_id),
    sequence INTEGER NOT NULL,
    origin_session TEXT NOT NULL,
    PRIMARY KEY (session_id, sequence),
    FOREIGN KEY (origin_session, sequence) REFERENCES events(session_id, sequence),
    CHECK (session_id <> origin_session)
) STRICT;
