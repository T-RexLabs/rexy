ALTER TABLE related_findings ADD COLUMN wakes INTEGER NOT NULL DEFAULT 0 CHECK(wakes IN (0, 1));

DROP VIEW wakeable_inbox;
CREATE VIEW wakeable_inbox AS
SELECT i.* FROM deliverable_inbox i
WHERE NOT EXISTS (
    SELECT 1 FROM related_findings f WHERE f.inbox_ordinal = i.ordinal AND f.wakes = 0
);

CREATE VIEW context_deliveries AS
SELECT e.session_id, e.sequence FROM events e
WHERE e.kind IN ('request', 'message', 'timer', 'goal_retry', 'child_result')
   OR (e.kind = 'related_finding' AND EXISTS (
       SELECT 1 FROM related_findings f WHERE f.inbox_ordinal = e.inbox_ordinal AND f.wakes = 1
   ));
