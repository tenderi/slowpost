-- Members can tell the admins about a post, with a reason. Only admins see
-- reports; the post's author isn't told. A report is open until an admin
-- marks it done. A member has at most one open report per post.
CREATE TABLE reports (
  id INTEGER PRIMARY KEY,
  post_id INTEGER NOT NULL REFERENCES posts(id) ON DELETE CASCADE,
  reporter_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  reason TEXT NOT NULL,
  created_at TEXT NOT NULL,
  resolved_at TEXT,
  resolved_by INTEGER REFERENCES members(id) ON DELETE SET NULL
);
CREATE UNIQUE INDEX reports_one_open ON reports (post_id, reporter_id) WHERE resolved_at IS NULL;
CREATE INDEX reports_by_reporter ON reports (reporter_id, created_at);
