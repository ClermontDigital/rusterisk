-- Voicemail. Asterisk keeps the messages as files. This is what else is known about them.

-- The folder of the extension at Asterisk. It changes when the number goes to another person. Null
-- only while this runs.
ALTER TABLE extensions ADD COLUMN mailbox TEXT;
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

UPDATE extensions SET mailbox = id;
CREATE UNIQUE INDEX extensions_by_mailbox ON extensions (mailbox);
CREATE UNIQUE INDEX extensions_by_mail_key ON extensions (mail_key_hash);

CREATE TABLE voicemail (
    -- Random. Asterisk's own name for the message says when it was left, and is not unique.
    id                TEXT    NOT NULL PRIMARY KEY,
    extension_id      TEXT    NOT NULL REFERENCES extensions (id) ON DELETE CASCADE,
    msg_id            TEXT    NOT NULL,
    left_at           INTEGER NOT NULL,
    seconds           INTEGER NOT NULL,
    -- Null for a hidden number.
    from_number       TEXT,
    -- The username, if one of our own phones called. It may have been removed since.
    from_device       TEXT,
    -- As it is at Asterisk.
    heard             INTEGER NOT NULL,
    -- What Asterisk still has to be told.
    wanted            TEXT    CHECK (wanted IN ('heard', 'delete')),
    mail              TEXT    NOT NULL CHECK (mail IN ('none', 'waiting', 'sent', 'failed')),
    -- Whether the mail that was sent had the recording.
    mailed_recording  INTEGER NOT NULL DEFAULT 0,
    tries             INTEGER NOT NULL DEFAULT 0,
    next_try_at       INTEGER,
    -- SHA-256 of the key in the link.
    link_hash         TEXT    UNIQUE,
    link_expires_at   INTEGER,
    UNIQUE (extension_id, msg_id)
) STRICT;

-- Mailboxes that nobody has any more. Asterisk's side deletes their files, again and again until
-- this time, because someone may still be listening.
CREATE TABLE voicemail_erase (
    mailbox TEXT    NOT NULL PRIMARY KEY,
    until   INTEGER NOT NULL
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
