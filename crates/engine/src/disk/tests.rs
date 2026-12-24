use std::{thread, time::Instant};

use tokio::runtime::Runtime;

use super::*;
use crate::{
    files::made_up::MadeUp,
    test_support::{LONG, site},
};

struct Bench {
    files: MadeUp,
    disk: Disk,
    thread: thread::JoinHandle<()>,
    runtime: Runtime,
}

fn bench() -> Bench {
    let files = with_reserve();
    let kept = Kept::open(files.clone(), None);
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
        self.runtime.block_on(self.disk.uses(Arc::clone(site)))
    }

    fn end(self) -> MadeUp {
        drop(self.disk);
        self.thread.join().unwrap();
        self.files
    }
}

/// The revision that the next start would find.
fn found(files: &MadeUp) -> Option<u64> {
    let site = Kept::open(files.clone(), None).choose();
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
    let mut kept = Kept::open(files.clone(), None);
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
    Kept::open(files, None).failed_with()
}

#[test]
fn a_site_is_announced_until_it_is_used_or_taken_back() {
    let bench = bench();
    let announce = |site: &Arc<Site>| {
        let site = Arc::clone(site);
        bench.runtime.block_on(bench.disk.announce(site));
    };
    let [first, second] = [1, 2].map(numbered);
    announce(&first);
    assert_eq!(would_blame(&bench.files), Some(1));
    assert!(bench.uses(&first));
    assert_eq!(would_blame(&bench.files), None);
    announce(&second);
    assert_eq!(would_blame(&bench.files), Some(2));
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
    announce(&second);
    assert!(start.elapsed() < PATIENCE + LONG / 2);
    drop(hangs);
    assert!(bench.uses(&second));
    assert_eq!(would_blame(&bench.end()), None);
}

/// Otherwise the next start would take it for a failure.
#[test]
fn it_writes_down_that_the_engine_was_asked_to_end() {
    let files = MadeUp::default();
    for _ in 0..10 {
        let mut kept = Kept::open(files.clone(), None);
        kept.choose();
        let (disk, thread) = disk(kept, Clock::start());
        let thread = thread::spawn(|| thread.run());
        let site = numbered(1);
        let runtime = crate::new_runtime().unwrap();
        assert!(runtime.block_on(disk.uses(site)));
        disk.end();
        drop(disk);
        thread.join().unwrap();
    }
    assert_eq!(found(&files), Some(1));
}
