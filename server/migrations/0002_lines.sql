-- Lines to the outside, and what goes with them. Until the first release this file can still
-- change.

-- A place with phones. The first one is there from the beginning.
CREATE TABLE offices (
    id        INTEGER NOT NULL PRIMARY KEY,
    name      TEXT    NOT NULL UNIQUE,
    -- What people leave out when they dial a number nearby. Null: nobody has said it yet.
    area_code TEXT    CHECK (area_code IN ('02', '03', '07', '08'))
) STRICT;

INSERT INTO offices (id, name) VALUES (1, 'Office');

-- Whether this is about a confirmed change to lines, or to what they need. These are counted apart,
-- so that no others can push them out.
ALTER TABLE mail_notices ADD COLUMN about_lines INTEGER NOT NULL DEFAULT 0;
