-- Calls in the browser. Until the first release this file can still change.

-- The page with which the person of an extension calls. There is one for each extension at most. It
-- has no password: each of its connections to the engine is opened with a ticket, which the server
-- of the page asks this server for.
CREATE TABLE browsers (
    extension_id TEXT    NOT NULL PRIMARY KEY
                 REFERENCES extensions (id) ON UPDATE CASCADE ON DELETE CASCADE,
    -- The engine knows the page by it, and no phone has the same one. A page that was taken away
    -- and is let in again gets a new one, so that nothing of before fits any more.
    username     TEXT    NOT NULL UNIQUE,
    created_at   INTEGER NOT NULL
) STRICT;

-- Where such pages are from, as a browser writes it in `Origin`, such as `https://office.example`.
CREATE TABLE origins (
    origin     TEXT    NOT NULL PRIMARY KEY,
    created_at INTEGER NOT NULL
) STRICT;

-- Another system with users of its own, whose server talks to this API with a secret.
CREATE TABLE connections (
    -- None is ever used again, so the record never means another one.
    id               INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    name             TEXT    NOT NULL UNIQUE,
    -- What it may do, with spaces between them: calls, people, messages.
    rights           TEXT    NOT NULL,
    -- The extension numbers that it can give to its people, both included. Null: none.
    first_number     TEXT,
    last_number      TEXT,
    -- SHA-256 of its secret. Null: it has none, and needs a new one before it works again.
    secret_hash      TEXT    UNIQUE,
    -- The one before, which works until this time.
    old_secret_hash  TEXT    UNIQUE,
    old_secret_until INTEGER,
    -- Where its requests come from, with spaces between them. Empty: from anywhere.
    networks         TEXT    NOT NULL DEFAULT '',
    created_at       INTEGER NOT NULL,
    last_used_at     INTEGER,
    CHECK ((first_number IS NULL) = (last_number IS NULL)),
    CHECK ((old_secret_hash IS NULL) = (old_secret_until IS NULL))
) STRICT;

-- The connection whose extension this is. Null: it belongs to the administrators alone.
ALTER TABLE extensions ADD COLUMN connection INTEGER
    REFERENCES connections (id) ON DELETE SET NULL;

CREATE INDEX extensions_by_connection ON extensions (connection);
