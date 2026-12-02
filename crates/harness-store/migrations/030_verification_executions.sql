CREATE TABLE verification_executions (
    verification_id INTEGER PRIMARY KEY REFERENCES verifications(id),
    schema INTEGER NOT NULL CHECK (schema = 1),
    status_json TEXT NOT NULL
) STRICT;

CREATE TRIGGER verification_executions_no_overwrite BEFORE INSERT ON verification_executions
WHEN EXISTS (SELECT 1 FROM verification_executions WHERE verification_id = NEW.verification_id)
BEGIN
    SELECT RAISE(ABORT, 'verification execution is immutable');
END;

CREATE TRIGGER verification_executions_no_update BEFORE UPDATE ON verification_executions
BEGIN
    SELECT RAISE(ABORT, 'verification execution is immutable');
END;

CREATE TRIGGER verification_executions_no_delete BEFORE DELETE ON verification_executions
BEGIN
    SELECT RAISE(ABORT, 'verification execution is immutable');
END;
