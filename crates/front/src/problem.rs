//! The one file that the front writes: what is wrong with its certificate, and when the one in
//! use ends. The server reads it, for the status and for mails. `preface` has its form.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use preface::problem::{self as form, Entry, Problems};
use rustix::fs::{Mode, OFlags};

use crate::certificates::Look;

const FILE: &str = "problem";
/// It is written under this name, and given its own when it is whole.
const NEW: &str = "problem.new";

/// How a client has refused our certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    UnknownRoot,
    Expired,
    Bad,
}

/// How often since the front started, and the second since 1970 of the last time.
#[derive(Debug, Default, Clone, Copy)]
struct Counted {
    times: u64,
    last: u64,
}

impl Counted {
    fn again(&mut self, now: u64) {
        self.times += 1;
        self.last = now;
    }

    fn entry(self) -> Option<Entry> {
        let Self { times, last } = self;
        (times > 0).then_some(Entry {
            count: times,
            second: last,
        })
    }
}

#[derive(Debug, Default)]
struct Counts {
    nothing: Counted,
    nothing_now: bool,
    refused: Counted,
    refused_now: bool,
    unknown_root: Counted,
    expired: Counted,
    bad: Counted,
    ends: Option<u64>,
}

/// What the front has to say. Connections and the look at the certificates both add to it.
#[derive(Default)]
pub struct Problem {
    counts: Mutex<Counts>,
}

impl Problem {
    fn counts(&self) -> MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A client has refused our certificate. Any stranger can do that, so it is a hint and no
    /// more.
    pub fn client_refused(&self, refusal: Refusal, now: u64) {
        let mut counts = self.counts();
        let counted = match refusal {
            Refusal::UnknownRoot => &mut counts.unknown_root,
            Refusal::Expired => &mut counts.expired,
            Refusal::Bad => &mut counts.bad,
        };
        counted.again(now);
    }

    /// What a look at the folder of certificates has found.
    pub fn looked(&self, look: &Look, now: u64) {
        let mut counts = self.counts();
        if look.no_certificate && !counts.nothing_now {
            counts.nothing.again(now);
        }
        if look.refused_anew {
            counts.refused.again(now);
        }
        counts.nothing_now = look.no_certificate;
        counts.refused_now = look.refused;
        counts.ends = look.ends;
    }

    /// The whole file as it stands now.
    pub fn text(&self) -> String {
        let counts = self.counts();
        form::write(&Problems {
            // These two are there only while they are true. The second is said for every
            // `current.pem` that is there and is not what is shown, whatever is wrong with it:
            // its chain, its key, its name or the file itself. Its count goes up when the file
            // or the reason changes, and not at each look.
            no_certificate: counts.nothing.entry().filter(|_| counts.nothing_now),
            current_refused: counts.refused.entry().filter(|_| counts.refused_now),
            phone_unknown_root: counts.unknown_root.entry(),
            phone_expired: counts.expired.entry(),
            phone_bad_certificate: counts.bad.entry(),
            ends: counts.ends.map(|second| Entry { count: 1, second }),
        })
    }
}

/// Writes the file, when it has something else to say than the last time.
pub struct Writer {
    file: PathBuf,
    new: PathBuf,
    written: Option<String>,
    failed: bool,
}

fn put(new: &Path, file: &Path, text: &str) -> io::Result<()> {
    // Never through a link that somebody has laid there.
    let flags =
        OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    // The server is another user, and has to read it.
    let mode = Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::ROTH;
    let mut whole = File::from(rustix::fs::open(new, flags, mode)?);
    whole.write_all(text.as_bytes())?;
    drop(whole);
    // So nobody ever reads half a file.
    fs::rename(new, file)
}

impl Writer {
    pub fn new(folder: &Path) -> Self {
        Self {
            file: folder.join(FILE),
            new: folder.join(NEW),
            written: None,
            failed: false,
        }
    }

    /// Writes the file if it differs from what was written last. If that fails, it gives a line
    /// for the log the first time, and tries again at the next call.
    pub fn write(&mut self, text: String) -> Option<String> {
        if self.written.as_ref() == Some(&text) {
            return None;
        }
        match put(&self.new, &self.file, &text) {
            Ok(()) => {
                self.written = Some(text);
                self.failed = false;
                None
            }
            Err(error) => {
                let first = !self.failed;
                self.failed = true;
                // Where it lies is a setting, and the log holds no words but ours.
                first.then(|| format!("the file about the certificate cannot be written: {error}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt, symlink};

    use tempfile::TempDir;

    use super::*;

    fn look(no_certificate: bool, refused: bool, refused_anew: bool, ends: Option<u64>) -> Look {
        Look {
            shown: None,
            no_certificate,
            refused,
            refused_anew,
            ends,
            says: Vec::new(),
        }
    }

    #[test]
    fn it_says_what_is_wrong_while_it_is_wrong_and_what_phones_refused_for_good() {
        let problem = Problem::default();
        assert_eq!(problem.text(), "");
        problem.looked(&look(false, false, false, Some(1_805_893_509)), 100);
        assert_eq!(problem.text(), "ends 1 1805893509\n");

        // A new file is refused, and another one after it.
        problem.looked(&look(false, true, true, Some(1_805_893_509)), 200);
        problem.looked(&look(false, true, false, Some(1_805_893_509)), 201);
        assert_eq!(problem.text(), "current_refused 1 200\nends 1 1805893509\n");
        problem.looked(&look(false, true, true, Some(1_805_893_509)), 300);
        assert_eq!(problem.text(), "current_refused 2 300\nends 1 1805893509\n");
        // A good one comes. The count stays for the next time.
        problem.looked(&look(false, false, false, Some(1_900_000_000)), 400);
        assert_eq!(problem.text(), "ends 1 1900000000\n");
        problem.looked(&look(false, true, true, Some(1_900_000_000)), 500);
        assert_eq!(problem.text(), "current_refused 3 500\nends 1 1900000000\n");

        // Clients that refuse are counted by their reason, and stay.
        problem.client_refused(Refusal::UnknownRoot, 600);
        problem.client_refused(Refusal::UnknownRoot, 601);
        problem.client_refused(Refusal::Expired, 602);
        problem.client_refused(Refusal::Bad, 603);
        problem.looked(&look(false, false, false, Some(1_900_000_000)), 700);
        let phones = "phone_unknown_root 2 601\nphone_expired 1 602\nphone_bad_certificate 1 603\n";
        assert_eq!(problem.text(), format!("{phones}ends 1 1900000000\n"));

        // Nothing to show is counted when it begins, and is there while it lasts.
        let problem = Problem::default();
        problem.looked(&look(true, true, true, None), 10);
        problem.looked(&look(true, true, false, None), 11);
        assert_eq!(
            problem.text(),
            "no_certificate 1 10\ncurrent_refused 1 10\n"
        );
        problem.looked(&look(false, false, false, Some(5)), 12);
        assert_eq!(problem.text(), "ends 1 5\n");
        problem.looked(&look(true, false, false, None), 13);
        assert_eq!(problem.text(), "no_certificate 2 13\n");
        // And whoever reads the file takes it.
        let read = form::read(problem.text().as_bytes()).unwrap();
        let entry = Entry {
            count: 2,
            second: 13,
        };
        assert_eq!(read.no_certificate, Some(entry));
    }

    #[test]
    fn the_file_is_whole_at_every_moment_and_written_only_when_it_changes() {
        let folder = TempDir::new().unwrap();
        let file = folder.path().join(FILE);
        let mut writer = Writer::new(folder.path());
        // Also an empty one is written, so that nothing of an earlier front stays.
        fs::write(&file, "ends 1 1\n").unwrap();
        assert_eq!(writer.write(String::new()), None);
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
        assert_eq!(writer.write("ends 1 2\n".into()), None);
        assert_eq!(fs::read_to_string(&file).unwrap(), "ends 1 2\n");
        // It is a new file each time, never one that changes under a reader.
        let first = fs::metadata(&file).unwrap().ino();
        assert_eq!(writer.write("ends 1 2\n".into()), None);
        assert_eq!(fs::metadata(&file).unwrap().ino(), first);
        assert_eq!(writer.write("ends 1 3\n".into()), None);
        assert_ne!(fs::metadata(&file).unwrap().ino(), first);
        assert!(!folder.path().join(NEW).exists());
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o644);

        // It does not write through a link.
        let elsewhere = folder.path().join("elsewhere");
        fs::write(&elsewhere, "untouched").unwrap();
        symlink(&elsewhere, folder.path().join(NEW)).unwrap();
        let said = writer.write("ends 1 4\n".into()).unwrap();
        assert!(said.contains("cannot be written"), "{said}");
        assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "untouched");
        assert_eq!(fs::read_to_string(&file).unwrap(), "ends 1 3\n");
        // It says so once, and writes when it can again.
        assert_eq!(writer.write("ends 1 4\n".into()), None);
        fs::remove_file(folder.path().join(NEW)).unwrap();
        assert_eq!(writer.write("ends 1 4\n".into()), None);
        assert_eq!(fs::read_to_string(&file).unwrap(), "ends 1 4\n");
    }
}
