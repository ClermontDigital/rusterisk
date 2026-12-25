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

-- Extensions that ring together.
CREATE TABLE groups (
    id             INTEGER NOT NULL PRIMARY KEY,
    name           TEXT    NOT NULL UNIQUE,
    -- What colleagues dial. It is never that of an extension. Null: only calls from outside get
    -- here.
    number         TEXT    UNIQUE,
    seconds        INTEGER NOT NULL,
    -- Where a call goes if nobody has answered by then. Both null: it ends.
    then_extension TEXT    REFERENCES extensions (id) ON UPDATE CASCADE,
    then_group     INTEGER REFERENCES groups (id),
    CHECK (then_extension IS NULL OR then_group IS NULL)
) STRICT;

CREATE TABLE group_members (
    group_id     INTEGER NOT NULL REFERENCES groups (id) ON DELETE CASCADE,
    -- The place in a group stays when the number goes to another person.
    extension_id TEXT    NOT NULL REFERENCES extensions (id) ON UPDATE CASCADE,
    -- If they have more phones than can ring at once, the first ones do.
    place        INTEGER NOT NULL,
    PRIMARY KEY (group_id, extension_id)
) STRICT;

CREATE INDEX group_members_by_extension ON group_members (extension_id);

-- The same for an extension on its own.
ALTER TABLE extensions ADD COLUMN seconds INTEGER NOT NULL DEFAULT 30;
ALTER TABLE extensions ADD COLUMN then_extension TEXT
    REFERENCES extensions (id) ON UPDATE CASCADE;
ALTER TABLE extensions ADD COLUMN then_group INTEGER
    REFERENCES groups (id) CHECK (then_extension IS NULL OR then_group IS NULL);

-- The highest ID that a group has ever had. None is used again.
ALTER TABLE site ADD COLUMN last_group INTEGER NOT NULL DEFAULT 0;

-- Whether this is about a confirmed change to lines, or to what they need. These are counted apart,
-- so that no others can push them out.
ALTER TABLE mail_notices ADD COLUMN about_lines INTEGER NOT NULL DEFAULT 0;
