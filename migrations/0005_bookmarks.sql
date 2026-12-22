-- One private bookmark per member: where they stopped reading, to come back
-- to later. Only the post is kept; its thread, title and author are looked
-- up when shown. Removing the post or the member removes the bookmark.
-- Read marks and email eligibility don't look at this table.
CREATE TABLE bookmarks (
  member_id INTEGER PRIMARY KEY REFERENCES members(id) ON DELETE CASCADE,
  post_id INTEGER NOT NULL REFERENCES posts(id) ON DELETE CASCADE,
  created_at TEXT NOT NULL
);
CREATE INDEX bookmarks_post ON bookmarks(post_id);
