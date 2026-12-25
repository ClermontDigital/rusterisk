//! The journal on the disk. Only the thread of the disk uses this.
//!
//! Each store has a folder of files with up to a thousand entries. An entry is a line: its sum, and
//! then what the server gets. Whatever a fault does to one line, the others can still be read.

use std::{collections::VecDeque, io, sync::Mutex, time::Duration};

use link::{Entry, Event, Store};
use serde::{Deserialize, de::IgnoredAny};
use tracing::{error, info, warn};
use types::{FileSum, JournalId, Random, Timestamp, limits::JOURNAL_ENTRIES};

use super::{Book, Each, Left, Name, Page, Past, RESERVED, STORES, Saved, open};
use crate::files::{
    self, Files,
    reserve::{self, with_reserve},
};

const NAMES: &str = "journal-id";
const NAMES_BYTES: usize = 64 * 1024;
const ENDING: &str = ".jsonl";
/// One file gets no more once it has so many entries or bytes.
const FILE_ENTRIES: usize = 1_000;
const FILE_BYTES: usize = 1024 * 1024;
/// The last entry can go beyond that.
const READ_BYTES: usize = 2 * FILE_BYTES;
const SUM_DIGITS: usize = 16;
/// Far beyond any number that is ever given, and still one that every database can have.
const LAST_NUMBER: u64 = 1 << 53;
/// So long may someone who has called for help be called back. Counted from the start or the last
/// entry, because the clock can be wrong.
const EMERGENCY_STAYS: Duration = Duration::from_secs(24 * 60 * 60);
const TRY_AGAIN: Duration = Duration::from_secs(10);

/// One file. Its name is the number of its first entry.
#[derive(Clone, Copy)]
struct Part {
    first: u64,
    last: u64,
    entries: usize,
    bytes: usize,
    /// More can be added.
    is_open: bool,
    /// Not before this, counted from the start of the engine.
    goes_at: Duration,
}

impl Part {
    fn new(first: u64) -> Self {
        Self {
            first,
            last: first,
            entries: 0,
            bytes: 0,
            is_open: true,
            goes_at: Duration::ZERO,
        }
    }

    fn has_room(&self) -> bool {
        self.is_open && self.entries < FILE_ENTRIES && self.bytes < FILE_BYTES
    }
}

pub struct Shelf<F> {
    files: F,
    parts: Each<Vec<Part>>,
    /// When to do again what has failed.
    again: Option<Duration>,
    /// It has said that it cannot write, and not yet that it can again.
    is_behind: bool,
    /// What has failed was a call for help itself.
    help_fails: bool,
    /// There was a reserve. When it is gone, the disk is full, and what is left belongs to a new
    /// site and to whoever calls for help.
    has_reserve: bool,
}

fn folder(store: Store) -> &'static str {
    match store {
        Store::Calls => "journal",
        Store::Emergency => "emergency",
        Store::Lines => "lines",
    }
}

fn path(store: Store, first: u64) -> String {
    let folder = folder(store);
    format!("{folder}/{first:020}{ENDING}")
}

fn number(name: &str) -> Option<u64> {
    let digits = name.strip_suffix(ENDING)?;
    let is_ours = digits.len() == 20 && digits.bytes().all(|byte| byte.is_ascii_digit());
    let number = digits.parse().ok().filter(|_| is_ours);
    number.filter(|number| *number <= LAST_NUMBER)
}

fn sum(json: &[u8]) -> String {
    let mut sum = FileSum::of(json).to_string();
    sum.truncate(SUM_DIGITS);
    sum
}

fn line(page: &Page) -> Vec<u8> {
    [sum(&page.json).as_bytes(), b" ", &*page.json, b"\n"].concat()
}

/// What `line` has made. Nothing else is one of our entries.
fn read_line(store: Store, line: &[u8]) -> Option<Page> {
    #[derive(Deserialize)]
    enum Outer {
        Journal {
            store: Store,
            seq: u64,
            #[serde(rename = "at")]
            _at: Timestamp,
            #[serde(rename = "entry")]
            _entry: IgnoredAny,
        },
    }
    let (its_sum, json) = line.split_at_checked(SUM_DIGITS)?;
    let json = json.strip_prefix(b" ")?;
    if its_sum != sum(json).as_bytes() {
        return None;
    }
    let Outer::Journal {
        store: its, seq, ..
    } = serde_json::from_slice(json).ok()?;
    let is_ours = its == store && (1..=LAST_NUMBER).contains(&seq);
    is_ours.then(|| Page {
        seq,
        json: json.into(),
    })
}

/// Everything in a file that can be read, and whether that is all of it.
fn read_lines(store: Store, bytes: &[u8]) -> (Vec<Page>, bool) {
    let mut is_whole = true;
    let pages = bytes
        .split_inclusive(|byte| *byte == b'\n')
        .filter_map(|line| {
            // A line without an end was written when the power failed.
            let line = line.strip_suffix(b"\n");
            let page = line.and_then(|line| read_line(store, line));
            is_whole &= page.is_some();
            page
        });
    let pages = pages.collect();
    (pages, is_whole)
}

/// All files of a store, all entries in them, and whether each file could be read. Whatever is wrong
/// with one, the others count.
fn read_store(files: &impl Files, store: Store) -> (Vec<Part>, Vec<Page>, bool) {
    let folder = folder(store);
    let mut has_all = true;
    let names = files.names(folder).unwrap_or_else(|error| {
        warn!(folder, %error, "a folder of the journal cannot be read");
        has_all = false;
        Vec::new()
    });
    let mut firsts: Vec<u64> = names.iter().filter_map(|name| number(name)).collect();
    firsts.sort_unstable();
    let (mut parts, mut all) = (Vec::new(), Vec::new());
    for first in firsts {
        let file = path(store, first);
        let mut is_read = true;
        let read = files.read(&file, READ_BYTES).unwrap_or_else(|error| {
            warn!(file, %error, "a file of the journal cannot be read");
            is_read = false;
            None
        });
        has_all &= is_read;
        let (mut pages, is_whole) = read_lines(store, &read.unwrap_or_default());
        if !is_whole {
            warn!(file, "some entries of the journal cannot be read");
        }
        parts.push(Part {
            last: pages.iter().map(|page| page.seq).fold(first, u64::max),
            // What this run adds stays apart from what it has found.
            is_open: false,
            // Nobody knows what the server has of a file that cannot be read, or how much is in it.
            // So only enough newer entries can remove it.
            entries: if is_read { pages.len() } else { FILE_ENTRIES },
            goes_at: match is_read {
                true => stays(store, Duration::ZERO),
                false => Duration::MAX,
            },
            ..Part::new(first)
        });
        all.append(&mut pages);
    }
    // After a write that has failed, the same entry can be there twice.
    all.sort_by_key(|page| page.seq);
    all.dedup_by_key(|page| page.seq);
    (parts, all, has_all)
}

/// What the exchange can read of these. An entry of a newer engine is only for the server.
fn attempts(pages: &[Page]) -> Vec<(Timestamp, Entry)> {
    let too_many = pages.len().saturating_sub(JOURNAL_ENTRIES);
    let read = |page: &Page| match serde_json::from_slice(&page.json) {
        Ok(Event::Journal { at, entry, .. }) => Some((at, entry)),
        _ => None,
    };
    pages.iter().skip(too_many).filter_map(read).collect()
}

fn stays(store: Store, now: Duration) -> Duration {
    match store {
        Store::Emergency => now.saturating_add(EMERGENCY_STAYS),
        Store::Calls | Store::Lines => Duration::ZERO,
    }
}

impl<F: Files> Shelf<F> {
    /// Reads what is there, and reserves numbers for this run.
    pub fn open(files: F, random: &mut dyn Random) -> (Self, Past) {
        let read = files::read_json(&files, NAMES, NAMES_BYTES).unwrap_or_else(|error| {
            error!(file = NAMES, %error, "a file of the journal cannot be read");
            None
        });
        let read: Option<Saved> = read.filter(|saved: &Saved| !saved.names.is_empty());
        let (mut pages, mut has_all) = (Each::default(), true);
        let parts = Each::new(|store| {
            let (parts, found, is_all) = read_store(&files, store);
            has_all &= is_all;
            *pages.get_mut(store) = found;
            parts
        });
        let highest = |store| parts.get(store).iter().map(|part: &Part| part.last).max();
        let found = Each::new(|store| highest(store).unwrap_or_default());
        let is_new = read.is_none();
        let has_files = STORES.into_iter().any(|it| !parts.get(it).is_empty());
        // Nobody knows under which name the entries were that are there. So they stay where they
        // are.
        let mut saved = read.unwrap_or_else(|| Saved {
            names: vec![Name {
                id: JournalId::generate(random),
                from: Each::new(|store| found.get(store).saturating_add(1)),
            }],
            reserved: found.clone(),
            seen: found.clone(),
            lost_by_store: Each::default(),
            left: Left::default(),
        });
        let attempts = attempts(&pages.emergency);
        let last = Each::new(|store| *found.get(store).max(saved.reserved.get(store)));
        let mut too_many = Each::default();
        let unseen = Each::new(|store| {
            let seen = *saved.seen.get(store);
            let pages = pages.get_mut(store).drain(..);
            let mut unseen: VecDeque<_> = pages.filter(|page| page.seq > seen).collect();
            let first = unseen.len().saturating_sub(JOURNAL_ENTRIES);
            unseen.drain(..first);
            *too_many.get_mut(store) = u64::try_from(first).unwrap_or(u64::MAX);
            unseen
        });
        saved.reserved = Each::new(|store| last.get(store).saturating_add(RESERVED));
        let mut again = None;
        if let Err(error) = files::replace_json(&files, NAMES, &saved) {
            error!(%error, "the engine cannot write its journal to the disk. It tries again");
            again = Some(TRY_AGAIN);
            // So the first entry gets a new name, and that one waits for the disk.
            saved.reserved = last.clone();
        }
        let past = Past {
            names: saved.names,
            is_new,
            last,
            reserved: saved.reserved,
            unseen,
            too_many,
            attempts,
            lost: saved.lost_by_store,
            leaves_some: !has_all || (is_new && has_files),
            left: saved.left,
        };
        let shelf = Self {
            files,
            parts,
            again,
            is_behind: again.is_some(),
            help_fails: false,
            has_reserve: false,
        };
        (shelf, past)
    }

    /// When to call `catch_up` although nothing is new, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        self.again
    }

    /// The disk has no room for one.
    pub fn reserve_is_gone(&mut self) {
        self.has_reserve = true;
    }

    /// Writes everything that is not on the disk yet, and removes what nobody needs any more.
    pub fn catch_up(&mut self, book: &Mutex<Book>, now: Duration) {
        if self.again.is_some_and(|again| now < again) {
            // Whoever calls for help does not wait because something else has failed. What goes
            // wrong here is in the log already.
            if !self.help_fails {
                let last = open(book).last().emergency;
                let result = self.write_entries(book, Store::Emergency, last, now);
                self.help_fails = result.is_err();
            }
            return;
        }
        let result = self.write(book, now, false);
        self.again = result.is_err().then(|| now.saturating_add(TRY_AGAIN));
        match result {
            Err(error) if !self.is_behind => {
                self.is_behind = true;
                error!(%error, "the engine cannot write its journal to the disk. It tries again");
            }
            // What waits for room is not there yet.
            Ok(false) if self.is_behind => {
                self.is_behind = false;
                info!("the journal is on the disk again");
            }
            _ => {}
        }
    }

    /// Nothing comes any more.
    pub fn end(&mut self, book: &Mutex<Book>, now: Duration) {
        if let Err(error) = self.write(book, now, true) {
            error!(%error, "the last entries of the journal are not on the disk");
        }
        let missing = Each::new(|store| open(book).stores.get(store).unsaved.len());
        if missing != Each::default() {
            let Each {
                calls,
                emergency,
                lines,
            } = missing;
            error!(
                calls,
                emergency,
                lines,
                "the engine ends with entries that are not on its disk. Those that the server does \
                 not have either are lost"
            );
        }
    }

    /// Whatever goes wrong with one store, the others get their turn. Gives the first fault, or
    /// whether something waits until the disk has room.
    fn write(&mut self, book: &Mutex<Book>, now: Duration, is_last: bool) -> io::Result<bool> {
        // Whoever makes another entry asks for the next pass. If they counted here, calls that never
        // stop would keep a new site from the disk.
        let last = open(book).last();
        // Also if this fails, there can be numbers left that were reserved before.
        let mut results = vec![self.write_names(book, is_last).map(|()| false)];
        for store in STORES {
            let result = self.write_entries(book, store, *last.get(store), now);
            if store == Store::Emergency {
                self.help_fails = result.is_err();
            }
            results.push(result);
        }
        for store in STORES {
            results.push(self.remove_done(book, store, now).map(|()| false));
        }
        let mut results = results.into_iter();
        results.try_fold(false, |waits, result| Ok(waits | result?))
    }

    fn write_names(&self, book: &Mutex<Book>, has_to: bool) -> io::Result<()> {
        let saved = open(book).names_to_save(has_to);
        if let Some(saved) = saved {
            files::replace_json(&self.files, NAMES, &saved)?;
            open(book).have_saved_names(&saved);
        }
        Ok(())
    }

    /// Up to the number `last`. Gives whether they wait in memory, because the disk is full.
    fn write_entries(
        &mut self,
        book: &Mutex<Book>,
        store: Store,
        last: u64,
        now: Duration,
    ) -> io::Result<bool> {
        loop {
            let pages = open(book).unsaved(store, last, FILE_ENTRIES);
            let Some(first) = pages.first().map(|page| page.seq) else {
                return Ok(false);
            };
            let files = self.files.clone();
            let has_one = reserve::is_there(&files);
            self.has_reserve |= has_one;
            let is_full = self.has_reserve && !has_one;
            let mut append = || self.append(store, first, &pages, now);
            let saved = match store {
                Store::Emergency => with_reserve(&files, append)?,
                // The status says that the disk is full.
                Store::Calls | Store::Lines if is_full => return Ok(true),
                Store::Calls | Store::Lines => append()?,
            };
            open(book).have_saved(store, saved);
        }
    }

    /// Adds as many of these as there is room for in one file, and gives the number of the last.
    fn append(
        &mut self,
        store: Store,
        first: u64,
        pages: &[Page],
        now: Duration,
    ) -> io::Result<u64> {
        let (files, parts) = (&self.files, self.parts.get_mut(store));
        let old = parts.pop_if(|part| part.has_room());
        let mut part = old.unwrap_or_else(|| Part::new(first));
        let mut bytes = Vec::new();
        for page in pages {
            if !part.has_room() {
                break;
            }
            let line = line(page);
            part.entries = part.entries.saturating_add(1);
            part.bytes = part.bytes.saturating_add(line.len());
            part.last = page.seq;
            bytes.extend(line);
        }
        let path = path(store, part.first);
        let write = || -> io::Result<()> {
            if old.is_none() {
                files::make_folders(files, &path)?;
                // An earlier attempt can have left one behind.
                files.remove(&path)?;
                files.create(&path)?;
            }
            files.append(&path, &bytes)?;
            files.save(&path)?;
            if old.is_none() {
                files::save_name(files, &path)?;
            }
            Ok(())
        };
        if let Err(error) = write() {
            // Nobody knows how much of it is there, so the next attempt begins another file. A new
            // one goes, because the next one can have another name.
            match old {
                Some(old) => parts.push(Part {
                    is_open: false,
                    ..old
                }),
                None => {
                    let _ = files.remove(&path);
                }
            }
            return Err(error);
        }
        part.is_open = part.has_room();
        part.goes_at = stays(store, now);
        parts.push(part);
        Ok(part.last)
    }

    /// The files that nobody needs any more, by the number of their first entry. The server has
    /// everything in them, or there is too much that is newer. What an old copy has left goes only
    /// for the second reason.
    fn done(&self, book: &Mutex<Book>, store: Store, now: Duration) -> Vec<u64> {
        let (from, unseen) = open(book).done(store);
        let parts = self.parts.get(store);
        let mut entries: usize = parts.iter().map(|part| part.entries).sum();
        let goes = |part: &&Part| {
            let newer = entries.saturating_sub(part.entries);
            let is_done = (from..unseen).contains(&part.last) && part.goes_at <= now;
            let goes = !part.is_open && (is_done || newer >= JOURNAL_ENTRIES);
            entries = if goes { newer } else { entries };
            goes
        };
        parts.iter().filter(goes).map(|part| part.first).collect()
    }

    fn remove_done(&mut self, book: &Mutex<Book>, store: Store, now: Duration) -> io::Result<()> {
        let done = self.done(book, store, now);
        let mut told = Ok(());
        if !done.is_empty() && open(book).has_unsaved_losses() {
            // Without the files, nobody could count any more what was lost with them.
            told = self.write_names(book, true);
        }
        // A full disk may need their room for a call for help, which is worth more than a number.
        if told.as_ref().is_err_and(|error| !reserve::is_full(error)) {
            return told;
        }
        let files = &self.files;
        let mut result = Ok(());
        self.parts.get_mut(store).retain(|part| {
            let goes = done.contains(&part.first);
            match goes.then(|| files.remove(&path(store, part.first))) {
                Some(Ok(())) => false,
                Some(Err(error)) => {
                    result = Err(error);
                    true
                }
                None => true,
            }
        });
        if told.is_err() {
            // Some systems have the room only then.
            result = result.and(self.files.save(folder(store)));
            result = result.and(self.write_names(book, true));
        }
        result
    }
}

#[cfg(test)]
mod tests;
