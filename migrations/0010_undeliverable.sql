-- Addresses the mail service reported: mail to them comes back, or their
-- owner marked it as spam. Digests, follow emails and reminders skip them.
-- By address, not by member, so a new address starts afresh. Only members'
-- addresses are kept here.
CREATE TABLE undeliverable (
  email TEXT PRIMARY KEY COLLATE NOCASE,
  reason TEXT NOT NULL CHECK (reason IN ('bounce', 'complaint')),
  detail TEXT NOT NULL DEFAULT '',                 -- what the other mail server said
  at TEXT NOT NULL
);
