CREATE TABLE evidence (
    goal_id INTEGER NOT NULL REFERENCES goals(id),
    digest TEXT NOT NULL REFERENCES payloads(digest),
    at_ms INTEGER NOT NULL,
    PRIMARY KEY (goal_id, digest)
) STRICT;

CREATE TABLE verifications (
    id INTEGER PRIMARY KEY,
    goal_id INTEGER NOT NULL,
    evidence_digest TEXT NOT NULL,
    contract_digest TEXT NOT NULL,
    verifier_digest TEXT,
    verdict TEXT NOT NULL CHECK (verdict IN ('pass', 'fail', 'needs_review')),
    certificate_digest TEXT NOT NULL REFERENCES payloads(digest),
    at_ms INTEGER NOT NULL,
    UNIQUE (goal_id, evidence_digest),
    FOREIGN KEY (goal_id, evidence_digest) REFERENCES evidence(goal_id, digest)
) STRICT;

CREATE INDEX latest_verification ON verifications(goal_id, id DESC);

CREATE TRIGGER evidence_no_overwrite BEFORE INSERT ON evidence
WHEN EXISTS (SELECT 1 FROM evidence WHERE goal_id = NEW.goal_id AND digest = NEW.digest)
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
    WHERE id = NEW.id OR (goal_id = NEW.goal_id AND evidence_digest = NEW.evidence_digest)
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

INSERT INTO event_kinds (name) VALUES
    ('evidence_collected'), ('verification'), ('verification_error'), ('goal_correction');
