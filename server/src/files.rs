//! Writing files that another process may be reading, and files that nobody else may read.

use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

use rustix::fs::{Mode, OFlags};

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
    remove(&temporary)?;
    let written = write_new(&temporary, contents, mode)
        .and_then(|()| fs::rename(&temporary, path))
        // Without this a power cut could bring the old file back.
        .and_then(|()| sync_folder(path));
    if written.is_err() {
        // Already failing. The next write removes what is left.
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Waits until it is on the disk that this file has another name, is there or is gone.
pub fn sync_folder(file: &Path) -> io::Result<()> {
    let dir = file.parent();
    let dir = dir.ok_or_else(|| io::Error::other("not a path to a file"))?;
    File::open(dir)?.sync_all()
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

/// Reads a file up to this many bytes. Anything else in its place is refused, such as a named pipe,
/// which holds whoever opens it until someone writes to it.
pub fn read_regular(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "this is not a regular file",
        ));
    }
    let mut contents = Vec::new();
    File::open(path)?.take(limit).read_to_end(&mut contents)?;
    Ok(contents)
}

/// Reads what another program has written, and what can be anything. A link is not followed, nothing
/// waits for a pipe, and a file that is too long is not read at all.
pub fn read_foreign(path: &Path, longest: usize) -> io::Result<Vec<u8>> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(rustix::fs::open(path, flags, Mode::empty())?);
    let longest = u64::try_from(longest).unwrap_or(u64::MAX);
    let about = file.metadata()?;
    if !about.is_file() || about.len() > longest {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "this is not a regular file of a normal size",
        ));
    }
    let mut contents = Vec::new();
    // It may grow meanwhile.
    file.take(longest).read_to_end(&mut contents)?;
    Ok(contents)
}

/// How many percent of the disk with this folder are free for this program, as `df` counts them.
pub fn free_percent(folder: &Path) -> io::Result<u8> {
    let disk = rustix::fs::statvfs(folder)?;
    let used = disk.f_blocks.saturating_sub(disk.f_bfree);
    percent(disk.f_bavail, used).ok_or_else(|| io::Error::other("it says no size"))
}

fn percent(free: u64, used: u64) -> Option<u8> {
    let all = u128::from(free) + u128::from(used);
    u8::try_from((u128::from(free) * 100).checked_div(all)?).ok()
}

/// Far more than a secret takes.
const MAX_SECRET: u64 = 1024;

pub fn is_secret(text: &str) -> bool {
    is_lower_hex(text, 64)
}

pub fn new_secret() -> String {
    random::hex::<32>()
}

pub fn save_secret(path: &Path, secret: &str) -> io::Result<()> {
    write_atomic(path, &format!("{secret}\n"), 0o600)
}

/// Reads one line of secret text, or makes it the first time.
pub fn load_or_create(
    path: &Path,
    is_valid: impl Fn(&str) -> bool,
    make: impl Fn() -> String,
) -> io::Result<String> {
    if let Some(secret) = load(path, is_valid)? {
        return Ok(secret);
    }
    let secret = make();
    save_secret(path, &secret)?;
    Ok(secret)
}

/// `None` if there is no such file.
pub fn load(path: &Path, is_valid: impl Fn(&str) -> bool) -> io::Result<Option<String>> {
    let text = match read_regular(path, MAX_SECRET) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        text => String::from_utf8(text?).unwrap_or_default(),
    };
    let secret = text.trim();
    if !is_valid(secret) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "this is not a secret made by this service. Delete the file to get a new one",
        ));
    }
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok(Some(secret.to_owned()))
}

/// Deletes a file, if there is one.
pub fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_or_create_secret(path: &Path) -> io::Result<String> {
        load_or_create(path, is_secret, new_secret)
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn write_replaces_the_file_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(dir.path().join(".a.txt.tmp"), "left by a crash").unwrap();
        write_atomic(&path, "one", 0o640).unwrap();
        write_atomic(&path, "two", 0o640).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert_eq!(mode(&path), 0o640);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_reader_never_sees_half_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        write_atomic(&path, "old", 0o640).unwrap();
        // Somebody has opened the file and reads it while it is replaced.
        let reading = File::open(&path).unwrap();
        write_atomic(&path, "new and longer", 0o640).unwrap();
        assert_eq!(io::read_to_string(reading).unwrap(), "old");
    }

    #[test]
    fn a_failed_write_keeps_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory in the way makes the rename fail.
        let path = dir.path().join("a.txt");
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
    fn what_another_program_wrote_is_read_with_care() {
        let dir = tempfile::tempdir().unwrap();
        let [file, link, pipe] = ["file", "link", "pipe"].map(|name| dir.path().join(name));
        fs::write(&file, "0123456789").unwrap();
        assert_eq!(read_foreign(&file, 10).unwrap(), b"0123456789");
        assert!(
            read_foreign(&file, 9).is_err(),
            "half of it is worth nothing"
        );
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        for path in [link.as_path(), &pipe, dir.path()] {
            assert!(read_foreign(path, 4096).is_err(), "{}", path.display());
        }
        let missing = read_foreign(&dir.path().join("missing"), 10);
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    /// Opening a pipe that nobody writes to would wait for ever.
    #[test]
    fn only_regular_files_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        for path in [pipe.as_path(), dir.path()] {
            let error = read_regular(path, 10).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert!(load_or_create_secret(path).is_err());
        }
        let path = dir.path().join("file");
        fs::write(&path, "0123456789abc").unwrap();
        assert_eq!(read_regular(&path, 10).unwrap(), b"0123456789");
        let missing = read_regular(&dir.path().join("missing"), 10);
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn what_is_free() {
        for (free, used, wanted) in [
            (0, 5, Some(0)),
            (99, 901, Some(9)),
            (100, 900, Some(10)),
            (5, 0, Some(100)),
            (u64::MAX, u64::MAX, Some(50)),
            (0, 0, None),
        ] {
            assert_eq!(percent(free, used), wanted, "{free} {used}");
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(free_percent(dir.path()).unwrap() <= 100);
        assert!(free_percent(&dir.path().join("missing")).is_err());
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
