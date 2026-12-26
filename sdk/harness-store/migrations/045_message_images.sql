-- An image set belongs to one admitted message, including after a retry or fork.
CREATE TABLE message_images (
    inbox_ordinal INTEGER PRIMARY KEY REFERENCES inbox(ordinal),
    payload_digest TEXT NOT NULL REFERENCES payload_records(digest)
) STRICT;

CREATE TRIGGER message_images_no_update BEFORE UPDATE ON message_images BEGIN
    SELECT RAISE(ABORT, 'message images are immutable');
END;
CREATE TRIGGER message_images_no_delete BEFORE DELETE ON message_images BEGIN
    SELECT RAISE(ABORT, 'message images are immutable');
END;
CREATE TRIGGER message_images_no_replace BEFORE INSERT ON message_images
WHEN EXISTS (SELECT 1 FROM message_images WHERE inbox_ordinal = NEW.inbox_ordinal)
BEGIN
    SELECT RAISE(ABORT, 'message images are immutable');
END;
