use link::Entry;
use types::Repeatable;

use super::*;
use crate::files::{
    made_up::{MadeUp, any},
    reserve::Reserve,
};

const CALLS: Store = Store::Calls;
const NOW: Timestamp = Timestamp::UNIX_EPOCH;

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
        let (_, pages) = read_store(&files, Store::Emergency);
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

#[test]
fn a_full_disk_has_room_for_the_journal_in_the_reserve() {
    let (files, _) = full();
    Reserve::default().due(&files, Duration::ZERO);
    let (mut shelf, book) = start(&files, 2);
    files.limit(files.used());
    add(&book, 100);
    shelf.catch_up(&book, Duration::ZERO);
    assert_eq!(shelf.next_due(), None);
    let unseen = &open(&book).stores.calls.unseen;
    assert_eq!(*unseen, read_store(&files, CALLS).1);
}
