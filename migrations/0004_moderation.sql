-- An admin can close a delivered thread to new replies.
ALTER TABLE threads ADD COLUMN locked_at TEXT;

-- What admins did to others' posts, threads and members. Admins read it;
-- the text of a deleted post is never kept here.
CREATE TABLE mod_log (
  id INTEGER PRIMARY KEY,
  at TEXT NOT NULL,
  admin_id INTEGER REFERENCES members(id) ON DELETE SET NULL,
  action TEXT NOT NULL,
  member_id INTEGER REFERENCES members(id) ON DELETE SET NULL,
  thread_id INTEGER REFERENCES threads(id) ON DELETE SET NULL,
  post_id INTEGER REFERENCES posts(id) ON DELETE SET NULL,
  detail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX mod_log_at ON mod_log(at);
