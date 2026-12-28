ALTER TABLE child_waits RENAME TO single_child_waits;

CREATE TABLE child_waits (
    session_id TEXT NOT NULL,
    input_sequence INTEGER NOT NULL,
    child_goal INTEGER NOT NULL REFERENCES child_sessions(child_goal),
    child_attempt INTEGER NOT NULL,
    deadline_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, input_sequence, child_goal),
    FOREIGN KEY (session_id, input_sequence) REFERENCES model_turns(session_id, input_sequence),
    FOREIGN KEY (child_goal, child_attempt) REFERENCES goal_attempts(goal_id, number)
) STRICT;

INSERT INTO child_waits (session_id, input_sequence, child_goal, child_attempt, deadline_ms)
SELECT session_id, input_sequence, child_goal, child_attempt, deadline_ms FROM single_child_waits;

DROP TABLE single_child_waits;
