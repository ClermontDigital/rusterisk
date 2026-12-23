-- Accounts for people, and an audit record that can name them.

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

-- The audit record again, now with who did something as a kind and a name. Otherwise an account
-- could be called "admin", or like a device.
CREATE TABLE new_audit (
    id        INTEGER NOT NULL PRIMARY KEY,
    at        INTEGER NOT NULL,
    -- The oldest entries are deleted when there are many. Each kind is counted on its own, so
    -- that a flood of one does not push out the others.
    kind      TEXT    NOT NULL CHECK (kind IN (
        'change', 'refusal', 'emergency', 'sign-in')),
    action    TEXT    NOT NULL,
    who_kind  TEXT    NOT NULL CHECK (who_kind IN (
        'account', 'admin-token', 'device', 'pairing-code', 'command', 'system', 'unknown')),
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

INSERT INTO new_audit (id, at, kind, action, who_kind, who_name, address, extension, device)
SELECT id, at,
       CASE refused WHEN 1 THEN 'refusal' ELSE 'change' END,
       action,
       CASE who
           WHEN 'admin' THEN 'admin-token'
           WHEN 'pairing-code' THEN 'pairing-code'
           WHEN 'unknown' THEN 'unknown'
           ELSE 'device'
       END,
       CASE WHEN who IN ('admin', 'pairing-code', 'unknown') THEN NULL ELSE who END,
       address, extension, device
FROM audit;

DROP TABLE audit;
ALTER TABLE new_audit RENAME TO audit;
CREATE INDEX audit_by_kind ON audit (kind, id);
