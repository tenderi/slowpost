-- Following threads automatically: never, threads the member starts, or
-- those plus threads they reply in.
ALTER TABLE members ADD COLUMN auto_follow TEXT NOT NULL DEFAULT 'off'
    CHECK (auto_follow IN ('off', 'started', 'joined'));

-- Threads where the rule has already been applied for a member, so that
-- unfollowing a thread sticks when they post in it again.
CREATE TABLE auto_follow_done (
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  thread_id INTEGER NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  PRIMARY KEY (member_id, thread_id)
);
