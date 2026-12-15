CREATE TABLE operator_commands (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    message_id TEXT NOT NULL,
    arguments BLOB NOT NULL,
    UNIQUE(session_id, message_id),
    UNIQUE(session_id, id)
) STRICT;

-- Every dispatch has exactly one source of authority. An operator command
-- does not need a dummy model turn or goal to own the audit trail.
CREATE TABLE new_actions (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL,
    goal_id INTEGER REFERENCES goals(id),
    dispatched_run_id INTEGER NOT NULL,
    actor TEXT NOT NULL,
    tool TEXT NOT NULL,
    tool_version TEXT NOT NULL,
    input_digest TEXT NOT NULL REFERENCES payloads(digest),
    state TEXT NOT NULL CHECK (state IN ('dispatched','succeeded','failed','unknown')),
    result_digest TEXT REFERENCES payloads(digest),
    attempt_number INTEGER CHECK (attempt_number > 0),
    turn_input_sequence INTEGER,
    operator_command INTEGER UNIQUE,
    CHECK ((state = 'dispatched') = (result_digest IS NULL)),
    CHECK ((goal_id IS NULL) = (attempt_number IS NULL)),
    CHECK ((goal_id IS NOT NULL) + (turn_input_sequence IS NOT NULL) + (operator_command IS NOT NULL) = 1),
    FOREIGN KEY (session_id, dispatched_run_id) REFERENCES runs(session_id, id),
    FOREIGN KEY (session_id, turn_input_sequence) REFERENCES model_turns(session_id, input_sequence),
    FOREIGN KEY (session_id, operator_command) REFERENCES operator_commands(session_id, id)
) STRICT;
INSERT INTO new_actions SELECT actions.*, NULL FROM actions;
DROP TABLE actions;
ALTER TABLE new_actions RENAME TO actions;
CREATE INDEX dispatched_actions ON actions(session_id, goal_id) WHERE state = 'dispatched';
CREATE INDEX actions_by_attempt ON actions(goal_id, attempt_number);
