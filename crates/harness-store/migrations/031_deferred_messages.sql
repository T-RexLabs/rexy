-- Keep delivery intent even after release, so a retry cannot change it.
CREATE TABLE deferred_messages (
    inbox_ordinal INTEGER PRIMARY KEY REFERENCES inbox(ordinal),
    released INTEGER NOT NULL CHECK(released IN (0, 1))
) STRICT;

DROP VIEW wakeable_inbox;
CREATE VIEW wakeable_inbox AS
SELECT i.* FROM deliverable_inbox i
WHERE NOT EXISTS (
    SELECT 1 FROM related_findings f WHERE f.inbox_ordinal = i.ordinal AND f.wakes = 0
)
AND NOT EXISTS (
    SELECT 1 FROM deferred_messages d WHERE d.inbox_ordinal = i.ordinal AND d.released = 0
);
