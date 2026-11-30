CREATE TABLE IF NOT EXISTS connections (
  id TEXT PRIMARY KEY,
  identity TEXT NOT NULL CHECK(identity IN ('delegated_user','installation')),
  credential TEXT NOT NULL,
  fixture INTEGER NOT NULL CHECK(fixture IN (0,1))
);
CREATE TABLE IF NOT EXISTS connection_grants (
  connection TEXT NOT NULL REFERENCES connections(id),
  operation TEXT NOT NULL,
  resource TEXT NOT NULL,
  active INTEGER NOT NULL CHECK(active IN (0,1)),
  allowed INTEGER NOT NULL CHECK(allowed IN (0,1)),
  revision INTEGER NOT NULL CHECK(revision >= 1),
  PRIMARY KEY(connection,operation,resource)
);
CREATE TABLE IF NOT EXISTS failed_check_results (
  id TEXT PRIMARY KEY,
  resource TEXT NOT NULL,
  grant_revision INTEGER NOT NULL,
  result TEXT NOT NULL
);
