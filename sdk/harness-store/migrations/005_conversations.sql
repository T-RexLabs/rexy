ALTER TABLE sessions ADD COLUMN owner TEXT;

UPDATE sessions SET owner = (
    SELECT actor FROM requests WHERE session_id = sessions.id ORDER BY id LIMIT 1
);

INSERT INTO event_kinds (name) VALUES ('goal_proposal_rejected');
