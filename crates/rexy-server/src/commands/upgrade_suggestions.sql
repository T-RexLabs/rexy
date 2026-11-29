DROP INDEX pending_suggestions;
ALTER TABLE improvement_suggestions RENAME TO previous_improvement_suggestions;
CREATE TABLE improvement_suggestions (
    id INTEGER PRIMARY KEY REFERENCES commands(id),
    first_command INTEGER NOT NULL REFERENCES commands(id),
    second_command INTEGER NOT NULL REFERENCES commands(id),
    argv TEXT NOT NULL,
    directory TEXT NOT NULL,
    policy TEXT NOT NULL,
    dismissed INTEGER NOT NULL DEFAULT 0 CHECK(dismissed IN (0,1)),
    repository TEXT NOT NULL,
    signature TEXT NOT NULL,
    guidance TEXT NOT NULL,
    finding_checked INTEGER NOT NULL DEFAULT 0 CHECK(finding_checked IN (0,1)),
    UNIQUE(argv, directory, policy, repository, signature, guidance)
) STRICT;
INSERT INTO improvement_suggestions
SELECT id, first_command, second_command, argv, directory, policy, dismissed,
       '', '', '', 1 FROM previous_improvement_suggestions;
DROP TABLE previous_improvement_suggestions;
CREATE INDEX pending_suggestions ON improvement_suggestions(id) WHERE dismissed = 0;
