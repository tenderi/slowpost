-- An optional plain-text signature, shown under a member's posts. Existing
-- members have none. The index keeps the post count beside each name cheap.
ALTER TABLE members ADD COLUMN signature TEXT NOT NULL DEFAULT '';
CREATE INDEX posts_delivered_author ON posts (author_id) WHERE status = 'delivered';
