-- Existing payload bytes and their foreign keys stay in place. New large
-- snapshots can store an ordered JSON array of immutable chunk IDs instead.
ALTER TABLE payloads RENAME TO payload_records;
ALTER TABLE payload_records ADD COLUMN chunked INTEGER NOT NULL DEFAULT 0 CHECK(chunked IN (0,1));

CREATE TABLE snapshot_chunks (
    id INTEGER PRIMARY KEY,
    digest BLOB NOT NULL UNIQUE,
    bytes BLOB NOT NULL
) STRICT;

CREATE TRIGGER snapshot_chunks_no_update BEFORE UPDATE ON snapshot_chunks
BEGIN
    SELECT RAISE(ABORT, 'snapshot chunks are immutable');
END;
CREATE TRIGGER snapshot_chunks_no_delete BEFORE DELETE ON snapshot_chunks
BEGIN
    SELECT RAISE(ABORT, 'snapshot chunks are immutable');
END;
CREATE TRIGGER snapshot_chunks_no_replace BEFORE INSERT ON snapshot_chunks
WHEN EXISTS (SELECT 1 FROM snapshot_chunks WHERE id = NEW.id OR digest = NEW.digest)
BEGIN
    SELECT RAISE(ABORT, 'snapshot chunks are immutable');
END;

DROP TRIGGER payloads_no_replace;
CREATE TRIGGER payloads_no_replace BEFORE INSERT ON payload_records
WHEN EXISTS (SELECT 1 FROM payload_records WHERE digest = NEW.digest
             AND (chunked <> NEW.chunked OR bytes <> NEW.bytes))
BEGIN
    SELECT RAISE(ABORT, 'payload digest refers to different bytes');
END;

-- Preserve the original blob interface for replay, history and SQL readers.
-- A missing chunk must never return a partial prompt.
CREATE VIEW payloads AS
SELECT r.digest, CASE WHEN r.chunked = 0 THEN r.bytes ELSE (
    SELECT CASE WHEN count(*) = count(part) THEN CAST(group_concat(part, '') AS BLOB) END
    FROM (
        SELECT c.bytes AS part
        FROM json_each(CAST(r.bytes AS TEXT)) j
        LEFT JOIN snapshot_chunks c ON c.id = j.value
        ORDER BY j.key
    )
) END AS bytes
FROM payload_records r;
