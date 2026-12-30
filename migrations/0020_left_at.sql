-- When a member left on their own. NULL for everyone else, also for those an
-- admin removed: both have the status 'removed', and an invite brings back
-- only one who left. Who left before this isn't known for certain, so they
-- stay NULL and an admin lets them back in.
ALTER TABLE members ADD COLUMN left_at TEXT;
