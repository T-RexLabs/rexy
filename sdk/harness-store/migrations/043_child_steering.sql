CREATE TABLE child_steering (
    child_goal INTEGER NOT NULL REFERENCES child_sessions(child_goal),
    child_attempt INTEGER NOT NULL,
    parent_session TEXT NOT NULL,
    parent_input INTEGER NOT NULL,
    inbox_ordinal INTEGER NOT NULL UNIQUE REFERENCES inbox(ordinal),
    PRIMARY KEY (child_goal, child_attempt, parent_session, parent_input),
    FOREIGN KEY (child_goal, child_attempt) REFERENCES goal_attempts(goal_id, number),
    FOREIGN KEY (parent_session, parent_input) REFERENCES model_turns(session_id, input_sequence)
) STRICT;
