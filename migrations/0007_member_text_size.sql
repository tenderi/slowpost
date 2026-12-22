-- Each member can make the reading text larger: post bodies, notes and the
-- writing box, while the columns keep their widths. Existing members keep
-- the normal size.
ALTER TABLE members ADD COLUMN text_size TEXT NOT NULL DEFAULT 'normal'
    CHECK (text_size IN ('normal', 'large', 'larger'));
