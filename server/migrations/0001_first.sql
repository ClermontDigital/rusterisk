-- Migrations run with foreign keys off and are checked afterwards, so a later one can rebuild a
-- table without deleting what refers to it.

CREATE TABLE extensions (
    -- Random and never used again. A number can be given to someone else, and voicemail kept under
    -- this ID stays with the person it was left for.
    id         TEXT    NOT NULL PRIMARY KEY,
    number     TEXT    NOT NULL UNIQUE,
    name       TEXT    NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE devices (
    username         TEXT    NOT NULL PRIMARY KEY,
    extension_id     TEXT    NOT NULL REFERENCES extensions (id) ON DELETE CASCADE,
    kind             TEXT    NOT NULL CHECK (kind IN ('desk', 'mobile')),
    name             TEXT,
    platform         TEXT    CHECK (platform IN ('ios', 'android')),
    digest           TEXT    NOT NULL,
    -- SHA-256 of the token. Desk phones have none.
    token_hash       TEXT    UNIQUE,
    push_provider    TEXT    CHECK (push_provider IN ('apns', 'fcm')),
    push_token       TEXT,
    push_environment TEXT    CHECK (push_environment IN ('sandbox', 'production')),
    created_at       INTEGER NOT NULL,
    CHECK ((kind = 'mobile') = (token_hash IS NOT NULL)),
    CHECK ((push_token IS NULL) = (push_provider IS NULL)),
    CHECK ((push_token IS NULL) = (push_environment IS NULL))
) STRICT;

CREATE INDEX devices_by_extension ON devices (extension_id);

-- A code is deleted when it is used.
CREATE TABLE pairing_codes (
    code_hash    TEXT    NOT NULL PRIMARY KEY,
    extension_id TEXT    NOT NULL REFERENCES extensions (id) ON DELETE CASCADE,
    expires_at   INTEGER NOT NULL
) STRICT;

CREATE INDEX pairing_codes_by_extension ON pairing_codes (extension_id);

-- Who changed what, and what was refused. The oldest entries are deleted when there are many.
-- Nothing here refers to another table, because the record outlives what it describes.
CREATE TABLE audit (
    id        INTEGER NOT NULL PRIMARY KEY,
    at        INTEGER NOT NULL,
    refused   INTEGER NOT NULL CHECK (refused IN (0, 1)),
    action    TEXT    NOT NULL,
    -- 'admin', the username of a device, 'pairing-code' or 'unknown'.
    who       TEXT    NOT NULL,
    address   TEXT    NOT NULL,
    extension TEXT,
    device    TEXT
) STRICT;

CREATE INDEX audit_by_refused ON audit (refused, id);
