CREATE TABLE child_waits (
    session_id TEXT NOT NULL,
    input_sequence INTEGER NOT NULL,
    child_goal INTEGER NOT NULL REFERENCES child_sessions(child_goal),
    child_attempt INTEGER NOT NULL,
    deadline_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, input_sequence),
    FOREIGN KEY (session_id, input_sequence) REFERENCES model_turns(session_id, input_sequence),
    FOREIGN KEY (child_goal, child_attempt) REFERENCES goal_attempts(goal_id, number)
) STRICT;
