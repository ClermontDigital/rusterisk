use types::Repeatable;

use super::*;
use crate::{
    files::{
        made_up::{MadeUp, any},
        reserve::Reserve,
    },
    test_support::log_of,
};

const CALLS: Store = Store::Calls;
const NOW: Timestamp = Timestamp::UNIX_EPOCH;

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_second(seconds).unwrap()
}

fn page(store: &str, seq: u64, entry: &str) -> Page {
    let at = "2026-01-02T03:04:05Z";
    let inside = format!(r#""store":"{store}","seq":{seq},"at":"{at}","entry":{entry}"#);
    let json = format!(r#"{{"Journal":{{{inside}}}}}"#);
    let json = json.into_bytes().into();
    Page { seq, json }
}

fn start(files: &MadeUp, seed: u64) -> (Shelf<MadeUp>, Mutex<Book>) {
    let mut random = Repeatable::new(seed);
    let (shelf, past) = Shelf::open(files.clone(), &mut random);
    let book = Book::new(Some(past), Box::new(random), NOW);
    (shelf, Mutex::new(book))
}

fn add(book: &Mutex<Book>, count: usize) {
    for store in STORES {
        for _ in 0..count {
            open(book).add(store, Entry::Started, NOW);
        }
    }
}

/// A disk with ten entries in each store, and those entries.
fn full() -> (MadeUp, Each<Vec<Page>>) {
    let files = MadeUp::default();
    let (mut shelf, book) = start(&files, 1);
    add(&book, 10);
    shelf.catch_up(&book, Duration::ZERO);
    assert_eq!(shelf.next_due(), None);
    let pages = Each::new(|store| read_store(&files, store).1);
    assert_eq!((pages.calls.len(), pages.emergency.len()), (11, 10));
    (files, pages)
}

#[test]
fn a_fault_costs_only_the_line_that_it_is_in() {
    // The second one is from a newer engine.
    let entries = [r#""Started""#, r#"{"Moved":{"to":[1,2]}}"#, "7", "null"];
    let entries = (1..).zip(entries);
    let pages: Vec<_> = entries.map(|(n, it)| page("Calls", n, it)).collect();
    let whole: Vec<u8> = pages.iter().flat_map(line).collect();
    assert_eq!(read_lines(CALLS, &whole), (pages.clone(), true));

    for (place, byte) in whole.iter().enumerate() {
        let is_end = |byte: &&u8| **byte == b'\n';
        let before = whole[..place].iter().filter(is_end).count();

        // The file ends here, or it has zeros from here on.
        let (read, is_whole) = read_lines(CALLS, &whole[..place]);
        assert_eq!(read, pages[..before]);
        assert_eq!(is_whole, place == 0 || whole[place - 1] == b'\n');
        let mut damaged = whole.clone();
        damaged[place..].fill(0);
        assert_eq!(read_lines(CALLS, &damaged), (read, false));

        // Without its end, a line runs into the next one.
        let gone = if *byte == b'\n' { 2 } else { 1 };
        for other in [byte ^ 1, b'\n', b' '] {
            let mut damaged = whole.clone();
            damaged[place] = other;
            if damaged == whole {
                continue;
            }
            let mut left = pages.clone();
            left.drain(before..pages.len().min(before + gone));
            assert_eq!(read_lines(CALLS, &damaged), (left, false));
        }
    }
}

#[test]
fn what_is_not_ours_is_passed_over() {
    let read = |page: &Page| read_line(CALLS, line(page).strip_suffix(b"\n").unwrap());
    for seq in [1, LAST_NUMBER] {
        let good = page("Calls", seq, "null");
        assert_eq!(read(&good), Some(good));
    }
    let others = [
        page("Lines", 1, "null"),
        page("Calls", 0, "null"),
        page("Calls", LAST_NUMBER + 1, "null"),
        page("Calls", 1, "nothing"),
    ];
    for other in others {
        assert_eq!(read(&other), None, "{other:?}");
    }

    assert_eq!(number("00000000000000000007.jsonl"), Some(7));
    for name in [
        "7.jsonl",
        "+0000000000000000007.jsonl",
        "00000000000000000007",
        "00000000000000000007.jsonl.new",
        "00009999999999999999.jsonl",
        "99999999999999999999.jsonl",
        "000000000000000000é.jsonl",
    ] {
        assert_eq!(number(name), None, "{name}");
    }
}

/// As many as there is room for in the journal.
#[test]
fn the_newest_calls_for_help_are_there_after_a_start() {
    let files = MadeUp::default();
    let (mut shelf, book) = start(&files, 1);
    let made: Vec<_> = (0..JOURNAL_ENTRIES + 5).map(|n| at(n as i64)).collect();
    for some in made.chunks(500) {
        for at in some {
            open(&book).add(Store::Emergency, Entry::Started, *at);
        }
        shelf.catch_up(&book, Duration::ZERO);
    }
    let (_, past) = Shelf::open(files, &mut Repeatable::new(2));
    let (found, entries): (Vec<_>, Vec<_>) = past.attempts.into_iter().unzip();
    assert!(found == made[made.len() - JOURNAL_ENTRIES..]);
    assert!(entries.iter().all(|entry| *entry == Entry::Started));

    // An entry of a newer engine costs only itself.
    let pages = [r#""Started""#, r#"{"Newer":1}"#, r#""Started""#];
    let pages = pages.map(|entry| page("Emergency", 1, entry));
    assert_eq!(attempts(&pages).len(), 2);
}

/// Random changes to random files.
#[test]
fn whatever_is_on_the_disk_there_is_a_journal() {
    let (files, pages) = full();
    for seed in 0..200 {
        let mut random = Repeatable::new(seed);
        let files = files.power_cut(&mut random);
        let mut paths = files.all();
        paths.retain(|path| path == NAMES || path.ends_with(ENDING));
        assert_eq!(paths.len(), 4);
        for _ in 0..=any(&mut random, 3) {
            let path = &paths[any(&mut random, paths.len())];
            files.damage(path, |bytes| {
                let place = any(&mut random, bytes.len() + 1);
                match any(&mut random, 4) {
                    0 => bytes.truncate(place),
                    1 => bytes.insert(place, b'0'),
                    2 => bytes.extend_from_within(place..),
                    _ => {
                        if let Some(byte) = bytes.get_mut(place) {
                            *byte ^= 4;
                        }
                    }
                }
            });
        }
        let (_, past) = Shelf::open(files.clone(), &mut random);
        for store in STORES {
            let (found, all) = (past.unseen.get(store), pages.get(store));
            assert!(found.iter().is_sorted_by(|one, next| one.seq < next.seq));
            assert!(found.iter().all(|page| all.contains(page)));
            // Either nobody knows the name, or all of its numbers are above those of before.
            assert!(past.is_new || *past.last.get(store) >= RESERVED);
        }
        let (mut shelf, book) = start(&files, seed);
        add(&book, 1);
        shelf.catch_up(&book, Duration::ZERO);
        assert_eq!(shelf.next_due(), None);
        let (_, pages, _) = read_store(&files, Store::Emergency);
        let last = open(&book).stores.emergency.last;
        assert_eq!(pages.last().unwrap().seq, last);
    }
}

/// From some step on, the disk does nothing any more, and then the power fails.
#[test]
fn what_was_on_the_disk_stays_there() {
    let goes_well = |step: &usize| {
        let (files, pages) = full();
        files.fail(*step..usize::MAX);
        let (mut shelf, book) = start(&files, 2);
        add(&book, 5);
        shelf.catch_up(&book, TRY_AGAIN);
        let is_done = shelf.next_due().is_none();
        for seed in 0..5 {
            let files = files.power_cut(&mut Repeatable::new(seed));
            let (_, past) = Shelf::open(files, &mut Repeatable::new(3));
            for store in STORES {
                let (found, old) = (past.unseen.get(store), pages.get(store));
                assert!(found.len() >= old.len());
                assert!(found.iter().zip(old).all(|(found, old)| found == old));
                if is_done {
                    assert_eq!(*found, open(&book).stores.get(store).unseen);
                }
            }
        }
        is_done
    };
    let steps = (0..100).find(goes_well).unwrap();
    assert!(steps > 20, "{steps}");
}

/// The disk is full. What the reserve gives is for a new site and for whoever calls for help, and
/// everything else waits in memory, also when there is room for it.
#[test]
fn nobody_else_gets_what_is_left_of_the_reserve() {
    let (files, _) = full();
    let mut reserve = Reserve::default();
    reserve.due(&files, Duration::ZERO);
    let (mut shelf, book) = start(&files, 2);
    let waiting = || {
        let book = open(&book);
        STORES.map(|store| book.stores.get(store).unsaved.len())
    };
    files.limit(files.used());
    add(&book, 100);
    shelf.catch_up(&book, Duration::ZERO);
    assert!(!reserve::is_there(&files));
    // With the news of the start.
    assert_eq!(waiting(), [0, 101, 101]);
    add(&book, 1);
    shelf.catch_up(&book, Duration::ZERO);
    assert_eq!((waiting(), shelf.next_due()), ([0, 102, 102], None));

    // The next start knows only that there is no room for a new one.
    let (mut shelf, book) = start(&files, 3);
    shelf.reserve_is_gone();
    add(&book, 1);
    shelf.catch_up(&book, Duration::ZERO);
    let waits = |store| !open(&book).stores.get(store).unsaved.is_empty();
    assert_eq!(STORES.map(waits), [false, true, true]);
    files.limit(usize::MAX);
    reserve.due(&files, Duration::from_secs(60));
    shelf.catch_up(&book, Duration::from_secs(60));
    assert_eq!(STORES.map(waits), [false; 3]);
}

/// Such as a folder that belongs to somebody else after a restore by hand.
#[test]
fn a_store_that_cannot_be_written_holds_up_no_other() {
    for broken in STORES {
        let files = MadeUp::default();
        files.create(folder(broken)).unwrap();
        let (mut shelf, book) = start(&files, 1);
        let waits = |store| !open(&book).stores.get(store).unsaved.is_empty();
        add(&book, 10);
        shelf.catch_up(&book, Duration::ZERO);
        assert_eq!(shelf.next_due(), Some(TRY_AGAIN));
        assert_eq!(STORES.map(waits), STORES.map(|store| store == broken));
        // Nor does whoever calls for help wait until it is tried again.
        add(&book, 1);
        shelf.catch_up(&book, Duration::from_secs(1));
        let is_well = broken != Store::Emergency;
        assert_eq!(STORES.map(waits), [!is_well, true, true]);
    }
}

/// What waits for room is not on the disk, and whoever stops the engine then has to hear of it.
#[test]
fn it_says_what_is_only_in_memory() {
    let (files, _) = full();
    let mut reserve = Reserve::default();
    reserve.due(&files, Duration::ZERO);
    let (mut shelf, book) = start(&files, 2);
    let mut catch_up = |now| {
        let said = log_of(|| shelf.catch_up(&book, now));
        // What it says about the reserve is another matter.
        let is_ours = |line: &&str| line.contains(" its journal ") || line.contains(" journal is ");
        said.lines().filter(is_ours).collect::<String>()
    };
    files.fail(0..usize::MAX);
    add(&book, 1);
    let said = catch_up(Duration::ZERO);
    assert!(
        said.contains("the engine cannot write its journal"),
        "{said}"
    );
    // Once, however often it fails.
    assert_eq!(catch_up(TRY_AGAIN), "");
    files.fail(0..0);
    files.limit(files.used());
    for n in 2..5 {
        assert_eq!(catch_up(n * TRY_AGAIN), "");
    }
    files.limit(usize::MAX);
    reserve.due(&files, Duration::from_secs(60));
    let said = catch_up(Duration::from_secs(60));
    assert!(said.contains("the journal is on the disk again"), "{said}");

    files.limit(files.used());
    add(&book, 3);
    assert_eq!(catch_up(Duration::from_secs(61)), "");
    let said = log_of(|| shelf.end(&book, Duration::from_secs(62)));
    let missing = "calls=3 emergency=0 lines=3";
    assert!(said.contains(missing), "{said}");
    files.limit(usize::MAX);
    reserve.due(&files, Duration::from_secs(120));
    let said = log_of(|| shelf.end(&book, Duration::from_secs(120)));
    assert_eq!(said, "");
}

#[test]
fn a_call_for_help_is_written_at_once_again_although_another_store_still_fails() {
    let files = MadeUp::default();
    let (mut shelf, book) = start(&files, 1);
    let call_for_help = || open(&book).add(Store::Emergency, Entry::Started, NOW);
    let waits = || !open(&book).stores.emergency.unsaved.is_empty();
    files.fail(0..usize::MAX);
    call_for_help();
    shelf.catch_up(&book, Duration::ZERO);
    assert!(waits());
    // There is room for some entries, but not for a thousand.
    files.fail(0..0);
    files.limit(files.used() + 4_096);
    (0..FILE_ENTRIES).for_each(|_| open(&book).add(CALLS, Entry::Started, NOW));
    shelf.catch_up(&book, TRY_AGAIN);
    assert!(!waits() && shelf.next_due().is_some());
    call_for_help();
    shelf.catch_up(&book, TRY_AGAIN);
    assert!(!waits());
    // Until one of them fails itself. The next ones wait like all others.
    files.fail(0..usize::MAX);
    call_for_help();
    shelf.catch_up(&book, TRY_AGAIN);
    let steps = files.steps();
    call_for_help();
    shelf.catch_up(&book, TRY_AGAIN);
    assert!(waits() && files.steps() == steps);
}

/// With so many of them, each new one pushes out the one that the next file would begin with.
#[test]
fn an_attempt_that_fails_leaves_no_file_behind() {
    let files = MadeUp::default();
    let (mut shelf, book) = start(&files, 1);
    shelf.catch_up(&book, Duration::ZERO);
    let call_for_help = || open(&book).add(Store::Emergency, Entry::Started, NOW);
    // There is room to reserve numbers, but not for a thousand entries.
    files.limit(files.used() + 4_096);
    (0..JOURNAL_ENTRIES).for_each(|_| call_for_help());
    shelf.catch_up(&book, Duration::ZERO);
    let there = files.all();
    let mut now = Duration::ZERO;
    for _ in 0..50 {
        call_for_help();
        now += TRY_AGAIN;
        shelf.catch_up(&book, now);
        assert_eq!(files.all(), there);
    }
    // What fails itself waits like the others.
    let steps = files.steps();
    for _ in 0..50 {
        call_for_help();
        shelf.catch_up(&book, now + TRY_AGAIN / 2);
    }
    assert_eq!(files.steps(), steps);
    files.limit(usize::MAX);
    shelf.catch_up(&book, now + TRY_AGAIN);
    assert_eq!(shelf.next_due(), None);
    assert!(open(&book).stores.emergency.unsaved.is_empty());
    // And from then on it does not wait any more.
    call_for_help();
    shelf.catch_up(&book, now + TRY_AGAIN);
    assert!(open(&book).stores.emergency.unsaved.is_empty());
}
