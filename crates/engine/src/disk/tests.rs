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
    let files = MadeUp::default();
    let (disk, thread) = disk(Kept::open(files.clone()), Clock::start());
    Bench {
        files,
        disk,
        thread: thread::spawn(|| thread.run()),
        runtime: crate::new_runtime().unwrap(),
    }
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
    let site = Kept::open(files.clone()).choose();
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
    let files = MadeUp::default();
    let almost_a_minute = Duration::from_millis(59_500);
    let (disk, thread) = disk(Kept::open(files.clone()), Clock::started(almost_a_minute));
    let thread = thread::spawn(|| thread.run());
    let start = Instant::now();
    while !files.all().contains(&"starts.json".into()) {
        assert!(start.elapsed() < LONG, "nothing is written");
        thread::sleep(Duration::from_millis(1));
    }
    drop(disk);
    thread.join().unwrap();
}
