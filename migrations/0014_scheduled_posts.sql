-- A post may be sent to wait for a chosen time: it isn't delivered before
-- `not_before`, in either delivery mode. Existing posts have none.
ALTER TABLE posts ADD COLUMN not_before TEXT;
