ALTER TABLE goals ADD COLUMN current_attempt INTEGER NOT NULL DEFAULT 1 CHECK (current_attempt > 0);

CREATE TABLE goal_attempts (
    goal_id INTEGER NOT NULL REFERENCES goals(id),
    number INTEGER NOT NULL CHECK (number > 0),
    status TEXT NOT NULL CHECK (status IN ('queued', 'active', 'awaiting_evidence', 'completed',
                                          'failed', 'needs_review', 'cancelling', 'cancelled')),
    started_at_ms INTEGER NOT NULL,
    retry_key TEXT,
    retry_inbox INTEGER UNIQUE REFERENCES inbox(ordinal),
    CHECK ((number = 1 AND retry_key IS NULL AND retry_inbox IS NULL)
           OR (number > 1 AND retry_key IS NOT NULL AND retry_inbox IS NOT NULL)),
    PRIMARY KEY (goal_id, number),
    UNIQUE (goal_id, retry_key)
) STRICT;

INSERT INTO goal_attempts (goal_id, number, status, started_at_ms)
SELECT g.id, 1, g.status, r.created_at_ms FROM goals g JOIN requests r ON r.id = g.request_id;

CREATE TRIGGER goals_start_attempt AFTER INSERT ON goals
BEGIN
    INSERT INTO goal_attempts (goal_id, number, status, started_at_ms)
    SELECT NEW.id, NEW.current_attempt, NEW.status, r.created_at_ms FROM requests r WHERE r.id = NEW.request_id;
END;

CREATE TRIGGER goals_update_attempt AFTER UPDATE OF status ON goals
BEGIN
    UPDATE goal_attempts SET status = NEW.status WHERE goal_id = NEW.id AND number = NEW.current_attempt
        AND status NOT IN ('completed', 'failed', 'needs_review', 'cancelled');
END;

CREATE TRIGGER attempts_no_overwrite BEFORE INSERT ON goal_attempts
WHEN EXISTS (
    SELECT 1 FROM goal_attempts WHERE goal_id = NEW.goal_id
        AND (number = NEW.number OR retry_key = NEW.retry_key)
)
BEGIN
    SELECT RAISE(ABORT, 'attempts are retained');
END;

CREATE TRIGGER past_attempts_no_update BEFORE UPDATE ON goal_attempts
WHEN OLD.number < (SELECT current_attempt FROM goals WHERE id = OLD.goal_id)
BEGIN
    SELECT RAISE(ABORT, 'past attempts are immutable');
END;

CREATE TRIGGER attempts_no_delete BEFORE DELETE ON goal_attempts
BEGIN
    SELECT RAISE(ABORT, 'attempts are retained');
END;

ALTER TABLE actions ADD COLUMN attempt_number INTEGER NOT NULL DEFAULT 1 CHECK (attempt_number > 0);
CREATE INDEX actions_by_attempt ON actions(goal_id, attempt_number);

CREATE TABLE new_evidence (
    goal_id INTEGER NOT NULL,
    attempt_number INTEGER NOT NULL DEFAULT 1,
    digest TEXT NOT NULL REFERENCES payloads(digest),
    at_ms INTEGER NOT NULL,
    PRIMARY KEY (goal_id, attempt_number, digest),
    FOREIGN KEY (goal_id, attempt_number) REFERENCES goal_attempts(goal_id, number)
) STRICT;

CREATE TABLE new_verifications (
    id INTEGER PRIMARY KEY,
    goal_id INTEGER NOT NULL,
    attempt_number INTEGER NOT NULL DEFAULT 1,
    evidence_digest TEXT NOT NULL,
    contract_digest TEXT NOT NULL,
    verifier_digest TEXT,
    verdict TEXT NOT NULL CHECK (verdict IN ('pass', 'fail', 'needs_review')),
    certificate_digest TEXT NOT NULL REFERENCES payloads(digest),
    at_ms INTEGER NOT NULL,
    UNIQUE (goal_id, attempt_number, evidence_digest),
    FOREIGN KEY (goal_id, attempt_number, evidence_digest) REFERENCES new_evidence(goal_id, attempt_number, digest)
) STRICT;

INSERT INTO new_evidence (goal_id, digest, at_ms) SELECT goal_id, digest, at_ms FROM evidence;
INSERT INTO new_verifications (id, goal_id, evidence_digest, contract_digest, verifier_digest, verdict, certificate_digest, at_ms)
SELECT id, goal_id, evidence_digest, contract_digest, verifier_digest, verdict, certificate_digest, at_ms FROM verifications;

DROP TABLE verifications;
DROP TABLE evidence;
ALTER TABLE new_evidence RENAME TO evidence;
ALTER TABLE new_verifications RENAME TO verifications;

CREATE INDEX latest_verification ON verifications(goal_id, attempt_number, id DESC);

CREATE TRIGGER evidence_no_overwrite BEFORE INSERT ON evidence
WHEN EXISTS (SELECT 1 FROM evidence WHERE goal_id = NEW.goal_id AND attempt_number = NEW.attempt_number AND digest = NEW.digest)
BEGIN
    SELECT RAISE(ABORT, 'evidence is immutable');
END;

CREATE TRIGGER evidence_no_update BEFORE UPDATE ON evidence
BEGIN
    SELECT RAISE(ABORT, 'evidence is immutable');
END;

CREATE TRIGGER evidence_no_delete BEFORE DELETE ON evidence
BEGIN
    SELECT RAISE(ABORT, 'evidence is immutable');
END;

CREATE TRIGGER verifications_no_overwrite BEFORE INSERT ON verifications
WHEN EXISTS (
    SELECT 1 FROM verifications
    WHERE id = NEW.id OR (goal_id = NEW.goal_id AND attempt_number = NEW.attempt_number AND evidence_digest = NEW.evidence_digest)
)
BEGIN
    SELECT RAISE(ABORT, 'verification is immutable');
END;

CREATE TRIGGER verifications_no_update BEFORE UPDATE ON verifications
BEGIN
    SELECT RAISE(ABORT, 'verification is immutable');
END;

CREATE TRIGGER verifications_no_delete BEFORE DELETE ON verifications
BEGIN
    SELECT RAISE(ABORT, 'verification is immutable');
END;

INSERT INTO event_kinds (name) VALUES ('goal_retry');
