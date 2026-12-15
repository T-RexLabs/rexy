DROP TRIGGER past_attempts_no_update;

CREATE TABLE new_goals (
    id INTEGER PRIMARY KEY,
    request_id INTEGER NOT NULL UNIQUE REFERENCES requests(id),
    kind TEXT NOT NULL CHECK (
        length(kind) BETWEEN 1 AND 128 AND kind NOT GLOB '*[^a-zA-Z0-9_.-]*'
    ),
    contract_id TEXT NOT NULL,
    contract_digest TEXT NOT NULL,
    status TEXT NOT NULL,
    cancel_requested_at_ms INTEGER,
    current_attempt INTEGER NOT NULL DEFAULT 1 CHECK (current_attempt > 0)
) STRICT;

INSERT INTO new_goals (id, request_id, kind, contract_id, contract_digest, status,
                       cancel_requested_at_ms, current_attempt)
SELECT id, request_id, kind, contract_id, contract_digest, status,
       cancel_requested_at_ms, current_attempt
FROM goals;

DROP TABLE goals;
ALTER TABLE new_goals RENAME TO goals;

CREATE TRIGGER goals_start_attempt AFTER INSERT ON goals
BEGIN
    INSERT INTO goal_attempts (goal_id, number, status, started_at_ms)
    SELECT NEW.id, NEW.current_attempt, NEW.status, r.created_at_ms FROM requests r WHERE r.id = NEW.request_id;
END;

CREATE TRIGGER goals_update_attempt AFTER UPDATE OF status ON goals
BEGIN
    UPDATE goal_attempts SET status = NEW.status WHERE goal_id = NEW.id AND number = NEW.current_attempt
        AND status NOT IN ('completed', 'failed', 'needs_review', 'cancelled');
END;

CREATE TRIGGER past_attempts_no_update BEFORE UPDATE ON goal_attempts
WHEN OLD.number < (SELECT current_attempt FROM goals WHERE id = OLD.goal_id)
BEGIN
    SELECT RAISE(ABORT, 'past attempts are immutable');
END;

CREATE TRIGGER stop_goal_timers AFTER UPDATE OF status ON goals
WHEN NEW.status IN ('completed', 'failed', 'needs_review', 'cancelling', 'cancelled')
BEGIN
    UPDATE timers SET next_due_ms = NULL WHERE goal_id = NEW.id AND next_due_ms IS NOT NULL;
END;
