CREATE TABLE goal_tools (
    goal_id INTEGER NOT NULL REFERENCES goals(id),
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    PRIMARY KEY (goal_id, name)
) STRICT;

CREATE TABLE model_turns (
    session_id TEXT NOT NULL,
    input_sequence INTEGER NOT NULL,
    source_through INTEGER NOT NULL CHECK (source_through >= 0),
    output_sequence INTEGER,
    handled INTEGER NOT NULL DEFAULT 0 CHECK (handled IN (0, 1)),
    followup INTEGER NOT NULL DEFAULT 0 CHECK (followup IN (0, 1)),
    CHECK (handled = 0 OR output_sequence IS NOT NULL),
    PRIMARY KEY (session_id, input_sequence),
    FOREIGN KEY (session_id, input_sequence) REFERENCES events(session_id, sequence),
    FOREIGN KEY (session_id, output_sequence) REFERENCES events(session_id, sequence)
) STRICT;

CREATE UNIQUE INDEX one_open_turn_per_session ON model_turns(session_id) WHERE handled = 0;

INSERT INTO event_kinds (name) VALUES ('model_retry'), ('tool_rejected'), ('run_suspended');

CREATE TABLE tool_rejections (
    session_id TEXT NOT NULL,
    action_key TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    PRIMARY KEY (session_id, action_key),
    FOREIGN KEY (session_id, sequence) REFERENCES events(session_id, sequence)
) STRICT;
