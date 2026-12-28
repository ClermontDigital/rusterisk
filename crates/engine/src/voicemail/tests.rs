use std::{
    sync::mpsc::{self, Receiver as Rung},
    thread::JoinHandle,
};

use types::{Lane, MessageId, RecordId, Repeatable};

use super::*;
use crate::{
    files::made_up::MadeUp,
    queue::{Crowd, Receiver, queue},
    test_support::{LONG, leg, record},
};

/// The thread with a disk in memory, and the exchange in the place of the test.
struct Bench {
    voicemail: Option<Voicemail>,
    events: Receiver<Input>,
    rung: Rung<()>,
    files: MadeUp,
    memory: Memory,
    thread: JoinHandle<()>,
}

fn bench() -> Bench {
    bench_on(MadeUp::default())
}

fn bench_on(files: MadeUp) -> Bench {
    let (voicemail, opening) = begin();
    let (ring, rung) = mpsc::channel();
    let (to_exchange, events) = queue(&Crowd::default(), move || {
        let _ = ring.send(());
    });
    let disk = files.clone();
    let random = || Ok(Box::new(Repeatable::new(1)) as Box<dyn Random + Send>);
    let most = 2_000_000_000;
    let world = (Clock::start(), Memory::default());
    let memory = world.1.clone();
    let thread = thread::spawn(move || {
        opening.run_with(move || disk.clone(), random, most, world, to_exchange);
    });
    Bench {
        voicemail: Some(voicemail),
        events,
        rung,
        files,
        memory,
        thread,
    }
}

fn a() -> LegId {
    leg(Lane::Ordinary, 1)
}

fn extension() -> ExtensionId {
    ExtensionId::generate(&mut Repeatable::new(7))
}

fn begins(leg: LegId) -> MessageOrder {
    MessageOrder::Begin {
        leg,
        record: record(),
        extension: extension(),
        number: Some("0491570156".into()),
        device: None,
    }
}

/// So many seconds of sound.
fn sound(leg: LegId, seconds: u32) -> impl Iterator<Item = Recorded> {
    (0..seconds * 50).map(move |packet| Recorded {
        leg,
        at: packet * 160,
        sound: vec![0x2a; 160],
    })
}

impl Bench {
    fn voicemail(&self) -> &Voicemail {
        self.voicemail.as_ref().unwrap()
    }

    /// Waits until the thread has taken everything that was ordered.
    fn is_taken(&self) {
        let end = Instant::now() + LONG;
        while !self.voicemail().shared.state().jobs.is_empty() {
            assert!(Instant::now() < end, "the thread takes nothing");
            thread::yield_now();
        }
    }

    fn next(&self) -> MessageEvent {
        let end = Instant::now() + LONG;
        loop {
            match self.events.next() {
                Some(Input::Message(event)) => return event,
                Some(other) => panic!("{other:?}"),
                None => {
                    let rest = end.saturating_duration_since(Instant::now());
                    self.rung.recv_timeout(rest).expect("a word");
                }
            }
        }
    }

    /// Somebody begins, and there is room.
    fn begins(&self, leg: LegId) {
        self.voicemail().order(begins(leg));
        assert_eq!(self.next(), MessageEvent::Go { leg });
    }

    /// Whether somebody has left a message, and how long it is.
    fn left(&self) -> (RecordId, MessageId, u32) {
        match self.next() {
            MessageEvent::Left {
                record,
                extension: of,
                message,
                seconds,
            } => {
                assert_eq!(of, extension());
                (record, message, seconds)
            }
            other => panic!("{other:?}"),
        }
    }

    fn change(&self, change: Change) -> Result<(), Box<str>> {
        let runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = { runtime }.enable_time().build().unwrap();
        runtime.block_on(self.voicemail().change(change))
    }

    fn count(&self, kind: &str) -> usize {
        let all = self.files.all();
        all.iter().filter(|path| path.ends_with(kind)).count()
    }

    /// Nobody wants anything any more.
    fn end(mut self) {
        self.voicemail = None;
        self.thread.join().unwrap();
    }
}

/// What is said waits in memory until it is on the disk, and nobody has counted that. So above
/// the first level no recording begins. One that runs is kept.
#[test]
fn nobody_begins_a_message_while_memory_is_tight() {
    let bench = bench();
    let b = leg(Lane::Ordinary, 2);
    bench.begins(a());
    for level in [Level::Tight, Level::Short, Level::VeryShort] {
        bench.memory.is(level);
        bench.voicemail().order(begins(b));
        assert_eq!(bench.next(), MessageEvent::No { leg: b });
    }
    bench.voicemail().sound(sound(a(), 2));
    bench.voicemail().order(MessageOrder::End { leg: a() });
    let (_, _, seconds) = bench.left();
    assert_eq!(seconds, 2);
    assert_eq!(bench.count(".wav"), 1);
    bench.memory.is(Level::Fine);
    bench.begins(b);
    bench.end();
}

#[test]
fn somebody_leaves_a_message() {
    let bench = bench();
    bench.begins(a());
    assert!(bench.voicemail().takes_messages());
    bench.voicemail().sound(sound(a(), 3));
    bench.voicemail().order(MessageOrder::End { leg: a() });
    let (of, message, seconds) = bench.left();
    assert_eq!((of, seconds), (record(), 3));
    assert_eq!((bench.count(".wav"), bench.count(".json")), (1, 1));

    assert_eq!(bench.change(Change::Heard(extension(), message)), Ok(()));
    assert_eq!(bench.change(Change::Delete(extension(), message)), Ok(()));
    assert_eq!(bench.count(".json"), 0);
    // Whoever is still speaking hears that there is nobody any more.
    bench.begins(a());
    assert_eq!(bench.change(Change::Erase(extension())), Ok(()));
    assert_eq!(bench.next(), MessageEvent::No { leg: a() });
    assert_eq!(bench.files.all(), Vec::<String>::new());
    bench.end();
}

/// What was said is on the disk long before the end.
#[test]
fn it_is_written_down_while_somebody_speaks() {
    let bench = bench();
    bench.begins(a());
    let before = bench.files.used();
    bench.voicemail().sound(sound(a(), 3));
    // Nobody has woken it.
    let end = Instant::now() + LONG;
    while bench.files.used() == before {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(20));
    }
    bench.end();
}

#[test]
fn a_call_that_ends_before_its_turn_leaves_nothing() {
    let bench = bench();
    bench.begins(a());
    let other = leg(Lane::Ordinary, 2);
    {
        let _hangs = bench.files.hang();
        // This one it has to wait for.
        bench.voicemail().order(MessageOrder::End { leg: a() });
        bench.is_taken();
        for _ in 0..1000 {
            bench.voicemail().order(begins(other));
            bench.voicemail().order(MessageOrder::End { leg: other });
        }
        assert!(bench.voicemail().shared.state().jobs.is_empty());
        // The server does not wait for ever.
        let change = Change::Erase(extension());
        assert_eq!(bench.change(change), Err(TOO_SLOW.into()));
    }
    // There was no word about the other one.
    bench.begins(leg(Lane::Ordinary, 3));
    bench.end();
}

/// The server has heard that it failed. Done when the disk answers again, it would take away the
/// message that was left meanwhile.
#[test]
fn a_change_that_was_too_slow_is_not_made_later() {
    let bench = bench();
    bench.begins(a());
    bench.voicemail().sound(sound(a(), 2));
    {
        let _hangs = bench.files.hang();
        // This one it has to wait for, and the message is there only after it.
        bench.voicemail().order(MessageOrder::End { leg: a() });
        bench.is_taken();
        let change = Change::Erase(extension());
        assert_eq!(bench.change(change), Err(TOO_SLOW.into()));
    }
    let (_, message, seconds) = bench.left();
    assert_eq!(seconds, 2);
    // This one comes after the one that was too slow.
    assert_eq!(bench.change(Change::Heard(extension(), message)), Ok(()));
    assert_eq!((bench.count(".wav"), bench.count(".json")), (1, 1));
    bench.end();
}

#[test]
fn no_more_waits_for_a_slow_disk_than_there_is_room_for() {
    let bench = bench();
    bench.begins(a());
    {
        let _hangs = bench.files.hang();
        let other = leg(Lane::Ordinary, 2);
        bench.voicemail().order(MessageOrder::End { leg: other });
        bench.voicemail().order(begins(other));
        bench.is_taken();
        for _ in 0..PACKETS / 100 + 5 {
            bench.voicemail().sound(sound(a(), 2));
        }
        let state = bench.voicemail().shared.state();
        assert_eq!((state.jobs.len(), state.packets), (PACKETS, PACKETS));
        assert!(state.lost > 0);
    }
    assert!(matches!(bench.next(), MessageEvent::Go { .. }));
    bench.voicemail().order(MessageOrder::End { leg: a() });
    assert_eq!(bench.left().2, 2);
    // Whoever comes then has all the room again.
    let third = leg(Lane::Ordinary, 3);
    bench.begins(third);
    bench.voicemail().sound(sound(third, 2));
    bench.voicemail().order(MessageOrder::End { leg: third });
    assert_eq!(bench.left().2, 2);
    bench.end();
}

/// The server asks again and again while the disk does not answer.
#[test]
fn only_so_many_changes_wait_for_a_slow_disk() {
    let bench = bench();
    bench.begins(a());
    let change = Change::Erase(extension());
    {
        let _hangs = bench.files.hang();
        bench.voicemail().order(MessageOrder::End { leg: a() });
        bench.is_taken();
        let runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = { runtime }.enable_time().build().unwrap();
        let answers = runtime.block_on(async {
            let mut asked = tokio::task::JoinSet::new();
            for _ in 0..=CHANGES {
                let voicemail = bench.voicemail().clone();
                asked.spawn(async move { voicemail.change(change).await });
            }
            asked.join_all().await
        });
        let count = |why: &str| answers.iter().filter(|it| **it == Err(why.into())).count();
        assert_eq!((count(TOO_MANY), count(TOO_SLOW)), (1, CHANGES));
    }
    // When it answers again, there is room again.
    bench.is_taken();
    assert_eq!(bench.change(change), Ok(()));
    bench.end();
}

/// Whoever cannot leave a message hears so, and does not wait for the tone.
#[test]
fn whoever_is_refused_hears_of_it() {
    let bench = bench();
    let for_help = leg(Lane::Emergency, 1);
    bench.voicemail().order(begins(for_help));
    assert_eq!(bench.next(), MessageEvent::No { leg: for_help });
    bench.end();
}

/// Nobody goes on speaking to a disk that takes no more.
#[test]
fn a_disk_that_fills_up_ends_the_message() {
    let bench = bench();
    bench.begins(a());
    bench.files.limit(bench.files.used() + 1000);
    bench.voicemail().sound(sound(a(), 3));
    assert_eq!(bench.next(), MessageEvent::No { leg: a() });
    bench.end();
}

#[test]
fn without_a_folder_nobody_leaves_a_message() {
    let files = MadeUp::default();
    files.hide_names();
    let bench = bench_on(files);
    bench.voicemail().order(begins(a()));
    assert_eq!(bench.next(), MessageEvent::No { leg: a() });
    assert!(!bench.voicemail().takes_messages());
    bench.voicemail().sound(sound(a(), 1));
    bench.voicemail().order(MessageOrder::End { leg: a() });
    let change = Change::Erase(extension());
    assert_eq!(bench.change(change), Err(NO_FOLDER.into()));
    bench.end();
}

/// A volume that comes late, or whose rights are put right, needs no new start of the engine.
#[test]
fn a_folder_that_comes_later_is_found() {
    let files = MadeUp::default();
    files.hide_names();
    let bench = bench_on(files);
    bench.voicemail().order(begins(a()));
    assert_eq!(bench.next(), MessageEvent::No { leg: a() });
    bench.files.show_names();
    let end = Instant::now() + LONG;
    while !bench.voicemail().takes_messages() {
        assert!(Instant::now() < end, "nobody looks for the folder again");
        thread::sleep(LOOKS_AGAIN);
    }
    bench.begins(a());
    bench.voicemail().sound(sound(a(), 2));
    bench.voicemail().order(MessageOrder::End { leg: a() });
    assert_eq!(bench.left().2, 2);
    assert_eq!(bench.change(Change::Erase(extension())), Ok(()));
    bench.end();
}

#[test]
fn after_a_panic_the_next_one_can_leave_a_message() {
    let bench = bench();
    bench.begins(a());
    bench.voicemail().sound(sound(a(), 3));
    bench.files.panic();
    let other = leg(Lane::Ordinary, 2);
    bench.voicemail().order(begins(other));
    // Nobody knows any more what the first one has said.
    assert_eq!(bench.next(), MessageEvent::No { leg: a() });
    let third = leg(Lane::Ordinary, 3);
    bench.begins(third);
    assert_eq!(bench.count(".part"), 1);
    bench.voicemail().sound(sound(third, 2));
    bench.voicemail().order(MessageOrder::End { leg: third });
    assert_eq!(bench.left().2, 2);
    bench.end();
}

/// The engine ends, or the exchange has failed.
#[test]
fn what_was_said_is_kept_when_everything_ends() {
    let bench = bench();
    bench.begins(a());
    bench.voicemail().sound(sound(a(), 5));
    let files = bench.files.clone();
    bench.end();
    let kinds = [".part", ".wav", ".json"];
    let counts = kinds.map(|kind| files.all().iter().filter(|it| it.ends_with(kind)).count());
    assert_eq!(counts, [0, 1, 1]);
}
