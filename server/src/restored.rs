//! `rusterisk-server restored`, for someone on the machine itself after a backup was put back.
//!
//! An older copy of the data has everything in it that was removed since it was made. This takes
//! out whatever lets somebody in, asks about what cannot be told apart, and says that the data is
//! right for this machine. The server beside it notices that and starts anew.

use std::{collections::BTreeSet, io, path::PathBuf, time::SystemTime};

use thiserror::Error;

use crate::{
    config::Config,
    db::{self, Db, DbError, Restored},
    files,
    mail::Caretaker,
    shut::{CannotOpen, Marks, MayNotChange, Waits},
    signin::{ADMIN_TOKEN, SETUP_CODE, SETUP_CODE_LIFE, reset::how_to_set_up},
    time::local_minute,
    types::{AccountName, DeviceKind, SetupCode},
};

#[derive(Debug, Error)]
pub enum RestoredError {
    #[error("{0}")]
    MayNotChange(#[from] MayNotChange),
    #[error("nothing was changed. {}", Waits::NoMachine.text())]
    NoMachine,
    #[error("there is no database at {}", .0.display())]
    NoDatabase(PathBuf),
    #[error("nothing was changed. There is no account with that name. The accounts are: {0}")]
    NoSuchAccount(String),
    #[error(
        "nothing was changed, because all accounts are damaged. First run \
         \"rusterisk-server reset-account\" with any name, and then this again"
    )]
    Damaged,
    #[error("nothing was changed, because the last answer was not yes")]
    NotSure,
    #[error("{}: {}. Repair that and run this again. Until then the data waits", .0.display(), .1)]
    File(PathBuf, io::Error),
    #[error("{0}. Repair that and run this again. Until then the data waits")]
    Marks(CannotOpen),
    #[error("{0}")]
    Db(#[from] DbError),
}

/// `ask` puts a question to whoever runs this, and has no answer when nobody is there any more.
/// `say` is told what they have to know. The server can end right after that, and this with it.
pub async fn restored(
    config: &Config,
    name: &str,
    ask: impl FnMut(&str) -> Option<String>,
    say: impl FnOnce(&str),
) -> Result<(), RestoredError> {
    let marks = Marks::of(config);
    marks.may_change()?;
    let machine = marks.this_machine().ok_or(RestoredError::NoMachine)?;
    let path = config.data_dir.join(db::FILE);
    // Opening it would create it.
    if !Db::exists(&path).await? {
        return Err(RestoredError::NoDatabase(path));
    }
    let db = Db::open(&path).await?;
    let done = take_out(&db, config, &marks, name, ask).await;
    db.close().await;
    say(&done?);
    marks.write(&machine).map_err(RestoredError::Marks)
}

async fn take_out(
    db: &Db,
    config: &Config,
    marks: &Marks,
    name: &str,
    mut ask: impl FnMut(&str) -> Option<String>,
) -> Result<String, RestoredError> {
    let account = account(db, name).await?;
    let zone = &config.voicemail.zone;
    let mut phones = Vec::new();
    let mut apps = 0;
    for extension in db.extensions().await?.extensions {
        for device in extension.devices {
            if device.kind != DeviceKind::Desk {
                apps += 1;
                continue;
            }
            let (id, number, name) = (device.username, &extension.number, &extension.name);
            let made = local_minute(device.created_at, zone);
            phones.push((format!("{id} of {name} ({number}), added on {made}"), id));
        }
    }
    let recipients = db.recipients().await?.into_iter().map(|to| {
        let line = format!("{} for {} ({})", to.address.expose(), to.name, to.number);
        (line, to.number)
    });
    let question = "These desk phones are in the data, also those that were removed after it was \
                    saved:";
    let phones = which(&mut ask, question, phones).ok_or(RestoredError::NotSure)?;
    let question = "These addresses get mail about voicemail:";
    let mail = which(&mut ask, question, recipients.collect()).ok_or(RestoredError::NotSure)?;
    let question = format!(
        "This removes {} desk phones and {} addresses for good, and all {apps} apps. Every session, \
         link and code ends. No account has a password or an authenticator after that. This does \
         not stop calls.\nType yes to go on: ",
        phones.len(),
        mail.len(),
    );
    if ask(&question).is_none_or(|answer| answer.trim() != "yes") {
        return Err(RestoredError::NotSure);
    }

    // If this stops from here on, the data waits, whatever it did before.
    marks.remove().map_err(RestoredError::Marks)?;
    let code = SetupCode::generate();
    let hash = SetupCode::hash(code.expose());
    let expires_at = SystemTime::now() + SETUP_CODE_LIFE;
    let caretaker = Caretaker::of(config);
    let letter = caretaker.as_ref().map(|it| (&it.address, it.restored()));
    db.restore(&Restored {
        phones: &phones,
        mail: &mail,
        account: account.as_ref().map(|name| (name, &hash, expires_at)),
        letter: letter.as_ref().map(|(to, letter)| (*to, letter)),
    })
    .await?;
    // Whoever knows what is in them comes from before. Without an account there are new ones soon.
    for file in [ADMIN_TOKEN, SETUP_CODE] {
        let path = config.data_dir.join(file);
        files::remove(&path)
            .and_then(|()| files::sync_folder(&path))
            .map_err(|error| RestoredError::File(path, error))?;
    }
    let next = match &account {
        Some(name) => format!(
            "{}\n\nEvery other account needs \"rusterisk-server reset-account\" and its name.",
            how_to_set_up(config, name, &code, expires_at)
        ),
        None => format!(
            "There is no account in this data. In a moment, the code for the first one is in the \
             file {}.",
            config.data_dir.join(SETUP_CODE).display()
        ),
    };
    Ok(format!(
        "Nobody from before gets in any more. The server starts anew by itself now. Pair the apps \
         again after that.\n\n{next}"
    ))
}

/// The account that is going to be set up again. `None` if there is none in the data at all.
async fn account(db: &Db, name: &str) -> Result<Option<AccountName>, RestoredError> {
    let accounts = db.accounts().await?;
    if accounts.is_empty() {
        let damaged = db.damaged_accounts().await?;
        return if damaged.is_empty() {
            Ok(None)
        } else {
            Err(RestoredError::Damaged)
        };
    }
    let asked = AccountName::parse(name).ok();
    if let Some(name) = asked.filter(|name| accounts.iter().any(|it| it.name == *name)) {
        return Ok(Some(name));
    }
    let names: Vec<_> = accounts.iter().map(|it| it.name.to_string()).collect();
    Err(RestoredError::NoSuchAccount(names.join(", ")))
}

/// Asks which of these are gone, until the answer makes sense. `None` if nobody answers.
fn which<T>(
    ask: &mut impl FnMut(&str) -> Option<String>,
    title: &str,
    all: Vec<(String, T)>,
) -> Option<Vec<T>> {
    if all.is_empty() {
        return Some(Vec::new());
    }
    let lines = (1..).zip(&all);
    let lines: String = lines
        .map(|(n, (line, _))| format!("  {n}. {line}\n"))
        .collect();
    let mut question = format!(
        "{title}\n{lines}Which of them are gone? Enter their numbers, such as \"1 3\", or \
         \"none\": "
    );
    loop {
        if let Some(numbers) = numbers(&ask(&question)?, all.len()) {
            let chosen = (1..).zip(all).filter(|(n, _)| numbers.contains(n));
            return Some(chosen.map(|(_, (_, what))| what).collect());
        }
        question = "Enter only numbers from this list, or \"none\": ".into();
    }
}

fn numbers(answer: &str, most: usize) -> Option<BTreeSet<usize>> {
    if answer.trim() == "none" {
        return Some(BTreeSet::new());
    }
    let words = answer.split(|c: char| c == ',' || c.is_whitespace());
    let words = words.filter(|word| !word.is_empty());
    let numbers = words.map(|word| {
        word.parse::<usize>()
            .ok()
            .filter(|n| (1..=most).contains(n))
    });
    let numbers: BTreeSet<_> = numbers.collect::<Option<_>>()?;
    (!numbers.is_empty()).then_some(numbers)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use sqlx::{ConnectOptions, Connection, sqlite::SqliteConnectOptions};
    use tempfile::TempDir;

    use super::*;
    use crate::{
        db::{Caller, NewDevice},
        shut::Gate,
        types::{DisplayName, ExtensionNumber, SipDigest, new_device_id, new_password},
    };

    #[test]
    fn answers() {
        for (answer, wanted) in [
            ("none\n", Some(vec![])),
            ("1", Some(vec![1])),
            (" 3, 1,1\n", Some(vec![1, 3])),
            ("", None),
            ("\n", None),
            ("0", None),
            ("4", None),
            ("1 4", None),
            ("-1", None),
            ("1-3", None),
            ("all", None),
            ("none 1", None),
            ("99999999999999999999999", None),
        ] {
            let numbers = numbers(answer, 3);
            let wanted: Option<BTreeSet<_>> = wanted.map(|it| it.into_iter().collect());
            assert_eq!(numbers, wanted, "{answer:?}");
        }
    }

    /// A machine with the ID `two`, and data from another one.
    async fn copy() -> (TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["data", "trial", "machine"] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        let config = Config {
            data_dir: dir.path().join("data"),
            trial_dir: dir.path().join("trial"),
            machine_dir: dir.path().join("machine"),
            ..Config::default()
        };
        id(&config, "one");
        let (_, db) = Gate::open(&config).await.unwrap();
        for number in ["101", "102"] {
            let (username, name) = (new_device_id(), DisplayName::parse("Reception").unwrap());
            let digest = SipDigest::new(&username, &new_password());
            let desk = NewDevice {
                username: &username,
                digest: &digest,
            };
            let number = ExtensionNumber::parse(number).unwrap();
            let by = Caller::admin();
            let added = db.create_extension(&by, &number, &name, desk);
            added.await.unwrap();
        }
        db.close().await;
        id(&config, "two");
        (dir, config)
    }

    fn id(config: &Config, id: &str) {
        fs::write(config.machine_dir.join("machine"), id).unwrap();
    }

    async fn waits(config: &Config) -> Option<Waits> {
        let (gate, db) = Gate::open(config).await.unwrap();
        db.close().await;
        gate.waits()
    }

    /// Whatever is still in the queue of answers was not asked for.
    async fn run(config: &Config, answers: &[&str]) -> (Result<String, RestoredError>, usize) {
        let mut answers = answers.iter();
        let mut said = String::new();
        let ask = |_: &str| answers.next().map(ToString::to_string);
        let say = |text: &str| {
            // Once this file is there, the server ends, and the command in its container with it.
            assert!(!config.data_dir.join("machine").exists());
            said = text.into();
        };
        let done = restored(config, "nobody", ask, say).await;
        (done.map(|()| said), answers.len())
    }

    #[tokio::test]
    async fn without_a_yes_nothing_changes() {
        let (_dir, config) = copy().await;
        let phones = async || {
            let db = Db::open(&config.data_dir.join(db::FILE)).await.unwrap();
            let extensions = db.extensions().await.unwrap().extensions;
            db.close().await;
            extensions.iter().map(|it| it.devices.len()).sum::<usize>()
        };
        for answers in [
            &[][..],
            &["1"],
            &["1", "no"],
            &["what", "1", "y"],
            &["1", ""],
        ] {
            let (refused, _) = run(&config, answers).await;
            assert!(
                matches!(refused, Err(RestoredError::NotSure)),
                "{answers:?}"
            );
            assert_eq!(phones().await, 2);
            assert_eq!(waits(&config).await, Some(Waits::OtherMachine));
        }
        let (done, left) = run(&config, &["3", "2", "yes", "more"]).await;
        assert!(
            done.unwrap()
                .contains("the code for the first one is in the file")
        );
        assert_eq!(left, 1);
        assert_eq!(phones().await, 1);
        assert_eq!(waits(&config).await, None);
    }

    #[tokio::test]
    async fn it_refuses_when_nobody_knows_where_it_is_or_an_update_is_tried() {
        let (_dir, config) = copy().await;
        let refused = async |config: &Config| {
            let (refused, left) = run(config, &["none", "yes"]).await;
            assert_eq!(left, 2, "it asks nothing");
            refused.unwrap_err().to_string()
        };
        fs::write(config.trial_dir.join("trial"), "").unwrap();
        assert!(refused(&config).await.contains("an update is being tried"));
        fs::remove_dir_all(&config.trial_dir).unwrap();
        assert!(refused(&config).await.contains("no folder /trial"));
        fs::create_dir(&config.trial_dir).unwrap();
        id(&config, "");
        assert!(refused(&config).await.contains("Repair the unit"));
        id(&config, "two");
        let empty = Config {
            data_dir: Path::new("/does/not/exist").into(),
            ..config.clone()
        };
        assert!(refused(&empty).await.contains("no database"));
        assert_eq!(waits(&config).await, Some(Waits::OtherMachine));
    }

    /// They would have no code after that, and whoever makes the first account has every right.
    #[tokio::test]
    async fn damaged_accounts_are_not_forgotten() {
        let (_dir, config) = copy().await;
        let database = SqliteConnectOptions::new().filename(config.data_dir.join(db::FILE));
        let mut database = database.connect().await.unwrap();
        let account = "INSERT INTO accounts (id, name, created_at) VALUES ('a', 'Not A Name', 0)";
        let added = sqlx::query(account).execute(&mut database);
        added.await.unwrap();
        database.close().await.unwrap();
        let (refused, left) = run(&config, &["none", "yes"]).await;
        assert_eq!(left, 2, "it asks nothing");
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("reset-account"), "{refused}");
        assert_eq!(waits(&config).await, Some(Waits::OtherMachine));
    }

    /// A script can still have the one from before.
    #[tokio::test]
    async fn the_first_secrets_are_new_after_it() {
        let (_dir, config) = copy().await;
        for file in [ADMIN_TOKEN, SETUP_CODE] {
            fs::write(config.data_dir.join(file), "known").unwrap();
        }
        run(&config, &["none", "yes"]).await.0.unwrap();
        for file in [ADMIN_TOKEN, SETUP_CODE] {
            assert!(!config.data_dir.join(file).exists(), "{file}");
        }
    }

    /// Then the next start must not take the data for a good one.
    #[tokio::test]
    async fn if_it_stops_in_the_middle_the_data_waits() {
        let (_dir, config) = copy().await;
        id(&config, "one");
        assert_eq!(waits(&config).await, None);
        fs::create_dir(config.data_dir.join(ADMIN_TOKEN)).unwrap();
        let (failed, _) = run(&config, &["none", "yes"]).await;
        assert!(matches!(failed, Err(RestoredError::File(..))));
        assert_eq!(waits(&config).await, Some(Waits::OtherMachine));
        fs::remove_dir(config.data_dir.join(ADMIN_TOKEN)).unwrap();
        run(&config, &["none", "yes"]).await.0.unwrap();
        assert_eq!(waits(&config).await, None);
    }
}
