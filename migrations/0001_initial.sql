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
  language TEXT NOT NULL DEFAULT '' CHECK (language IN ('', 'en', 'fi')),   -- '' = the forum's
  hold_minutes INTEGER NOT NULL DEFAULT 0 CHECK (hold_minutes IN (0, 5, 10, 30)),  -- own posts wait this long (instant mode)
  theme TEXT NOT NULL DEFAULT '',                   -- '' = the forum's; a preset name; or 't<id>' of a theme
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'suspended', 'removed')),
  last_digest_seq INTEGER NOT NULL DEFAULT 0,       -- newest post seq already sent in a digest
  joined_seq INTEGER NOT NULL DEFAULT 0,            -- posts up to this seq count as read
  away_until TEXT,                                  -- away (no email) until this time
  away_since TEXT,                                  -- when the last time away began
  away_since_seq INTEGER,                           -- newest seq then; set until the summary is dismissed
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
  purpose TEXT NOT NULL DEFAULT 'login' CHECK (purpose IN ('login', 'join', 'email')),
  created_at TEXT NOT NULL DEFAULT '',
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
  last_seq INTEGER NOT NULL DEFAULT 0,              -- seq of its newest delivered post
  note_md TEXT NOT NULL DEFAULT '',                 -- the starter's optional thread note
  note_visible INTEGER NOT NULL DEFAULT 0,          -- shown to others only when the starter says so
  note_edited_at TEXT,
  note_edited_by INTEGER REFERENCES members(id)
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

-- Full-text search over post bodies (delivered posts only are shown).
CREATE VIRTUAL TABLE posts_fts USING fts5(
  body_md, content='posts', content_rowid='id', tokenize='unicode61 remove_diacritics 0'
);
CREATE TRIGGER posts_fts_ai AFTER INSERT ON posts BEGIN
  INSERT INTO posts_fts (rowid, body_md) VALUES (new.id, new.body_md);
END;
CREATE TRIGGER posts_fts_ad AFTER DELETE ON posts BEGIN
  INSERT INTO posts_fts (posts_fts, rowid, body_md) VALUES ('delete', old.id, old.body_md);
END;
CREATE TRIGGER posts_fts_au AFTER UPDATE OF body_md ON posts BEGIN
  INSERT INTO posts_fts (posts_fts, rowid, body_md) VALUES ('delete', old.id, old.body_md);
  INSERT INTO posts_fts (rowid, body_md) VALUES (new.id, new.body_md);
END;

-- Per-member thread preferences: muted threads stay out of "New" and the
-- digest; followed threads are emailed after each delivery instead.
-- Themes members write (see src/domain/theme.rs). The source is the theme
-- text itself; the CSS is generated from it on request. Shared themes can be
-- used by everyone, the others only by their owner.
CREATE TABLE themes (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  owner_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  source TEXT NOT NULL,
  shared INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX themes_owner ON themes (owner_id);

CREATE TABLE thread_prefs (
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  thread_id INTEGER NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  mode TEXT NOT NULL CHECK (mode IN ('muted', 'followed')),
  since_seq INTEGER NOT NULL DEFAULT 0,             -- follow emails start after this
  PRIMARY KEY (member_id, thread_id)
);

-- Each time a member was away: posts delivered in [started_at, until) are
-- never emailed to them. Kept until both the member's digest cursor and the
-- follow cursor have passed `until`, so a second absence can't undo a first.
CREATE TABLE away_spans (
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  started_at TEXT NOT NULL,
  until TEXT NOT NULL,
  PRIMARY KEY (member_id, started_at)
);

-- Capabilities that ride in email: a member's reply address for a thread,
-- their new-thread address for a board, and their unsubscribe link. Kept in
-- the clear so the same address can be put in every email.
CREATE TABLE email_tokens (
  token TEXT PRIMARY KEY,
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN ('reply', 'new', 'unsub')),
  thread_id INTEGER REFERENCES threads(id) ON DELETE CASCADE,
  board_id INTEGER REFERENCES boards(id) ON DELETE CASCADE,
  created_at TEXT NOT NULL
);
CREATE UNIQUE INDEX email_tokens_one ON email_tokens (member_id, kind, COALESCE(thread_id, 0), COALESCE(board_id, 0));

-- Passkeys (WebAuthn). The public key is kept as COSE bytes.
CREATE TABLE passkeys (
  id INTEGER PRIMARY KEY,
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  credential_id TEXT NOT NULL UNIQUE,              -- base64url
  public_key BLOB NOT NULL,
  alg INTEGER NOT NULL,
  sign_count INTEGER NOT NULL DEFAULT 0,
  name TEXT NOT NULL,
  created_at TEXT NOT NULL,
  last_used_at TEXT
);

-- One-time challenges for registering or using a passkey.
CREATE TABLE webauthn_challenges (
  challenge TEXT PRIMARY KEY,                      -- base64url
  member_id INTEGER REFERENCES members(id) ON DELETE CASCADE,  -- set when registering
  expires_at TEXT NOT NULL
);
