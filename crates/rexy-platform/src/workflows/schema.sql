CREATE TABLE IF NOT EXISTS workflows (
  id TEXT PRIMARY KEY REFERENCES jobs(key),
  draft TEXT NOT NULL,
  draft_revision INTEGER NOT NULL CHECK(draft_revision >= 1),
  published_revision INTEGER,
  updated INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS workflow_proposal_inputs (
  job TEXT PRIMARY KEY REFERENCES jobs(key),
  prompt TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS workflow_versions (
  workflow TEXT NOT NULL REFERENCES workflows(id),
  revision INTEGER NOT NULL,
  definition TEXT NOT NULL,
  PRIMARY KEY(workflow,revision)
);
CREATE TABLE IF NOT EXISTS workflow_runs (
  id TEXT PRIMARY KEY,
  workflow TEXT NOT NULL REFERENCES workflows(id),
  revision INTEGER NOT NULL,
  mode TEXT NOT NULL CHECK(mode IN ('test','published')),
  definition TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('queued','running','completed','needs_review')),
  next TEXT,
  detail TEXT NOT NULL DEFAULT '',
  created INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS workspace_workflow_run_queue ON workflow_runs(status,created);
CREATE TABLE IF NOT EXISTS workflow_run_grants (
  run TEXT NOT NULL REFERENCES workflow_runs(id),
  repository TEXT NOT NULL,
  revision INTEGER NOT NULL,
  PRIMARY KEY(run,repository)
);
CREATE TABLE IF NOT EXISTS workflow_steps (
  run TEXT NOT NULL REFERENCES workflow_runs(id),
  step TEXT NOT NULL,
  result TEXT NOT NULL,
  created INTEGER NOT NULL,
  PRIMARY KEY(run,step)
);
CREATE TABLE IF NOT EXISTS workflow_webhook_deliveries (
  workflow TEXT NOT NULL REFERENCES workflows(id),
  event TEXT NOT NULL,
  digest TEXT NOT NULL,
  run TEXT NOT NULL UNIQUE REFERENCES workflow_runs(id),
  PRIMARY KEY(workflow,event)
);
CREATE TABLE IF NOT EXISTS workflow_approvals (
  run TEXT NOT NULL REFERENCES workflow_runs(id),
  step TEXT NOT NULL,
  requested INTEGER NOT NULL,
  approved INTEGER,
  actor TEXT,
  PRIMARY KEY(run,step)
);
CREATE UNIQUE INDEX IF NOT EXISTS workflow_pending_approval
  ON workflow_approvals(run) WHERE approved IS NULL;
CREATE TABLE IF NOT EXISTS workflow_notification_policy (
  id INTEGER PRIMARY KEY CHECK(id=1),
  revision INTEGER NOT NULL
);
INSERT OR IGNORE INTO workflow_notification_policy VALUES(1,1);
CREATE TRIGGER IF NOT EXISTS workflow_notification_policy_revision
AFTER UPDATE OF notification ON settings WHEN NEW.notification<>OLD.notification
BEGIN
  UPDATE workflow_notification_policy SET revision=revision+1 WHERE id=1;
END;
CREATE TABLE IF NOT EXISTS workflow_notification_grants (
  run TEXT PRIMARY KEY REFERENCES workflow_runs(id),
  revision INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS workflow_notification_intents (
  run TEXT NOT NULL REFERENCES workflow_runs(id),
  step TEXT NOT NULL,
  input TEXT NOT NULL,
  proof TEXT,
  PRIMARY KEY(run,step)
);
