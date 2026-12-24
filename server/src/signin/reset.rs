//! `rusterisk-server reset-account`, for someone on the machine itself. It works beside a running
//! service, which looks accounts and sessions up in the database for every request.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use thiserror::Error;

use super::SETUP_CODE_LIFE;
use crate::{
    config::Config,
    db::{self, DamagedAccount, Db, DbError},
    shut::{Marks, MayNotChange},
    time::rfc3339,
    types::{AccountName, SetupCode},
};

#[derive(Debug, Error)]
pub enum ResetError {
    #[error("{0}")]
    MayNotChange(#[from] MayNotChange),
    #[error("there is no database at {0}, so there are no accounts")]
    NoDatabase(PathBuf),
    #[error("there is no account with that name. The accounts are: {0}")]
    NoSuchAccount(String),
    #[error(
        "there are no accounts. The code for the first one is in the file {0}. The server writes \
         it when it starts"
    )]
    NoAccounts(PathBuf),
    #[error("nothing was changed, because the answer was not yes")]
    NotSure,
    #[error("{0}")]
    Db(#[from] DbError),
}

/// Takes away everything that lets this account sign in, and returns what to tell the person: a
/// new setup code that works for this name only. `is_sure` is asked before accounts are removed for
/// good, which happens only when all of them are damaged.
pub async fn reset_account(
    config: &Config,
    name: &str,
    is_sure: impl FnOnce(&str) -> bool,
) -> Result<String, ResetError> {
    Marks::of(config).may_change()?;
    let path = config.data_dir.join(db::FILE);
    // Opening it would create it. An empty one looks as if all phones had been removed.
    if !Db::exists(&path).await? {
        return Err(ResetError::NoDatabase(path));
    }
    let db = Db::open(&path).await?;
    let answer = reset(&db, config, name, is_sure).await;
    db.close().await;
    answer
}

async fn reset(
    db: &Db,
    config: &Config,
    name: &str,
    is_sure: impl FnOnce(&str) -> bool,
) -> Result<String, ResetError> {
    let accounts = db.accounts().await?;
    if accounts.is_empty() {
        let code = config.data_dir.join(super::SETUP_CODE);
        let damaged = db.damaged_accounts().await?;
        if damaged.is_empty() {
            return Err(ResetError::NoAccounts(code));
        }
        return start_afresh(db, &damaged, &code, is_sure).await;
    }
    let Some(name) = AccountName::parse(name)
        .ok()
        .filter(|name| accounts.iter().any(|account| account.name == *name))
    else {
        let names: Vec<_> = accounts.iter().map(|a| a.name.to_string()).collect();
        return Err(ResetError::NoSuchAccount(names.join(", ")));
    };
    let code = SetupCode::generate();
    let expires_at = SystemTime::now() + SETUP_CODE_LIFE;
    db.reset_account(&name, &SetupCode::hash(code.expose()), expires_at)
        .await?;
    Ok(format!(
        "The password, authenticator, recovery codes and sessions of {name} no longer work.\n{}",
        how_to_set_up(config, &name, &code, expires_at),
    ))
}

pub(crate) fn how_to_set_up(
    config: &Config,
    name: &AccountName,
    code: &SetupCode,
    expires_at: SystemTime,
) -> String {
    let page = match &config.url {
        Some(site) => format!("open {site}/setup"),
        None => "give RUSTERISK_URL a valid address, open the setup page there".to_owned(),
    };
    format!(
        "To set the account up again, {page} and enter the name {name} and this code:\n\n    \
         {}\n\nIt works once, for this name only, until {}.",
        code.expose(),
        rfc3339(expires_at),
    )
}

/// Nobody can sign in, and there is no name that a setup code could be for. The accounts count all
/// the same, so nothing gets better by itself, and it must not: whoever damages an account would
/// be offered a new first one.
async fn start_afresh(
    db: &Db,
    damaged: &[DamagedAccount],
    code: &Path,
    is_sure: impl FnOnce(&str) -> bool,
) -> Result<String, ResetError> {
    let names: Vec<_> = damaged.iter().map(|a| format!("\"{}\"", a.name)).collect();
    let question = format!(
        "No account can be used or reset, because all of them are damaged. Their names are: {}\n\
         An older copy of the database may still have them as they were. Without one, they can \
         only be removed. The server then offers a code for a new first account when it starts \
         again. Extensions and phones stay as they are.\n\
         Type yes to remove these accounts: ",
        names.join(", ")
    );
    if !is_sure(&question) {
        return Err(ResetError::NotSure);
    }
    db.remove_damaged_accounts(damaged).await?;
    Ok(format!(
        "The damaged accounts are removed. Now start the server again. It writes the code for a \
         new first account to the file {}, and the admin token works until there is one.",
        code.display()
    ))
}
