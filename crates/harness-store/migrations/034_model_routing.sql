CREATE TABLE model_routes (
    session_id TEXT NOT NULL,
    source_sequence INTEGER NOT NULL,
    request_digest TEXT NOT NULL REFERENCES payloads(digest),
    response_digest TEXT REFERENCES payloads(digest),
    PRIMARY KEY (session_id, source_sequence),
    FOREIGN KEY (session_id, source_sequence) REFERENCES events(session_id, sequence)
);
