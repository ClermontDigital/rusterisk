use std::{thread, time::Instant};

use link::{Budget, Entry, Store};
use sip::Home;
use tokio::runtime::Runtime;
use types::{Registration, Where};

use super::*;
use crate::{
    files::made_up::MadeUp,
    journal::{Each, Journal},
    network::Signalling,
    test_support::{LONG, RELEASE, desk_phone_was_here, new_sip, sent, site},
};

struct Bench {
    files: MadeUp,
    disk: Disk,
    thread: thread::JoinHandle<()>,
    runtime: Runtime,
}

fn bench() -> Bench {
    let files = with_reserve();
    let kept = Kept::open_somewhere(files.clone());
    let (disk, thread) = disk(kept, Clock::start());
    Bench {
        files,
        disk,
        thread: thread::spawn(|| thread.run()),
        runtime: crate::new_runtime().unwrap(),
    }
}

/// Then the thread does nothing by itself.
fn with_reserve() -> MadeUp {
    let files = MadeUp::default();
    Reserve::default().due(&files, Duration::ZERO);
    files
}

fn numbered(revision: u64) -> Arc<Site> {
    let site = site();
    Arc::new(Site { revision, ..site })
}

impl Bench {
    fn uses(&self, site: &Arc<Site>) -> bool {
        let site = sent(Arc::clone(site));
        self.runtime.block_on(self.disk.uses(site))
    }

    fn end(self) -> MadeUp {
        drop(self.disk);
        self.thread.join().unwrap();
        self.files
    }
}

fn journal(past: Option<Past>, disk: &Disk) -> Journal {
    let random = Box::new(SystemRandom::new().unwrap());
    Journal::new(Book::new(past, random, Timestamp::UNIX_EPOCH), disk.clone())
}

/// The thread has not begun yet.
fn with_journal(files: &MadeUp) -> (Journal, Disk, DiskThread<MadeUp>) {
    let (shelf, past) = Shelf::open(files.clone(), &mut SystemRandom::new().unwrap());
    let kept = Kept::open_somewhere(files.clone());
    let (disk, thread) = disk_with(kept, Some(shelf), Clock::start());
    (journal(Some(past), &disk), disk, thread)
}

/// How many entries the next start has for the server, with the two about itself.
fn entries(files: &MadeUp) -> usize {
    let (journal, ..) = with_journal(files);
    journal.hello(journal.id(), None, &Each::default());
    std::iter::from_fn(|| journal.next()).count()
}

/// It has done everything that anyone has wanted so far.
fn is_idle(disk: &Disk) -> bool {
    let state = disk.shared.state();
    state.wanted.is_empty() && state.busy_since.is_none()
}

fn wait_until(is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < LONG, "it never comes to that");
        thread::sleep(Duration::from_millis(1));
    }
}

/// The revision that the next start would find.
fn found(files: &MadeUp) -> Option<u64> {
    let site = Kept::open_somewhere(files.clone()).choose();
    site.map(|site| site.revision)
}

#[test]
fn whoever_waits_hears_whether_it_is_on_the_disk() {
    let bench = bench();
    assert!(bench.disk.report().saved.is_none());
    let start = Instant::now();
    for revision in 1..=20 {
        let site = numbered(revision);
        assert!(bench.uses(&site));
        assert!(Arc::ptr_eq(&bench.disk.report().saved.unwrap(), &site));
    }
    // It takes far less, also on a busy machine, unless the thread looks only by itself.
    assert!(start.elapsed() < PATIENCE, "{:?}", start.elapsed());
    bench.files.fail(0..usize::MAX);
    assert!(!bench.uses(&numbered(21)));
    assert!(bench.disk.report().saved.is_none());
    bench.files.fail(0..0);
    // What the last ones want is done as well.
    assert!(bench.uses(&numbered(22)));
    assert_eq!(found(&bench.end()), Some(22));
}

/// Not only at the next look, which can be a minute later.
#[test]
fn whoever_asks_hears_at_once_that_the_disk_is_full() {
    let bench = bench();
    assert!(bench.uses(&numbered(1)));
    wait_until(|| is_idle(&bench.disk));
    assert!(!bench.disk.report().is_full);
    bench.files.limit(bench.files.used());
    assert!(bench.uses(&numbered(2)));
    assert!(bench.disk.report().is_full);
    assert_eq!(found(&bench.end()), Some(2));
}

#[test]
fn nobody_waits_for_long_for_a_disk_that_hangs() {
    let bench = bench();
    let files = bench.files.clone();
    let hangs = files.hang();
    let start = Instant::now();
    assert!(!bench.uses(&numbered(1)));
    assert!(!bench.uses(&numbered(2)));
    let last = numbered(3);
    assert!(!bench.uses(&last));
    let time = start.elapsed();
    let expected = 3 * PATIENCE..3 * PATIENCE + LONG / 2;
    assert!(expected.contains(&time), "{time:?}");
    // Even now nobody waits to hear how things are.
    assert!(bench.disk.report().saved.is_none());

    drop(hangs);
    let start = Instant::now();
    while bench.disk.report().saved.is_none_or(|it| it != last) {
        assert!(start.elapsed() < LONG, "it does not go on");
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(found(&bench.end()), Some(3));
}

/// The network hears it with the first site, and the server with each status.
#[test]
fn a_start_says_whether_this_machine_is_a_copy() {
    let runtime = crate::new_runtime().unwrap();
    let files = with_reserve();
    let on = |machine: &str| Machine {
        here: crate::kept::Id::parse(machine),
        confirmed: None,
    };
    for (machine, may) in [("first", true), ("second", false), ("first", true)] {
        let (disk, opening, mut at_start) = begin(LONG);
        let (opening, on_it) = (opening.on(on(machine)), files.clone());
        let thread = thread::spawn(|| opening.run(|| Ok(on_it), || RELEASE.into()));
        runtime.block_on(at_start.open()).unwrap();
        let found = runtime.block_on(at_start.read(Clock::start(), true));
        assert_eq!(found.unwrap().before.may_sign_in, may);
        wait_until(|| disk.report().has_read);
        assert_eq!(disk.report().about_machine.is_some(), !may);
        disk.end();
        drop(disk);
        thread.join().unwrap().unwrap();
    }
}

/// The main thread does not wait for ever, and what it did not wait for comes later.
#[test]
fn a_start_waits_only_for_a_while() {
    let runtime = crate::new_runtime().unwrap();
    let soon = Duration::from_millis(50);
    let start = |files: &MadeUp, patience| {
        let (disk, opening, at_start) = begin(patience);
        let files = files.clone();
        let thread = thread::spawn(|| opening.run(|| Ok(files), || RELEASE.into()));
        (disk, at_start, thread)
    };
    let files = with_reserve();
    let mut kept = Kept::open_somewhere(files.clone());
    kept.uses(Duration::ZERO, sent(numbered(1)));
    kept.end(Duration::ZERO);
    for has_time in [true, false] {
        let hangs = (!has_time).then(|| files.hang());
        let (disk, mut at_start, thread) = start(&files, if has_time { LONG } else { soon });
        runtime.block_on(at_start.open()).unwrap();
        let found = runtime.block_on(at_start.read(Clock::start(), true));
        let revision = found.map(|found| found.site.unwrap().revision);
        assert_eq!(revision, has_time.then_some(1));
        drop(hangs);
        let begin = Instant::now();
        while disk.report().can_try == has_time {
            assert!(begin.elapsed() < LONG, "it does not say so");
            thread::sleep(Duration::from_millis(1));
        }
        let again = runtime.block_on(disk.try_again());
        assert_eq!(again.is_some(), !has_time);
        disk.end();
        drop(disk);
        thread.join().unwrap().unwrap();
    }

    // Whoever stops meanwhile blames nobody.
    for _ in 0..5 {
        let hangs = files.hang();
        let (disk, at_start, thread) = start(&files, soon);
        runtime.block_on(at_start.read(Clock::start(), true));
        disk.end();
        drop((disk, hangs));
        thread.join().unwrap().unwrap();
    }
    assert_eq!(found(&files), Some(1));
}

/// Whoever calls meanwhile waits for both.
#[test]
fn a_start_waits_for_two_answers_no_longer_than_for_one() {
    let runtime = crate::new_runtime().unwrap();
    let patience = Duration::from_secs(2);
    let files = with_reserve();
    let hangs = files.hang();
    let (disk, opening, mut at_start) = begin(patience);
    let on_it = files.clone();
    let thread = thread::spawn(move || {
        let open = || {
            thread::sleep(patience * 3 / 4);
            Ok(on_it)
        };
        opening.run(open, || RELEASE.into())
    });
    let start = Instant::now();
    runtime.block_on(at_start.open()).unwrap();
    assert!(start.elapsed() < patience, "it answers too late");
    let found = runtime.block_on(at_start.read(Clock::start(), true));
    let time = start.elapsed();
    assert!(found.is_none());
    assert!((patience..patience * 3 / 2).contains(&time), "{time:?}");
    drop((hangs, disk));
    thread.join().unwrap().unwrap();
}

/// The network does not know it before that, and what it says would take the place of the homes.
#[test]
fn what_comes_too_late_stays_until_somebody_has_it() {
    let files = with_reserve();
    let homes = vec![Home {
        device: types::DeviceId::parse("d3f9c2a81b7e4d605").unwrap(),
        address: Where::Direct([192, 168, 1, 5].into()),
        missing: Duration::from_secs(7),
    }];
    let now = Clock::start().now();
    let was_here = desk_phone_was_here();
    let places = Places {
        phones: vec![was_here.clone()],
        homes: homes.clone(),
        lines: Vec::new(),
    };
    let (journal, disk, thread) = with_journal(&files);
    journal.add(Store::Emergency, Entry::Started, now.wall);
    drop((journal, disk));
    thread.run();
    let mut kept = Kept::open_somewhere(files.clone());
    kept.uses(Duration::ZERO, sent(numbered(1)));
    kept.set_phones(now, places.clone());
    kept.end(Duration::ZERO);

    let hangs = files.hang();
    let (disk, opening, at_start) = begin(Duration::from_millis(50));
    let on_it = files.clone();
    let thread = thread::spawn(|| opening.run(|| Ok(on_it), || RELEASE.into()));
    let runtime = crate::new_runtime().unwrap();
    let found = runtime.block_on(at_start.read(Clock::start(), true));
    assert!(found.is_none());
    // With a site from the server, it counts again where the phones are.
    let (say, _answer) = oneshot::channel();
    disk.want(|wanted| wanted.uses = Some((sent(numbered(2)), say)));
    disk.phones(now, Places::default());
    drop(hangs);
    // Not a start. The third one that nobody ends would leave the phones out.
    let known = || {
        let kept = Kept::open_uncounted(files.clone(), now);
        kept.read_phones(now.wall)
    };
    wait_until(|| is_idle(&disk));
    assert_eq!(known(), places);
    disk.phones(now, Places::default());
    wait_until(|| is_idle(&disk));
    assert_eq!(known(), places);

    let late = disk.late().unwrap();
    assert_eq!(late.places.homes, homes);
    // Its time has gone on meanwhile.
    let seconds_left = late.places.phones[0].seconds_left;
    let is_here = Registration {
        seconds_left,
        ..was_here
    };
    assert_eq!(late.places.phones, [is_here]);
    assert_eq!(late.attempts, [(now.wall, Entry::Started)]);
    assert_eq!(disk.late(), None);
    disk.phones(now, Places::default());
    wait_until(|| is_idle(&disk));
    assert_eq!(known(), Places::default());
    drop(disk);
    thread.join().unwrap().unwrap();
}

/// The first site can come hours later, and then somebody else can be at that address.
#[test]
fn the_time_of_a_phone_goes_on_while_its_place_waits() {
    let (disk, _thread) = disk(Kept::open_somewhere(MadeUp::default()), Clock::start());
    let phones = [1, 60].map(|seconds_left| Registration {
        seconds_left,
        ..desk_phone_was_here()
    });
    let homes = vec![Home {
        device: phones[0].device.clone(),
        address: Where::Direct(phones[0].address.ip()),
        missing: Duration::from_secs(7),
    }];
    let places = Places {
        phones: phones.into(),
        homes: homes.clone(),
        lines: Vec::new(),
    };
    let attempts = Vec::new();
    let minutes = [5, 60].map(|left| UsedUp {
        left: Duration::from_secs(left),
        minutes: vec![(Budget::Site, 7)],
    });
    disk.comes_late(Before {
        places,
        attempts,
        minutes: minutes.into(),
        may_sign_in: true,
    });
    let waited = Duration::from_secs(10);
    disk.shared.state().late.as_mut().unwrap().0 -= waited;
    // What the exchange says before it knows of these would take their place.
    disk.minutes(Clock::start().now(), Vec::new());
    assert!(disk.shared.state().wanted.minutes.is_none());
    let Before {
        places, minutes, ..
    } = disk.late().unwrap();
    let Places {
        phones, homes: at, ..
    } = places;
    let left: Vec<_> = phones.iter().map(|phone| phone.seconds_left).collect();
    // The test itself can take a while.
    assert!(matches!(left[..], [40..=50]), "{left:?}");
    assert_eq!(at, homes);
    let left: Vec<_> = minutes.iter().map(|part| part.left.as_secs()).collect();
    assert!(matches!(left[..], [40..=50]), "{left:?}");
}

/// Whenever the last engine has ended, and whichever file it could not write.
#[test]
fn a_place_from_before_a_new_password_does_not_count_with_the_site_that_has_it() {
    let now = Clock::start().now();
    let old = Site {
        revision: 1,
        ..site()
    };
    let mut new = Site {
        revision: 2,
        ..site()
    };
    let password = types::SipDigest::parse(&"0".repeat(32)).ok();
    new.extensions[0].devices[0].digest.clone_from(&password);
    let [old, new] = [old, new].map(Arc::new);
    // Whether the next start has the new site, and the phones: in the file, and those it calls.
    let look = |files: &MadeUp| {
        let copy = files.power_cut(&mut types::Repeatable::new(1));
        let mut kept = Kept::open_somewhere(copy);
        let site = kept.choose().unwrap();
        let places = kept.read_phones(now.wall);
        let mut devices = site.extensions.iter().flat_map(|it| &it.devices);
        let is_new = devices.any(|device| device.digest == password);
        let in_the_file = places.phones.len();
        let mut sip = new_sip(site);
        Signalling::restore(&mut sip, now, places, &mut sip::Out::default());
        (is_new, in_the_file, sip.phones(now).len())
    };
    // Nothing goes well from this step on, or everything but this step.
    for (is_over, is_late) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut seen = Vec::new();
        for step in 0..100 {
            let files = with_reserve();
            let mut kept = Kept::open_somewhere(files.clone());
            kept.uses(Duration::ZERO, sent(Arc::clone(&old)));
            let places = Places {
                phones: vec![desk_phone_was_here()],
                homes: Vec::new(),
                lines: Vec::new(),
            };
            kept.set_phones(now, places);
            kept.end(Duration::ZERO);
            assert_eq!(look(&files), (false, 1, 1));

            let mut kept = Kept::open_somewhere(files.clone());
            kept.choose().unwrap();
            if is_late {
                kept.came_too_late(Duration::ZERO);
            }
            let (_disk, mut thread) = disk(kept, Clock::start());
            let end = if is_over { usize::MAX } else { step + 1 };
            files.fail(step..end);
            let (say, _answer) = oneshot::channel();
            thread.work(Wanted {
                uses: Some((sent(Arc::clone(&new)), say)),
                phones: Some((now, Places::default())),
                ..Wanted::default()
            });
            seen.push(look(&files));
        }
        assert!(!seen.contains(&(true, 1, 1)), "{seen:?}");
        // If the disk took nothing of the new site, the next start has the old one with the old
        // password, until the server sends the new one. Some have the new site beside the old place.
        assert!(seen.contains(&(true, 1, 0)), "{seen:?}");
        assert_eq!(seen[99], (true, 0, 0));
    }
}

/// The engine has begun another one, and the next start still has to find this one.
#[test]
fn a_journal_that_was_read_too_late_stays_as_it_is() {
    let runtime = crate::new_runtime().unwrap();
    let files = with_reserve();
    let ids = [true, false, true].map(|has_time| {
        let hangs = (!has_time).then(|| files.hang());
        let soon = Duration::from_millis(50);
        let (disk, opening, at_start) = begin(if has_time { LONG } else { soon });
        let on_it = files.clone();
        let thread = thread::spawn(|| opening.run(|| Ok(on_it), || RELEASE.into()));
        let found = runtime.block_on(at_start.read(Clock::start(), true));
        assert_eq!(found.is_some(), has_time);
        let journal = journal(found.and_then(|found| found.journal), &disk);
        drop(hangs);
        let id = journal.id();
        drop((journal, disk));
        thread.join().unwrap().unwrap();
        id
    });
    assert_eq!(ids[0], ids[2]);
    assert_ne!(ids[0], ids[1]);
}

/// The disk took so long that nobody waits for the answer any more.
#[test]
fn a_site_that_nobody_took_gets_another_try() {
    let files = with_reserve();
    let mut kept = Kept::open_somewhere(files.clone());
    kept.uses(Duration::ZERO, sent(numbered(1)));
    let mut kept = Kept::open_somewhere(files.clone());
    assert!(kept.choose().is_some());
    kept.came_too_late(Duration::ZERO);
    let (disk, thread) = disk(kept, Clock::start());
    let thread = thread::spawn(|| thread.run());
    assert!(disk.report().can_try);
    let (say, answer) = oneshot::channel();
    drop(answer);
    disk.want(|wanted| wanted.next = Some(Next::Again(say)));
    wait_until(|| is_idle(&disk));
    assert!(disk.report().can_try);
    drop(disk);
    thread.join().unwrap();
}

/// Not only at the end, because the power can fail at any time.
#[test]
fn an_entry_goes_to_the_disk_at_once() {
    let files = with_reserve();
    let (journal, disk, thread) = with_journal(&files);
    let thread = thread::spawn(|| thread.run());
    wait_until(|| is_idle(&disk));
    journal.add(Store::Emergency, Entry::Started, Timestamp::UNIX_EPOCH);
    wait_until(|| is_idle(&disk));
    let after_a_power_cut = files.power_cut(&mut types::Repeatable::new(1));
    assert_eq!(entries(&after_a_power_cut), 2 + 1 + 2);
    drop((journal, disk));
    thread.join().unwrap();
}

/// It can have room again by then.
#[test]
fn what_the_disk_did_not_take_gets_another_try_at_the_end() {
    let files = with_reserve();
    let (journal, disk, thread) = with_journal(&files);
    let thread = thread::spawn(|| thread.run());
    files.fail(0..usize::MAX);
    journal.add(Store::Emergency, Entry::Started, Timestamp::UNIX_EPOCH);
    wait_until(|| disk.report().is_behind);
    files.fail(0..0);
    drop((journal, disk));
    thread.join().unwrap();
    assert_eq!(entries(&files), 2 + 1 + 2);
}

#[test]
fn whoever_comes_second_hears_it_or_ends_later() {
    let runtime = crate::new_runtime().unwrap();
    let in_use = || Err::<MadeUp, _>(InUse);
    let (_disk, opening, mut at_start) = begin(LONG);
    let thread = thread::spawn(move || opening.run(in_use, || RELEASE.into()));
    assert!(runtime.block_on(at_start.open()).is_err());
    assert!(thread.join().unwrap().is_err());

    let patience = Duration::from_secs(1);
    let (_disk, opening, mut at_start) = begin(patience);
    let (go_on, waits) = std::sync::mpsc::channel::<()>();
    let thread = thread::spawn(move || {
        let open = || {
            let _ = waits.recv();
            in_use()
        };
        opening.run(open, || RELEASE.into())
    });
    assert!(runtime.block_on(at_start.open()).is_ok());
    // It has waited long enough, and does not wait once more.
    let start = Instant::now();
    let found = runtime.block_on(at_start.read(Clock::start(), true));
    assert!(found.is_none() && start.elapsed() < patience);
    drop(go_on);
    assert!(thread.join().unwrap().is_err());
}

/// Calls go on, so this thread has to as well.
#[test]
fn a_panic_does_not_end_the_thread() {
    let bench = bench();
    bench.files.panic();
    assert!(!bench.uses(&numbered(1)));
    assert!(bench.uses(&numbered(2)));
    assert_eq!(found(&bench.end()), Some(2));
}

/// It does not wait for the next question, and does what is due by itself.
#[test]
fn what_is_due_happens_without_a_question() {
    let files = with_reserve();
    let almost_a_minute = Duration::from_millis(59_500);
    let mut kept = Kept::open_somewhere(files.clone());
    kept.choose();
    let steps = files.steps();
    let (disk, thread) = disk(kept, Clock::started(almost_a_minute));
    let thread = thread::spawn(|| thread.run());
    let start = Instant::now();
    while files.steps() == steps {
        assert!(start.elapsed() < LONG, "nothing is written");
        thread::sleep(Duration::from_millis(1));
    }
    drop(disk);
    thread.join().unwrap();
}

/// With which one the engine would have failed if it failed now.
fn would_blame(files: &MadeUp) -> Option<u64> {
    let files = files.power_cut(&mut types::Repeatable::new(1));
    Kept::open_somewhere(files).failed_with()
}

#[test]
fn a_site_is_announced_until_it_is_used_or_taken_back() {
    let bench = bench();
    let announce = |site: &Arc<Site>| {
        let site = sent(Arc::clone(site));
        bench.runtime.block_on(bench.disk.announce(site));
    };
    let [first, second, third] = [1, 2, 3].map(numbered);
    assert!(bench.uses(&first));
    announce(&second);
    assert_eq!(would_blame(&bench.files), Some(2));
    assert!(bench.uses(&second));
    assert_eq!(would_blame(&bench.files), None);
    announce(&third);
    assert_eq!(would_blame(&bench.files), Some(3));
    bench.disk.take_back();
    let start = Instant::now();
    while would_blame(&bench.files).is_some() {
        assert!(start.elapsed() < LONG, "the note stays");
        thread::sleep(Duration::from_millis(1));
    }

    // Nobody waits for a disk that hangs, and it must not blame the site later.
    let hangs = bench.files.clone();
    let hangs = hangs.hang();
    let start = Instant::now();
    announce(&third);
    assert!(start.elapsed() < PATIENCE + LONG / 2);
    drop(hangs);
    assert!(bench.uses(&third));
    assert_eq!(would_blame(&bench.end()), None);
}

/// Otherwise the next start would take it for a failure.
#[test]
fn it_writes_down_that_the_engine_was_asked_to_end() {
    let files = MadeUp::default();
    for _ in 0..10 {
        let mut kept = Kept::open_somewhere(files.clone());
        kept.choose();
        let (disk, thread) = disk(kept, Clock::start());
        let thread = thread::spawn(|| thread.run());
        let site = sent(numbered(1));
        let runtime = crate::new_runtime().unwrap();
        assert!(runtime.block_on(disk.uses(site)));
        disk.end();
        drop(disk);
        thread.join().unwrap();
    }
    assert_eq!(found(&files), Some(1));
}
