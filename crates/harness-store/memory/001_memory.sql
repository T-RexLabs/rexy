CREATE TABLE memory (
    actor TEXT NOT NULL,
    workspace TEXT NOT NULL,
    key TEXT NOT NULL,
    text TEXT NOT NULL,
    origin TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1 CHECK (revision >= 1),
    PRIMARY KEY (actor, workspace, key)
);
CREATE TABLE memory_grants (
    actor TEXT NOT NULL,
    workspace TEXT NOT NULL,
    key TEXT NOT NULL,
    recipient TEXT NOT NULL,
    PRIMARY KEY (actor, workspace, key, recipient),
    FOREIGN KEY (actor, workspace, key) REFERENCES memory(actor, workspace, key) ON DELETE CASCADE
);
CREATE INDEX memory_grants_recipient ON memory_grants (actor, recipient);
PRAGMA user_version = 1;
