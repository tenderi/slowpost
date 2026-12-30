-- Every page counts the reader's own drafts and waiting posts. Without this
-- index it went through all posts to find them.
CREATE INDEX posts_queued ON posts (author_id, status) WHERE status IN ('draft', 'waiting');
