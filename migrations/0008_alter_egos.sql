-- Members who may act as an admin account (their alter ego). The link is
-- private: only admins and the member see it. A row is kept when the link
-- ends, so that pages which leave out what would give it away keep doing so.
CREATE TABLE alter_egos (
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  admin_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  created_at TEXT NOT NULL,
  ended_at TEXT,
  PRIMARY KEY (member_id, admin_id),
  CHECK (member_id <> admin_id)
);

-- The admin account a session acts as, and until when unless it's used.
-- sessions.member_id stays the member who signed in.
ALTER TABLE sessions ADD COLUMN acting_as INTEGER REFERENCES members(id) ON DELETE SET NULL;
ALTER TABLE sessions ADD COLUMN acting_until TEXT;
