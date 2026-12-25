//! `rusterisk-server check-database`. An update asks a new release with it whether it can go on
//! with the data of the old one, before anything has changed.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use link::Broken;
use rustix::{
    fs::{Access, access},
    io::Errno,
};
use thiserror::Error;
use tokio::time::{Instant, timeout};

use crate::{
    config::Config,
    db::{self, Db, DbError},
    site,
};

/// To bring the data up to date. An update waits 3 minutes for the new server, which needs some of
/// that for itself.
const LONGEST: Duration = Duration::from_secs(120);

#[derive(Debug, Error)]
pub enum CheckError {
    #[error("there is no valid RUSTERISK_NAME, and without it the server never counts as healthy")]
    NoName,
    #[error(
        "RUSTERISK_DEV_LISTEN is set. With it there is no web.sock, and the server never counts as \
         healthy"
    )]
    InDevelopment,
    #[error(
        "the server cannot make its socket in {0}: {1}. This release needs the compose.yaml that \
         belongs to it"
    )]
    NoPlace(PathBuf, Errno),
    #[error("there is no folder {0}. This release needs the compose.yaml that belongs to it")]
    NoFolder(PathBuf),
    #[error("give the name of a copy in {0}, without a path. The data in use is never checked")]
    NotACopy(PathBuf),
    #[error("cannot read {0}: {1}")]
    Unreadable(PathBuf, io::Error),
    #[error("{0} is not a database of this server")]
    SomethingElse(PathBuf),
    #[error("the data is damaged: {0}")]
    Damaged(String),
    #[error(
        "the data was not up to date after {0} seconds, and an update does not wait any longer. \
         The notes of this release say what to do"
    )]
    TooSlow(u64),
    #[error("{row} is not right, and the call engine would get no changes after an update: {rule}")]
    Unusable { row: String, rule: String },
    #[error("{0}")]
    Db(#[from] DbError),
}

/// Brings the copy with this name up to date, reads all of it and says how that went, and which
/// rows the call engine is not told as they are. Those are no reason to stay with the old release.
/// Whoever asks throws the copy away. No other file with data is opened.
pub async fn check_database(config: &Config, name: &str) -> Result<String, CheckError> {
    check_within(config, name, LONGEST).await
}

async fn check_within(
    config: &Config,
    name: &str,
    longest: Duration,
) -> Result<String, CheckError> {
    if config.name.is_none() {
        return Err(CheckError::NoName);
    }
    if config.listen.is_some() {
        return Err(CheckError::InDevelopment);
    }
    for folder in [&config.trial_dir, &config.machine_dir] {
        if !folder.is_dir() {
            return Err(CheckError::NoFolder(folder.clone()));
        }
    }
    let place = config.web_socket.parent().unwrap_or(Path::new("/"));
    access(place, Access::WRITE_OK | Access::EXEC_OK)
        .map_err(|error| CheckError::NoPlace(place.into(), error))?;
    let is_bare = Path::new(name).file_name() == Some(name.as_ref());
    if !is_bare || name == db::FILE {
        return Err(CheckError::NotACopy(config.data_dir.clone()));
    }
    let path = config.data_dir.join(name);
    // A link could lead to the data in use.
    let found = fs::symlink_metadata(&path);
    let found = found.map_err(|error| CheckError::Unreadable(path.clone(), error))?;
    if !found.is_file() || !Db::exists(&path).await? {
        return Err(CheckError::SomethingElse(path));
    }

    let start = Instant::now();
    // What goes on in the copy then ends with this program.
    let opened = timeout(longest, Db::open(&path)).await;
    let db = opened.map_err(|_| CheckError::TooSlow(longest.as_secs()))??;
    let ms = start.elapsed().as_millis();
    let checked = read_all(&db).await;
    db.close().await;
    let mut text = format!("{name} is good. It was up to date after {ms} ms.");
    let problems = checked?;
    if !problems.is_empty() {
        text += "\nThese rows in it are not right, and the status page names them as well:";
        for row in problems {
            text += &format!("\n- {}: {}", row.row, row.rule);
        }
    }
    Ok(text)
}

/// Gives the rows that are left out because they are not right.
async fn read_all(db: &Db) -> Result<Vec<Broken>, CheckError> {
    if let Some(damage) = db.damage().await? {
        return Err(CheckError::Damaged(damage));
    }
    db.accounts().await?;
    let described = site::describe_any(db.stored().await?);
    match described.unusable.into_iter().next() {
        Some(Broken { row, rule }) => Err(CheckError::Unusable {
            row: row.into(),
            rule: rule.into(),
        }),
        None => Ok(described.left_out),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        os::unix::fs::{FileExt, symlink},
        process::Command,
    };

    use sqlx::{ConnectOptions, Connection, Row, sqlite::SqliteConnectOptions};
    use tempfile::TempDir;

    use super::*;

    /// Data with a file `copy` beside the data in use. Whoever opens that one waits for ever.
    async fn with_copy() -> (TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let copy = Db::open(&dir.path().join("copy")).await.unwrap();
        copy.close().await;
        let in_use = dir.path().join(db::FILE);
        let made = Command::new("mkfifo").arg(in_use).status();
        assert!(made.unwrap().success());
        for folder in ["trial", "machine"] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        let config = Config {
            data_dir: dir.path().into(),
            trial_dir: dir.path().join("trial"),
            machine_dir: dir.path().join("machine"),
            web_socket: dir.path().join("web.sock"),
            name: "pbx.example".parse().ok(),
            ..Config::default()
        };
        (dir, config)
    }

    async fn check(config: &Config, name: &str) -> Result<String, CheckError> {
        let checked = timeout(Duration::from_secs(20), check_database(config, name));
        checked.await.expect("it opens nothing but the copy")
    }

    /// What this statement says about the copy, or does with it.
    async fn ask(dir: &TempDir, sql: &str) -> Option<i64> {
        let options = SqliteConnectOptions::new().filename(dir.path().join("copy"));
        let mut copy = options.connect().await.unwrap();
        let row = sqlx::query(sql).fetch_optional(&mut copy).await.unwrap();
        copy.close().await.unwrap();
        row.map(|row| row.get(0))
    }

    #[tokio::test]
    async fn it_takes_a_good_copy_and_nothing_else() {
        let (dir, config) = with_copy().await;
        let said = check(&config, "copy").await.unwrap();
        assert!(said.starts_with("copy is good."), "{said}");
        assert_eq!(said.lines().count(), 1, "{said}");
        let whole = dir.path().join("copy").display().to_string();
        for name in [
            "",
            ".",
            "..",
            "../copy",
            "./copy",
            "copy/",
            &whole,
            db::FILE,
        ] {
            let refused = check(&config, name).await;
            assert!(matches!(refused, Err(CheckError::NotACopy(_))), "{name}");
        }
        let refused = check(&config, "missing").await;
        assert!(matches!(refused, Err(CheckError::Unreadable(..))));
        assert!(!dir.path().join("missing").exists());
        symlink("copy", dir.path().join("link")).unwrap();
        fs::write(dir.path().join("empty"), "").unwrap();
        for name in ["link", "empty"] {
            let refused = check(&config, name).await;
            assert!(
                matches!(refused, Err(CheckError::SomethingElse(_))),
                "{name}"
            );
        }
        fs::write(dir.path().join("text"), "this is something else entirely").unwrap();
        assert!(matches!(
            check(&config, "text").await,
            Err(CheckError::Db(_))
        ));
    }

    /// Going back would change nothing about it.
    #[tokio::test]
    async fn it_names_the_rows_that_are_not_right() {
        let (dir, config) = with_copy().await;
        let wrong = "INSERT INTO extensions (id, number, name, created_at) \
                     VALUES (printf('%032x', 1), '101', '', 0)";
        ask(&dir, wrong).await;
        let said = check(&config, "copy").await.unwrap();
        assert!(said.starts_with("copy is good."), "{said}");
        assert!(said.contains("\n- extension 101: "), "{said}");
    }

    /// After the update nothing at all would reach the call engine.
    #[tokio::test]
    async fn it_refuses_what_cannot_be_left_out() {
        for (wrong, row) in [
            ("UPDATE offices SET name = ''", "office 1"),
            ("UPDATE offices SET id = -1", "office -1"),
            ("DELETE FROM offices", "site"),
        ] {
            let (dir, config) = with_copy().await;
            ask(&dir, wrong).await;
            let error = check(&config, "copy").await.unwrap_err();
            let is_it = matches!(&error, CheckError::Unusable { row: it, .. } if it == row);
            assert!(is_it, "{wrong}: {error}");
        }
    }

    /// Where nobody would look until they needed it.
    #[tokio::test]
    async fn it_finds_damage_anywhere() {
        let (dir, config) = with_copy().await;
        let size = ask(&dir, "PRAGMA page_size").await.unwrap();
        let page = "SELECT rootpage FROM sqlite_schema WHERE name = 'audit_by_kind'";
        let page = ask(&dir, page).await.unwrap();
        let copy = fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join("copy"))
            .unwrap();
        let nothing = vec![0; usize::try_from(size).unwrap()];
        let place = u64::try_from((page - 1) * size).unwrap();
        copy.write_all_at(&nothing, place).unwrap();
        let refused = check(&config, "copy").await;
        assert!(
            matches!(refused, Err(CheckError::Damaged(_))),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn it_refuses_what_a_newer_release_has_changed() {
        let (dir, config) = with_copy().await;
        let newer = "INSERT INTO _sqlx_migrations \
                     (version, description, success, checksum, execution_time) \
                     VALUES (9999, 'later', 1, x'00', 0)";
        ask(&dir, newer).await;
        let refused = check(&config, "copy").await;
        let refused = refused.expect_err("it does not know that release");
        assert!(refused.to_string().contains("a newer release"), "{refused}");
    }

    /// The new server would never count as healthy, and nor would the old one after it.
    #[tokio::test]
    async fn it_looks_at_what_the_health_check_needs() {
        let (dir, config) = with_copy().await;
        let nameless = Config {
            name: None,
            ..config.clone()
        };
        let refused = check(&nameless, "copy").await;
        assert!(matches!(refused, Err(CheckError::NoName)));
        let in_development = Config {
            listen: "127.0.0.1:0".parse().ok(),
            ..config.clone()
        };
        let refused = check(&in_development, "copy").await;
        assert!(matches!(refused, Err(CheckError::InDevelopment)));
        for folder in ["trial", "machine"] {
            fs::remove_dir(dir.path().join(folder)).unwrap();
            let refused = check(&config, "copy").await;
            assert!(matches!(refused, Err(CheckError::NoFolder(_))), "{folder}");
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        let homeless = Config {
            web_socket: dir.path().join("web/web.sock"),
            ..config
        };
        let refused = check(&homeless, "copy").await;
        assert!(matches!(refused, Err(CheckError::NoPlace(..))));
    }

    #[tokio::test]
    async fn it_says_when_an_update_would_not_wait_long_enough() {
        let (_dir, config) = with_copy().await;
        assert_eq!(LONGEST, Duration::from_secs(120));
        let refused = check_within(&config, "copy", Duration::ZERO).await;
        assert!(matches!(refused, Err(CheckError::TooSlow(..))));
    }
}
