-- How far each member's follow emails have got. There was one cursor for
-- everyone, moved before the first email went out, so a restart or a failed
-- email lost the rest.
ALTER TABLE members ADD COLUMN last_follow_seq INTEGER NOT NULL DEFAULT 0;

UPDATE members SET last_follow_seq = COALESCE(
  (SELECT CAST(value AS INTEGER) FROM settings WHERE key = 'state.last_follow_seq'), 0);

DELETE FROM settings WHERE key = 'state.last_follow_seq';
