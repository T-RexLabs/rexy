-- A single INSERT deletes a whole idle conversation or fails. The trigger
-- consumes its argument before the statement ends. No tombstone survives.
CREATE TABLE conversation_deletion (
    session_id TEXT PRIMARY KEY NOT NULL,
    owner TEXT NOT NULL
) STRICT;

-- Keep normal event, image and snapshot operations append-only. A whole
-- conversation can release only its own records, never another owner's data.
DROP TRIGGER events_no_delete;
CREATE TRIGGER events_no_delete BEFORE DELETE ON events
WHEN NOT EXISTS (SELECT 1 FROM conversation_deletion WHERE session_id = OLD.session_id)
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

DROP TRIGGER message_images_no_delete;
CREATE TRIGGER message_images_no_delete BEFORE DELETE ON message_images
WHEN NOT EXISTS (
    SELECT 1 FROM inbox JOIN conversation_deletion USING (session_id)
    WHERE ordinal = OLD.inbox_ordinal
)
BEGIN
    SELECT RAISE(ABORT, 'message images are immutable');
END;

DROP TRIGGER payloads_no_delete;
CREATE TRIGGER payloads_no_delete BEFORE DELETE ON payload_records
WHEN NOT EXISTS (SELECT 1 FROM conversation_deletion)
BEGIN
    SELECT RAISE(ABORT, 'payloads are immutable');
END;

DROP TRIGGER snapshot_chunks_no_delete;
CREATE TRIGGER snapshot_chunks_no_delete BEFORE DELETE ON snapshot_chunks
WHEN NOT EXISTS (SELECT 1 FROM conversation_deletion)
BEGIN
    SELECT RAISE(ABORT, 'snapshot chunks are immutable');
END;

-- Collect only the bytes owned by this conversation. Shared records and
-- chunks must remain readable after deletion, including in other snapshots.
CREATE TABLE deletion_payloads (digest TEXT PRIMARY KEY NOT NULL) STRICT;
CREATE TABLE deletion_chunks (id INTEGER PRIMARY KEY) STRICT;

CREATE TRIGGER delete_idle_conversation AFTER INSERT ON conversation_deletion
BEGIN
    SELECT RAISE(ABORT, 'not an idle conversation owned by this actor')
    WHERE NOT EXISTS (SELECT 1 FROM sessions WHERE id = NEW.session_id AND owner = NEW.owner)
       OR EXISTS (SELECT 1 FROM requests WHERE session_id = NEW.session_id)
       OR EXISTS (SELECT 1 FROM conversation_forks WHERE source_session = NEW.session_id OR session_id = NEW.session_id)
       OR EXISTS (SELECT 1 FROM runs WHERE session_id = NEW.session_id AND status = 'leased')
       OR EXISTS (SELECT 1 FROM actions WHERE session_id = NEW.session_id AND
                  (goal_id IS NOT NULL OR operator_command IS NOT NULL OR state IN ('dispatched','unknown')))
       OR EXISTS (SELECT 1 FROM operator_commands WHERE session_id = NEW.session_id)
       OR EXISTS (SELECT 1 FROM timers WHERE session_id = NEW.session_id)
       OR EXISTS (SELECT 1 FROM activations WHERE session_id = NEW.session_id AND status = 'pending')
       OR EXISTS (SELECT 1 FROM events WHERE session_id = NEW.session_id AND goal_id IS NOT NULL);

    DELETE FROM deletion_payloads;
    DELETE FROM deletion_chunks;
    INSERT INTO deletion_payloads
        SELECT payload_digest FROM events WHERE session_id = NEW.session_id
        UNION SELECT payload_digest FROM inbox WHERE session_id = NEW.session_id
        UNION SELECT payload_digest FROM message_images WHERE inbox_ordinal IN
            (SELECT ordinal FROM inbox WHERE session_id = NEW.session_id)
        UNION SELECT payload_digest FROM message_revisions WHERE inbox_ordinal IN
            (SELECT ordinal FROM inbox WHERE session_id = NEW.session_id)
        UNION SELECT input_digest FROM actions WHERE session_id = NEW.session_id
        UNION SELECT result_digest FROM actions WHERE session_id = NEW.session_id
        UNION SELECT request_digest FROM model_routes WHERE session_id = NEW.session_id
        UNION SELECT response_digest FROM model_routes WHERE session_id = NEW.session_id AND response_digest IS NOT NULL
        UNION SELECT request_digest FROM model_triage WHERE session_id = NEW.session_id
        UNION SELECT response_digest FROM model_triage WHERE session_id = NEW.session_id AND response_digest IS NOT NULL;

    DELETE FROM message_images WHERE inbox_ordinal IN (SELECT ordinal FROM inbox WHERE session_id = NEW.session_id);
    DELETE FROM message_revisions WHERE inbox_ordinal IN (SELECT ordinal FROM inbox WHERE session_id = NEW.session_id);
    DELETE FROM deferred_messages WHERE inbox_ordinal IN (SELECT ordinal FROM inbox WHERE session_id = NEW.session_id);
    DELETE FROM related_findings WHERE inbox_ordinal IN (SELECT ordinal FROM inbox WHERE session_id = NEW.session_id);
    DELETE FROM model_routes WHERE session_id = NEW.session_id;
    DELETE FROM model_triage WHERE session_id = NEW.session_id;
    DELETE FROM tool_rejections WHERE session_id = NEW.session_id;
    DELETE FROM actions WHERE session_id = NEW.session_id;
    DELETE FROM model_turns WHERE session_id = NEW.session_id;
    DELETE FROM events WHERE session_id = NEW.session_id;
    DELETE FROM inbox WHERE session_id = NEW.session_id;
    DELETE FROM worker_pauses WHERE session_id = NEW.session_id;
    DELETE FROM runs WHERE session_id = NEW.session_id;
    DELETE FROM activations WHERE session_id = NEW.session_id;
    DELETE FROM session_preferences WHERE session_id = NEW.session_id;
    DELETE FROM session_models WHERE session_id = NEW.session_id;
    DELETE FROM session_tools WHERE session_id = NEW.session_id;
    DELETE FROM sessions WHERE id = NEW.session_id;

    DELETE FROM deletion_payloads WHERE digest IN (
        SELECT payload_digest FROM events
        UNION ALL SELECT payload_digest FROM inbox
        UNION ALL SELECT payload_digest FROM message_images
        UNION ALL SELECT payload_digest FROM message_revisions
        UNION ALL SELECT input_digest FROM actions
        UNION ALL SELECT result_digest FROM actions
        UNION ALL SELECT request_digest FROM model_routes
        UNION ALL SELECT response_digest FROM model_routes
        UNION ALL SELECT request_digest FROM model_triage
        UNION ALL SELECT response_digest FROM model_triage
        UNION ALL SELECT payload_digest FROM requests
        UNION ALL SELECT payload_digest FROM timers
        UNION ALL SELECT payload_digest FROM implementation_proposals
        UNION ALL SELECT digest FROM evidence
        UNION ALL SELECT certificate_digest FROM verifications
        UNION ALL SELECT certificate_digest FROM goal_notifications
    );
    INSERT INTO deletion_chunks
        SELECT DISTINCT j.value FROM payload_records r, json_each(CAST(r.bytes AS TEXT)) j
        WHERE r.chunked = 1 AND r.digest IN (SELECT digest FROM deletion_payloads);
    DELETE FROM payload_records WHERE digest IN (SELECT digest FROM deletion_payloads);
    DELETE FROM snapshot_chunks WHERE id IN (SELECT id FROM deletion_chunks)
        AND id NOT IN (SELECT j.value FROM payload_records r, json_each(CAST(r.bytes AS TEXT)) j WHERE r.chunked = 1);
    DELETE FROM deletion_chunks;
    DELETE FROM deletion_payloads;
    DELETE FROM conversation_deletion WHERE session_id = NEW.session_id;
END;
