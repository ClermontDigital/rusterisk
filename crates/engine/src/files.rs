//! The files of the engine. After a power cut, each of them is either as it was before a change or
//! as it is after it.

use std::{
    fs::{File, TryLockError},
    io::{self, Read, Write as _},
    os::fd::{AsFd, OwnedFd},
    path::Path,
    sync::Arc,
};

use rustix::{
    fs::{
        AtFlags, CWD, Dir, FileType, Mode, OFlags, fchmod, fstatvfs, mkdirat, openat, renameat,
        statat, unlinkat,
    },
    io::{Errno, pwrite},
};
use serde::{Serialize, de::DeserializeOwned};
use tracing::warn;
use types::FileSum;

use self::reserve::with_reserve;

#[cfg(test)]
pub mod made_up;
pub mod reserve;

/// The single steps that every change is made of. Tests can let the power fail between any two of
/// them.
///
/// Each path is one in the folder of the engine, such as `sites/1/current.json`. The folder itself
/// is the empty one.
///
/// Copies are the same disk.
pub trait Files: Clone + Send + 'static {
    /// `None`: there is no such file. One with more than `most` bytes takes no memory.
    fn read(&self, path: &str, most: usize) -> io::Result<Option<Vec<u8>>>;

    /// Everything in a folder. Nothing if there is no such folder.
    fn names(&self, folder: &str) -> io::Result<Vec<String>>;

    /// Makes an empty file. Fails if that name is taken.
    fn create(&self, path: &str) -> io::Result<()>;

    fn append(&self, path: &str, bytes: &[u8]) -> io::Result<()>;

    /// Puts these in the place of its first bytes.
    fn write_over(&self, path: &str, bytes: &[u8]) -> io::Result<()>;

    /// How many bytes it has. `None`: there is no such file, or it is something else.
    fn size(&self, path: &str) -> io::Result<Option<u64>>;

    /// From now on, a power cut does not change this file, or which names are in this folder.
    fn save(&self, path: &str) -> io::Result<()>;

    /// Within one folder. Whatever had the new name is gone.
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;

    /// Goes well if there is no such file.
    fn remove(&self, path: &str) -> io::Result<()>;

    /// Goes well if there is one already.
    fn make_folder(&self, path: &str) -> io::Result<()>;

    /// Goes well if there is no such folder, and fails if there is something in it.
    fn remove_folder(&self, path: &str) -> io::Result<()>;

    /// How many more bytes the disk has room for, whoever takes them.
    fn free(&self) -> io::Result<u64>;
}

/// The folder on the disk. No other engine can use it at the same time.
#[derive(Debug, Clone)]
pub struct Folder {
    /// If there is none, everything that is done with it fails for this reason.
    root: Result<Arc<OwnedFd>, Errno>,
    rights: Rights,
    /// Locked for as long as it is open. `None`: the system cannot do that here.
    _lock: Option<Arc<File>>,
}

/// Another engine has the folder, or the socket.
#[derive(Debug)]
pub struct InUse;

const LOCK: &str = "lock";
/// Without `NONBLOCK`, whoever opens a pipe waits until somebody writes into it.
const ANY: OFlags = OFlags::NOFOLLOW
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);
const A_FOLDER: OFlags = ANY.union(OFlags::RDONLY).union(OFlags::DIRECTORY);
const OWNER_ONLY: Mode = Mode::RUSR.union(Mode::WUSR);
const FOLDER_OF_OWNER: Mode = Mode::RWXU;

/// Who can read what the engine writes.
#[derive(Debug, Clone, Copy)]
struct Rights {
    file: Mode,
    folder: Mode,
}

const FOR_THE_ENGINE: Rights = Rights {
    file: OWNER_ONLY,
    folder: FOLDER_OF_OWNER,
};
/// The group is that of the folder, because Linux hands it down with the bit that says so. A folder
/// that gets its rights again would lose that bit, so nothing here sets them twice.
const FOR_THE_GROUP: Rights = Rights {
    file: OWNER_ONLY.union(Mode::RGRP),
    folder: FOLDER_OF_OWNER.union(Mode::RGRP).union(Mode::XGRP),
};

impl Folder {
    /// The engine also has to work without it, so only another engine makes this fail.
    pub fn open(path: &Path) -> Result<Self, InUse> {
        let folder = path.display();
        let root = open_root(path);
        let rights = FOR_THE_ENGINE;
        let Ok(opened) = &root else {
            return Ok(Self {
                root,
                rights,
                _lock: None,
            });
        };
        if let Err(error) = fchmod(opened, FOLDER_OF_OWNER) {
            warn!(%folder, %error, "others may be able to read what the engine keeps");
        }
        let lock = keep_others_out(path, lock(opened, Path::new(LOCK)))?;
        let lock = lock.map(Arc::new);
        Ok(Self {
            root,
            rights,
            _lock: lock,
        })
    }

    /// One that the server reads. Whoever has made it says which group that is. Only the engine that
    /// has the other folder uses it, so there is no lock.
    pub fn open_for_group(path: &Path) -> Self {
        Self {
            root: open_root(path),
            rights: FOR_THE_GROUP,
            _lock: None,
        }
    }

    /// Opens the folder that a file is in, and gives the name that it has there. Looks at each
    /// folder on the way by itself, because `NOFOLLOW` is only about the last name of a path.
    fn find<'a>(&self, path: &'a str) -> Result<(OwnedFd, &'a str), Errno> {
        let root = self.root.as_ref().map_err(|error| *error)?;
        let mut folder = openat(root, ".", A_FOLDER, Mode::empty())?;
        let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
        for next in folders.split('/').filter(|next| !next.is_empty()) {
            folder = openat(folder, next, A_FOLDER, Mode::empty())?;
        }
        Ok((folder, if name.is_empty() { "." } else { name }))
    }

    fn open_file(&self, path: &str, how: OFlags) -> Result<File, Errno> {
        let (folder, name) = self.find(path)?;
        openat(folder, name, how | ANY, self.rights.file).map(File::from)
    }
}

fn open_root(path: &Path) -> Result<Arc<OwnedFd>, Errno> {
    openat(CWD, path, A_FOLDER, Mode::empty()).map(Arc::new)
}

/// Nobody else opens this socket as long as this file is open. A disk can take so long that the
/// engine goes on without an answer about its folder, and the socket is not on that disk. `None`:
/// the system cannot do that here.
pub fn lock_beside(socket: &Path) -> Result<Option<File>, InUse> {
    let mut path = socket.as_os_str().to_owned();
    path.push(".lock");
    keep_others_out(socket, lock(CWD, Path::new(&path)))
}

/// Without a lock, the engine still has to work.
fn keep_others_out(place: &Path, lock: Result<File, TryLockError>) -> Result<Option<File>, InUse> {
    match lock {
        Ok(lock) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Err(InUse),
        Err(TryLockError::Error(error)) => {
            warn!(place = %place.display(), %error, "cannot keep other engines out");
            Ok(None)
        }
    }
}

fn lock(folder: impl AsFd, path: &Path) -> Result<File, TryLockError> {
    let open = |how| openat(folder.as_fd(), path, how | ANY, OWNER_ONLY);
    // The first one fails on a disk that can only be read.
    let lock = open(OFlags::RDWR | OFlags::CREATE).or_else(|_| open(OFlags::RDONLY));
    let lock = lock.map_err(|error| TryLockError::Error(error.into()))?;
    let lock = File::from(lock);
    lock.try_lock().map(|()| lock)
}

impl Files for Folder {
    fn read(&self, path: &str, most: usize) -> io::Result<Option<Vec<u8>>> {
        let file = match self.open_file(path, OFlags::RDONLY) {
            Err(Errno::NOENT) => return Ok(None),
            file => file?,
        };
        let found = file.metadata()?;
        if !found.is_file() {
            return Err(io::Error::other("it is not a file"));
        }
        let too_long = || io::Error::other(format!("it is longer than {most} bytes"));
        let length = usize::try_from(found.len()).map_err(|_| too_long())?;
        if length > most {
            return Err(too_long());
        }
        // Not more than there were a moment ago, however fast it grows.
        let mut bytes = Vec::with_capacity(length);
        file.take(found.len()).read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    fn names(&self, folder: &str) -> io::Result<Vec<String>> {
        let (parent, name) = match self.find(folder) {
            Err(Errno::NOENT) => return Ok(Vec::new()),
            found => found?,
        };
        let folder = match openat(parent, name, A_FOLDER, Mode::empty()) {
            Err(Errno::NOENT) => return Ok(Vec::new()),
            folder => folder?,
        };
        let mut names = Vec::new();
        for found in Dir::read_from(folder)? {
            // What is not UTF-8 is not ours.
            let found = found?;
            let name = found.file_name().to_str().ok();
            let name = name.filter(|name| ![".", ".."].contains(name));
            names.extend(name.map(Into::into));
        }
        Ok(names)
    }

    fn create(&self, path: &str) -> io::Result<()> {
        let how = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL;
        self.open_file(path, how)?;
        Ok(())
    }

    fn append(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let how = OFlags::WRONLY | OFlags::APPEND;
        self.open_file(path, how)?.write_all(bytes)
    }

    fn write_over(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let file = self.open_file(path, OFlags::WRONLY)?;
        match pwrite(&file, bytes, 0)? {
            written if written == bytes.len() => Ok(()),
            _ => Err(io::ErrorKind::WriteZero.into()),
        }
    }

    fn size(&self, path: &str) -> io::Result<Option<u64>> {
        let found = self
            .find(path)
            .and_then(|(folder, name)| statat(folder, name, AtFlags::SYMLINK_NOFOLLOW));
        match found {
            Ok(found) if FileType::from_raw_mode(found.st_mode) == FileType::RegularFile => {
                Ok(u64::try_from(found.st_size).ok())
            }
            Ok(_) | Err(Errno::NOENT) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn save(&self, path: &str) -> io::Result<()> {
        self.open_file(path, OFlags::RDONLY)?.sync_all()
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let ((from_folder, from), (to_folder, to)) = (self.find(from)?, self.find(to)?);
        Ok(renameat(from_folder, from, to_folder, to)?)
    }

    fn remove(&self, path: &str) -> io::Result<()> {
        let (folder, name) = self.find(path)?;
        match unlinkat(folder, name, AtFlags::empty()) {
            Err(Errno::NOENT) => Ok(()),
            removed => Ok(removed?),
        }
    }

    fn make_folder(&self, path: &str) -> io::Result<()> {
        let (folder, name) = self.find(path)?;
        match mkdirat(folder, name, self.rights.folder) {
            Err(Errno::EXIST) => Ok(()),
            made => Ok(made?),
        }
    }

    fn remove_folder(&self, path: &str) -> io::Result<()> {
        let (folder, name) = self.find(path)?;
        match unlinkat(folder, name, AtFlags::REMOVEDIR) {
            Err(Errno::NOENT) => Ok(()),
            removed => Ok(removed?),
        }
    }

    fn free(&self) -> io::Result<u64> {
        let root = self.root.as_ref().map_err(|error| *error)?;
        let disk = fstatvfs(root)?;
        Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
    }
}

/// Puts this content in the place of the old one, or fails and leaves the old one there. If only
/// the last step fails, either of them can be there after a power cut.
pub fn replace(files: &impl Files, path: &str, content: &[u8]) -> io::Result<()> {
    let new = format!("{path}.new");
    let sum = FileSum::of(content).to_string();
    let bytes = [sum.as_bytes(), b"\n", content].concat();
    let write = || {
        make_folders(files, path)?;
        // An earlier attempt can have left one behind.
        files.remove(&new)?;
        files.create(&new)?;
        files.append(&new, &bytes)?;
        files.save(&new)?;
        files.rename(&new, path)?;
        save_name(files, path)
    };
    with_reserve(files, || {
        write().inspect_err(|_| {
            // It would only take space, which may be what was missing.
            let _ = files.remove(&new);
        })
    })
}

/// Gives a file another name in the same folder, and whatever had that name is gone. Goes well if
/// there is no such file: maybe the last attempt has only failed to save the new name.
pub fn rename(files: &impl Files, from: &str, to: &str) -> io::Result<()> {
    match files.rename(from, to) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        renamed => renamed?,
    }
    save_name(files, to)
}

/// Makes the folders that this file belongs in, if they are not there yet.
pub fn make_folders(files: &impl Files, path: &str) -> io::Result<()> {
    let mut ends = path.match_indices('/').map(|(end, _)| end);
    ends.try_for_each(|end| files.make_folder(path.get(..end).unwrap_or_default()))
}

/// From now on, a power cut leaves this name where it is. Its folders can be new as well.
pub fn save_name(files: &impl Files, path: &str) -> io::Result<()> {
    let mut folder = path;
    while !folder.is_empty() {
        folder = parent(folder);
        files.save(folder)?;
    }
    Ok(())
}

/// The folder that this is in.
fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// What `replace` has written. Fails if it has changed since then.
pub fn read(files: &impl Files, path: &str, most: usize) -> io::Result<Option<Vec<u8>>> {
    let Some(mut bytes) = files.read(path, most.saturating_add(FIRST_LINE))? else {
        return Ok(None);
    };
    let parts = bytes.split_at_checked(FIRST_LINE);
    let is_other = |(line, content): (&[u8], &[u8])| {
        let sum = FileSum::of(content).to_string();
        line.strip_suffix(b"\n") != Some(sum.as_bytes())
    };
    if parts.is_none_or(is_other) {
        return Err(io::Error::other("it is damaged"));
    }
    bytes.drain(..FIRST_LINE);
    Ok(Some(bytes))
}

pub fn replace_json(files: &impl Files, path: &str, value: &impl Serialize) -> io::Result<()> {
    replace(files, path, &serde_json::to_vec(value)?)
}

/// Quotes nothing from the file when it fails, except names of fields.
pub fn read_json<T: DeserializeOwned>(
    files: &impl Files,
    path: &str,
    most: usize,
) -> io::Result<Option<T>> {
    let read = |json: Vec<u8>| {
        serde_json::from_slice(&json).map_err(|error| io::Error::other(link::explain(&error)))
    };
    self::read(files, path, most)?.map(read).transpose()
}

/// In front of each content is its sum, with 64 digits.
const FIRST_LINE: usize = 65;

#[cfg(test)]
mod tests;
