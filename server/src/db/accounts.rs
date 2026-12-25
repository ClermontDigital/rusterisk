//! Accounts, sessions and the codes that lead to them.
//!
//! What was checked before a change, such as a password, is compared again inside the change. In
//! between, someone could have changed the password or reset the account.

use std::{
    net::IpAddr,
    time::{Duration, SystemTime},
};

use sqlx::{Row, SqliteConnection, SqliteExecutor, sqlite::SqliteRow};
use tracing::error;

use super::{Action, Caller, Db, DbError, already_exists, found, from_unix_seconds, unix_seconds};
use crate::{
    signin::{SESSION_IDLE, SESSION_LIFE, WRONG_CONFIRMATIONS},
    types::{AccountId, AccountName, SecretHash},
};

/// How exactly the last use of a session is kept. Otherwise every request would write to the disk.
const USE_COUNTS_AFTER: Duration = Duration::from_secs(30);

/// Clocks are corrected by a few seconds all the time.
const CLOCK_STEPS: Duration = Duration::from_secs(60);

/// Of the name of a damaged account, which can be anything.
const LONGEST_SHOWN: usize = 64;

/// Browsers remembered for one account. The one that was used the longest ago is forgotten first.
const KNOWN_BROWSERS: i64 = 20;

/// An account that can sign in, with what is needed to check that.
#[derive(Debug, Clone)]
pub struct StoredAccount {
    pub id: AccountId,
    pub name: AccountName,
    pub password_hash: String,
    pub sealed_totp: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedAccount {
    pub name: AccountName,
    pub created_at: SystemTime,
    pub last_sign_in_at: Option<SystemTime>,
}

/// An account that nobody can use, and that cannot be reset either, because the ID or the name that
/// is stored makes no sense.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamagedAccount {
    row: i64,
    /// Safe to show, also on a terminal: what cannot be printed is written as `\u{1b}`.
    pub name: String,
}

/// The second thing someone proved, next to the password. It works once.
#[derive(Debug, Clone)]
pub enum SecondFactor {
    /// The half minute of a code from the authenticator.
    Totp(i64),
    RecoveryCode(SecretHash),
}

/// A right password and second factor. It says nothing until the database has used it up.
#[derive(Debug, Clone)]
pub struct Proof {
    pub account: AccountId,
    pub name: AccountName,
    /// The one that the password was compared with.
    pub password_hash: String,
    /// The authenticator that the account had then.
    pub sealed_totp: Vec<u8>,
    pub second: SecondFactor,
}

/// Someone who is signed in.
#[derive(Debug, Clone)]
pub struct Session {
    pub id: SecretHash,
    pub account: AccountId,
    pub name: AccountName,
    pub expires_at: SystemTime,
}

/// The secrets for a new session, as hashes.
pub struct NewSession<'a> {
    pub id: &'a SecretHash,
    /// The browser is known to this account from now on.
    pub browser: &'a SecretHash,
    /// The session that this browser had before. It ends.
    pub replaces: Option<&'a SecretHash>,
}

pub struct NewAuthenticator<'a> {
    pub sealed_totp: &'a [u8],
    /// The half minute of the code that proved it.
    pub step: i64,
    pub recovery_codes: &'a [SecretHash],
}

/// An account as someone with a setup code wants it.
pub struct SetUp<'a> {
    pub id: &'a AccountId,
    pub name: &'a AccountName,
    pub password_hash: &'a str,
    pub authenticator: NewAuthenticator<'a>,
}

/// What a setup code is good for.
pub enum SetupFor {
    NewAccount,
    /// An account that was reset. The code works for no other name.
    Account(AccountId, AccountName),
}

impl Db {
    pub async fn has_accounts(&self) -> Result<bool, DbError> {
        any_account(&self.pool).await
    }

    pub async fn accounts(&self) -> Result<Vec<ListedAccount>, DbError> {
        let sql = "SELECT id, name, created_at, last_sign_in_at FROM accounts ORDER BY name";
        let rows = sqlx::query(sql).fetch_all(&self.pool).await?;
        rows.iter()
            // One that is damaged must not hide the others.
            .filter(|row| !is_damaged(row))
            .map(|row| {
                Ok(ListedAccount {
                    name: name_from(row)?,
                    created_at: from_unix_seconds(row.try_get("created_at")?),
                    last_sign_in_at: row
                        .try_get::<Option<i64>, _>("last_sign_in_at")?
                        .map(from_unix_seconds),
                })
            })
            .collect()
    }

    /// The ones that `accounts` leaves out.
    pub async fn damaged_accounts(&self) -> Result<Vec<DamagedAccount>, DbError> {
        let sql = "SELECT rowid AS row, id, name FROM accounts ORDER BY rowid";
        let rows = sqlx::query(sql).fetch_all(&self.pool).await?;
        rows.iter()
            .filter(|row| is_damaged(row))
            .map(|row| {
                let name = String::from_utf8_lossy(row.try_get("name")?);
                Ok(DamagedAccount {
                    row: row.try_get("row")?,
                    name: name.escape_debug().take(LONGEST_SHOWN).collect(),
                })
            })
            .collect()
    }

    /// Also when it was reset and cannot sign in.
    pub async fn account_exists(&self, name: &AccountName) -> Result<bool, DbError> {
        let row = sqlx::query("SELECT 1 FROM accounts WHERE name = ?")
            .bind(name.as_str())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    /// `None` as well for an account that was reset and not set up again.
    pub async fn stored_account(
        &self,
        name: &AccountName,
    ) -> Result<Option<StoredAccount>, DbError> {
        let sql = "SELECT id, name, password_hash, totp_secret FROM accounts \
                   WHERE name = ? AND password_hash IS NOT NULL";
        let row = sqlx::query(sql)
            .bind(name.as_str())
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(stored_from).transpose()
    }

    /// Each on its own, because one that is damaged says nothing about the others.
    pub async fn stored_accounts(&self) -> Result<Vec<Result<StoredAccount, DbError>>, DbError> {
        let sql = "SELECT id, name, password_hash, totp_secret FROM accounts \
                   WHERE password_hash IS NOT NULL ORDER BY name";
        let rows = sqlx::query(sql).fetch_all(&self.pool).await?;
        Ok(rows.iter().map(stored_from).collect())
    }

    pub async fn has_recovery_code(
        &self,
        account: Option<&AccountId>,
        code: &SecretHash,
    ) -> Result<bool, DbError> {
        let sql = "SELECT 1 FROM recovery_codes WHERE account_id = ? AND code_hash = ?";
        let row = sqlx::query(sql)
            .bind(account.map(AccountId::as_str))
            .bind(code.to_hex())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    /// Whether someone has signed in to this account with this browser before.
    pub async fn knows_browser(
        &self,
        browser: &SecretHash,
        account: Option<&AccountId>,
    ) -> Result<bool, DbError> {
        let sql = "SELECT 1 FROM known_browsers WHERE browser_hash = ? AND account_id = ?";
        let row = sqlx::query(sql)
            .bind(browser.to_hex())
            .bind(account.map(AccountId::as_str))
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    /// The same for any account.
    pub async fn knows_browser_at_all(&self, browser: &SecretHash) -> Result<bool, DbError> {
        let row = sqlx::query("SELECT 1 FROM known_browsers WHERE browser_hash = ? LIMIT 1")
            .bind(browser.to_hex())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    // Sessions

    /// Uses the proof up and starts a session. Says no if someone else was faster.
    pub async fn sign_in(
        &self,
        proof: &Proof,
        session: &NewSession<'_>,
        address: IpAddr,
    ) -> Result<bool, DbError> {
        let mut tx = self.begin().await?;
        let by = Caller::arriving(&proof.name, address);
        if !self.use_up(&mut tx, proof, &by).await? {
            return Ok(false);
        }
        start_session(&mut tx, &proof.account, session).await?;
        self.record_account(&mut tx, Some(&by), Action::SignIn, Some(&proof.name))
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// The session with this ID, unless it has ended. A request that a person caused keeps it
    /// going, and `used` says whether this is one.
    pub async fn session(&self, id: &SecretHash, used: bool) -> Result<Option<Session>, DbError> {
        let now = SystemTime::now();
        let Some(row) = live_session(&self.pool, &id.to_hex()).await? else {
            return Ok(None);
        };
        let created_at = from_unix_seconds(row.try_get("created_at")?);
        let mut last_used_at = from_unix_seconds(row.try_get("last_used_at")?);
        if used && now > last_used_at + USE_COUNTS_AFTER && self.keep_going(id, now).await {
            last_used_at = now;
        }
        Ok(Some(Session {
            id: id.clone(),
            account: AccountId::stored(row.try_get("id")?),
            name: name_from(&row)?,
            expires_at: (last_used_at + SESSION_IDLE).min(created_at + SESSION_LIFE),
        }))
    }

    /// Says no if it cannot be saved. That is no reason to refuse somebody who only wants to look.
    async fn keep_going(&self, id: &SecretHash, now: SystemTime) -> bool {
        let save = async {
            let mut tx = self.begin().await?;
            sqlx::query("UPDATE sessions SET last_used_at = ? WHERE id_hash = ?")
                .bind(unix_seconds(now))
                .bind(id.to_hex())
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok::<_, DbError>(())
        };
        let saved = save.await;
        if let Err(error) = &saved {
            error!(%error, "a session ends early, because it cannot be saved that it is used");
        }
        saved.is_ok()
    }

    pub async fn end_session(&self, id: &SecretHash) -> Result<(), DbError> {
        sqlx::query("DELETE FROM sessions WHERE id_hash = ?")
            .bind(id.to_hex())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Uses the proof up for one change in this session. Says no if someone else was faster.
    pub async fn confirm(
        &self,
        by: &Caller,
        proof: &Proof,
        session: &SecretHash,
    ) -> Result<bool, DbError> {
        let mut tx = self.begin().await?;
        let confirmed = self.confirm_in(&mut tx, by, proof, session).await?;
        if confirmed {
            tx.commit().await?;
        }
        Ok(confirmed)
    }

    /// The same as a part of the change itself.
    pub(super) async fn confirm_in(
        &self,
        connection: &mut SqliteConnection,
        by: &Caller,
        proof: &Proof,
        session: &SecretHash,
    ) -> Result<bool, DbError> {
        if !self.use_up(connection, proof, by).await? {
            return Ok(false);
        }
        sqlx::query("UPDATE sessions SET wrong_confirmations = 0 WHERE id_hash = ?")
            .bind(session.to_hex())
            .execute(connection)
            .await?;
        Ok(true)
    }

    /// Counts a wrong confirmation, and says whether the session has ended, by this or before.
    pub async fn count_wrong_confirmation(&self, session: &SecretHash) -> Result<bool, DbError> {
        let mut tx = self.begin().await?;
        let counted = sqlx::query(
            "UPDATE sessions SET wrong_confirmations = wrong_confirmations + 1 WHERE id_hash = ?",
        )
        .bind(session.to_hex())
        .execute(&mut *tx)
        .await?;
        let ended =
            sqlx::query("DELETE FROM sessions WHERE id_hash = ? AND wrong_confirmations >= ?")
                .bind(session.to_hex())
                .bind(WRONG_CONFIRMATIONS)
                .execute(&mut *tx)
                .await?;
        tx.commit().await?;
        Ok(counted.rows_affected() == 0 || ended.rows_affected() > 0)
    }

    /// Checks the proof against what is stored now, and makes sure that it cannot be used again.
    async fn use_up(
        &self,
        connection: &mut SqliteConnection,
        proof: &Proof,
        by: &Caller,
    ) -> Result<bool, DbError> {
        if !is_used_up(connection, proof).await? {
            return Ok(false);
        }
        if matches!(proof.second, SecondFactor::RecoveryCode(_)) {
            let action = Action::UseRecoveryCode;
            self.record_account(connection, Some(by), action, Some(&proof.name))
                .await?;
        }
        Ok(true)
    }

    // Setup codes

    /// The code for the first account. Another one from before no longer works.
    pub async fn set_first_setup_code(&self, code: &SecretHash) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        sqlx::query("DELETE FROM setup_codes WHERE expires_at IS NULL")
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO setup_codes (code_hash) VALUES (?)")
            .bind(code.to_hex())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Lets one more person make an account.
    pub async fn offer_account(
        &self,
        by: &Caller,
        maker: &AccountId,
        code: &SecretHash,
        expires_at: SystemTime,
    ) -> Result<(), DbError> {
        let mut tx = self.begin_for(by).await?;
        delete_expired_setup_codes(&mut tx).await?;
        sqlx::query("INSERT INTO setup_codes (code_hash, made_by, expires_at) VALUES (?, ?, ?)")
            .bind(code.to_hex())
            .bind(maker.as_str())
            .bind(unix_seconds(expires_at))
            .execute(&mut *tx)
            .await?;
        self.record_account(&mut tx, Some(by), Action::OfferAccount, None)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `None` when there is no such code, or it has expired.
    pub async fn setup_code(&self, code: &SecretHash) -> Result<Option<SetupFor>, DbError> {
        let row = sqlx::query(
            "SELECT a.id, a.name FROM setup_codes c LEFT JOIN accounts a ON a.id = c.for_account \
             WHERE c.code_hash = ? AND (c.expires_at IS NULL OR c.expires_at > ?)",
        )
        .bind(code.to_hex())
        .bind(unix_seconds(SystemTime::now()))
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(match row.try_get::<Option<String>, _>("id")? {
            None => SetupFor::NewAccount,
            Some(id) => SetupFor::Account(AccountId::stored(id), name_from(&row)?),
        }))
    }

    // Accounts

    /// Uses up a setup code, makes the account or sets it up again, and signs in. Or does none
    /// of these.
    pub async fn set_up_account(
        &self,
        code: &SecretHash,
        account: &SetUp<'_>,
        session: &NewSession<'_>,
        address: IpAddr,
    ) -> Result<(), DbError> {
        let SetUp { id, name, .. } = account;
        let mut tx = self.begin().await?;
        // Finding the code and using it up is one statement, so only one request can have it.
        let row = sqlx::query(
            "DELETE FROM setup_codes \
             WHERE code_hash = ? AND (expires_at IS NULL OR expires_at > ?) \
             RETURNING for_account",
        )
        .bind(code.to_hex())
        .bind(unix_seconds(SystemTime::now()))
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DbError::NotFound)?;
        let action = match row.try_get::<Option<&str>, _>("for_account")? {
            None => {
                sqlx::query("INSERT INTO accounts (id, name, created_at) VALUES (?, ?, ?)")
                    .bind(id.as_str())
                    .bind(name.as_str())
                    .bind(unix_seconds(SystemTime::now()))
                    .execute(&mut *tx)
                    .await
                    .map_err(already_exists)?;
                Action::CreateAccount
            }
            Some(only) if only == id.as_str() => Action::RestoreAccount,
            Some(_) => return Err(DbError::NotFound),
        };
        let result = sqlx::query(
            "UPDATE accounts SET password_hash = ?, totp_secret = ?, totp_step = ? \
             WHERE id = ? AND name = ?",
        )
        .bind(account.password_hash)
        .bind(account.authenticator.sealed_totp)
        .bind(account.authenticator.step)
        .bind(id.as_str())
        .bind(name.as_str())
        .execute(&mut *tx)
        .await?;
        found(result.rows_affected())?;
        replace_recovery_codes(&mut tx, id, account.authenticator.recovery_codes).await?;
        start_session(&mut tx, id, session).await?;
        let by = Caller::arriving(name, address);
        self.record_account(&mut tx, Some(&by), action, Some(name))
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn set_password(
        &self,
        by: &Caller,
        session: &Session,
        password_hash: &str,
    ) -> Result<(), DbError> {
        let mut tx = self.begin_for(by).await?;
        let result = sqlx::query(
            "UPDATE accounts SET password_hash = ? WHERE id = ? AND password_hash IS NOT NULL",
        )
        .bind(password_hash)
        .bind(session.account.as_str())
        .execute(&mut *tx)
        .await?;
        found(result.rows_affected())?;
        end_what_it_let_in(&mut tx, session).await?;
        let action = Action::ChangePassword;
        self.record_account(&mut tx, Some(by), action, Some(&session.name))
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn replace_authenticator(
        &self,
        by: &Caller,
        session: &Session,
        authenticator: &NewAuthenticator<'_>,
    ) -> Result<(), DbError> {
        let mut tx = self.begin_for(by).await?;
        let result = sqlx::query(
            "UPDATE accounts SET totp_secret = ?, totp_step = ? \
             WHERE id = ? AND password_hash IS NOT NULL",
        )
        .bind(authenticator.sealed_totp)
        .bind(authenticator.step)
        .bind(session.account.as_str())
        .execute(&mut *tx)
        .await?;
        found(result.rows_affected())?;
        replace_recovery_codes(&mut tx, &session.account, authenticator.recovery_codes).await?;
        end_what_it_let_in(&mut tx, session).await?;
        let action = Action::ReplaceAuthenticator;
        self.record_account(&mut tx, Some(by), action, Some(&session.name))
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// With the account go its sessions, its codes and the setup codes it made. One account that
    /// can sign in always stays. `can_sign_in` decides which can, and also hears whether there are
    /// recovery codes for it.
    pub async fn delete_account(
        &self,
        by: &Caller,
        name: &AccountName,
        can_sign_in: impl Fn(&StoredAccount, bool) -> bool,
    ) -> Result<(), DbError> {
        let mut tx = self.begin_for(by).await?;
        let result = sqlx::query("DELETE FROM accounts WHERE name = ?")
            .bind(name.as_str())
            .execute(&mut *tx)
            .await?;
        found(result.rows_affected())?;
        let others = sqlx::query(
            "SELECT id, name, password_hash, totp_secret, \
                    EXISTS (SELECT 1 FROM recovery_codes WHERE account_id = accounts.id) AS codes \
             FROM accounts WHERE password_hash IS NOT NULL",
        )
        .fetch_all(&mut *tx)
        .await?;
        let someone_is_left = others.iter().any(|row| {
            let has_codes = row.try_get::<i64, _>("codes").is_ok_and(|codes| codes != 0);
            stored_from(row).is_ok_and(|account| can_sign_in(&account, has_codes))
        });
        if !someone_is_left {
            return Err(DbError::LastAccount);
        }
        self.record_account(&mut tx, Some(by), Action::DeleteAccount, Some(name))
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Only for someone on the machine itself who has agreed to it. If no other account is left,
    /// the next start offers a setup code to whoever can read it there.
    pub async fn remove_damaged_accounts(&self, them: &[DamagedAccount]) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        for DamagedAccount { row, name } in them {
            let sql = "DELETE FROM accounts WHERE rowid = ? RETURNING id, name";
            let gone = sqlx::query(sql).bind(row).fetch_optional(&mut *tx).await?;
            // Someone may have repaired it, or removed it.
            if !gone.as_ref().is_some_and(is_damaged) {
                return Err(DbError::NotFound);
            }
            self.record_damaged_account(&mut tx, name).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Takes away everything that lets the account sign in, and gives it a setup code instead.
    pub async fn reset_account(
        &self,
        name: &AccountName,
        code: &SecretHash,
        expires_at: SystemTime,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let row = sqlx::query(
            "UPDATE accounts SET password_hash = NULL, totp_secret = NULL, totp_step = 0 \
             WHERE name = ? RETURNING id",
        )
        .bind(name.as_str())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DbError::NotFound)?;
        let id: &str = row.try_get("id")?;
        for sql in [
            "DELETE FROM sessions WHERE account_id = ?",
            "DELETE FROM recovery_codes WHERE account_id = ?",
            "DELETE FROM known_browsers WHERE account_id = ?",
            "DELETE FROM setup_codes WHERE made_by = ?1 OR for_account = ?1",
        ] {
            sqlx::query(sql).bind(id).execute(&mut *tx).await?;
        }
        delete_expired_setup_codes(&mut tx).await?;
        sqlx::query(
            "INSERT INTO setup_codes (code_hash, for_account, expires_at) VALUES (?, ?, ?)",
        )
        .bind(code.to_hex())
        .bind(id)
        .bind(unix_seconds(expires_at))
        .execute(&mut *tx)
        .await?;
        self.record_account(&mut tx, None, Action::ResetAccount, Some(name))
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

/// In one statement, so that two requests with the same proof cannot both have it.
async fn is_used_up(connection: &mut SqliteConnection, proof: &Proof) -> Result<bool, DbError> {
    let result = match &proof.second {
        SecondFactor::Totp(step) => {
            // One from far in the future was used before the clock was set back. It would refuse
            // every code until that time comes again.
            sqlx::query(
                "UPDATE accounts SET totp_step = ?1 \
                 WHERE id = ?2 AND password_hash = ?3 AND totp_secret = ?4 \
                 AND (totp_step < ?1 OR totp_step > ?1 + 4)",
            )
            .bind(step)
            .bind(proof.account.as_str())
            .bind(&proof.password_hash)
            .bind(&proof.sealed_totp)
            .execute(connection)
            .await?
        }
        SecondFactor::RecoveryCode(code) => {
            sqlx::query(
                "DELETE FROM recovery_codes WHERE account_id = ?1 AND code_hash = ?2 \
                 AND EXISTS (SELECT 1 FROM accounts \
                             WHERE id = ?1 AND password_hash = ?3 AND totp_secret = ?4)",
            )
            .bind(proof.account.as_str())
            .bind(code.to_hex())
            .bind(&proof.password_hash)
            .bind(&proof.sealed_totp)
            .execute(connection)
            .await?
        }
    };
    Ok(result.rows_affected() == 1)
}

async fn start_session(
    connection: &mut SqliteConnection,
    account: &AccountId,
    session: &NewSession<'_>,
) -> Result<(), DbError> {
    let now = SystemTime::now();
    sqlx::query(
        "DELETE FROM sessions \
         WHERE id_hash = ? OR last_used_at <= ? OR created_at <= ? OR last_used_at > ?",
    )
    .bind(session.replaces.map(SecretHash::to_hex))
    .bind(unix_seconds(now - SESSION_IDLE))
    .bind(unix_seconds(now - SESSION_LIFE))
    .bind(unix_seconds(now + CLOCK_STEPS))
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "INSERT INTO sessions (id_hash, account_id, created_at, last_used_at) \
         VALUES (?1, ?2, ?3, ?3)",
    )
    .bind(session.id.to_hex())
    .bind(account.as_str())
    .bind(unix_seconds(now))
    .execute(&mut *connection)
    .await?;
    sqlx::query("UPDATE accounts SET last_sign_in_at = ? WHERE id = ?")
        .bind(unix_seconds(now))
        .bind(account.as_str())
        .execute(&mut *connection)
        .await?;
    sqlx::query(
        "INSERT INTO known_browsers (browser_hash, account_id, last_used_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT DO UPDATE SET last_used_at = ?3",
    )
    .bind(session.browser.to_hex())
    .bind(account.as_str())
    .bind(unix_seconds(now))
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "DELETE FROM known_browsers WHERE account_id = ?1 AND browser_hash NOT IN \
         (SELECT browser_hash FROM known_browsers WHERE account_id = ?1 \
          ORDER BY last_used_at DESC, rowid DESC LIMIT ?2)",
    )
    .bind(account.as_str())
    .bind(KNOWN_BROWSERS)
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Ends the account's other sessions and cancels the setup codes it made. People change what they
/// sign in with when someone else may know it, and that person could have made such a code.
async fn end_what_it_let_in(
    connection: &mut SqliteConnection,
    session: &Session,
) -> Result<(), DbError> {
    sqlx::query("DELETE FROM sessions WHERE account_id = ? AND id_hash != ?")
        .bind(session.account.as_str())
        .bind(session.id.to_hex())
        .execute(&mut *connection)
        .await?;
    sqlx::query("DELETE FROM setup_codes WHERE made_by = ?")
        .bind(session.account.as_str())
        .execute(connection)
        .await?;
    Ok(())
}

pub(super) async fn any_account(executor: impl SqliteExecutor<'_>) -> Result<bool, DbError> {
    let row = sqlx::query("SELECT 1 FROM accounts LIMIT 1");
    Ok(row.fetch_optional(executor).await?.is_some())
}

/// The session with its account, unless it has ended. One that was used in the future comes from
/// before the clock was set back, and would outlast its time.
pub(super) async fn live_session(
    executor: impl SqliteExecutor<'_>,
    id_hash: &str,
) -> Result<Option<SqliteRow>, DbError> {
    let now = SystemTime::now();
    let row = sqlx::query(
        "SELECT s.created_at, s.last_used_at, a.id, a.name \
         FROM sessions s JOIN accounts a ON a.id = s.account_id \
         WHERE s.id_hash = ? AND s.last_used_at > ? AND s.created_at > ? AND s.last_used_at <= ?",
    )
    .bind(id_hash)
    .bind(unix_seconds(now - SESSION_IDLE))
    .bind(unix_seconds(now - SESSION_LIFE))
    .bind(unix_seconds(now + CLOCK_STEPS))
    .fetch_optional(executor)
    .await?;
    Ok(row)
}

async fn replace_recovery_codes(
    connection: &mut SqliteConnection,
    account: &AccountId,
    codes: &[SecretHash],
) -> Result<(), DbError> {
    sqlx::query("DELETE FROM recovery_codes WHERE account_id = ?")
        .bind(account.as_str())
        .execute(&mut *connection)
        .await?;
    for code in codes {
        sqlx::query("INSERT INTO recovery_codes (account_id, code_hash) VALUES (?, ?)")
            .bind(account.as_str())
            .bind(code.to_hex())
            .execute(&mut *connection)
            .await?;
    }
    Ok(())
}

async fn delete_expired_setup_codes(connection: &mut SqliteConnection) -> Result<(), DbError> {
    sqlx::query("DELETE FROM setup_codes WHERE expires_at <= ?")
        .bind(unix_seconds(SystemTime::now()))
        .execute(connection)
        .await?;
    Ok(())
}

fn name_from(row: &SqliteRow) -> Result<AccountName, DbError> {
    AccountName::parse(row.try_get("name")?).map_err(|_| DbError::Corrupt("account name"))
}

fn is_damaged(row: &SqliteRow) -> bool {
    name_from(row).is_err() || row.try_get::<&str, _>("id").is_err()
}

fn stored_from(row: &SqliteRow) -> Result<StoredAccount, DbError> {
    Ok(StoredAccount {
        id: AccountId::stored(row.try_get("id")?),
        name: name_from(row)?,
        password_hash: row.try_get("password_hash")?,
        sealed_totp: row.try_get("totp_secret")?,
    })
}

#[cfg(test)]
pub(super) mod tests {
    use tempfile::TempDir;

    use super::{super::tests::open, *};
    use crate::{
        db::NewDevice,
        random,
        test_log::capture,
        types::{DeviceId, DisplayName, ExtensionNumber, SipDigest, new_device_id, new_password},
    };

    const ADDRESS: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    /// One account, with the password hash `old`.
    pub(in crate::db) async fn with_account() -> (TempDir, Db, Proof) {
        let (dir, db) = open().await;
        let code = SecretHash::of("code");
        db.set_first_setup_code(&code).await.unwrap();
        let (id, name) = (AccountId::generate(), AccountName::parse("alice").unwrap());
        let set_up = SetUp {
            id: &id,
            name: &name,
            password_hash: "old",
            authenticator: NewAuthenticator {
                sealed_totp: b"sealed",
                step: 100,
                recovery_codes: &[SecretHash::of("recovery")],
            },
        };
        let (session, browser) = (SecretHash::of("session"), SecretHash::of("browser"));
        let session = NewSession {
            id: &session,
            browser: &browser,
            replaces: None,
        };
        db.set_up_account(&code, &set_up, &session, ADDRESS)
            .await
            .unwrap();
        let proof = Proof {
            account: id,
            name,
            password_hash: "old".into(),
            sealed_totp: b"sealed".to_vec(),
            second: SecondFactor::Totp(101),
        };
        (dir, db, proof)
    }

    async fn sign_in(db: &Db, proof: &Proof, browser: &str) -> bool {
        let session = SecretHash::of(&random::hex::<8>());
        let browser = SecretHash::of(browser);
        let session = NewSession {
            id: &session,
            browser: &browser,
            replaces: None,
        };
        db.sign_in(proof, &session, ADDRESS).await.unwrap()
    }

    /// Someone with the session that `with_account` starts.
    pub(in crate::db) async fn signed_in(db: &Db) -> (Caller, Session) {
        let session = db.session(&SecretHash::of("session"), false).await.unwrap();
        let session = session.unwrap();
        let by = Caller {
            session: Some(session.id.clone()),
            ..Caller::arriving(&session.name, ADDRESS)
        };
        (by, session)
    }

    #[tokio::test]
    async fn the_log_says_why_a_session_ends_early() {
        let (logged, _guard) = capture(tracing::Level::ERROR);
        let (_dir, db, _) = with_account().await;
        let id = SecretHash::of("session");
        for sql in [
            "UPDATE sessions SET last_used_at = last_used_at - 60",
            "CREATE TRIGGER full BEFORE UPDATE ON sessions \
             BEGIN SELECT RAISE(ABORT, 'no room'); END",
        ] {
            sqlx::raw_sql(sql).execute(&db.pool).await.unwrap();
        }
        let used = db.session(&id, true).await.unwrap().unwrap();
        let unused = db.session(&id, false).await.unwrap().unwrap();
        assert_eq!(used.expires_at, unused.expires_at);
        assert!(logged.text().contains("no room"), "{}", logged.text());
    }

    const NEW_AUTHENTICATOR: NewAuthenticator<'_> = NewAuthenticator {
        sealed_totp: b"new",
        step: 1,
        recovery_codes: &[],
    };

    /// Checking a password takes a while, and what it was checked with can change meanwhile.
    #[tokio::test]
    async fn a_proof_is_worth_nothing_after_a_change() {
        for changes_password in [true, false] {
            let (_dir, db, mut proof) = with_account().await;
            let (by, session) = signed_in(&db).await;
            if changes_password {
                db.set_password(&by, &session, "new").await.unwrap();
            } else {
                db.replace_authenticator(&by, &session, &NEW_AUTHENTICATOR)
                    .await
                    .unwrap();
            }
            let recovery = SecondFactor::RecoveryCode(SecretHash::of("recovery"));
            for second in [SecondFactor::Totp(101), recovery] {
                proof.second = second;
                assert!(!sign_in(&db, &proof, "browser").await, "{changes_password}");
                assert!(!db.confirm(&by, &proof, &session.id).await.unwrap());
            }
            // What is stored now works, so it was only the change.
            if changes_password {
                proof.password_hash = "new".into();
                assert!(sign_in(&db, &proof, "browser").await);
            }
        }
    }

    /// Someone else may have made it, and it would still make an administrator.
    #[tokio::test]
    async fn setup_codes_end_with_what_their_maker_signed_in_with() {
        for changes_password in [true, false] {
            let (_dir, db, _) = with_account().await;
            let (by, session) = signed_in(&db).await;
            let code = SecretHash::of("intruder");
            let later = SystemTime::now() + Duration::from_secs(60);
            db.offer_account(&by, &session.account, &code, later)
                .await
                .unwrap();
            assert!(db.setup_code(&code).await.unwrap().is_some());
            if changes_password {
                db.set_password(&by, &session, "new").await.unwrap();
            } else {
                db.replace_authenticator(&by, &session, &NEW_AUTHENTICATOR)
                    .await
                    .unwrap();
            }
            assert!(db.setup_code(&code).await.unwrap().is_none());
        }
    }

    /// Everything that a person can change, tried by someone who was let in and then lost that.
    #[tokio::test]
    async fn no_change_happens_after_what_let_someone_in_has_ended() {
        let (_dir, db, _) = with_account().await;
        let (by, session) = signed_in(&db).await;
        let number = ExtensionNumber::parse("101").unwrap();
        let name = DisplayName::parse("Reception").unwrap();
        let (desk, digest) = desk_phone();
        let phone = NewDevice {
            username: &desk,
            digest: &digest,
        };
        db.create_extension(&by, &number, &name, phone)
            .await
            .unwrap();
        let waiting = SecretHash::of("waiting");
        let later = SystemTime::now() + Duration::from_secs(60);
        db.create_pairing_code(&by, &number, &waiting, later)
            .await
            .unwrap();
        db.end_session(&session.id).await.unwrap();
        let before = db.stored().await.unwrap().extensions;
        let count = db.audit(None, None, 100).await.unwrap().0.len();
        // There is an account now, so the admin token has ended as well.
        for by in [by, Caller::admin()] {
            let (other, digest) = desk_phone();
            let phone = || NewDevice {
                username: &other,
                digest: &digest,
            };
            let second = ExtensionNumber::parse("102").unwrap();
            let code = SecretHash::of("new");
            let alice = AccountName::parse("alice").unwrap();
            for (what, result) in [
                (
                    "create",
                    db.create_extension(&by, &second, &name, phone()).await,
                ),
                ("rename", db.rename_extension(&by, &number, &name).await),
                ("delete", db.delete_extension(&by, &number).await),
                ("add", db.add_desk_phone(&by, &number, phone()).await),
                (
                    "pairing",
                    db.create_pairing_code(&by, &number, &code, later).await,
                ),
                (
                    "cancel",
                    db.cancel_pairing_code(&by, &number, &waiting).await,
                ),
                ("remove", db.delete_device(&by, &desk).await),
                (
                    "invite",
                    db.offer_account(&by, &session.account, &code, later).await,
                ),
                ("password", db.set_password(&by, &session, "new").await),
                (
                    "authenticator",
                    db.replace_authenticator(&by, &session, &NEW_AUTHENTICATOR)
                        .await,
                ),
                ("account", db.delete_account(&by, &alice, |_, _| true).await),
            ] {
                assert!(matches!(result, Err(DbError::NotLetIn)), "{what}: {by:?}");
            }
        }
        assert_eq!(db.stored().await.unwrap().extensions, before);
        assert_eq!(db.audit(None, None, 100).await.unwrap().0.len(), count);
    }

    fn desk_phone() -> (DeviceId, SipDigest) {
        let username = new_device_id();
        let digest = SipDigest::new(&username, &new_password());
        (username, digest)
    }

    /// The clock was a day ahead when someone signed in, and is right again.
    #[tokio::test]
    async fn a_clock_set_back_keeps_no_session_and_no_authenticator_waiting() {
        let (_dir, db, proof) = with_account().await;
        for (seconds, lives) in [(50, true), (24 * 60 * 60, false)] {
            sqlx::query(
                "UPDATE sessions SET created_at = unixepoch() + ?1, last_used_at = unixepoch() + ?1",
            )
            .bind(seconds)
            .execute(&db.pool)
            .await
            .unwrap();
            let session = db.session(&SecretHash::of("session"), true).await.unwrap();
            assert_eq!(session.is_some(), lives, "{seconds}");
        }
        // The code of that day must not make every code until then a used one.
        sqlx::query("UPDATE accounts SET totp_step = 101 + 2880")
            .execute(&db.pool)
            .await
            .unwrap();
        assert!(sign_in(&db, &proof, "browser").await);
        assert!(!sign_in(&db, &proof, "browser").await);
    }

    #[tokio::test]
    async fn a_half_minute_counts_once_and_only_forwards() {
        let (_dir, db, mut proof) = with_account().await;
        for (step, right) in [
            (100, false),
            (102, true),
            (101, false),
            (102, false),
            (103, true),
        ] {
            proof.second = SecondFactor::Totp(step);
            assert_eq!(sign_in(&db, &proof, "browser").await, right, "{step}");
        }
    }

    #[tokio::test]
    async fn only_the_latest_browsers_are_remembered() {
        let (_dir, db, mut proof) = with_account().await;
        for step in 0..KNOWN_BROWSERS {
            proof.second = SecondFactor::Totp(101 + step);
            assert!(sign_in(&db, &proof, &format!("browser {step}")).await);
        }
        for (browser, known) in [("browser", false), ("browser 0", true), ("other", false)] {
            let browser = SecretHash::of(browser);
            let id = Some(&proof.account);
            assert_eq!(db.knows_browser(&browser, id).await.unwrap(), known);
            assert_eq!(db.knows_browser_at_all(&browser).await.unwrap(), known);
            let other = AccountId::generate();
            assert!(!db.knows_browser(&browser, Some(&other)).await.unwrap());
            assert!(!db.knows_browser(&browser, None).await.unwrap());
        }
    }
}
