-- The number of a deleted image is never given to another. Browsers keep an
-- image for a month without asking again, and old quotations still name it, so
-- they would show the deleted image in place of the new one, or the reverse.
--
-- `uploads.id` has no AUTOINCREMENT, and rebuilding the table to add it would
-- clear every member's picture (ON DELETE SET NULL).
CREATE TABLE counters (
  name TEXT PRIMARY KEY,
  value INTEGER NOT NULL
);

-- Numbers above today's highest may have been in use too, and nobody knows
-- how many. A thousand is well past them.
INSERT INTO counters (name, value)
  SELECT 'uploads', COALESCE(MAX(id) + 1000, 0) FROM uploads;

CREATE TRIGGER uploads_number AFTER INSERT ON uploads BEGIN
  UPDATE counters SET value = MAX(value, NEW.id) WHERE name = 'uploads';
END;
