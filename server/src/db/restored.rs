//! What `rusterisk-server restored` takes out of an older copy of the data.

use std::time::SystemTime;

use sqlx::Row;

use super::{
    Action, Db, DbError,
    mail::insert_notice,
    sent::ROUTE_REMOVED,
    unix_seconds,
    voicemail::{address_from, name_from},
};
use crate::{
    mail::Letter,
    types::{AccountName, DeviceId, DisplayName, ExtensionNumber, MailAddress, SecretHash},
};

/// Everything that lets somebody in, apart from what is asked about. Whoever adds a table decides
/// in the test below whether it belongs here.
const LETS_IN: [&str; 15] = [
    "DELETE FROM devices WHERE kind <> 'desk'",
    // The other system lets each of its people in again, once it has compared them with ours.
    "DELETE FROM browsers",
    // Whoever has the copy may have read them. Each connection needs a new one.
    "UPDATE connections SET secret_hash = NULL, old_secret_hash = NULL, old_secret_until = NULL",
    "DELETE FROM pairing_codes",
    "DELETE FROM recovery_codes",
    "DELETE FROM sessions",
    "DELETE FROM known_browsers",
    "DELETE FROM setup_codes",
    // They can be for people who have left.
    "DELETE FROM mail_notices",
    "UPDATE extensions SET mail_key_hash = NULL, mail_key_expires_at = NULL",
    "UPDATE voicemail SET link_hash = NULL, link_expires_at = NULL",
    "UPDATE accounts SET password_hash = NULL, totp_secret = NULL, totp_step = 0",
    // What the engine has said is settled with this, and it gets everything anew.
    "UPDATE site SET older_since = NULL, content = NULL",
    // They can have been changed since then, and nobody has tried them as they are in the copy.
    "UPDATE lines SET proven_at = NULL, proven_by = NULL, as_it_is_since = unixepoch()",
    // The copy can have fewer routes to emergency services than the engine, which may be away now.
    ROUTE_REMOVED,
];

/// Who gets the mail about the voicemail of an extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub address: MailAddress,
}

/// What is gone since this copy was made, and what is new.
pub struct Restored<'a> {
    pub phones: &'a [DeviceId],
    /// The extensions whose mail goes to an address that is gone.
    pub mail: &'a [ExtensionNumber],
    /// Who can set an account up again, with this code until then. `None` if there is none.
    pub account: Option<(&'a AccountName, &'a SecretHash, SystemTime)>,
    /// For whoever looks after the site.
    pub letter: Option<(&'a MailAddress, &'a Letter)>,
}

impl Db {
    pub async fn recipients(&self) -> Result<Vec<Recipient>, DbError> {
        let sql = "SELECT number, name, mail_to FROM extensions WHERE mail_to IS NOT NULL \
                   ORDER BY number";
        let rows = sqlx::query(sql).fetch_all(&self.pool).await?;
        let recipients = rows.iter().filter_map(|row| {
            let number = ExtensionNumber::parse(row.try_get("number").ok()?).ok()?;
            Some(Recipient {
                name: name_from(row, "name").unwrap_or_else(|_| DisplayName::from(&number)),
                number,
                address: address_from(row).ok()??,
            })
        });
        Ok(recipients.collect())
    }

    /// Takes everything out that lets somebody in, all of it or nothing.
    pub async fn restore(&self, restored: &Restored<'_>) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        for sql in LETS_IN {
            sqlx::query(sql).execute(&mut *tx).await?;
        }
        for phone in restored.phones {
            sqlx::query("DELETE FROM devices WHERE username = ?")
                .bind(phone.as_str())
                .execute(&mut *tx)
                .await?;
        }
        for number in restored.mail {
            for sql in [
                "UPDATE voicemail SET mail = 'none', next_try_at = NULL WHERE mail = 'waiting' \
                 AND extension_id = (SELECT id FROM extensions WHERE number = ?)",
                "UPDATE extensions SET mail_to = NULL, mail_confirmed = 0 WHERE number = ?",
            ] {
                let gone = sqlx::query(sql).bind(number.as_str());
                gone.execute(&mut *tx).await?;
            }
        }
        if let Some((name, code, expires_at)) = restored.account {
            sqlx::query(
                "INSERT INTO setup_codes (code_hash, for_account, expires_at) \
                 SELECT ?, id, ? FROM accounts WHERE name = ?",
            )
            .bind(code.to_hex())
            .bind(unix_seconds(expires_at))
            .bind(name.as_str())
            .execute(&mut *tx)
            .await?;
        }
        if let Some((to, letter)) = restored.letter {
            insert_notice(&mut tx, to, letter).await?;
        }
        let account = restored.account.map(|(name, ..)| name);
        self.record_account(&mut tx, None, Action::Restored, account)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::open;

    /// What is left of a table.
    enum Left {
        Nothing,
        /// These columns are null in every row. The others let nobody in.
        Without(&'static [&'static str], &'static [&'static str]),
    }
    use Left::{Nothing, Without};

    /// Every table and every column, with the decision whether it lets somebody in.
    const TABLES: [(&str, Left); 29] = [
        (
            "accounts",
            Without(
                &["password_hash", "totp_secret"],
                &[
                    "id",
                    "name",
                    "totp_step",
                    "created_at",
                    "last_sign_in_at",
                    "warned_at",
                ],
            ),
        ),
        (
            "audit",
            Without(
                &[],
                &[
                    "id",
                    "at",
                    "kind",
                    "action",
                    "who_kind",
                    "who_name",
                    "address",
                    "extension",
                    "device",
                    "account",
                    "office",
                    "office_id",
                    "group_name",
                    "group_id",
                    "line",
                    "line_id",
                    "hours",
                    "hours_id",
                    "changes",
                    "numbers",
                    "number",
                    "called_at",
                    "more",
                    "more_tried",
                    "more_connected",
                ],
            ),
        ),
        ("browsers", Nothing),
        (
            // They stay, and wait for a new secret.
            "connections",
            Without(
                &["secret_hash", "old_secret_hash", "old_secret_until"],
                &[
                    "id",
                    "name",
                    "rights",
                    "first_number",
                    "last_number",
                    "networks",
                    "created_at",
                    "last_used_at",
                ],
            ),
        ),
        (
            // The desk phones. Somebody has been asked about each of them.
            "devices",
            Without(
                &[
                    "platform",
                    "connection_key",
                    "token_hash",
                    "push_provider",
                    "push_token",
                    "push_environment",
                ],
                &[
                    "username",
                    "extension_id",
                    "kind",
                    "name",
                    "digest",
                    "push_set_at",
                    "created_at",
                    "office",
                ],
            ),
        ),
        ("engine_mails", Without(&[], &["at"])),
        (
            // Somebody has been asked about each address.
            "extensions",
            Without(
                &["mail_key_hash", "mail_key_expires_at"],
                &[
                    "id",
                    "number",
                    "name",
                    "created_at",
                    "voicemail",
                    "mail_to",
                    "mail_confirmed",
                    "mail_recording",
                    "mail_link",
                    "seconds",
                    "then_extension",
                    "then_group",
                    "shows",
                    "minutes_a_day",
                    "connection",
                ],
            ),
        ),
        (
            "group_members",
            Without(&[], &["group_id", "extension_id", "place"]),
        ),
        (
            "groups",
            Without(
                &[],
                &[
                    "id",
                    "name",
                    "number",
                    "seconds",
                    "then_extension",
                    "then_group",
                ],
            ),
        ),
        (
            "hours",
            Without(&[], &["id", "name", "zone", "week", "special"]),
        ),
        (
            "journal",
            Without(&[], &["store", "place", "journal", "seq", "at", "entry"]),
        ),
        (
            "journal_seen",
            Without(&[], &["journal", "store", "seen", "used"]),
        ),
        ("known_browsers", Nothing),
        (
            "limits",
            Without(
                &[],
                &["one", "minutes_a_day", "extension_minutes_a_day", "allowed"],
            ),
        ),
        (
            // A line that is gone lets nobody in: the provider would have to call.
            "lines",
            Without(
                &["proven_at", "proven_by"],
                &[
                    "as_it_is_since",
                    "id",
                    "place",
                    "name",
                    "office",
                    "server",
                    "port",
                    "networks",
                    "inside",
                    "domain",
                    "from_user",
                    "user",
                    "password",
                    "password_since",
                    "register",
                    "shown_in",
                    "sends",
                    "our_port",
                    "main_number",
                    "calls",
                    "minutes_a_day",
                    "callback",
                ],
            ),
        ),
        ("mail_notices", Nothing),
        (
            "numbers",
            Without(
                &[],
                &[
                    "number",
                    "line",
                    "name",
                    "goes_to",
                    "extension_id",
                    "group_id",
                    "hours",
                    "closed_goes_to",
                    "closed_extension_id",
                    "closed_group_id",
                ],
            ),
        ),
        (
            "offices",
            Without(&[], &["id", "name", "area_code", "networks"]),
        ),
        (
            "old_mailboxes",
            Without(&[], &["extension_id", "state", "seen"]),
        ),
        // An address alone lets nobody in: a page needs a ticket as well.
        ("origins", Without(&[], &["origin", "created_at"])),
        ("pairing_codes", Nothing),
        ("recovery_codes", Nothing),
        ("sessions", Nothing),
        (
            "set_aside",
            Without(&[], &["one", "revision", "in_use", "since", "told"]),
        ),
        ("setup_codes", Nothing),
        (
            "site",
            Without(
                &["content", "older_since"],
                &[
                    "one",
                    "database",
                    "revision",
                    "last_group",
                    "last_hours",
                    "last_line",
                    "last_office",
                    "sent_without_password",
                    "route_removed",
                ],
            ),
        ),
        ("steady_clock", Without(&[], &["one", "seconds", "wall"])),
        (
            "voicemail",
            Without(
                &["link_hash", "link_expires_at"],
                &[
                    "id",
                    "extension_id",
                    "left_at",
                    "found_at",
                    "seconds",
                    "from_number",
                    "from_name",
                    "heard",
                    "wanted",
                    "mail",
                    "mailed_recording",
                    "tries",
                    "timeouts",
                    "next_try_at",
                ],
            ),
        ),
        ("warned", Without(&[], &["word", "about", "at"])),
    ];

    /// Something that lets somebody in, wherever that is possible.
    const FULL: &str = "\
        INSERT INTO extensions (id, number, name, created_at, mail_to, mail_key_hash, \
         mail_key_expires_at) VALUES \
         ('e1', '101', 'Reception', 0, 'sam@office.example', 'k', 1), \
         ('e2', '102', 'Workshop', 0, 'alex@office.example', NULL, NULL); \
        INSERT INTO devices (username, extension_id, kind, digest, created_at) VALUES \
         ('d1', 'e1', 'desk', 'x', 0), ('d2', 'e2', 'desk', 'x', 0); \
        INSERT INTO devices (username, extension_id, kind, platform, digest, connection_key, \
         token_hash, push_provider, push_token, push_environment, created_at) VALUES \
         ('m1', 'e1', 'mobile', 'ios', 'x', 'c', 't', 'apns', 'p', 'production', 0); \
        INSERT INTO accounts (id, name, password_hash, totp_secret, totp_step, created_at) VALUES \
         ('a1', 'alice', 'h', x'00', 7, 0), ('a2', 'bob', 'h', x'00', 7, 0); \
        INSERT INTO sessions VALUES ('s', 'a1', 0, 0, 0); \
        INSERT INTO recovery_codes VALUES ('a1', 'r'); \
        INSERT INTO known_browsers VALUES ('b', 'a1', 0); \
        INSERT INTO setup_codes VALUES ('u', 'a1', NULL, NULL); \
        INSERT INTO pairing_codes VALUES ('p', 'e1', 9999999999, NULL); \
        INSERT INTO browsers VALUES ('e1', 'w1', 0); \
        INSERT INTO origins VALUES ('https://office.example', 0); \
        INSERT INTO connections (id, name, rights, secret_hash, old_secret_hash, \
         old_secret_until, created_at) VALUES (1, 'Platform', 'people', 's', 'o', 9999999999, 0); \
        UPDATE extensions SET connection = 1 WHERE id = 'e2'; \
        INSERT INTO voicemail (id, extension_id, left_at, found_at, seconds, heard, mail, \
         link_hash, link_expires_at) VALUES ('v1', 'e1', 0, 0, 1, 0, 'sent', 'l', 9999999999), \
         ('v2', 'e1', 0, 0, 1, 0, 'waiting', NULL, NULL), \
         ('v3', 'e2', 0, 0, 1, 0, 'waiting', NULL, NULL); \
        INSERT INTO mail_notices (address, subject, text, created_at) VALUES \
         ('sam@office.example', 'Old', 'Text', 0); \
        BEGIN; \
        INSERT INTO lines (id, place, name, office, server, networks, inside, shown_in, sends, \
         our_port, main_number, calls, minutes_a_day, as_it_is_since, proven_at, proven_by) \
         VALUES (1, 1, 'Reception', 1, 'sip.provider.example', '203.0.113.7/32', 0, 'from', \
         'national', 5062, '+61755501234', 4, 500, 0, 1, 'alice'); \
        INSERT INTO numbers (number, line, goes_to) VALUES ('+61755501234', 1, 'closed'); \
        COMMIT; \
        UPDATE site SET content = 'c', older_since = 1";

    async fn full() -> (tempfile::TempDir, Db) {
        let (dir, db) = open().await;
        sqlx::raw_sql(FULL).execute(&db.pool).await.unwrap();
        (dir, db)
    }

    async fn count(db: &Db, sql: &str) -> i64 {
        let row = sqlx::query(sql).fetch_one(&db.pool).await;
        row.unwrap_or_else(|error| panic!("{sql}: {error}")).get(0)
    }

    const NOTHING: Restored<'_> = Restored {
        phones: &[],
        mail: &[],
        account: None,
        letter: None,
    };

    #[tokio::test]
    async fn for_every_table_it_is_known_whether_it_lets_somebody_in() {
        let (_dir, db) = full().await;
        let sql = "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite%' \
                   AND name NOT LIKE '_sqlx%' ORDER BY name";
        let rows = sqlx::query(sql).fetch_all(&db.pool).await.unwrap();
        let names: Vec<String> = rows.iter().map(|row| row.get("name")).collect();
        let known: Vec<_> = TABLES.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, known, "decide whether a new table lets somebody in");

        let holds = async |table: &str, column: &str| {
            count(&db, &format!("SELECT count({column}) FROM {table}")).await > 0
        };
        for (table, left) in &TABLES {
            match left {
                Nothing => assert!(holds(table, "*").await, "nothing in {table} to begin with"),
                Without(gone, stays) => {
                    let sql = format!("SELECT name FROM pragma_table_info('{table}')");
                    let rows = sqlx::query(&sql).fetch_all(&db.pool).await.unwrap();
                    let mut names: Vec<String> = rows.iter().map(|row| row.get("name")).collect();
                    let mut known: Vec<_> = gone.iter().chain(*stays).copied().collect();
                    names.sort();
                    known.sort();
                    assert_eq!(names, known, "decide about a new column of {table}");
                    for column in *gone {
                        assert!(
                            holds(table, column).await,
                            "no {column} in {table} at first"
                        );
                    }
                }
            }
        }
        db.restore(&NOTHING).await.unwrap();
        for (table, left) in &TABLES {
            match left {
                Nothing => assert!(!holds(table, "*").await, "{table}"),
                Without(gone, _) => {
                    for column in *gone {
                        assert!(!holds(table, column).await, "{column} in {table}");
                    }
                }
            }
        }
        assert_eq!(count(&db, "SELECT count(*) FROM devices").await, 2);
        assert_eq!(count(&db, "SELECT count(mail_to) FROM extensions").await, 2);
        assert_eq!(count(&db, "SELECT count(*) FROM voicemail").await, 3);
        assert_eq!(count(&db, "SELECT sum(totp_step) FROM accounts").await, 0);
    }

    #[tokio::test]
    async fn what_is_gone_goes_and_one_account_can_be_set_up() {
        let (_dir, db) = full().await;
        let recipients = db.recipients().await.unwrap();
        let shown = recipients
            .iter()
            .map(|to| (to.number.as_str(), to.address.expose()));
        let expected = [
            ("101", "sam@office.example"),
            ("102", "alex@office.example"),
        ];
        assert_eq!(shown.collect::<Vec<_>>(), expected);

        let (bob, code) = (AccountName::parse("bob").unwrap(), SecretHash::of("code"));
        let caretaker = MailAddress::parse("casey@office.example").unwrap();
        let letter = Letter {
            subject: "Restored".into(),
            text: "Text".into(),
            recording: None,
        };
        sqlx::raw_sql("UPDATE devices SET username = printf('d%016x', rowid)")
            .execute(&db.pool)
            .await
            .unwrap();
        let first = "SELECT username FROM devices WHERE kind = 'desk' AND extension_id = 'e1'";
        let row = sqlx::query(first).fetch_one(&db.pool).await.unwrap();
        let gone = [DeviceId::parse(row.get("username")).unwrap()];
        let restored = Restored {
            phones: &gone,
            mail: &[ExtensionNumber::parse("101").unwrap()],
            account: Some((&bob, &code, SystemTime::now())),
            letter: Some((&caretaker, &letter)),
        };
        db.restore(&restored).await.unwrap();
        for (sql, expected) in [
            ("SELECT count(*) FROM devices", 1),
            ("SELECT extension_id = 'e2' FROM devices", 1),
            ("SELECT count(mail_to) FROM extensions", 1),
            (
                "SELECT mail_to IS NULL FROM extensions WHERE number = '101'",
                1,
            ),
            // Whoever gets the next address does not get what was left before.
            ("SELECT count(*) FROM voicemail WHERE mail = 'waiting'", 1),
            (
                "SELECT extension_id = 'e2' FROM voicemail WHERE mail = 'waiting'",
                1,
            ),
            (
                "SELECT count(*) FROM setup_codes WHERE for_account = 'a2'",
                1,
            ),
            ("SELECT count(*) FROM setup_codes", 1),
            ("SELECT subject = 'Restored' FROM mail_notices", 1),
            ("SELECT count(*) FROM mail_notices", 1),
            (
                "SELECT count(*) FROM audit WHERE action = 'restored' AND account = 'bob'",
                1,
            ),
        ] {
            assert_eq!(count(&db, sql).await, expected, "{sql}");
        }
    }

    #[tokio::test]
    async fn half_of_it_is_never_done() {
        let (_dir, db) = full().await;
        let refuses = "CREATE TRIGGER no_room BEFORE INSERT ON audit \
                       BEGIN SELECT RAISE(ABORT, 'no room'); END";
        sqlx::raw_sql(refuses).execute(&db.pool).await.unwrap();
        assert!(db.restore(&NOTHING).await.is_err());
        assert_eq!(count(&db, "SELECT count(*) FROM sessions").await, 1);
        assert_eq!(count(&db, "SELECT count(*) FROM devices").await, 3);
        assert!(db.older_copy().await.unwrap().is_some());
    }
}
