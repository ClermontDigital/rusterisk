-- Migrations run with foreign keys off and are checked afterwards, so a later one can rebuild a
-- table without deleting what refers to it. Until the first release this file can still change.
-- After it, what changes goes into a new file.

-- What the call engine needs to know which site it has.
CREATE TABLE site (
    one      INTEGER NOT NULL PRIMARY KEY CHECK (one = 1),
    -- Made once. The engine refuses the site of another database, because that is an accident.
    database TEXT    NOT NULL,
    -- Goes up when there is something new to send, and always means the same site.
    revision INTEGER NOT NULL,
    -- A hash of the site with this revision. Null if the next site has to have a new one, even if
    -- it is the same.
    content  TEXT,
    -- Since when it is known that this is an older copy of the database. `restored` ends that.
    older_since INTEGER
) STRICT;

INSERT INTO site (one, database, revision) VALUES (1, lower(hex(randomblob(16))), 0);

-- The last site with which the engine has failed at every start, or without which it keeps coming
-- back. It is there until the engine has one that works.
CREATE TABLE set_aside (
    one      INTEGER NOT NULL PRIMARY KEY CHECK (one = 1),
    revision INTEGER NOT NULL,
    -- The site before it, or only what calls to emergency services need.
    in_use   TEXT    NOT NULL CHECK (in_use IN ('previous', 'emergency_only')),
    since    INTEGER NOT NULL,
    -- 0: nobody has mail about it. 1: there is one. 2: it says which removed phones are signed in,
    -- or one more does.
    told     INTEGER NOT NULL DEFAULT 0 CHECK (told IN (0, 1, 2))
) STRICT;

-- What the call engine has written down: calls, uses of lines, and calls to emergency services.
CREATE TABLE journal (
    store   TEXT    NOT NULL CHECK (store IN ('calls', 'emergency', 'lines')),
    -- Counts what was saved in this store, whatever engine it came from.
    place   INTEGER NOT NULL,
    -- The engine that wrote it, and its number there.
    journal TEXT    NOT NULL,
    seq     INTEGER NOT NULL,
    -- By the clock of the engine, in milliseconds.
    at      INTEGER NOT NULL,
    -- As the engine says it. This server may not be able to read what a newer one says.
    entry   TEXT    NOT NULL,
    PRIMARY KEY (store, place),
    UNIQUE (journal, store, seq)
) STRICT;

-- Up to which number everything was saved. An engine that cannot write to its disk has a journal of
-- its own for that run, and comes back with the old one later.
CREATE TABLE journal_seen (
    journal TEXT    NOT NULL,
    store   TEXT    NOT NULL,
    seen    INTEGER NOT NULL,
    -- Higher for one that was used later.
    used    INTEGER NOT NULL,
    PRIMARY KEY (journal, store)
) STRICT;

-- The messages of whoever has no extension any more. A row stays for good, because the files can
-- come back with a volume from a backup.
CREATE TABLE old_mailboxes (
    extension_id TEXT NOT NULL PRIMARY KEY,
    -- 'erase' until the engine says that the files are gone. 'unknown': files that were found and
    -- that belong to nobody here, because this data is older than they are or they came from
    -- somewhere else. They become 'erase' once messages are kept no longer than that.
    state        TEXT NOT NULL CHECK (state IN ('erase', 'gone', 'unknown')),
    -- What the steady clock said when unknown ones were first found.
    seen         INTEGER,
    CHECK ((state = 'unknown') = (seen IS NOT NULL))
) STRICT;

CREATE TABLE extensions (
    -- 32 random hex digits. The engine knows the extension by it, and it is the name of the folder
    -- with its messages. A person who gets the number of somebody else gets a new one, and none is
    -- ever used again, so nobody finds what belonged to the person before.
    id                  TEXT    NOT NULL PRIMARY KEY,
    number              TEXT    NOT NULL UNIQUE,
    name                TEXT    NOT NULL,
    created_at          INTEGER NOT NULL,
    -- Whether it takes messages.
    voicemail           INTEGER NOT NULL DEFAULT 1,
    mail_to             TEXT,
    -- Whether its owner has opened the link in the test mail. Nothing else is mailed before that.
    mail_confirmed      INTEGER NOT NULL DEFAULT 0,
    -- SHA-256 of the key in that link.
    mail_key_hash       TEXT    UNIQUE,
    mail_key_expires_at INTEGER,
    -- Whether a mail has the recording, and whether it has a link to it.
    mail_recording      INTEGER NOT NULL DEFAULT 0,
    mail_link           INTEGER NOT NULL DEFAULT 1
) STRICT;

CREATE TABLE devices (
    username         TEXT    NOT NULL PRIMARY KEY,
    -- The desk phones stay when the number goes to another person.
    extension_id     TEXT    NOT NULL
                     REFERENCES extensions (id) ON UPDATE CASCADE ON DELETE CASCADE,
    kind             TEXT    NOT NULL CHECK (kind IN ('desk', 'mobile')),
    name             TEXT,
    platform         TEXT    CHECK (platform IN ('ios', 'android')),
    digest           TEXT    NOT NULL,
    -- SHA-256 of what an app shows when it opens its connection to the engine. It is always
    -- replaced together with the password.
    connection_key   TEXT    UNIQUE,
    -- SHA-256 of the token. Desk phones have none.
    token_hash       TEXT    UNIQUE,
    push_provider    TEXT    CHECK (push_provider IN ('apns', 'fcm')),
    push_token       TEXT,
    push_environment TEXT    CHECK (push_environment IN ('sandbox', 'production')),
    -- When the phone sent its push token, in milliseconds. Apple says since when a token is dead,
    -- and a token that was sent after that must be kept.
    push_set_at      INTEGER NOT NULL DEFAULT 0,
    created_at       INTEGER NOT NULL,
    CHECK ((kind = 'mobile') = (token_hash IS NOT NULL)),
    CHECK ((kind = 'mobile') = (connection_key IS NOT NULL)),
    CHECK ((push_token IS NULL) = (push_provider IS NULL)),
    CHECK ((push_token IS NULL) = (push_environment IS NULL))
) STRICT;

CREATE INDEX devices_by_extension ON devices (extension_id);

-- A code is deleted when it is used.
CREATE TABLE pairing_codes (
    code_hash    TEXT    NOT NULL PRIMARY KEY,
    extension_id TEXT    NOT NULL REFERENCES extensions (id) ON DELETE CASCADE,
    expires_at   INTEGER NOT NULL,
    -- The session in which it was made. It works as long as that one does. Null for a code that was
    -- made with the admin token, which works as long as that token.
    session      TEXT
) STRICT;

CREATE INDEX pairing_codes_by_extension ON pairing_codes (extension_id);

-- The engine keeps the messages as files. This is what else is known about them.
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

-- Mails that are not about a message: to whoever got the mail of an extension until now, and to
-- whoever looks after the site.
CREATE TABLE mail_notices (
    id          INTEGER NOT NULL PRIMARY KEY,
    address     TEXT    NOT NULL,
    subject     TEXT    NOT NULL,
    text        TEXT    NOT NULL,
    created_at  INTEGER NOT NULL,
    tries       INTEGER NOT NULL DEFAULT 0,
    timeouts    INTEGER NOT NULL DEFAULT 0,
    next_try_at INTEGER NOT NULL DEFAULT 0
) STRICT;

-- When a mail was put in line because of what the call engine says. There are only a few a day,
-- whatever it says.
CREATE TABLE engine_mails (
    at INTEGER NOT NULL
) STRICT;

-- What was mailed to whoever looks after the site, past the line above, so that a new start of the
-- server does not repeat it.
CREATE TABLE warned (
    word  TEXT    NOT NULL PRIMARY KEY,
    -- Tells one from the next with the same word, such as the time when an update began.
    about INTEGER NOT NULL,
    at    INTEGER NOT NULL
) STRICT;

CREATE TABLE accounts (
    -- Random and never used again. The authenticator secret is tied to it.
    id              TEXT    NOT NULL PRIMARY KEY,
    name            TEXT    NOT NULL UNIQUE,
    -- Argon2id. Null after a reset, until someone has set the account up again.
    password_hash   TEXT,
    -- Encrypted with /data/totp-key.
    totp_secret     BLOB,
    -- The half minute of the last code that was used. That one and older ones no longer work.
    totp_step       INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    last_sign_in_at INTEGER,
    -- When a mail said last that somebody else may know the password.
    warned_at       INTEGER,
    CHECK ((password_hash IS NULL) = (totp_secret IS NULL))
) STRICT;

-- A code is deleted when it is used.
CREATE TABLE recovery_codes (
    account_id TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    code_hash  TEXT NOT NULL,
    PRIMARY KEY (account_id, code_hash)
) STRICT;

CREATE TABLE sessions (
    -- SHA-256 of what is in the cookie.
    id_hash             TEXT    NOT NULL PRIMARY KEY,
    account_id          TEXT    NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    created_at          INTEGER NOT NULL,
    last_used_at        INTEGER NOT NULL,
    wrong_confirmations INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE INDEX sessions_by_account ON sessions (account_id);

-- Browsers that someone has signed in with before. This gives them a delay of their own after
-- wrong attempts, and never any access.
CREATE TABLE known_browsers (
    browser_hash TEXT    NOT NULL,
    account_id   TEXT    NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    last_used_at INTEGER NOT NULL,
    PRIMARY KEY (browser_hash, account_id)
) STRICT;

CREATE INDEX known_browsers_by_account ON known_browsers (account_id);

-- A code is deleted when it is used, and with the account that made it.
CREATE TABLE setup_codes (
    code_hash   TEXT    NOT NULL PRIMARY KEY,
    -- Null for the first code, and for one made on the machine itself.
    made_by     TEXT    REFERENCES accounts (id) ON DELETE CASCADE,
    -- The one account that this code sets up again. Null for a new account.
    for_account TEXT    REFERENCES accounts (id) ON DELETE CASCADE,
    -- Null for the first code, which does not expire.
    expires_at  INTEGER
) STRICT;

CREATE INDEX setup_codes_by_maker ON setup_codes (made_by);
CREATE INDEX setup_codes_by_account ON setup_codes (for_account);

-- Who changed what, and what was refused. Nothing here refers to another table, because the record
-- outlives what it describes.
CREATE TABLE audit (
    id        INTEGER NOT NULL PRIMARY KEY,
    at        INTEGER NOT NULL,
    -- The oldest entries are deleted when there are many. Each kind is counted on its own, so
    -- that a flood of one does not push out the others.
    kind      TEXT    NOT NULL CHECK (kind IN (
        'change', 'refusal', 'serious-refusal', 'emergency', 'sign-in', 'voicemail', 'line')),
    action    TEXT    NOT NULL,
    -- A kind and a name. Otherwise an account could be called like a device.
    who_kind  TEXT    NOT NULL CHECK (who_kind IN (
        'account', 'admin-token', 'device', 'pairing-code', 'mail-link', 'connection', 'command',
        'system', 'unknown')),
    who_name  TEXT,
    -- Null when it did not come over the network.
    address   TEXT,
    -- What it was about.
    extension TEXT,
    device    TEXT,
    account   TEXT,
    -- Its name as it was then. Names change without a confirmation, so the ID says which one it is.
    office    TEXT,
    office_id INTEGER,
    -- The same for a group.
    group_name TEXT,
    group_id   INTEGER,
    -- The same for hours.
    hours      TEXT,
    hours_id   INTEGER,
    -- The same for a line to the outside.
    line       TEXT,
    line_id    INTEGER,
    -- What a confirmed change has changed, as JSON: a list of what, from and to.
    changes   TEXT,
    -- Numbers of ours in the public network, as they were written then: five at most, and how many
    -- more there were.
    numbers   TEXT,
    -- The emergency number that was called.
    number    TEXT,
    -- When that was, because an entry can be written later. Null if nobody knows.
    called_at INTEGER,
    -- How many calls before it have no entry, and how many of those had reached a line. Then how
    -- many were answered and have no entry that says so, which can be more than those. Null if this
    -- is not about such a call.
    more           INTEGER,
    more_tried     INTEGER,
    more_connected INTEGER
) STRICT;

CREATE INDEX audit_by_kind ON audit (kind, id);
-- What other systems do is counted apart from what everybody else does.
CREATE INDEX audit_by_asker ON audit (kind, (who_kind = 'connection'), id);
CREATE INDEX audit_by_device ON audit (device, id);
