//! `rusterisk-server snapshot`. A whole copy of the database, also while the server uses it, for
//! whoever makes a backup. Copying the file itself could take half of a change along.

use std::{
    fs::{self, File, OpenOptions},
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
    let copy = config.data_dir.join(FOLDER).join(db::FILE);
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

/// An empty file that nobody else can read, in the place of one that was never finished.
fn make_room(new: &Path) -> io::Result<()> {
    if let Some(folder) = new.parent() {
        files::ensure_dir(folder, 0o700)?;
    }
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

    use super::*;
    use crate::db::Caller;

    #[tokio::test]
    async fn it_is_whole_and_only_for_us() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: dir.path().into(),
            ..Config::default()
        };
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
            let entries = async |db: &Db| db.audit(None, 100).await.unwrap().0.len();
            assert_eq!(entries(&copied).await, entries(&db).await);
            copied.close().await;
        }
    }
}
