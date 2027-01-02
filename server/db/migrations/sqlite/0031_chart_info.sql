CREATE TABLE chart_info (
  chart_sha256 TEXT NOT NULL REFERENCES charts(sha256) ON DELETE CASCADE,
  revision INTEGER NOT NULL,
  editor TEXT NOT NULL,
  content TEXT NOT NULL,
  PRIMARY KEY (chart_sha256, revision)
);
