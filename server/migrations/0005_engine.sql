-- What the call engine needs to know which site it has.

CREATE TABLE site (
    one      INTEGER NOT NULL PRIMARY KEY CHECK (one = 1),
    -- Made once. The engine refuses the site of another database, because that is an accident.
    database TEXT    NOT NULL,
    -- Goes up each time the site is sent.
    revision INTEGER NOT NULL
) STRICT;

INSERT INTO site (one, database, revision) VALUES (1, lower(hex(randomblob(16))), 0);

-- SHA-256 of what an app shows when it opens its connection. An app that was paired before there
-- were keys has none, and has to be paired again.
ALTER TABLE devices ADD COLUMN connection_key TEXT;
CREATE UNIQUE INDEX devices_by_connection_key ON devices (connection_key);
