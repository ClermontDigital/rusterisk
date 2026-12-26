-- Lines to the outside, and what goes with them. Until the first release this file can still
-- change.

-- A place with phones. The first one is there from the beginning.
CREATE TABLE offices (
    id        INTEGER NOT NULL PRIMARY KEY,
    name      TEXT    NOT NULL UNIQUE,
    -- What people leave out when they dial a number nearby. Null: nobody has said it yet.
    area_code TEXT    CHECK (area_code IN ('02', '03', '07', '08')),
    -- Where its phones are, with spaces between them. A phone that calls from there is in this
    -- office, whatever it says.
    networks  TEXT    NOT NULL DEFAULT ''
) STRICT;

INSERT INTO offices (id, name) VALUES (1, 'Office');

-- The highest ID that an office has ever had. None is used again.
ALTER TABLE site ADD COLUMN last_office INTEGER NOT NULL DEFAULT 1;

-- Where a desk phone stands, if somebody has said it. An app can be anywhere.
ALTER TABLE devices ADD COLUMN office INTEGER
    REFERENCES offices (id) CHECK (office IS NULL OR kind = 'desk');

CREATE INDEX devices_by_office ON devices (office);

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

-- A line to the outside, from a phone provider.
CREATE TABLE lines (
    -- None is used again, or a new line would get what is known about an old one. See `last_line`.
    id            INTEGER NOT NULL PRIMARY KEY,
    -- Calls to the outside try the one with the lowest place first.
    place         INTEGER NOT NULL,
    name          TEXT    NOT NULL UNIQUE,
    office        INTEGER NOT NULL REFERENCES offices (id),
    -- Where the provider is: a host name or an IPv4 address, and the addresses from which messages
    -- and sound come, with spaces between them.
    server        TEXT    NOT NULL,
    -- Null: the provider's name server says which.
    port          INTEGER,
    networks      TEXT    NOT NULL,
    -- Whether the provider is reached through a network of the office.
    inside        INTEGER NOT NULL CHECK (inside IN (0, 1)),
    -- What stands around the @ in our address, if it is not what it usually is.
    domain        TEXT,
    from_user     TEXT,
    -- What we sign in with. All four are null for a provider that knows us by our address. The
    -- password is sealed with the key in `totp-key`, for this ID and this server.
    user           TEXT,
    password       BLOB,
    password_since INTEGER,
    -- Whether we tell the provider where we are, or only sign our calls.
    register       INTEGER CHECK (register IN (0, 1)),
    -- Where the provider looks for the number that we show, and how it wants numbers to be written.
    shown_in      TEXT    NOT NULL
                  CHECK (shown_in IN ('nowhere', 'from', 'asserted_identity', 'remote_party_id')),
    sends         TEXT    NOT NULL CHECK (sends IN ('national', 'national_without_zero',
                                                    'international', 'international_with_plus')),
    -- The port of this machine for it. It is chosen once.
    our_port      INTEGER NOT NULL UNIQUE,
    -- It needs its line, and the line needs it, so this is looked at when the change ends.
    main_number   TEXT    NOT NULL REFERENCES numbers (number) DEFERRABLE INITIALLY DEFERRED,
    -- How many it takes at once.
    calls         INTEGER NOT NULL,
    minutes_a_day INTEGER NOT NULL,
    -- Who is rung when emergency services call back. Null: calls to them do not go over this line
    -- before all others.
    callback      TEXT    REFERENCES extensions (id) ON UPDATE CASCADE,
    -- Since when calls over it go the way that they go now.
    as_it_is_since INTEGER NOT NULL,
    -- When an account has said that somebody tried it like this with a call to a mobile phone.
    proven_at      INTEGER,
    proven_by      TEXT,
    CHECK ((proven_at IS NULL) = (proven_by IS NULL)),
    CHECK ((user IS NULL) = (password IS NULL)),
    CHECK ((user IS NULL) = (password_since IS NULL)),
    CHECK ((user IS NULL) = (register IS NULL))
) STRICT;

CREATE INDEX lines_by_callback ON lines (callback);

-- When somebody is there.
CREATE TABLE hours (
    id      INTEGER NOT NULL PRIMARY KEY,
    name    TEXT    NOT NULL UNIQUE,
    -- Such as Australia/Sydney. Null: that of the site.
    zone    TEXT,
    -- JSON: a list of openings with day, from and to.
    week    TEXT    NOT NULL,
    -- JSON: a list of days that differ, with date, name and a list of openings.
    special TEXT    NOT NULL
) STRICT;

-- The highest ID that hours have ever had. None is used again.
ALTER TABLE site ADD COLUMN last_hours INTEGER NOT NULL DEFAULT 0;

-- Our numbers in the public network, and where a call to each of them goes.
CREATE TABLE numbers (
    -- Such as +61733334444.
    number       TEXT    NOT NULL PRIMARY KEY,
    line         INTEGER NOT NULL REFERENCES lines (id),
    -- Phones show it in front of the caller.
    name         TEXT,
    goes_to      TEXT    NOT NULL
                 CHECK (goes_to IN ('extension', 'group', 'messages', 'closed', 'not_in_use')),
    -- The desk keeps its numbers when it goes to another person.
    extension_id TEXT    REFERENCES extensions (id) ON UPDATE CASCADE,
    group_id     INTEGER REFERENCES groups (id),
    -- While these are closed, a call goes there instead. Null: always the same way.
    hours               INTEGER REFERENCES hours (id),
    closed_goes_to      TEXT CHECK (closed_goes_to IN ('extension', 'group', 'messages',
                                                       'closed', 'not_in_use')),
    closed_extension_id TEXT    REFERENCES extensions (id) ON UPDATE CASCADE,
    closed_group_id     INTEGER REFERENCES groups (id),
    CHECK ((goes_to IN ('extension', 'messages')) = (extension_id IS NOT NULL)),
    CHECK ((goes_to = 'group') = (group_id IS NOT NULL)),
    CHECK ((hours IS NULL) = (closed_goes_to IS NULL)),
    CHECK ((ifnull(closed_goes_to, '') IN ('extension', 'messages'))
           = (closed_extension_id IS NOT NULL)),
    CHECK ((ifnull(closed_goes_to, '') = 'group') = (closed_group_id IS NOT NULL))
) STRICT;

CREATE INDEX numbers_by_line ON numbers (line);
CREATE INDEX numbers_by_extension ON numbers (extension_id);
CREATE INDEX numbers_by_closed_extension ON numbers (closed_extension_id);

-- The number that people see when this extension calls them. Null: the main number of the line. It
-- goes only after somebody has chosen another one here, which is looked at when the change ends.
ALTER TABLE extensions ADD COLUMN shows TEXT
    REFERENCES numbers (number) DEFERRABLE INITIALLY DEFERRED;
-- For its calls to the outside in 24 hours. Null: as many as everybody has. 0: nobody outside but
-- emergency services.
ALTER TABLE extensions ADD COLUMN minutes_a_day INTEGER;

CREATE INDEX extensions_by_shows ON extensions (shows);

-- What can be called, and for how long. There is a row from the first line on.
CREATE TABLE limits (
    one                     INTEGER NOT NULL PRIMARY KEY CHECK (one = 1),
    -- In 24 hours, all calls to the outside together.
    minutes_a_day           INTEGER NOT NULL,
    -- The same for each extension that has none of its own.
    extension_minutes_a_day INTEGER NOT NULL,
    -- Kinds of numbers in Australia, with spaces between them.
    allowed                 TEXT    NOT NULL
) STRICT;

-- The highest ID that a line has ever had.
ALTER TABLE site ADD COLUMN last_line INTEGER NOT NULL DEFAULT 0;

-- Whether somebody has taken the last route to emergency services away from an office, so that the
-- engine does not take that for an accident. Null: nobody has. Below 0: somebody has asked for it.
-- Above: the revision of the first site without that route.
ALTER TABLE site ADD COLUMN route_removed INTEGER;

-- Whether the engine was sent a site without the password of a line, because nobody could read it.
-- Once all of them can be read again, it needs a new one.
ALTER TABLE site ADD COLUMN sent_without_password INTEGER NOT NULL DEFAULT 0;
