-- The database of a site from before there were accounts, with only the first migration. The server
-- of that time made it: two extensions with a desk phone and a mobile phone each, one extension
-- and one phone that were removed again, a pairing code that nobody has used yet, and two refusals.
--
-- Changed by hand: the tokens of the two phones, so that a test can know them, the addresses, and
-- when the pairing code expires. Nothing here belongs to anyone.
PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE _sqlx_migrations (
    version BIGINT PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    success BOOLEAN NOT NULL,
    checksum BLOB NOT NULL,
    execution_time BIGINT NOT NULL
);
INSERT INTO _sqlx_migrations VALUES(1,'first','2026-12-23 15:40:03',1,x'08f641567d75b74cc5d57643d686e770d9c65b89a1f815b2cbd3b971245a60aab902c0097f6529de9767f2116e255601',47507250);
CREATE TABLE extensions (
    -- Random and never used again. A number can be given to someone else, and voicemail kept under
    -- this ID stays with the person it was left for.
    id         TEXT    NOT NULL PRIMARY KEY,
    number     TEXT    NOT NULL UNIQUE,
    name       TEXT    NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
INSERT INTO extensions VALUES('eaeb4db6d12b84057','101','Zoë O''Brien',1798040404);
INSERT INTO extensions VALUES('ed28ff3c15ee4982e','102','Reception',1798040404);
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
INSERT INTO devices VALUES('d01ac492547eb77d3','eaeb4db6d12b84057','desk',NULL,NULL,'f4431186f15f41541a38e0bc488cb5e9',NULL,NULL,NULL,NULL,1798040404);
INSERT INTO devices VALUES('d90163497c9df848b','ed28ff3c15ee4982e','desk',NULL,NULL,'503008e9d9ad062c3374d95316faaa92',NULL,NULL,NULL,NULL,1798040404);
INSERT INTO devices VALUES('d0aa2e4aa33a2fbe3','eaeb4db6d12b84057','mobile','Zoë’s iPhone','ios','5185f6ea17067ae3592f1605d476da5c','53b463ece4259faef08896217f66ec93afeb0deef5324ced29312b59e3c4a7d2','apns','abababababababababababababababababababababababababababababababab','production',1798040405);
INSERT INTO devices VALUES('d72e62308a3832410','ed28ff3c15ee4982e','mobile','Pixel','android','e37922a95a1dc608c59c8177e47f39be','a6ca2b5cca339c8e96334f2f4c5820c5f2f425161d8e35e2f97e7f3016732978','fcm','example-token-of-a-phone','production',1798040405);
CREATE TABLE pairing_codes (
    code_hash    TEXT    NOT NULL PRIMARY KEY,
    extension_id TEXT    NOT NULL REFERENCES extensions (id) ON DELETE CASCADE,
    expires_at   INTEGER NOT NULL
) STRICT;
INSERT INTO pairing_codes VALUES('e0b9fce5874a3c9020d7bdf8a30ccfbd692212cf0b005ce8de112e39d48d30e2','ed28ff3c15ee4982e',4102444800);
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
INSERT INTO audit VALUES(1,1798040404,0,'create_extension','admin','192.0.2.1','101','d01ac492547eb77d3');
INSERT INTO audit VALUES(2,1798040404,0,'create_extension','admin','192.0.2.1','102','d90163497c9df848b');
INSERT INTO audit VALUES(3,1798040405,0,'create_extension','admin','192.0.2.1','103','d9a89df4482f94013');
INSERT INTO audit VALUES(4,1798040405,0,'rename_extension','admin','192.0.2.1','102',NULL);
INSERT INTO audit VALUES(5,1798040405,0,'offer_pairing','admin','192.0.2.1','101',NULL);
INSERT INTO audit VALUES(6,1798040405,0,'pair','pairing-code','192.0.2.1','101','d0aa2e4aa33a2fbe3');
INSERT INTO audit VALUES(7,1798040405,0,'offer_pairing','admin','192.0.2.1','102',NULL);
INSERT INTO audit VALUES(8,1798040405,0,'pair','pairing-code','192.0.2.1','102','d72e62308a3832410');
INSERT INTO audit VALUES(9,1798040405,0,'offer_pairing','admin','192.0.2.1','102',NULL);
INSERT INTO audit VALUES(10,1798040405,0,'pair','pairing-code','192.0.2.1','102','dc27437e37b1a0ac2');
INSERT INTO audit VALUES(11,1798040405,0,'delete_device','admin','192.0.2.1','102','dc27437e37b1a0ac2');
INSERT INTO audit VALUES(12,1798040406,0,'delete_extension','admin','192.0.2.1','103',NULL);
INSERT INTO audit VALUES(13,1798040406,1,'pair','unknown','192.0.2.1',NULL,NULL);
INSERT INTO audit VALUES(14,1798040406,1,'admin_sign_in','unknown','192.0.2.1',NULL,NULL);
INSERT INTO audit VALUES(15,1798040406,0,'offer_pairing','admin','192.0.2.1','102',NULL);
CREATE INDEX devices_by_extension ON devices (extension_id);
CREATE INDEX pairing_codes_by_extension ON pairing_codes (extension_id);
CREATE INDEX audit_by_refused ON audit (refused, id);
COMMIT;
