//! Signing in: what is checked, and how guessing is slowed down. The rules are in
//! `docs/ARCHITECTURE.md`, under "Signing in".

pub mod enrolment;
pub mod passwords;
pub mod reset;
pub mod site;
pub mod throttle;
pub mod totp;
pub mod vault;

use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use thiserror::Error;
use tracing::{error, info};

use self::{
    enrolment::Enrolments,
    passwords::{HashError, Passwords},
    site::SiteUrl,
    throttle::Throttle,
    vault::Vault,
};
use crate::{
    config::Config,
    db::{Db, DbError, StoredAccount},
    files, random,
    shut::Trial,
    types::{SecretHash, SetupCode},
};

/// A session ends this long after it was last used.
pub const SESSION_IDLE: Duration = Duration::from_secs(30 * 60);
/// A session ends this long after the sign-in, however much it is used.
pub const SESSION_LIFE: Duration = Duration::from_secs(12 * 60 * 60);
/// So many wrong confirmations end the session.
pub const WRONG_CONFIRMATIONS: i64 = 5;
/// For every setup code but the first.
pub const SETUP_CODE_LIFE: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) const ADMIN_TOKEN: &str = "admin-token";
pub(crate) const SETUP_CODE: &str = "setup-code";
const TOTP_KEY: &str = "totp-key";

/// Everything that signing in needs apart from the database.
pub struct SignIn {
    /// Where people open the web GUI.
    pub site: Option<SiteUrl>,
    /// Only until there is an account.
    pub admin_token: Option<SecretHash>,
    pub throttle: Throttle,
    pub enrolments: Enrolments,
    /// `None` when nobody can sign in. The log says why.
    pub checks: Option<Checks>,
    data_dir: PathBuf,
    /// Whoever goes back to the release before brings only the database back.
    keeps_files: bool,
}

/// What it takes to find out who someone is.
pub struct Checks {
    pub passwords: Passwords,
    pub vault: Arc<Vault>,
}

impl Checks {
    /// Whether someone can still sign in to this account, as far as what is stored can tell.
    pub fn can_sign_in(&self, account: &StoredAccount, has_recovery_codes: bool) -> bool {
        passwords::is_hash(&account.password_hash)
            && (has_recovery_codes || self.vault.open(&account.id, &account.sealed_totp).is_some())
    }
}

/// Why nobody can sign in.
#[derive(Debug, Error)]
pub enum Problem {
    #[error("RUSTERISK_URL is not set, or not valid")]
    NoAddress,
    #[error("{path}: {source}")]
    File { path: PathBuf, source: io::Error },
    #[error("{0}")]
    Db(#[from] DbError),
    #[error("{0}")]
    Passwords(#[from] HashError),
}

/// Opens what is sealed in the database. This comes before the engine is told anything, because the
/// site has the passwords of lines. The key is made the first time.
pub fn vault(config: &Config, trial: Trial) -> Result<Arc<Vault>, Problem> {
    let key = secret_in(
        &config.data_dir,
        TOTP_KEY,
        trial != Trial::Off,
        files::is_secret,
        files::new_secret,
    )?;
    let key = random::from_hex(&key).expect("a secret was checked when read");
    Ok(Arc::new(Vault::new(key)))
}

fn secret_in(
    data_dir: &Path,
    name: &str,
    keeps_files: bool,
    is_valid: impl Fn(&str) -> bool,
    make: impl Fn() -> String,
) -> Result<String, Problem> {
    let path = data_dir.join(name);
    let secret = if keeps_files {
        files::load(&path, is_valid).and_then(|secret| {
            let missing = "it is missing, and none is made while an update is being tried";
            secret.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, missing))
        })
    } else {
        files::load_or_create(&path, is_valid, make)
    };
    secret.map_err(|source| Problem::File { path, source })
}

impl SignIn {
    /// Never fails, whatever is wrong with the files or the settings. Without this service nobody
    /// can remove a lost phone.
    pub async fn start(
        config: &Config,
        db: &Db,
        vault: Result<Arc<Vault>, Problem>,
        trial: Trial,
    ) -> Self {
        let mut sign_in = Self {
            site: config.url.clone(),
            admin_token: None,
            throttle: Throttle::default(),
            enrolments: Enrolments::default(),
            checks: None,
            data_dir: config.data_dir.clone(),
            keeps_files: trial != Trial::Off,
        };
        if let Err(problem) = db.forget_pairing_codes().await {
            error!(%problem, "pairing codes from before this start still work");
        }
        if let Err(problem) = sign_in.prepare(config, db, vault).await {
            error!(
                "nobody can sign in to the web GUI until this is repaired and the server started \
                 again: {problem}. This does not stop phones or calls"
            );
        }
        sign_in
    }

    async fn prepare(
        &mut self,
        config: &Config,
        db: &Db,
        vault: Result<Arc<Vault>, Problem>,
    ) -> Result<(), Problem> {
        let has_accounts = db.has_accounts().await?;
        if has_accounts {
            // In case the service stopped just before it could do this.
            if !self.keeps_files {
                self.delete_first_secrets();
            }
        } else {
            match self.secret(ADMIN_TOKEN, files::is_secret, files::new_secret) {
                Ok(token) => self.admin_token = Some(SecretHash::of(&token)),
                Err(problem) => error!("the admin token does not work: {problem}"),
            }
        }
        let vault = vault?;
        check_stored_accounts(&vault, db).await?;
        if !has_accounts {
            let new = || SetupCode::generate().expose().to_owned();
            let code = self.secret(SETUP_CODE, SetupCode::is_valid, new)?;
            db.set_first_setup_code(&SetupCode::hash(&code)).await?;
        }
        let passwords = Passwords::new()?;
        let site = config.url.as_ref().ok_or(Problem::NoAddress)?;
        if !has_accounts {
            info!(
                "there is no account yet. Open {site} and enter the code from {}. The first \
                 account ends the admin token, so scripts that use it stop working then",
                self.data_dir.join(SETUP_CODE).display()
            );
        }
        self.checks = Some(Checks { passwords, vault });
        Ok(())
    }

    fn secret(
        &self,
        name: &str,
        is_valid: impl Fn(&str) -> bool,
        make: impl Fn() -> String,
    ) -> Result<String, Problem> {
        secret_in(&self.data_dir, name, self.keeps_files, is_valid, make)
    }

    /// The first account replaces the setup code and the admin token. The database already refuses
    /// both, so it does no harm if this has to wait for the next start.
    pub fn delete_first_secrets(&self) {
        for name in [ADMIN_TOKEN, SETUP_CODE] {
            let path = self.data_dir.join(name);
            if let Err(error) = files::remove(&path) {
                error!(path = %path.display(), %error, "cannot delete a file that is no longer used");
            }
        }
    }
}

/// Says which accounts cannot sign in, or not with their authenticator. The others can.
async fn check_stored_accounts(vault: &Vault, db: &Db) -> Result<(), DbError> {
    for account in db.stored_accounts().await? {
        match account {
            Err(error) => error!(
                %error,
                "an account is damaged, so nobody can use it. If there is no other one, run \
                 reset-account"
            ),
            Ok(account) if !passwords::is_hash(&account.password_hash) => error!(
                account = %account.name,
                "nobody can sign in to this account, because its password is damaged. Use \
                 reset-account"
            ),
            Ok(account) if vault.open(&account.id, &account.sealed_totp).is_none() => error!(
                account = %account.name,
                "this account's authenticator does not work, because {TOTP_KEY} is not the file it \
                 was set up with. Restore that file, or sign in with a recovery code and replace \
                 the authenticator, or use reset-account"
            ),
            Ok(_) => {}
        }
    }
    Ok(())
}
