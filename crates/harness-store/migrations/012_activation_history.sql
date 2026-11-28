CREATE TABLE new_activations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    ready_at_ms INTEGER NOT NULL,
    reason TEXT NOT NULL CHECK (reason IN ('legacy', 'inbox', 'timer', 'child_result', 'goal_retry',
                                           'cancellation', 'worker_resume', 'worker_deferred',
                                           'lease_expired', 'unfinished_action')),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'claimed', 'satisfied'))
) STRICT;

INSERT INTO new_activations (session_id, ready_at_ms, reason)
SELECT session_id, ready_at_ms, 'legacy' FROM activations ORDER BY ready_at_ms, session_id;

DROP TABLE activations;
ALTER TABLE new_activations RENAME TO activations;

CREATE UNIQUE INDEX one_pending_activation_per_session ON activations(session_id)
    WHERE status = 'pending';
CREATE INDEX ready_activations ON activations(ready_at_ms, session_id)
    WHERE status = 'pending';
CREATE INDEX activation_history_by_session ON activations(session_id, id);

ALTER TABLE runs ADD COLUMN activation_id INTEGER REFERENCES activations(id);
CREATE UNIQUE INDEX activation_claimed_once ON runs(activation_id)
    WHERE activation_id IS NOT NULL;
