//! `rusterisk-server snapshot`. A whole copy of the database, also while the server uses it, for
//! whoever makes a backup. Copying the file itself could take half of a change along.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use thiserror::Error;

use crate::{
    config::Config,
    db::{self, Db, DbError},
    files,
};

/// In the folder with the data.
const FOLDER: &str = "snapshot";

#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("there is no database at {}", .0.display())]
    NoDatabase(PathBuf),
    #[error("another copy is being made just now. Wait until that is done, and run this again")]
    NotAlone,
    #[error("{}: {}", .0.display(), .1)]
    File(PathBuf, io::Error),
    #[error("{0}")]
    Db(#[from] DbError),
}

/// Says where the copy is. The one from before stays until this one is whole and on the disk.
pub async fn snapshot(config: &Config) -> Result<PathBuf, SnapshotError> {
    let database = config.data_dir.join(db::FILE);
    if !Db::exists(&database).await? {
        return Err(SnapshotError::NoDatabase(database));
    }
    let folder = config.data_dir.join(FOLDER);
    let _alone = alone_in(&folder)?;
    let copy = folder.join(db::FILE);
    let new = copy.with_extension("new");
    let failed = |error| SnapshotError::File(new.clone(), error);
    make_room(&new).map_err(failed)?;
    if let Err(error) = Db::copy(&database, &new).await {
        // It can have filled the disk.
        let _ = fs::remove_file(&new);
        return Err(error.into());
    }
    put_in_place(&new, &copy).map_err(failed)?;
    Ok(copy)
}

/// For as long as this is kept, no other one works in this folder. When a program ends, however that
/// happens, the kernel gives it up.
fn alone_in(folder: &Path) -> Result<File, SnapshotError> {
    let failed = |error| SnapshotError::File(folder.into(), error);
    files::ensure_dir(folder, 0o700).map_err(failed)?;
    let lock = File::open(folder).map_err(failed)?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(TryLockError::WouldBlock) => Err(SnapshotError::NotAlone),
        Err(TryLockError::Error(error)) => Err(failed(error)),
    }
}

/// An empty file that nobody else can read, in the place of one that was never finished.
fn make_room(new: &Path) -> io::Result<()> {
    files::remove(new)?;
    files::remove(&new.with_extension("new-journal"))?;
    let mut file = OpenOptions::new();
    file.write(true).create_new(true).mode(0o600);
    file.open(new).map(drop)
}

fn put_in_place(new: &Path, copy: &Path) -> io::Result<()> {
    File::open(new)?.sync_all()?;
    fs::rename(new, copy)?;
    files::sync_folder(copy)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use tempfile::TempDir;
    use tokio::task::yield_now;

    use super::*;
    use crate::db::Caller;

    fn empty() -> (TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: dir.path().into(),
            ..Config::default()
        };
        (dir, config)
    }

    #[tokio::test]
    async fn it_is_whole_and_only_for_us() {
        let (dir, config) = empty();
        let missing = snapshot(&config).await;
        assert!(matches!(missing, Err(SnapshotError::NoDatabase(_))));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        // The server has it open, and something of an earlier try is left.
        let db = Db::open(&dir.path().join(db::FILE)).await.unwrap();
        fs::create_dir(dir.path().join(FOLDER)).unwrap();
        fs::write(dir.path().join("snapshot/rusterisk.new"), "half").unwrap();
        for _ in 0..2 {
            db.try_site_again(&Caller::admin()).await.unwrap();
            let copy = snapshot(&config).await.unwrap();
            assert_eq!(copy, dir.path().join("snapshot/rusterisk.db"));
            assert_eq!(
                fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(fs::read_dir(dir.path().join(FOLDER)).unwrap().count(), 1);
            let copied = Db::open(&copy).await.unwrap();
            assert_eq!(copied.damage().await.unwrap(), None);
            assert_eq!(copied.name().await.unwrap(), db.name().await.unwrap());
            let entries = async |db: &Db| db.audit(None, None, 100).await.unwrap().0.len();
            assert_eq!(entries(&copied).await, entries(&db).await);
            copied.close().await;
        }
    }

    #[tokio::test]
    async fn only_one_is_made_at_a_time() {
        let (dir, config) = empty();
        let db = Db::open(&dir.path().join(db::FILE)).await.unwrap();
        db.close().await;
        let folder = dir.path().join(FOLDER);
        let new = folder.join("rusterisk.new");
        let first = tokio::spawn({
            let config = config.clone();
            async move { snapshot(&config).await }
        });
        while !new.exists() && !first.is_finished() {
            yield_now().await;
        }
        assert!(matches!(alone_in(&folder), Err(SnapshotError::NotAlone)));
        let copy = first.await.unwrap().unwrap();

        // The second one leaves everything as it is.
        let before = fs::read(&copy).unwrap();
        let alone = alone_in(&folder).unwrap();
        fs::write(&new, "half").unwrap();
        let second = snapshot(&config).await;
        assert!(matches!(second, Err(SnapshotError::NotAlone)));
        assert_eq!(fs::read(&new).unwrap(), b"half");
        assert_eq!(fs::read(&copy).unwrap(), before);
        drop(alone);
        snapshot(&config).await.unwrap();
        assert!(!new.exists());
    }
}
