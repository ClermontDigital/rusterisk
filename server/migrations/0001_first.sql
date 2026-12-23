CREATE TABLE extensions (
    number     TEXT    NOT NULL PRIMARY KEY,
    name       TEXT    NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE devices (
    username         TEXT    NOT NULL PRIMARY KEY,
    extension        TEXT    NOT NULL REFERENCES extensions (number) ON DELETE CASCADE,
    kind             TEXT    NOT NULL CHECK (kind IN ('desk', 'mobile')),
    name             TEXT,
    platform         TEXT    CHECK (platform IN ('ios', 'android')),
    -- The digest covers the realm, so the two are kept together.
    realm            TEXT    NOT NULL,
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

CREATE INDEX devices_by_extension ON devices (extension);

-- A code is deleted when it is used.
CREATE TABLE pairing_codes (
    code_hash  TEXT    NOT NULL PRIMARY KEY,
    extension  TEXT    NOT NULL REFERENCES extensions (number) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL
) STRICT;

CREATE INDEX pairing_codes_by_extension ON pairing_codes (extension);
