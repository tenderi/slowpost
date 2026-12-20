-- Each member picks how the forum is laid out: the original cards with a
-- sidebar, or the classic rows and tables of issue #3. Existing members keep
-- the cards until they choose otherwise.
ALTER TABLE members ADD COLUMN layout TEXT NOT NULL DEFAULT 'cards'
    CHECK (layout IN ('cards', 'classic'));
