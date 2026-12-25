//! What happened, for the server: calls, each use of a line, and who tried to call for help.
//!
//! An entry goes to the server at once, and to the disk at the same time. It stays in memory until
//! the server has saved it. So neither of them can hold up the other, and whoever makes an entry
//! waits for nobody.
//!
//! The server knows an entry by its number and by the name of the journal, and no number is given
//! twice under one name. So numbers are reserved on the disk before they are given. When the disk
//! does not take that, the journal goes on under another name.

use std::{
    collections::VecDeque,
    iter, mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use link::{Entry, Event, Store};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tracing::{error, warn};
use types::{JournalId, Random, Timestamp, limits::JOURNAL_ENTRIES};

use crate::{disk::Disk, world::is_within_a_day};

pub mod shelf;

/// The most urgent first.
const STORES: [Store; 3] = [Store::Emergency, Store::Lines, Store::Calls];
/// So many numbers are reserved at a time, for each store.
const RESERVED: u64 = 1_000;
/// So many entries of each store can be on their way, before the server says that it has them.
const ON_THE_WAY: usize = 100;

/// The same thing for each store.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Each<T> {
    pub calls: T,
    pub emergency: T,
    pub lines: T,
}

impl<T> Each<T> {
    fn new(mut make: impl FnMut(Store) -> T) -> Self {
        Self {
            calls: make(Store::Calls),
            emergency: make(Store::Emergency),
            lines: make(Store::Lines),
        }
    }

    pub fn get(&self, store: Store) -> &T {
        match store {
            Store::Calls => &self.calls,
            Store::Emergency => &self.emergency,
            Store::Lines => &self.lines,
        }
    }

    fn get_mut(&mut self, store: Store) -> &mut T {
        match store {
            Store::Calls => &mut self.calls,
            Store::Emergency => &mut self.emergency,
            Store::Lines => &mut self.lines,
        }
    }
}

/// As it goes to the server and to the disk. An entry of a newer engine passes through unread.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Page {
    seq: u64,
    json: Arc<[u8]>,
}

/// The name of a journal, and with which numbers it begins. They go on from one name to the next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Name {
    id: JournalId,
    from: Each<u64>,
}

/// What of a store did not get to the server, because there was no room for it any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Lost {
    count: u64,
    last: Timestamp,
}

/// There may be entries on the disk that the server does not have and that nobody sends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Left {
    /// This run knows of some.
    has_some: bool,
    /// When a run has begun after one that knew of some. It may not find them itself, because by
    /// then they count as seen.
    before: Option<Timestamp>,
}

/// What the last run has left on the disk.
#[derive(Default)]
pub struct Past {
    names: Vec<Name>,
    /// This run has made the name.
    is_new: bool,
    /// Up to here, any number may have been given.
    last: Each<u64>,
    /// Up to here, this run may give them.
    reserved: Each<u64>,
    unseen: Each<VecDeque<Page>>,
    /// So many before those have no room any more, and the last run may not have counted them. The
    /// server can have some of these if it took them after the names were saved.
    too_many: Each<u64>,
    /// The newest calls for help, the oldest of them first, also those that the server has. They are
    /// for the exchange.
    pub attempts: Vec<(Timestamp, Entry)>,
    lost: Each<Option<Lost>>,
    /// There may be more on the disk that the server does not have.
    leaves_some: bool,
    /// What the last run knew of that.
    left: Left,
}

/// What the disk has to know before a number is given.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Saved {
    names: Vec<Name>,
    reserved: Each<u64>,
    /// The server has these, or they are not for it any more.
    seen: Each<u64>,
    /// An older engine has written only one, without its store. That one does not count.
    #[serde(default)]
    lost_by_store: Each<Option<Lost>>,
    #[serde(default)]
    left: Left,
}

struct InUse {
    name: Name,
    /// It was on the disk when this run began.
    is_old: bool,
    /// The disk knows it, so its numbers have to be reserved there.
    is_saved: bool,
    /// The server cannot have more than this.
    most_seen: Each<u64>,
}

impl InUse {
    /// For everything that comes after these.
    fn new(random: &mut dyn Random, last: &Each<u64>) -> Self {
        let from = Each::new(|store| last.get(store).saturating_add(1));
        let id = JournalId::generate(random);
        Self {
            name: Name { id, from },
            is_old: false,
            is_saved: false,
            most_seen: last.clone(),
        }
    }
}

#[derive(Default)]
struct Pages {
    /// What the server does not have yet, as far as anyone knows.
    unseen: VecDeque<Page>,
    /// What the disk does not have yet.
    unsaved: VecDeque<Page>,
    /// The number that was given last.
    last: u64,
    /// The one before the first of this run.
    before: u64,
    /// Up to here, the disk knows that numbers may have been given.
    reserved: u64,
}

/// What the server has been sent on this connection.
struct Talk {
    sent: Each<u64>,
    has_warned: bool,
}

pub struct Book {
    random: Box<dyn Random>,
    /// The one that the server hears of. The next one has its turn when the server has everything
    /// of this one.
    name: InUse,
    /// New entries belong to the last one.
    next_names: VecDeque<InUse>,
    stores: Each<Pages>,
    /// `None`: there is no server, or it must not get anything.
    talk: Option<Talk>,
    is_server_wrong: bool,
    lost: Each<Option<Lost>>,
    left: Left,
    /// Both as the disk knows them.
    saved_lost: Each<Option<Lost>>,
    saved_left: Left,
    /// Whether anyone writes the entries down.
    has_disk: bool,
}

impl Book {
    /// `None`: there is no disk that can be trusted with it. Then it is only in memory.
    pub fn new(past: Option<Past>, mut random: Box<dyn Random>, now: Timestamp) -> Self {
        let has_disk = past.is_some();
        let Past {
            names,
            is_new,
            last,
            reserved,
            mut unseen,
            too_many,
            attempts: _,
            lost,
            leaves_some,
            left,
        } = past.unwrap_or_default();
        // The numbers of each one end where the next one begins.
        let before = |next: &Name| Each::new(|store| next.from.get(store).saturating_sub(1));
        let ends: Vec<_> = names.iter().skip(1).map(before).collect();
        let ends = ends.into_iter().chain(iter::once(last.clone()));
        let names = names.into_iter().zip(ends);
        let mut names = names.map(|(name, most_seen)| InUse {
            name,
            is_old: !is_new,
            is_saved: true,
            most_seen,
        });
        let first = names.next();
        let mut book = Self {
            name: first.unwrap_or_else(|| InUse::new(&mut *random, &last)),
            next_names: names.collect(),
            random,
            stores: Each::new(|store| Pages {
                unseen: mem::take(unseen.get_mut(store)),
                unsaved: VecDeque::new(),
                last: *last.get(store),
                before: *last.get(store),
                reserved: *reserved.get(store),
            }),
            talk: None,
            is_server_wrong: false,
            saved_lost: lost.clone(),
            lost,
            left: Left {
                has_some: leaves_some,
                before: if left.has_some {
                    Some(now)
                } else {
                    left.before
                },
            },
            saved_left: left,
            has_disk,
        };
        for store in STORES {
            book.count_losses(store, *too_many.get(store), now);
        }
        for store in [Store::Calls, Store::Lines] {
            book.add(store, Entry::Started, now);
        }
        book.drop_finished();
        book
    }

    fn add(&mut self, store: Store, entry: Entry, at: Timestamp) {
        let last_name = self.next_names.back().unwrap_or(&self.name);
        let pages = self.stores.get(store);
        if last_name.is_saved && pages.last >= pages.reserved {
            // The next start could give this number again.
            warn!("the disk has not reserved any more numbers, so the journal gets a new name");
            self.add_name();
        }
        let pages = self.stores.get_mut(store);
        let seq = pages.last.saturating_add(1);
        pages.last = seq;
        let entry = Event::Journal {
            store,
            seq,
            at,
            entry,
        };
        let json = match serde_json::to_vec(&entry) {
            Ok(json) => json.into(),
            Err(error) => {
                error!(%error, "an entry of the journal cannot be written");
                return;
            }
        };
        let page = Page { seq, json };
        if self.has_disk {
            add_to(&mut pages.unsaved, page.clone());
        }
        if !add_to(&mut pages.unseen, page) {
            self.count_losses(store, 1, at);
            self.drop_finished();
        }
    }

    fn count_losses(&mut self, store: Store, count: u64, now: Timestamp) {
        if count == 0 {
            return;
        }
        let before = self.recently_lost(store, now);
        if before == 0 {
            warn!(?store, "the journal is full, so its oldest entries go");
        }
        let count = before.saturating_add(count);
        *self.lost.get_mut(store) = Some(Lost { count, last: now });
    }

    /// The numbers that were given last.
    fn last(&self) -> Each<u64> {
        Each::new(|store| self.stores.get(store).last)
    }

    /// From here on, entries have another name.
    fn add_name(&mut self) {
        let last = self.last();
        let name = InUse::new(&mut *self.random, &last);
        self.next_names.push_back(name);
        self.drop_finished();
    }

    /// The server has everything of a journal to which nothing comes any more, so it can hear of
    /// the next one.
    fn drop_finished(&mut self) {
        while let Some(next) = self.next_names.front() {
            let has_more = |store| {
                let first = self.stores.get(store).unseen.front();
                first.is_some_and(|page| page.seq < *next.name.from.get(store))
            };
            if STORES.into_iter().any(has_more) {
                return;
            }
            if let Some(next) = self.next_names.pop_front() {
                self.name = next;
                self.talk = None;
            }
        }
    }

    fn id(&self) -> JournalId {
        self.name.name.id
    }

    /// The answer of the server when it has heard `told` as the name of the journal: which one it
    /// knows, and what it has of it.
    fn hello(&mut self, told: JournalId, journal: Option<JournalId>, seen: &Each<u64>) {
        self.talk = None;
        if told != self.id() {
            // It hears the new name on its next connection.
            return;
        }
        let knows_it = journal == Some(told);
        let is_too_much = |store| seen.get(store) > self.name.most_seen.get(store);
        if knows_it && STORES.into_iter().any(is_too_much) {
            if self.name.is_old {
                self.leave_old();
            } else {
                warn!("the server says that it has entries that the engine has never made");
                self.is_server_wrong = true;
            }
            return;
        }
        self.is_server_wrong = false;
        let from = &self.name.name.from;
        let sent = Each::new(|store| {
            let before = from.get(store).saturating_sub(1);
            let seen = if knows_it { *seen.get(store) } else { 0 };
            before.max(seen)
        });
        if knows_it {
            for store in STORES {
                self.confirm(store, *sent.get(store));
            }
        }
        self.talk = Some(Talk {
            sent,
            has_warned: false,
        });
        self.drop_finished();
    }

    /// An engine has already gone on from here, and this disk is an old copy. So the same numbers
    /// mean something else to the server, and what this run has made needs a name of its own.
    fn leave_old(&mut self) {
        warn!("this disk is an old copy, so the journal gets a new name");
        let before = Each::new(|store| self.stores.get(store).before);
        for store in STORES {
            let unseen = &mut self.stores.get_mut(store).unseen;
            let before = *before.get(store);
            self.left.has_some |= unseen.front().is_some_and(|page| page.seq <= before);
            remove_up_to(unseen, before);
        }
        self.next_names.retain(|name| !name.is_old);
        self.name = InUse::new(&mut *self.random, &before);
        self.drop_finished();
    }

    /// The server has saved everything up to this number.
    fn seen(&mut self, store: Store, seq: u64) {
        let Some(talk) = &mut self.talk else {
            return;
        };
        if seq <= *talk.sent.get(store) {
            self.confirm(store, seq);
            self.drop_finished();
        } else if !mem::replace(&mut talk.has_warned, true) {
            warn!(
                ?store,
                seq, "the server confirms an entry that it was not sent"
            );
        }
    }

    fn confirm(&mut self, store: Store, seq: u64) {
        let pages = self.stores.get_mut(store);
        remove_up_to(&mut pages.unseen, seq);
        // Whoever has called for help may be called back, so those go to the disk in any case.
        if store != Store::Emergency {
            remove_up_to(&mut pages.unsaved, seq);
        }
    }

    fn hang_up(&mut self) {
        self.talk = None;
    }

    /// The next message for the server. It counts as sent from here on, before the first byte of it
    /// is on its way. So whatever the server has can never look like one from the future.
    fn next(&mut self) -> Option<Vec<u8>> {
        let talk = self.talk.as_mut()?;
        for store in STORES {
            let sent = talk.sent.get_mut(store);
            let unseen = &self.stores.get(store).unseen;
            let on_the_way = unseen.partition_point(|page| page.seq <= *sent);
            if on_the_way >= ON_THE_WAY {
                continue;
            }
            let next_name = self.next_names.front();
            let is_of_next = |seq: u64| next_name.is_some_and(|it| seq >= *it.name.from.get(store));
            let next = unseen.get(on_the_way);
            let Some(page) = next.filter(|page| !is_of_next(page.seq)) else {
                continue;
            };
            *sent = page.seq;
            let most_seen = self.name.most_seen.get_mut(store);
            *most_seen = page.seq.max(*most_seen);
            // An entry is far shorter than that.
            let length = u32::try_from(page.json.len()).unwrap_or_default();
            return Some([&length.to_be_bytes(), &*page.json].concat());
        }
        None
    }

    /// With which number the name begins that the server hears, and the first one that the server
    /// does not have.
    fn done(&self, store: Store) -> (u64, u64) {
        let pages = self.stores.get(store);
        let next = pages.last.saturating_add(1);
        let first = pages.unseen.front().map_or(next, |page| page.seq);
        (*self.name.name.from.get(store), first)
    }

    fn has_unsaved_losses(&self) -> bool {
        self.saved_lost != self.lost
    }

    /// `None`: the disk knows enough, unless it has to hear all of it.
    fn names_to_save(&self, has_to: bool) -> Option<Saved> {
        let is_short = |store| {
            let pages = self.stores.get(store);
            pages.reserved.saturating_sub(pages.last) < RESERVED / 2
        };
        let names = || iter::once(&self.name).chain(&self.next_names);
        let is_known = names().all(|name| name.is_saved)
            && !STORES.into_iter().any(is_short)
            && self.saved_left == self.left;
        if is_known && !has_to {
            return None;
        }
        Some(Saved {
            names: names().map(|it| it.name.clone()).collect(),
            reserved: Each::new(|store| {
                let pages = self.stores.get(store);
                pages.reserved.max(pages.last.saturating_add(RESERVED))
            }),
            seen: Each::new(|store| self.done(store).1.saturating_sub(1)),
            lost_by_store: self.lost.clone(),
            left: self.left,
        })
    }

    fn have_saved_names(&mut self, saved: &Saved) {
        self.saved_left = saved.left;
        self.saved_lost = saved.lost_by_store.clone();
        for store in STORES {
            self.stores.get_mut(store).reserved = *saved.reserved.get(store);
        }
        // It can have taken so long that this was not enough for a name that did not wait for it.
        let is_enough = |store| {
            let pages = self.stores.get(store);
            pages.last <= pages.reserved
        };
        if STORES.into_iter().all(is_enough) {
            for name in iter::once(&mut self.name).chain(&mut self.next_names) {
                name.is_saved |= saved.names.contains(&name.name);
            }
        }
    }

    /// The next entries for the disk, up to this number. Never one whose number is not reserved
    /// there.
    fn unsaved(&self, store: Store, last: u64, most: usize) -> Vec<Page> {
        let last_name = self.next_names.back().unwrap_or(&self.name);
        let waits = |page: &Page| page.seq >= *last_name.name.from.get(store);
        let waits = |page: &Page| !last_name.is_saved && waits(page);
        let unsaved = self.stores.get(store).unsaved.iter();
        let unsaved = unsaved.take_while(|page| page.seq <= last && !waits(page));
        unsaved.take(most).cloned().collect()
    }

    fn have_saved(&mut self, store: Store, seq: u64) {
        remove_up_to(&mut self.stores.get_mut(store).unsaved, seq);
    }

    /// How many entries, or 0 once the last loss is a day ago.
    fn recently_lost(&self, store: Store, now: Timestamp) -> u64 {
        let lost = self.lost.get(store).as_ref();
        let recently = lost.filter(|lost| is_within_a_day(lost.last, now));
        recently.map_or(0, |lost| lost.count)
    }

    fn report(&self, now: Timestamp) -> Report {
        let is_recent = |at| is_within_a_day(at, now);
        Report {
            lost: Each::new(|store| self.recently_lost(store, now)),
            is_server_wrong: self.is_server_wrong,
            leaves_some: self.left.has_some || self.left.before.is_some_and(is_recent),
            is_in_memory: !self.has_disk,
        }
    }
}

/// `false`: there was no room, so the oldest one is gone.
fn add_to(pages: &mut VecDeque<Page>, page: Page) -> bool {
    pages.push_back(page);
    let has_room = pages.len() <= JOURNAL_ENTRIES;
    if !has_room {
        pages.pop_front();
    }
    has_room
}

fn remove_up_to(pages: &mut VecDeque<Page>, seq: u64) {
    while pages.front().is_some_and(|page| page.seq <= seq) {
        pages.pop_front();
    }
}

/// What the status says about the journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// How many entries of each store the server will never get.
    pub lost: Each<u64>,
    /// It gets nothing, because it says that it has more than there is.
    pub is_server_wrong: bool,
    /// There may be entries on the disk that it does not have and will not get.
    pub leaves_some: bool,
    /// Nothing of this run gets to the disk.
    pub is_in_memory: bool,
}

/// Nobody holds it while something is written or sent.
fn open(book: &Mutex<Book>) -> MutexGuard<'_, Book> {
    book.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The exchange has a copy, and so does the thread that talks to the server.
#[derive(Clone)]
pub struct Journal {
    book: Arc<Mutex<Book>>,
    news: Arc<Notify>,
    disk: Disk,
}

impl Journal {
    pub fn new(book: Book, disk: Disk) -> Self {
        let journal = Self {
            book: Arc::new(Mutex::new(book)),
            news: Arc::default(),
            disk,
        };
        journal.tell_disk();
        journal
    }

    /// Never waits.
    pub fn add(&self, store: Store, entry: Entry, at: Timestamp) {
        open(&self.book).add(store, entry, at);
        self.tell_disk();
        self.news.notify_one();
    }

    fn tell_disk(&self) {
        self.disk.journal(Arc::clone(&self.book));
    }

    pub fn id(&self) -> JournalId {
        open(&self.book).id()
    }

    /// See `Book::hello`. From here on, `next` has something for the server.
    pub fn hello(&self, told: JournalId, journal: Option<JournalId>, seen: &Each<u64>) {
        open(&self.book).hello(told, journal, seen);
        // It may have another name now.
        self.tell_disk();
    }

    pub fn seen(&self, store: Store, seq: u64) {
        open(&self.book).seen(store, seq);
    }

    /// The server is gone.
    pub fn hang_up(&self) {
        open(&self.book).hang_up();
    }

    /// The next message for the server, with its length in front.
    pub fn next(&self) -> Option<Vec<u8>> {
        open(&self.book).next()
    }

    /// Waits until there may be something for `next`.
    pub async fn news(&self) {
        self.news.notified().await;
    }

    pub fn report(&self, now: Timestamp) -> Report {
        open(&self.book).report(now)
    }
}

/// How much memory the entries take when each store is full of the largest there are.
#[cfg(test)]
pub fn most_bytes() -> usize {
    use types::limits::JOURNAL_ENTRY_BYTES;

    // An entry has its place in two lists, and each of them can be half empty.
    let places = 4 * size_of::<Page>();
    let counters = 2 * size_of::<usize>();
    STORES.len() * JOURNAL_ENTRIES * (JOURNAL_ENTRY_BYTES + counters + places)
}

#[cfg(test)]
mod tests;
