-- When the inviter was told that this invite is about to expire unused.
-- Set before the email is sent, so a failing mailer can't make the
-- scheduler send it again every tick. Existing invites start unreminded.
ALTER TABLE invites ADD COLUMN reminded_at TEXT;
