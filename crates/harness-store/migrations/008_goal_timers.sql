ALTER TABLE timers ADD COLUMN goal_id INTEGER REFERENCES goals(id)
    CHECK (goal_id IS NULL OR interval_ms IS NOT NULL);

ALTER TABLE inbox ADD COLUMN timer_goal_id INTEGER REFERENCES goals(id)
    CHECK (timer_goal_id IS NULL OR kind = 'timer');

CREATE INDEX active_goal_timers ON timers(goal_id)
    WHERE goal_id IS NOT NULL AND next_due_ms IS NOT NULL;

CREATE TRIGGER stop_goal_timers AFTER UPDATE OF status ON goals
WHEN NEW.status IN ('completed', 'failed', 'needs_review', 'cancelling', 'cancelled')
BEGIN
    UPDATE timers SET next_due_ms = NULL WHERE goal_id = NEW.id AND next_due_ms IS NOT NULL;
END;
