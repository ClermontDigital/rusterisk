//! Writing files that another process may be reading, and files that nobody else may read.

use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

use crate::{random, types::is_lower_hex};

/// Makes the directory if it is missing. An existing one is left as it is.
pub fn ensure_dir(path: &Path, mode: u32) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    fs::set_permissions(path, Permissions::from_mode(mode))
}

/// Replaces a file in one step: a reader sees the old contents or the new, never a part.
pub fn write_atomic(path: &Path, contents: &str, mode: u32) -> io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::other("not a path to a file"));
    };
    let temporary = dir.join(format!(".{}.tmp", name.to_string_lossy()));
    match fs::remove_file(&temporary) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let written = write_new(&temporary, contents, mode)
        .and_then(|()| fs::rename(&temporary, path))
        // Without this a power cut could bring the old file back.
        .and_then(|()| File::open(dir)?.sync_all());
    if written.is_err() {
        // Already failing. The next write removes what is left.
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn write_new(path: &Path, contents: &str, mode: u32) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(contents.as_bytes())?;
    // Set after opening, because the process umask applies to the mode given there.
    file.set_permissions(Permissions::from_mode(mode))?;
    file.sync_all()
}

/// Reads a 256-bit secret, or makes one the first time.
pub fn load_or_create_secret(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let secret = text.trim();
            if !is_lower_hex(secret, 64) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "this is not a secret made by this service. Delete the file to get a new one",
                ));
            }
            fs::set_permissions(path, Permissions::from_mode(0o600))?;
            Ok(secret.to_owned())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let secret = random::hex::<32>();
            write_atomic(path, &format!("{secret}\n"), 0o600)?;
            Ok(secret)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn write_replaces_the_file_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.conf");
        fs::write(dir.path().join(".a.conf.tmp"), "left by a crash").unwrap();
        write_atomic(&path, "one", 0o640).unwrap();
        write_atomic(&path, "two", 0o640).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert_eq!(mode(&path), 0o640);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_reader_never_sees_half_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.conf");
        write_atomic(&path, "old", 0o640).unwrap();
        // Asterisk has opened the file and reads it while it is replaced.
        let reading = File::open(&path).unwrap();
        write_atomic(&path, "new and longer", 0o640).unwrap();
        assert_eq!(io::read_to_string(reading).unwrap(), "old");
    }

    #[test]
    fn a_failed_write_keeps_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory in the way makes the rename fail.
        let path = dir.path().join("a.conf");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("old"), "old").unwrap();
        assert!(write_atomic(&path, "new", 0o640).is_err());
        assert!(path.join("old").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn secrets_are_private_and_stay_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        let secret = load_or_create_secret(&path).unwrap();
        assert_eq!(secret.len(), 64);
        assert_eq!(mode(&path), 0o600);
        fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        assert_eq!(load_or_create_secret(&path).unwrap(), secret);
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn a_damaged_secret_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        for text in ["", "changeme", "a\r\nb"] {
            fs::write(&path, text).unwrap();
            assert!(load_or_create_secret(&path).is_err());
        }
    }

    #[test]
    fn missing_directories_get_the_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a").join("b");
        ensure_dir(&path, 0o750).unwrap();
        assert_eq!(mode(&path), 0o750);
        ensure_dir(&path, 0o700).unwrap();
        assert_eq!(mode(&path), 0o750);
    }
}
