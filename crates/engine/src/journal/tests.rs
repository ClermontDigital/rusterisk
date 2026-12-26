use std::{
    collections::HashMap,
    net::Ipv4Addr,
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use calls::{Earlier, Exchange, Input, Output};
use types::{Caller, Cause, Dialled, Gone, Lane, Now, Repeatable, Sdp, SignalEvent, WayIn, Where};

use super::{shelf::Shelf, *};
use crate::{
    files::{
        Files,
        made_up::{MadeUp, any},
    },
    test_support,
};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const CALLS: Store = Store::Calls;

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_second(seconds).unwrap()
}

fn entry(n: u32) -> Entry {
    Entry::Ended {
        record: test_support::record(),
        rang: n,
        talked: 0,
        why: Cause::HungUp,
    }
}

/// What a server has saved. It looks at names and numbers, and at nothing else.
#[derive(Default)]
struct Database {
    seen: HashMap<JournalId, Each<u64>>,
    /// Which ones there are of each store, in the order in which they came.
    entries: Each<Vec<u32>>,
}

impl Database {
    /// The message as it comes, and the name that the engine has told.
    fn save(&mut self, journal: JournalId, message: &[u8]) -> (Store, u64) {
        let (length, json) = message.split_at(4);
        assert_eq!(length, u32::try_from(json.len()).unwrap().to_be_bytes());
        let Ok(Event::Journal {
            store, seq, entry, ..
        }) = serde_json::from_slice(json)
        else {
            panic!("not an entry");
        };
        let seen = self.seen.entry(journal).or_default().get_mut(store);
        assert!(seq > *seen, "the number {seq} comes after {seen}");
        *seen = seq;
        if let Entry::Ended { rang, .. } = entry {
            self.entries.get_mut(store).push(rang);
        }
        (store, seq)
    }
}

/// The first call for help after a start has to wait for this. A thread that takes 5 seconds for
/// something ends the engine.
#[test]
fn the_exchange_soon_knows_as_many_calls_for_help_as_there_can_be() {
    let count = types::limits::JOURNAL_ENTRIES as u32;
    let devices = types::limits::DEVICES as u32;
    let device = |n: u32| types::DeviceId::parse(&format!("d{:016x}", n % devices)).unwrap();
    // All strangers together have no more in a day. Each of these has an address of its own.
    let strangers = 350;
    let earlier = |n: u32| Earlier {
        at: at(n.into()),
        entry: Entry::Emergency {
            record: types::RecordId::generate(&mut Repeatable::new(n.into())),
            by: match n < strangers {
                true => Caller::Stranger(WayIn::LocalNetwork),
                false => Caller::Device(device(n)),
            },
            address: Where::Direct(
                Ipv4Addr::from_bits(Ipv4Addr::new(10, 0, 0, 0).to_bits() + n).into(),
            ),
            dialled: Dialled::parse("000").unwrap(),
            office: None,
            tried: None,
            connected: false,
            more: 0,
            more_tried: 0,
            more_connected: 0,
            waited: 0,
        },
        is_at_home: n.is_multiple_of(2),
    };
    let all = (0..count).map(earlier).collect();
    let site = Arc::new(test_support::site());
    let random = Box::new(Repeatable::new(1));
    let mut exchange = Exchange::new(calls::Settings::default(), site, random);
    let now = Now {
        since_start: Duration::ZERO,
        wall: at(count.into()),
    };
    let start = Instant::now();
    exchange.handle(now, Input::Attempts(all), &mut Vec::new());
    let time = start.elapsed();
    println!("{count} calls for help: {time:?}");
    assert!(time < Duration::from_secs(2), "{time:?}");
}

/// A phone has called for help 300 times in 15 hours, and calls once more after the start. The
/// server has all of it already.
#[test]
fn the_next_engine_goes_on_counting_calls_for_help() {
    let phone = types::DeviceId::parse("d3f9c2a81b7e4d605").unwrap();
    let new_exchange = || {
        let site = Arc::new(test_support::site());
        Exchange::new(
            calls::Settings::default(),
            site,
            Box::new(Repeatable::new(1)),
        )
    };
    let now = |seconds, since_start| Now {
        since_start: Duration::from_secs(since_start),
        wall: at(seconds),
    };
    let entries = |out: Vec<Output>| {
        let entry = |output| match output {
            Output::Journal(Store::Emergency, entry) => Some(entry),
            _ => None,
        };
        out.into_iter().filter_map(entry).collect::<Vec<_>>()
    };
    // Gives what is written at once.
    let dial = |exchange: &mut Exchange, n: u64, now: Now| {
        let (leg, why) = (test_support::leg(Lane::Emergency, n), Gone::HungUp);
        let called = SignalEvent::Called {
            leg,
            record: types::RecordId::generate(&mut Repeatable::new(n)),
            from: Caller::Device(phone.clone()),
            address: Where::Direct([192, 168, 1, 5].into()),
            is_at_home: true,
            dialled: Dialled::parse("000").unwrap(),
            unknown: None,
            shown: None,
            sdp: Sdp::new("an offer"),
        };
        let mut out = Vec::new();
        for event in [called, SignalEvent::Gone { leg, why }] {
            exchange.handle(now, Input::Signal(event), &mut out);
        }
        entries(out)
    };
    let files = MadeUp::default();
    let (mut shelf, book) = start(&files);
    let mut exchange = new_exchange();
    for n in 1..=300 {
        let now = now(180 * n as i64, 180 * n);
        let mut out = Vec::new();
        exchange.handle(now, Input::Due, &mut out);
        for entry in [entries(out), dial(&mut exchange, n, now)].concat() {
            open(&book).add(Store::Emergency, entry, now.wall);
        }
    }
    let last = open(&book).last().emergency;
    assert!((200..250).contains(&last), "{last}");
    let id = open(&book).id();
    open(&book).hello(id, None, &Each::default());
    while open(&book).next().is_some() {
        let sent = open(&book).talk.as_ref().unwrap().sent.emergency;
        open(&book).seen(Store::Emergency, sent);
    }
    shelf.catch_up(&book, Duration::ZERO);

    let (_, past) = Shelf::open(files, &mut Repeatable::new(2));
    assert_eq!(past.attempts.len() as u64, last);
    let earlier = |(at, entry)| Earlier {
        at,
        entry,
        is_at_home: true,
    };
    let attempts = past.attempts.into_iter().map(earlier).collect();
    let now = now(180 * 300 + 1, 1);
    // Without them, it would be the first one of the day.
    let [mut knows, mut knows_nothing] = [new_exchange(), new_exchange()];
    knows.handle(now, Input::Attempts(attempts), &mut Vec::new());
    assert_eq!(dial(&mut knows, 301, now), []);
    assert_eq!(dial(&mut knows_nothing, 301, now).len(), 1);
}

/// An engine and its server, without threads.
struct World {
    files: MadeUp,
    book: Mutex<Book>,
    shelf: Shelf<MadeUp>,
    now: Duration,
    database: Database,
    /// Everything that has happened so far.
    made: Each<Vec<u32>>,
    count: u32,
}

/// Every run has other randomness.
fn start(files: &MadeUp) -> (Shelf<MadeUp>, Mutex<Book>) {
    static RUNS: AtomicU64 = AtomicU64::new(0);
    let mut random = Repeatable::new(RUNS.fetch_add(1, Ordering::Relaxed) << 32);
    let (shelf, past) = Shelf::open(files.clone(), &mut random);
    let book = Book::new(Some(past), Box::new(random), at(0));
    (shelf, Mutex::new(book))
}

impl World {
    fn new() -> Self {
        let files = MadeUp::default();
        let (shelf, book) = start(&files);
        Self {
            files,
            book,
            shelf,
            now: Duration::ZERO,
            database: Database::default(),
            made: Each::default(),
            count: 0,
        }
    }

    /// The last run is over, whatever it had not done yet.
    fn restart_on(&mut self, files: MadeUp) {
        self.files = files;
        (self.shelf, self.book) = start(&self.files);
        self.now = Duration::ZERO;
    }

    fn restart(&mut self) {
        self.restart_on(self.files.clone());
    }

    fn power_cut(&mut self, random: &mut Repeatable) {
        self.restart_on(self.files.power_cut(random));
    }

    fn add(&mut self, store: Store, count: usize) {
        for _ in 0..count {
            self.count += 1;
            self.made.get_mut(store).push(self.count);
            open(&self.book).add(store, entry(self.count), at(0));
        }
    }

    /// So long after the last time that the disk tries again.
    fn catch_up(&mut self) {
        self.now += Duration::from_secs(10);
        self.shelf.catch_up(&self.book, self.now);
    }

    /// One connection, up to so many entries. `confirms` is asked after each of them.
    fn talk(&mut self, most: usize, mut confirms: impl FnMut() -> bool) {
        let mut book = open(&self.book);
        let told = book.id();
        let seen = self.database.seen.get(&told);
        let known = seen.map(|_| told);
        book.hello(told, known, &seen.cloned().unwrap_or_default());
        for _ in 0..most {
            if book.id() != told {
                break;
            }
            let Some(message) = book.next() else {
                break;
            };
            let (store, seq) = self.database.save(told, &message);
            if confirms() {
                book.seen(store, seq);
            }
        }
        book.hang_up();
        assert!(!book.is_server_wrong);
    }

    fn talk_to_the_end(&mut self) {
        let is_done = (0..1_000).any(|_| {
            let told = open(&self.book).id();
            self.talk(usize::MAX, || true);
            open(&self.book).id() == told
        });
        assert!(is_done, "there is always another name");
        for store in STORES {
            assert!(open(&self.book).stores.get(store).unseen.is_empty());
        }
    }

    /// Everything has come, once and in its order.
    fn is_complete(&self) {
        assert_eq!(self.database.entries, self.made);
    }

    fn files_of(&self, folder: &str) -> usize {
        self.files.names(folder).unwrap().len()
    }

    fn report(&self) -> Report {
        open(&self.book).report(at(0))
    }

    /// Of the calls, the lines and the calls for help.
    fn all_files(&self) -> [usize; 3] {
        ["journal", "lines", "emergency"].map(|folder| self.files_of(folder))
    }
}

#[test]
fn an_entry_comes_until_the_server_has_it() {
    let mut world = World::new();
    world.add(CALLS, 3);
    // It has all of them, and the engine never hears so.
    world.talk(usize::MAX, || false);
    world.is_complete();
    // The next connection begins with that.
    world.talk_to_the_end();
    world.is_complete();

    // One that knows another journal has nothing of this one, whatever it says.
    world.add(CALLS, 2);
    let mut book = open(&world.book);
    let (told, other) = (book.id(), JournalId::generate(&mut Repeatable::new(99)));
    book.hello(told, Some(other), &Each::new(|_| u64::MAX));
    assert!(book.next().is_some());
    drop(book);

    // Another server has nothing, and gets what the engine still has.
    world.talk(1, || false);
    world.database = Database::default();
    world.made.calls.drain(..3);
    world.talk_to_the_end();
    world.is_complete();
}

/// A server can be as quick as it wants, and a connection can break in the middle of an entry.
#[test]
fn a_number_counts_as_sent_before_the_first_byte_is_on_its_way() {
    let mut world = World::new();
    world.talk_to_the_end();
    // The names of a run before this one are those that a wrong number would cost.
    world.restart();
    world.talk_to_the_end();
    world.add(CALLS, 2);
    let mut book = open(&world.book);
    let told = book.id();
    let seen = world.database.seen[&told].clone();
    let numbers = [1, 2].map(|n| seen.calls + n);
    let with = |calls| Each {
        calls,
        ..seen.clone()
    };
    book.hello(told, Some(told), &seen);
    // The engine does nothing between these two.
    assert!(book.next().is_some());
    book.seen(CALLS, numbers[0]);
    assert_eq!(book.stores.calls.unseen.len(), 1);

    assert!(book.next().is_some());
    book.hang_up();
    // Nobody knows whether it has got there. Both are right.
    for (calls, comes_again) in [(numbers[0], true), (numbers[1], false)] {
        book.hello(told, Some(told), &with(calls));
        assert_eq!(book.id(), told);
        assert_eq!(book.next().is_some(), comes_again);
    }
    assert!(!book.is_server_wrong);
}

#[test]
fn calls_for_help_go_first_and_a_limited_number_is_on_the_way() {
    let mut world = World::new();
    world.add(CALLS, 150);
    world.add(Store::Emergency, 150);
    let mut book = open(&world.book);
    let told = book.id();
    assert!(book.next().is_none(), "there is no server");
    book.hello(told, None, &Each::default());
    let mut take = |book: &mut Book| {
        let messages = std::iter::from_fn(|| book.next());
        let stores = messages.map(|message| world.database.save(told, &message).0);
        stores.collect::<Vec<_>>()
    };
    let first = take(&mut book);
    let expected = [
        vec![Store::Emergency; 100],
        vec![Store::Lines],
        vec![CALLS; 100],
    ];
    assert_eq!(first, expected.concat());
    book.seen(Store::Emergency, 10);
    assert_eq!(take(&mut book), [Store::Emergency; 10]);
    // What it cannot have changes nothing.
    book.seen(CALLS, 101);
    book.seen(CALLS, u64::MAX);
    assert!(take(&mut book).is_empty());
    assert_eq!(book.stores.calls.unseen.len(), 151);
    book.seen(CALLS, 100);
    assert_eq!(take(&mut book), [CALLS; 51]);
    // Nothing is on its way to a server that is gone.
    book.add(CALLS, entry(0), at(0));
    book.hang_up();
    assert!(book.next().is_none());
}

/// Such as one that is broken, or wants to do harm. It costs one name at most.
#[test]
fn a_server_that_always_says_the_highest_number_gets_nothing() {
    let mut world = World::new();
    world.add(CALLS, 3);
    world.talk_to_the_end();
    world.restart();
    world.add(CALLS, 3);
    let highest = Each::new(|_| u64::MAX);
    let mut names = vec![open(&world.book).id()];
    for _ in 0..5 {
        let mut book = open(&world.book);
        let told = book.id();
        book.hello(told, Some(told), &highest);
        assert!(book.next().is_none());
        for store in STORES {
            book.seen(store, u64::MAX);
        }
        names.push(book.id());
        assert_eq!(book.is_server_wrong, names.len() > 2);
        assert_eq!(book.report(at(0)).is_server_wrong, book.is_server_wrong);
    }
    names.dedup();
    assert_eq!(names.len(), 2);
    // Nothing of it is lost for one that is right.
    world.talk_to_the_end();
    world.is_complete();
}

/// The first number after those that are used would be an entry that does not exist yet.
#[test]
fn a_number_that_is_reserved_and_not_used_is_too_much_as_well() {
    let mut world = World::new();
    world.talk_to_the_end();
    world.restart();
    world.add(CALLS, 3);
    let mut book = open(&world.book);
    let old = book.id();
    let given = book.stores.calls.last;
    assert!(book.stores.calls.reserved > given + 10);
    let with = |calls| Each {
        calls,
        ..Each::default()
    };
    book.hello(old, Some(old), &with(given + 10));
    let new = book.id();
    assert_ne!(new, old);
    // The connection has heard the old one, so nothing may come on it.
    assert!(book.next().is_none());
    book.hello(old, Some(old), &with(0));
    assert!(book.next().is_none());
    book.hello(new, Some(new), &with(given + 10));
    assert_eq!((book.id(), book.is_server_wrong), (new, true));
    drop(book);
    world.talk_to_the_end();
    world.is_complete();
}

/// Somebody has gone back to a copy of the disk. The numbers of its next run are used already.
#[test]
fn an_old_copy_of_the_disk_costs_a_name_and_no_entry() {
    let mut world = World::new();
    // More than can be on their way at a time. They must not hold up those that come after them.
    world.add(CALLS, 200);
    world.catch_up();
    world.talk_to_the_end();
    let copy = world.files.power_cut(&mut Repeatable::new(1));
    world.restart();
    world.add(CALLS, 700);
    world.add(Store::Lines, 5);
    world.catch_up();
    world.talk_to_the_end();

    world.restart_on(copy);
    // More than the server has, so what was given says nothing.
    world.add(CALLS, 900);
    world.add(Store::Emergency, 2);
    world.catch_up();
    world.talk_to_the_end();
    world.is_complete();
    assert_eq!(world.database.seen.len(), 2);
    // This run cannot know that the server has all from before the copy.
    assert!(world.report().leaves_some);

    // From here on, everything is as usual.
    world.catch_up();
    world.restart();
    world.add(CALLS, 5);
    world.talk_to_the_end();
    world.is_complete();
    assert_eq!(world.database.seen.len(), 2);
    let a_day_later = open(&world.book).report(at(24 * 60 * 60));
    assert!(!a_day_later.leaves_some);
}

/// The disk is full or broken for a while. The server is there all the time, or never.
#[test]
fn a_disk_that_fails_in_the_middle_costs_a_name_and_no_entry() {
    for has_server in [true, false] {
        let mut world = World::new();
        world.add(CALLS, 200);
        world.catch_up();
        world.files.fail(0..usize::MAX);
        for n in 0..12 {
            world.add([CALLS, Store::Lines, Store::Emergency][n % 3], 400);
            world.catch_up();
            if has_server {
                world.talk_to_the_end();
                world.is_complete();
            }
        }
        // What the server knows would not tell the next start apart from this one.
        assert_eq!(world.database.seen.len(), if has_server { 2 } else { 0 });
        world.files.fail(0..0);
        world.add(CALLS, 1);
        world.catch_up();
        // All that is not with the server is on the disk now.
        world.power_cut(&mut Repeatable::new(1));
        world.add(CALLS, 300);
        world.talk_to_the_end();
        world.is_complete();
        assert_eq!(world.database.seen.len(), 2);
    }
}

#[test]
fn without_a_disk_the_journal_is_only_in_memory() {
    let names = [1, 2].map(|seed| {
        let mut world = World::new();
        let random = Box::new(Repeatable::new(seed));
        world.book = Mutex::new(Book::new(None, random, at(0)));
        world.add(CALLS, 3_000);
        assert!(open(&world.book).stores.calls.unsaved.is_empty());
        assert!(world.report().is_in_memory);
        world.talk_to_the_end();
        world.is_complete();
        assert_eq!(world.database.seen.len(), 1);
        open(&world.book).id()
    });
    assert_ne!(names[0], names[1]);
}

/// A name that is not on the disk yet does not wait for it, and so much can happen in the meantime.
#[test]
fn a_slow_disk_gets_no_number_that_is_not_reserved() {
    let mut world = World::new();
    world.add(CALLS, 2_000);
    let mut book = open(&world.book);
    for (more, is_enough) in [(1_500, false), (0, true)] {
        let saved = book.names_to_save(false).unwrap();
        for n in 0..more {
            book.add(CALLS, entry(n), at(0));
        }
        book.have_saved_names(&saved);
        let pages = book.unsaved(CALLS, u64::MAX, usize::MAX);
        let last = pages.last().unwrap().seq;
        assert!(last <= saved.reserved.calls, "{last}");
        // The first thousand have the name of the start.
        let all = book.stores.calls.last;
        assert_eq!(last, if is_enough { all } else { 1_000 });
    }
}

/// Somebody calls all the time. A new site waits until this is over, and with it the removal of a
/// phone.
#[test]
fn the_disk_writes_only_what_was_there_when_it_began() {
    let files = MadeUp::default();
    let (mut shelf, book) = start(&files);
    let book = Arc::new(book);
    let last = open(&book).last().calls;
    let calls = Arc::clone(&book);
    files.meanwhile(move || open(&calls).add(CALLS, entry(0), at(0)));
    shelf.catch_up(&book, Duration::ZERO);
    let waits = |book: &Book| book.stores.calls.unsaved.front().map(|page| page.seq);
    assert_eq!(waits(&open(&book)), Some(last + 1));
    files.meanwhile(|| {});
    shelf.catch_up(&book, Duration::ZERO);
    assert_eq!(waits(&open(&book)), None);
}

/// The disk does not know which numbers this run gives, so the next one gives them again.
#[test]
fn a_start_that_can_reserve_nothing_costs_a_name_and_no_entry() {
    let mut world = World::new();
    world.talk_to_the_end();
    let before = open(&world.book).id();
    world.files.fail(0..usize::MAX);
    world.restart();
    world.add(CALLS, 3);
    world.talk_to_the_end();
    assert_ne!(open(&world.book).id(), before);
    world.power_cut(&mut Repeatable::new(1));
    world.add(CALLS, 2);
    world.talk_to_the_end();
    world.is_complete();
}

/// Whoever calls all the time cannot push out who has called for help.
#[test]
fn a_store_that_is_full_loses_its_oldest_and_counts_them() {
    let mut world = World::new();
    world.add(Store::Emergency, 1);
    // After an odd number, the disk has not heard yet how many are lost.
    for _ in 0..31 {
        world.add(CALLS, 400);
        world.catch_up();
    }
    assert!(world.files_of("journal") <= 12);
    let has_another_name = !open(&world.book).next_names.is_empty();
    assert!(
        !has_another_name,
        "the disk has reserved all numbers in time"
    );
    let copy = world.files.power_cut(&mut Repeatable::new(1));
    let after_a_crash = start(&copy).1;
    assert_eq!(
        open(&after_a_crash).stores.calls.unseen.len(),
        JOURNAL_ENTRIES
    );
    // With the news of the start.
    let lost = 12_401 - JOURNAL_ENTRIES;
    let of_calls = |calls| Each {
        calls,
        ..Each::default()
    };
    assert_eq!(world.report().lost, of_calls(lost as u64));
    let a_day_later = at(24 * 60 * 60);
    let later = open(&world.book).report(a_day_later);
    assert_eq!(later.lost, of_calls(0));
    // The next run still says so. The news of its start has pushed out one more.
    world.shelf.end(&world.book, world.now);
    world.restart();
    assert_eq!(world.report().lost, of_calls(lost as u64 + 1));
    world.talk_to_the_end();
    // The first one that was lost was the news of the first start.
    world.made.calls.drain(..lost);
    world.is_complete();

    // The next loss begins another count.
    let mut book = open(&world.book);
    book.count_losses(CALLS, 1, a_day_later);
    assert_eq!(book.report(a_day_later).lost, of_calls(1));
}

/// How many of this store the next engine counts as lost if this one is killed now.
fn lost_after_a_crash(files: &MadeUp, store: Store) -> u64 {
    let copy = files.power_cut(&mut Repeatable::new(1));
    let (_, book) = start(&copy);
    let report = open(&book).report(at(0));
    *report.lost.get(store)
}

/// The disk hears only now and then how many are lost. What it has not heard, the next engine counts
/// in the files, and those stay until the disk has heard it.
#[test]
fn an_engine_that_was_killed_does_not_forget_how_many_are_lost() {
    // How many there are when the store is full. Among the calls are also the starts of two engines.
    for (store, mut made) in [(Store::Emergency, 10_000), (CALLS, 10_002)] {
        let mut world = World::new();
        for _ in 0..25 {
            world.add(store, 400);
            world.catch_up();
        }
        // There are passes that write the names, one in which a file goes, and some with neither.
        for count in [200, 400, 200, 200, 200] {
            world.add(store, count);
            world.catch_up();
            made += count;
            let lost = (made - JOURNAL_ENTRIES) as u64;
            assert_eq!(lost_after_a_crash(&world.files, store), lost, "{store:?}");
        }
        // Also if the next one counts them and is killed at once.
        let lost = (made - JOURNAL_ENTRIES) as u64;
        world.power_cut(&mut Repeatable::new(1));
        assert_eq!(lost_after_a_crash(&world.files, store), lost, "{store:?}");
        // Or if the server takes all others from it, and their files go.
        world.talk_to_the_end();
        world.catch_up();
        assert_eq!(lost_after_a_crash(&world.files, store), lost, "{store:?}");
    }
}

/// Before the first file goes, the disk hears how many are lost. Each step of that fails once.
#[test]
fn a_file_stays_as_long_as_the_disk_does_not_know_what_is_lost_with_it() {
    let store = Store::Emergency;
    let mut world = World::new();
    for _ in 0..27 {
        world.add(store, 400);
        world.catch_up();
    }
    let before = world.files;
    // Gives how many steps the pass has in which the file goes.
    let pass = |fails: Range<usize>| {
        let mut world = World::new();
        world.restart_on(before.power_cut(&mut Repeatable::new(1)));
        assert_eq!(world.files_of("emergency"), 11);
        world.add(store, 200);
        let steps = world.files.steps();
        world.files.fail(fails.clone());
        world.catch_up();
        let steps = world.files.steps() - steps;
        world.files.fail(0..0);
        world.catch_up();
        // This run has a new one.
        assert_eq!(world.files_of("emergency"), 11);
        let lost = lost_after_a_crash(&world.files, store);
        assert_eq!(lost, 1_000, "{fails:?}");
        steps
    };
    let all = pass(0..0);
    for n in all - 8..all {
        pass(n..n + 1);
    }
}

/// Something else has filled it, and our own files have the last room there is. The server has them
/// already, so they go first, and then the disk hears how many are lost.
#[test]
fn a_full_disk_gets_the_room_of_old_files_for_a_call_for_help() {
    let mut world = World::new();
    for count in [400; 25].into_iter().chain([200, 200]) {
        world.add(CALLS, count);
        world.catch_up();
    }
    world.talk_to_the_end();
    world.files.limit(world.files.used());
    world.add(Store::Emergency, 1);
    for _ in 0..2 {
        world.catch_up();
    }
    assert_eq!(world.files_of("emergency"), 1);
    // With the entry that says that the engine has started.
    assert_eq!(lost_after_a_crash(&world.files, CALLS), 401);
}

#[test]
fn what_the_server_has_goes_from_the_disk_except_calls_for_help_of_a_day() {
    let mut world = World::new();
    for store in STORES {
        world.add(store, 10);
    }
    world.catch_up();
    assert_eq!(world.all_files(), [1, 1, 1]);
    // They stay until the server has them, also over a start.
    world.restart();
    world.catch_up();
    assert_eq!(world.all_files(), [2, 2, 1]);
    world.talk_to_the_end();
    world.catch_up();
    // The last file of each is still in use.
    assert_eq!(world.all_files(), [1, 1, 1]);
    world.now = DAY - Duration::from_secs(11);
    world.catch_up();
    assert_eq!(world.all_files(), [1, 1, 1]);
    world.catch_up();
    assert_eq!(world.all_files(), [1, 1, 0]);

    // With ten thousand of them, a day is too long.
    for _ in 0..25 {
        world.add(Store::Emergency, 450);
        world.catch_up();
        world.talk_to_the_end();
    }
    world.catch_up();
    assert!(world.files_of("emergency") <= 11);
}

/// Otherwise the others would grow until the disk is full.
#[test]
fn a_file_that_cannot_be_removed_keeps_no_other() {
    let mut world = World::new();
    for store in STORES {
        world.add(store, 10);
    }
    world.catch_up();
    world.restart();
    world.catch_up();
    assert_eq!(world.all_files(), [2, 2, 1]);
    world.talk_to_the_end();
    world.now = 2 * DAY;
    // The next step is to remove the first of them.
    world.files.fail(0..1);
    world.catch_up();
    assert_eq!(world.all_files(), [1, 1, 1]);
    world.catch_up();
    assert_eq!(world.all_files(), [1, 1, 0]);
}

/// The server had it before the disk. After a power cut, the engine still has to know whom to ring
/// when emergency services call back.
#[test]
fn a_call_for_help_goes_to_the_disk_although_the_server_has_it() {
    let mut world = World::new();
    world.catch_up();
    world.files.fail(0..usize::MAX);
    world.add(Store::Emergency, 1);
    world.add(Store::Lines, 1);
    world.catch_up();
    world.talk_to_the_end();
    world.files.fail(0..0);
    world.catch_up();
    world.power_cut(&mut Repeatable::new(1));
    let stores = &open(&world.book).stores;
    assert_eq!(stores.emergency.unseen.len(), 1);
    // Of the other store, there is only the news of both starts.
    assert_eq!(stores.lines.unseen.len(), 2);
}

/// The disk gets its next try only 10 seconds after something has failed. Whoever calls for help does
/// not wait for that.
#[test]
fn a_call_for_help_is_on_the_disk_within_a_second_although_something_else_has_failed() {
    let mut world = World::new();
    world.catch_up();
    world.files.fail(0..1);
    world.add(CALLS, 1);
    world.catch_up();
    assert!(world.shelf.next_due().is_some());
    for store in STORES {
        world.add(store, 1);
    }
    world.now += Duration::from_secs(1);
    world.shelf.catch_up(&world.book, world.now);
    world.power_cut(&mut Repeatable::new(1));
    let unseen = |store| open(&world.book).stores.get(store).unseen.len();
    // Of the others, there is only the news of both starts.
    assert_eq!(STORES.map(unseen), [1, 2, 2]);
}

/// Random starts, crashes, power cuts and servers that hang up. In every second world, the disk
/// also fails for a while, but nothing else goes wrong until it works again.
#[test]
fn nothing_is_lost_or_comes_twice() {
    for seed in 0..12 {
        let has_faults = seed % 2 == 1;
        let mut random = Repeatable::new(seed);
        let mut world = World::new();
        for _ in 0..40 {
            let store = STORES[any(&mut random, 3)];
            match any(&mut random, if has_faults { 9 } else { 8 }) {
                0..=2 => {
                    world.add(store, any(&mut random, 400));
                    world.catch_up();
                }
                3 | 4 => {
                    let (most, often) = (any(&mut random, 300), any(&mut random, 4) + 1);
                    world.talk(most, || any(&mut random, often) == 0);
                }
                // The server has these before the disk.
                5 => {
                    world.add(store, any(&mut random, 400));
                    world.talk_to_the_end();
                    match any(&mut random, 2) {
                        0 => world.power_cut(&mut random),
                        _ => world.catch_up(),
                    }
                }
                6 => world.power_cut(&mut random),
                7 => {
                    if any(&mut random, 2) == 0 {
                        world.shelf.end(&world.book, world.now);
                    }
                    world.restart();
                }
                _ => {
                    world.files.fail(any(&mut random, 9)..usize::MAX);
                    for _ in 0..3 {
                        world.add(store, any(&mut random, 900));
                        world.catch_up();
                        world.talk(any(&mut random, 300), || true);
                    }
                    world.files.fail(0..0);
                    world.catch_up();
                }
            }
            let report = world.report();
            assert!(!report.leaves_some && !report.is_in_memory);
        }
        world.talk_to_the_end();
        world.is_complete();
        let names = world.database.seen.len();
        assert!(names == 1 || has_faults, "{names} names in world {seed}");
    }
}

/// The same with crashes while the disk fails, and with old copies of it. Entries can get lost
/// then. But the server never gets a number again that it knows, which would hide an entry.
#[test]
fn whatever_happens_no_number_means_two_things() {
    let mut names = 0;
    for seed in 0..12 {
        let mut random = Repeatable::new(seed);
        let mut world = World::new();
        let mut copy = MadeUp::default();
        for _ in 0..40 {
            match any(&mut random, 10) {
                0..=2 => {
                    let store = STORES[any(&mut random, 3)];
                    world.add(store, any(&mut random, 900));
                }
                3 => world.catch_up(),
                4 => {
                    let (most, often) = (any(&mut random, 300), any(&mut random, 4) + 1);
                    world.talk(most, || any(&mut random, often) == 0);
                }
                5 => world.files.fail(any(&mut random, 9)..usize::MAX),
                6 => world.files.fail(0..any(&mut random, 9)),
                7 => copy = world.files.power_cut(&mut random),
                8 => world.restart_on(copy.power_cut(&mut random)),
                _ => world.power_cut(&mut random),
            }
        }
        world.talk_to_the_end();
        names += world.database.seen.len();
    }
    // Otherwise this test has seen nothing.
    assert!(names > 20, "{names}");
}

/// The file with the names cannot be read, so nobody knows what the server has of the old entries.
#[test]
fn without_its_names_the_journal_begins_anew_and_removes_nothing() {
    let mut world = World::new();
    world.add(CALLS, 10);
    world.catch_up();
    world.files.damage("journal-id", |bytes| bytes.push(b' '));
    let id = open(&world.book).id();
    world.restart();
    assert_ne!(open(&world.book).id(), id);
    assert!(world.report().leaves_some);
    world.add(CALLS, 5);
    world.made.calls.drain(..10);
    world.catch_up();
    world.talk_to_the_end();
    world.catch_up();
    world.is_complete();
    assert_eq!(world.files_of("journal"), 2);
}

/// Nobody knows what the server has of it, so it does not go with those that are done.
#[test]
fn a_file_that_cannot_be_read_stays_until_there_is_enough_that_is_newer() {
    let mut world = World::new();
    world.add(CALLS, 10);
    world.catch_up();
    let file = format!("journal/{:020}.jsonl", 1);
    world
        .files
        .damage(&file, |bytes| bytes.resize(3 << 20, b' '));
    world.restart();
    assert!(world.report().leaves_some);
    world.made.calls.drain(..10);
    world.add(CALLS, 10);
    world.catch_up();
    world.restart();
    world.talk_to_the_end();
    world.is_complete();
    // The one with the next ten goes.
    assert_eq!(world.files_of("journal"), 2);
    world.catch_up();
    assert_eq!(world.files.names("journal").unwrap(), [&file[8..]]);

    let is_there = |world: &World| world.files.all().contains(&file);
    for n in 1..=JOURNAL_ENTRIES / 400 {
        assert!(is_there(&world), "{n}");
        world.add(CALLS, 400);
        world.catch_up();
    }
    assert!(!is_there(&world));
}

/// By then its entries count as seen, and they go. Somebody should look at them before.
#[test]
fn a_file_that_can_be_read_again_is_still_told_for_a_day() {
    let mut world = World::new();
    world.add(CALLS, 10);
    world.catch_up();
    let file = format!("journal/{:020}.jsonl", 1);
    let mut good = Vec::new();
    world.files.damage(&file, |bytes| {
        good = bytes.clone();
        bytes.resize(3 << 20, b' ');
    });
    let a_day = at(24 * 60 * 60);
    let is_told = |world: &World, now| open(&world.book).report(now).leaves_some;
    world.restart();
    world.catch_up();
    // As long as this run lasts.
    assert!(is_told(&world, at(0)) && is_told(&world, a_day));
    world.files.damage(&file, |bytes| *bytes = good);
    for _ in 0..3 {
        // However each run ends.
        world.power_cut(&mut Repeatable::new(1));
        assert!(is_told(&world, at(0)) && !is_told(&world, a_day));
        world.catch_up();
    }
}
