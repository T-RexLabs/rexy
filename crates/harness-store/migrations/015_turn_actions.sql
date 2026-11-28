CREATE TABLE session_tools (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    PRIMARY KEY (session_id, name)
) STRICT;

CREATE TABLE new_actions (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL,
    goal_id INTEGER REFERENCES goals(id),
    dispatched_run_id INTEGER NOT NULL,
    actor TEXT NOT NULL,
    tool TEXT NOT NULL,
    tool_version TEXT NOT NULL,
    input_digest TEXT NOT NULL REFERENCES payloads(digest),
    state TEXT NOT NULL CHECK (state IN ('dispatched', 'succeeded', 'failed', 'unknown')),
    result_digest TEXT REFERENCES payloads(digest),
    attempt_number INTEGER CHECK (attempt_number > 0),
    turn_input_sequence INTEGER,
    CHECK ((state = 'dispatched') = (result_digest IS NULL)),
    CHECK ((goal_id IS NULL) = (attempt_number IS NULL)),
    CHECK ((goal_id IS NULL) <> (turn_input_sequence IS NULL)),
    FOREIGN KEY (session_id, dispatched_run_id) REFERENCES runs(session_id, id),
    FOREIGN KEY (session_id, turn_input_sequence) REFERENCES model_turns(session_id, input_sequence)
) STRICT;

INSERT INTO new_actions (
    id, session_id, goal_id, dispatched_run_id, actor, tool, tool_version,
    input_digest, state, result_digest, attempt_number
) SELECT
    id, session_id, goal_id, dispatched_run_id, actor, tool, tool_version,
    input_digest, state, result_digest, attempt_number
FROM actions ORDER BY rowid;

DROP TABLE actions;
ALTER TABLE new_actions RENAME TO actions;

CREATE INDEX dispatched_actions ON actions(session_id, goal_id) WHERE state = 'dispatched';
CREATE INDEX actions_by_attempt ON actions(goal_id, attempt_number);
