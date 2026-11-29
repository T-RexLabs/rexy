INSERT INTO event_kinds (name) VALUES ('related_finding');

CREATE TABLE related_findings (
    inbox_ordinal INTEGER PRIMARY KEY REFERENCES inbox(ordinal)
) STRICT;

CREATE VIEW wakeable_inbox AS
SELECT i.* FROM deliverable_inbox i
WHERE NOT EXISTS (SELECT 1 FROM related_findings f WHERE f.inbox_ordinal = i.ordinal);
