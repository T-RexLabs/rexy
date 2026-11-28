CREATE TABLE message_revisions (
    inbox_ordinal INTEGER NOT NULL REFERENCES inbox(ordinal),
    revision INTEGER NOT NULL CHECK (revision > 0),
    payload_digest TEXT REFERENCES payloads(digest),
    at_ms INTEGER NOT NULL,
    PRIMARY KEY (inbox_ordinal, revision)
) STRICT;

CREATE VIEW deliverable_inbox AS
SELECT i.ordinal, i.session_id, i.kind, i.message_id, i.actor, i.arrived_at_ms,
       i.consumed_sequence, i.timer_goal_id, COALESCE(r.revision, 0) AS revision,
       COALESCE(r.payload_digest, i.payload_digest) AS payload_digest
FROM inbox i LEFT JOIN message_revisions r ON r.inbox_ordinal = i.ordinal AND r.revision = (
    SELECT MAX(revision) FROM message_revisions WHERE inbox_ordinal = i.ordinal
)
WHERE r.revision IS NULL OR r.payload_digest IS NOT NULL;
