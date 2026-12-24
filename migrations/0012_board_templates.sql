-- A board's starting text for new threads, such as "Book: / Author: /
-- Thoughts:" on a reading board. Existing boards have none.
ALTER TABLE boards ADD COLUMN template TEXT NOT NULL DEFAULT '';
