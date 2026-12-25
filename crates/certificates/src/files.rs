//! How files are written, so that whoever reads one finds the old one or the new one, and never a
//! half. That holds after a power cut as well.

use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use front::{CURRENT, PREVIOUS};

/// The name that each file has while it is written. No front looks for it.
const NEW: &str = "new";
/// Its own user writes it, and the front reads it as the group of the folder. The folder gives
/// that group to every new file.
pub const FOR_THE_FRONT: u32 = 0o640;
pub const FOR_EVERYBODY: u32 = 0o644;
pub const FOR_NOBODY_ELSE: u32 = 0o600;

/// Deletes a file, if it is there.
pub fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Deletes what a program has left that was cut off while it wrote. It can hold a key.
pub fn remove_new(folder: &Path) -> io::Result<()> {
    remove(&folder.join(NEW))
}

/// Writes a file under the name for new ones, and waits until the disk has it.
fn write(folder: &Path, content: &[u8], mode: u32) -> io::Result<PathBuf> {
    remove_new(folder)?;
    let path = folder.join(NEW);
    let mut how = OpenOptions::new();
    how.write(true).create_new(true).mode(mode);
    let written = how.open(&path).and_then(|mut file| {
        // Whatever the system takes away from the mode of a new file.
        file.set_permissions(Permissions::from_mode(mode))?;
        file.write_all(content)?;
        file.sync_all()
    });
    if written.is_err() {
        // On a full disk, a half would take the room that the next try needs.
        let _ = fs::remove_file(&path);
    }
    written.map(|()| path)
}

/// Waits until the disk has the names in a folder.
fn save_names(folder: &Path) -> io::Result<()> {
    File::open(folder)?.sync_all()
}

/// Writes a whole file in the place of the one with this name.
pub fn put(folder: &Path, name: &str, content: &[u8], mode: u32) -> io::Result<()> {
    let new = write(folder, content, mode)?;
    fs::rename(&new, folder.join(name)).inspect_err(|_| drop(fs::remove_file(&new)))?;
    save_names(folder)
}

/// Puts a new certificate into use. If the one before it is good, it is kept.
///
/// The order counts. The new one is whole and on the disk before anything else is touched, so a full
/// disk changes nothing. Then the one before gets its new name, and only then the new one gets the
/// name of the current one. So wherever this is cut off, one of the two is good, and a front that
/// starts takes that one.
pub fn replace(folder: &Path, content: &[u8], is_good: bool) -> io::Result<()> {
    let new = write(folder, content, FOR_THE_FRONT)?;
    let current = folder.join(CURRENT);
    let kept = if is_good {
        fs::rename(&current, folder.join(PREVIOUS))
    } else {
        Ok(())
    };
    let replaced = kept.and_then(|()| fs::rename(&new, &current));
    replaced.inspect_err(|_| drop(fs::remove_file(&new)))?;
    save_names(folder)
}

#[cfg(test)]
mod tests {
    use std::{
        io::Read,
        sync::atomic::{AtomicBool, Ordering},
        thread,
    };

    use tempfile::TempDir;

    use super::*;

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn text(folder: &Path, name: &str) -> String {
        fs::read_to_string(folder.join(name)).unwrap()
    }

    /// What somebody reads who has opened a file before.
    fn rest(mut file: File) -> String {
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    }

    #[test]
    fn a_file_takes_the_place_of_the_one_before_with_its_own_mode() {
        let folder = TempDir::new().unwrap();
        let folder = folder.path();
        // Left by a program that was cut off, with a mode that nobody wants.
        fs::write(folder.join(NEW), "half").unwrap();
        for (content, mode) in [
            ("first", FOR_NOBODY_ELSE),
            ("second", FOR_THE_FRONT),
            ("third", FOR_EVERYBODY),
        ] {
            put(folder, "file", content.as_bytes(), mode).unwrap();
            assert_eq!(text(folder, "file"), content);
            let about = fs::metadata(folder.join("file")).unwrap();
            assert_eq!(about.permissions().mode() & 0o7777, mode, "{content}");
            assert_eq!(names(folder), ["file"]);
        }
        // Whoever reads the old one just now reads it to its end.
        let old = File::open(folder.join("file")).unwrap();
        put(folder, "file", b"fourth", FOR_EVERYBODY).unwrap();
        assert_eq!(rest(old), "third");
    }

    #[test]
    fn what_cannot_be_written_leaves_nothing_behind() {
        let folder = TempDir::new().unwrap();
        let folder = folder.path();
        fs::create_dir(folder.join("file")).unwrap();
        fs::write(folder.join("file/in"), "").unwrap();
        assert!(put(folder, "file", b"new", FOR_EVERYBODY).is_err());
        assert_eq!(names(folder), ["file"]);
        assert!(put(&folder.join("none"), "file", b"new", FOR_EVERYBODY).is_err());
        // The one before cannot be kept, so it stays in use, and the new one goes.
        fs::write(folder.join(CURRENT), "one").unwrap();
        fs::rename(folder.join("file"), folder.join(PREVIOUS)).unwrap();
        assert!(replace(folder, b"two", true).is_err());
        assert_eq!(names(folder), [CURRENT, PREVIOUS]);
        assert_eq!(text(folder, CURRENT), "one");
    }

    #[test]
    fn a_good_one_is_kept_and_another_one_is_not() {
        let folder = TempDir::new().unwrap();
        let folder = folder.path();
        replace(folder, b"one", false).unwrap();
        assert_eq!(names(folder), [CURRENT]);
        replace(folder, b"two", true).unwrap();
        assert_eq!(
            (text(folder, PREVIOUS), text(folder, CURRENT)),
            ("one".into(), "two".into())
        );
        let old = File::open(folder.join(CURRENT)).unwrap();
        replace(folder, b"three", false).unwrap();
        assert_eq!(rest(old), "two");
        assert_eq!(
            (text(folder, PREVIOUS), text(folder, CURRENT)),
            ("one".into(), "three".into())
        );
        assert_eq!(names(folder), [CURRENT, PREVIOUS]);
    }

    /// Whoever starts at any moment looks for the current one first, and then for the one before.
    #[test]
    fn at_every_moment_one_of_the_two_is_there_and_whole() {
        let folder = TempDir::new().unwrap();
        let folder = folder.path();
        let content = |n: usize| format!("{n:09}").repeat(1000);
        let is_whole = |text: &str| {
            let first = text.get(..9).unwrap_or("none");
            text.len() == 9000 && text == first.repeat(1000)
        };
        replace(folder, content(0).as_bytes(), false).unwrap();
        let is_done = AtomicBool::new(false);
        thread::scope(|scope| {
            let looks = scope.spawn(|| {
                let mut looks = 0;
                while !is_done.load(Ordering::Relaxed) {
                    let found = fs::read_to_string(folder.join(CURRENT));
                    let found = found.or_else(|_| fs::read_to_string(folder.join(PREVIOUS)));
                    assert!(is_whole(&found.unwrap()));
                    looks += 1;
                }
                looks
            });
            for n in 1..60 {
                // If the other thread has failed, this one ends as well.
                if looks.is_finished() {
                    break;
                }
                replace(folder, content(n).as_bytes(), true).unwrap();
            }
            is_done.store(true, Ordering::Relaxed);
            assert!(looks.join().unwrap() > 0);
        });
    }
}
