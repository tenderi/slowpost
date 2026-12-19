-- Slowpost v0.1 schema. See docs/DESIGN.md, "Data model".
-- Timestamps are fixed-width RFC 3339 UTC text, so text order is time order.

CREATE TABLE members (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL UNIQUE COLLATE NOCASE,
  display_name TEXT NOT NULL,
  bio TEXT NOT NULL DEFAULT '',
  avatar_upload_id INTEGER REFERENCES uploads(id) ON DELETE SET NULL,
  role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('member', 'admin')),
  invited_by INTEGER REFERENCES members(id),        -- the invite tree; NULL for the first admin
  digest TEXT NOT NULL DEFAULT 'daily' CHECK (digest IN ('daily', 'weekly', 'off')),
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'suspended', 'removed')),
  last_digest_seq INTEGER NOT NULL DEFAULT 0,       -- newest post seq already sent in a digest
  joined_seq INTEGER NOT NULL DEFAULT 0,            -- posts up to this seq count as read
  created_at TEXT NOT NULL
);

CREATE TABLE invites (
  id INTEGER PRIMARY KEY,
  token_hash TEXT NOT NULL UNIQUE,
  created_by INTEGER REFERENCES members(id),        -- NULL: made on the command line
  role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('member', 'admin')),
  created_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  used_by INTEGER REFERENCES members(id),
  revoked_at TEXT
);

-- One-time sign-in links. A link for a new member carries the invite and the
-- chosen name; the member row is created only when the link is opened, so an
-- email address is confirmed before anyone joins.
CREATE TABLE login_tokens (
  token_hash TEXT PRIMARY KEY,
  member_id INTEGER REFERENCES members(id) ON DELETE CASCADE,
  invite_id INTEGER REFERENCES invites(id),
  email TEXT,
  display_name TEXT,
  expires_at TEXT NOT NULL,
  used_at TEXT
);

CREATE TABLE sessions (
  id_hash TEXT PRIMARY KEY,
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  created_at TEXT NOT NULL,
  last_seen_at TEXT NOT NULL,
  expires_at TEXT NOT NULL
);

CREATE TABLE boards (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  position INTEGER NOT NULL
);

CREATE TABLE threads (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES boards(id),
  title TEXT NOT NULL,
  created_by INTEGER NOT NULL REFERENCES members(id),
  created_at TEXT NOT NULL,
  last_delivered_at TEXT,                           -- NULL until its first post is delivered
  last_seq INTEGER NOT NULL DEFAULT 0               -- seq of its newest delivered post
);
CREATE INDEX threads_board ON threads (board_id, last_delivered_at);

CREATE TABLE posts (
  id INTEGER PRIMARY KEY,
  thread_id INTEGER NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  author_id INTEGER NOT NULL REFERENCES members(id),
  body_md TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('draft', 'waiting', 'delivered', 'deleted')),
  created_at TEXT NOT NULL,
  sent_at TEXT,                                     -- author pressed Send
  delivered_at TEXT,                                -- set by the delivery job
  seq INTEGER UNIQUE,                               -- delivery order, set with delivered_at
  edited_at TEXT                                    -- edited after delivery
);
CREATE INDEX posts_thread ON posts (thread_id, seq);
CREATE INDEX posts_waiting ON posts (status, sent_at);
-- At most one reply draft per member per thread.
CREATE UNIQUE INDEX posts_one_draft ON posts (thread_id, author_id) WHERE status = 'draft';

CREATE TABLE uploads (
  id INTEGER PRIMARY KEY,
  owner_id INTEGER NOT NULL REFERENCES members(id),
  post_id INTEGER REFERENCES posts(id) ON DELETE SET NULL,
  path TEXT NOT NULL,                               -- relative to the uploads directory
  thumb_path TEXT NOT NULL,
  mime TEXT NOT NULL,
  thumb_mime TEXT NOT NULL,
  width INTEGER NOT NULL,
  height INTEGER NOT NULL,
  bytes INTEGER NOT NULL,                           -- full file plus thumbnail
  full_quality INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);
CREATE INDEX uploads_owner ON uploads (owner_id);

CREATE TABLE read_marks (
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  thread_id INTEGER NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  last_read_seq INTEGER NOT NULL,
  PRIMARY KEY (member_id, thread_id)
);

CREATE TABLE settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
