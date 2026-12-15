CREATE TABLE goal_notifications (
    id INTEGER PRIMARY KEY,
    recipient TEXT NOT NULL,
    goal_id INTEGER NOT NULL,
    attempt_number INTEGER NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('completed', 'failed', 'needs_review', 'cancelled')),
    certificate_digest TEXT REFERENCES payloads(digest),
    uncertain_action_id TEXT REFERENCES actions(id),
    recorded_at_ms INTEGER NOT NULL,
    acknowledged_at_ms INTEGER,
    CHECK (
        (status IN ('completed', 'failed') AND certificate_digest IS NOT NULL AND uncertain_action_id IS NULL)
        OR (status = 'needs_review' AND (certificate_digest IS NULL) != (uncertain_action_id IS NULL))
        OR (status = 'cancelled' AND certificate_digest IS NULL AND uncertain_action_id IS NULL)
    ),
    UNIQUE (goal_id, attempt_number, status),
    FOREIGN KEY (goal_id, attempt_number) REFERENCES goal_attempts(goal_id, number)
) STRICT;

CREATE INDEX pending_goal_notifications ON goal_notifications(recipient, id)
    WHERE acknowledged_at_ms IS NULL;

-- Reconstruct prior outcomes from certificates and durable worker records.
WITH uncertain AS (
    SELECT a.goal_id, a.attempt_number, a.id, e.at_ms,
           ROW_NUMBER() OVER (PARTITION BY a.goal_id, a.attempt_number ORDER BY e.sequence) AS rank
    FROM actions a
    JOIN goal_attempts ga ON ga.goal_id = a.goal_id AND ga.number = a.attempt_number
    JOIN events e ON e.session_id = a.session_id AND e.action_id = a.id AND e.kind = 'tool_result'
    WHERE a.state = 'unknown' AND ga.status = 'needs_review'
      AND NOT EXISTS (
          SELECT 1 FROM verifications v WHERE v.goal_id = a.goal_id AND v.attempt_number = a.attempt_number
      )
),
outcomes(goal_id, attempt_number, status, certificate_digest, uncertain_action_id, at_ms) AS (
    SELECT v.goal_id, v.attempt_number,
           CASE v.verdict WHEN 'pass' THEN 'completed' WHEN 'fail' THEN 'failed' ELSE 'needs_review' END,
           v.certificate_digest, NULL, v.at_ms
    FROM verifications v
    UNION ALL
    SELECT goal_id, attempt_number, 'needs_review', NULL, id, at_ms FROM uncertain WHERE rank = 1
    UNION ALL
    SELECT g.id, g.current_attempt, 'cancelled', NULL, NULL, e.at_ms FROM goals g
    JOIN events e ON e.goal_id = g.id AND e.kind = 'goal_cancelled' WHERE g.status = 'cancelled'
)
INSERT INTO goal_notifications
    (recipient, goal_id, attempt_number, status, certificate_digest, uncertain_action_id, recorded_at_ms)
SELECT r.actor, o.goal_id, o.attempt_number, o.status, o.certificate_digest, o.uncertain_action_id, o.at_ms
FROM outcomes o JOIN goals g ON g.id = o.goal_id JOIN requests r ON r.id = g.request_id
ORDER BY o.at_ms, o.goal_id, o.attempt_number, o.status
ON CONFLICT (goal_id, attempt_number, status) DO NOTHING;
