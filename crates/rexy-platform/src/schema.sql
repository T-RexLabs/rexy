PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS jobs (
  key TEXT PRIMARY KEY,
  fingerprint TEXT NOT NULL,
  capability TEXT NOT NULL,
  version TEXT NOT NULL,
  title TEXT NOT NULL,
  input TEXT,
  plan TEXT,
  status TEXT NOT NULL CHECK(status IN ('received','queued','confirmed','starting','running','needs_confirmation','needs_review','ignored','linked','stopping','stopped','completed','failed')),
  detail TEXT NOT NULL DEFAULT '',
  proofs TEXT NOT NULL DEFAULT '[]',
  sources TEXT NOT NULL DEFAULT '[]',
  created INTEGER NOT NULL,
  updated INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS jobs_status ON jobs(status,created);
CREATE TABLE IF NOT EXISTS effect_results (
  job TEXT NOT NULL REFERENCES jobs(key),
  position INTEGER NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('pending','checking','confirmed','failed','unconfirmed')),
  detail TEXT NOT NULL,
  proof TEXT,
  PRIMARY KEY(job,position)
);
CREATE TABLE IF NOT EXISTS booking_shadow_reports (
  job TEXT NOT NULL,
  position INTEGER NOT NULL,
  contract TEXT NOT NULL,
  intent TEXT NOT NULL,
  report TEXT,
  attempts INTEGER NOT NULL DEFAULT 0,
  retry_at INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (job, position, contract),
  FOREIGN KEY (job, position) REFERENCES effect_results(job, position)
) STRICT;
CREATE TABLE IF NOT EXISTS settings (
  id INTEGER PRIMARY KEY CHECK(id=1),
  auto_rsvp INTEGER NOT NULL,
  auto_investigate INTEGER NOT NULL,
  notification TEXT NOT NULL
);
INSERT OR IGNORE INTO settings VALUES (1,1,0,'start_page');
CREATE TABLE IF NOT EXISTS shown (
  draft TEXT NOT NULL,
  revision INTEGER NOT NULL,
  candidates TEXT NOT NULL,
  chosen TEXT,
  PRIMARY KEY(draft,revision)
);
CREATE TABLE IF NOT EXISTS feedback (
  draft TEXT NOT NULL,
  revision INTEGER NOT NULL,
  kind TEXT NOT NULL,
  value TEXT NOT NULL,
  observed INTEGER NOT NULL,
  PRIMARY KEY(draft,revision,kind)
);
CREATE TABLE IF NOT EXISTS preferences (
  capability TEXT PRIMARY KEY,
  status TEXT NOT NULL,
  label TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS schedules (
  key TEXT PRIMARY KEY,
  event TEXT NOT NULL,
  interval_seconds INTEGER NOT NULL,
  next_due INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS investigations (
  correlation TEXT PRIMARY KEY,
  job TEXT NOT NULL REFERENCES jobs(key)
);
CREATE TABLE IF NOT EXISTS draft_heads (
  draft TEXT PRIMARY KEY,
  revision INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS investigation_messages (
  job TEXT NOT NULL REFERENCES jobs(key),
  id TEXT NOT NULL,
  text TEXT NOT NULL,
  after_sequence INTEGER,
  active INTEGER NOT NULL DEFAULT 1 CHECK(active IN (0,1)),
  PRIMARY KEY(job,id)
);
CREATE UNIQUE INDEX IF NOT EXISTS one_active_investigation_message
  ON investigation_messages(job) WHERE active=1;
CREATE TABLE IF NOT EXISTS investigation_replies (
  job TEXT NOT NULL,
  id TEXT NOT NULL,
  reply TEXT NOT NULL,
  PRIMARY KEY(job,id),
  FOREIGN KEY(job,id) REFERENCES investigation_messages(job,id)
);
