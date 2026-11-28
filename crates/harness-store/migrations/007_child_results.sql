CREATE TABLE child_sessions (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(id),
    child_goal INTEGER NOT NULL UNIQUE REFERENCES goals(id),
    parent_goal INTEGER NOT NULL,
    parent_attempt INTEGER NOT NULL,
    CHECK (child_goal <> parent_goal),
    FOREIGN KEY (parent_goal, parent_attempt) REFERENCES goal_attempts(goal_id, number)
) STRICT;

CREATE TABLE child_results (
    child_goal INTEGER NOT NULL REFERENCES child_sessions(child_goal),
    child_attempt INTEGER NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('completed', 'failed', 'needs_review', 'cancelled')),
    inbox_ordinal INTEGER NOT NULL UNIQUE REFERENCES inbox(ordinal),
    PRIMARY KEY (child_goal, child_attempt, status),
    FOREIGN KEY (child_goal, child_attempt) REFERENCES goal_attempts(goal_id, number)
) STRICT;

INSERT INTO event_kinds (name) VALUES ('child_result');
