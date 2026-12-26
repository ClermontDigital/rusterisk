-- Calls in the browser.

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
