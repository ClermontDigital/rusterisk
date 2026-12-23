-- Voicemail. The engine keeps the messages as files. This is what else is known about them.

-- Every mailbox there has ever been. No number is used again, because the files of the one before
-- could still be there. They are random, so that this also holds after a database was lost.
CREATE TABLE mailboxes (
    id    INTEGER NOT NULL PRIMARY KEY CHECK (id BETWEEN 1 AND 4294967295),
    -- 'erase' when nobody has it any more, until the engine says that its files are gone.
    state TEXT    NOT NULL DEFAULT 'used' CHECK (state IN ('used', 'erase', 'gone'))
) STRICT;

-- It changes when the number goes to another person. Null only while this runs.
ALTER TABLE extensions ADD COLUMN mailbox INTEGER;
-- Off for everyone who was here before voicemail. New extensions are created with 1.
ALTER TABLE extensions ADD COLUMN voicemail INTEGER NOT NULL DEFAULT 0;
-- Whether the desk phones may listen. Not when several people share the desk.
ALTER TABLE extensions ADD COLUMN desk_listening INTEGER NOT NULL DEFAULT 1;
ALTER TABLE extensions ADD COLUMN mail_to TEXT;
-- Whether its owner has opened the link in the test mail. Nothing else is mailed before that.
ALTER TABLE extensions ADD COLUMN mail_confirmed INTEGER NOT NULL DEFAULT 0;
-- SHA-256 of the key in that link.
ALTER TABLE extensions ADD COLUMN mail_key_hash TEXT;
ALTER TABLE extensions ADD COLUMN mail_key_expires_at INTEGER;
-- Whether a mail has the recording, and whether it has a link to it.
ALTER TABLE extensions ADD COLUMN mail_recording INTEGER NOT NULL DEFAULT 0;
ALTER TABLE extensions ADD COLUMN mail_link INTEGER NOT NULL DEFAULT 1;

UPDATE extensions SET mailbox = random() & 4294967295;
INSERT INTO mailboxes (id) SELECT mailbox FROM extensions;
CREATE UNIQUE INDEX extensions_by_mailbox ON extensions (mailbox);
CREATE UNIQUE INDEX extensions_by_mail_key ON extensions (mail_key_hash);

CREATE TABLE voicemail (
    -- 32 random digits from the engine, which are also the name of the files.
    id                TEXT    NOT NULL PRIMARY KEY,
    extension_id      TEXT    NOT NULL REFERENCES extensions (id) ON DELETE CASCADE,
    left_at           INTEGER NOT NULL,
    -- What the steady clock said when the message was found. See the table below.
    found_at          INTEGER NOT NULL,
    seconds           INTEGER NOT NULL,
    -- Null for a hidden number.
    from_number       TEXT,
    -- What the phone was called at that time, if it was one of our own.
    from_name         TEXT,
    -- As the file says it.
    heard             INTEGER NOT NULL,
    -- What the engine still has to do.
    wanted            TEXT    CHECK (wanted IN ('heard', 'delete')),
    -- One that was tried too often stays 'waiting', and is not tried any more.
    mail              TEXT    NOT NULL CHECK (mail IN ('none', 'waiting', 'sent')),
    -- Whether the mail that was sent had the recording.
    mailed_recording  INTEGER NOT NULL DEFAULT 0,
    tries             INTEGER NOT NULL DEFAULT 0,
    -- How many of those got no answer. The mail may have arrived each time. One that is going out
    -- now counts too, in case this service stops before the answer is there.
    timeouts          INTEGER NOT NULL DEFAULT 0,
    next_try_at       INTEGER,
    -- SHA-256 of the key in the link.
    link_hash         TEXT    UNIQUE,
    link_expires_at   INTEGER
) STRICT;

CREATE INDEX voicemail_by_extension ON voicemail (extension_id);

-- Counts the seconds that have really gone by, as far as that is known. A clock on the wall can be
-- set to another year, and messages must not be deleted for that.
CREATE TABLE steady_clock (
    one     INTEGER NOT NULL PRIMARY KEY CHECK (one = 1),
    seconds INTEGER NOT NULL,
    -- What the clock on the wall said at that moment.
    wall    INTEGER NOT NULL
) STRICT;

-- Whoever got the mail of an extension until now and has to be told that this has ended.
CREATE TABLE mail_notices (
    id          INTEGER NOT NULL PRIMARY KEY,
    number      TEXT    NOT NULL,
    name        TEXT    NOT NULL,
    address     TEXT    NOT NULL,
    created_at  INTEGER NOT NULL,
    tries       INTEGER NOT NULL DEFAULT 0,
    timeouts    INTEGER NOT NULL DEFAULT 0,
    next_try_at INTEGER NOT NULL DEFAULT 0
) STRICT;

-- The audit record again. It gets the kind 'mail-link' for whoever has a link from a mail, and
-- counts what happens to messages apart, so that it does not push out the changes.
CREATE TABLE new_audit (
    id        INTEGER NOT NULL PRIMARY KEY,
    at        INTEGER NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN (
        'change', 'refusal', 'emergency', 'sign-in', 'voicemail')),
    action    TEXT    NOT NULL,
    who_kind  TEXT    NOT NULL CHECK (who_kind IN (
        'account', 'admin-token', 'device', 'pairing-code', 'mail-link', 'command', 'system',
        'unknown')),
    who_name  TEXT,
    -- Null when it did not come over the network.
    address   TEXT,
    -- What it was about.
    extension TEXT,
    device    TEXT,
    account   TEXT,
    -- The emergency number that was called.
    number    TEXT
) STRICT;

INSERT INTO new_audit
    (id, at, kind, action, who_kind, who_name, address, extension, device, account, number)
SELECT id, at, kind, action, who_kind, who_name, address, extension, device, account, number
FROM audit;

DROP TABLE audit;
ALTER TABLE new_audit RENAME TO audit;
CREATE INDEX audit_by_kind ON audit (kind, id);
