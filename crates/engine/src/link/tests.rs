use std::{
    os::unix::net::UnixStream as Stream,
    thread,
    time::{Duration, Instant},
};

use calls::OnLine;
use link::{EmergencyRoute, Entry, Office, Renumbered, Store, TrunkPassword};
use tempfile::TempDir;
use types::{CallId, DeviceId, ExtensionId, Lane, Where, limits};

use super::*;
use crate::{
    disk::disk,
    files::{self, made_up::MadeUp},
    kept::Kept,
    memory::Meter,
    queue::{Crowd, Receiver, queue},
    test_support::{self, LONG, RELEASE, Server, log_of, own_user, sent, signed_in, site},
};

/// The thread, and the test in place of the exchange and the network.
struct Bench {
    // Without these two, the threads end. So they go first.
    _end: oneshot::Sender<()>,
    journal: Journal,
    /// What the exchange has for the server.
    wakes: Wakes,
    /// This one and that of the disk.
    _threads: Threads,
    tasks: Receiver<Task>,
    memory: Memory,
    files: MadeUp,
    path: PathBuf,
    clock: Clock,
    tickets: Tickets,
    _folder: TempDir,
}

struct Threads(Vec<thread::JoinHandle<()>>);

impl Drop for Threads {
    fn drop(&mut self) {
        for thread in self.0.drain(..) {
            let thread = thread.join();
            assert!(thread::panicking() || thread.is_ok());
        }
    }
}

fn bench(user: u32, site: Option<Site>) -> Bench {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    bench_at(folder, path, user, site)
}

fn bench_at(folder: TempDir, path: PathBuf, user: u32, site: Option<Site>) -> Bench {
    let files = MadeUp::default();
    let kept = Kept::open_somewhere(files.clone());
    let site = site.map(Arc::new);
    bench_on(folder, path, user, site, (files, kept), Clock::start())
}

fn bench_on(
    folder: TempDir,
    path: PathBuf,
    user: u32,
    site: Option<Arc<Site>>,
    disk: (MadeUp, Kept<MadeUp>),
    clock: Clock,
) -> Bench {
    bench_of(folder, link_at(path, user, site), disk, clock)
}

fn link_at(path: PathBuf, user: u32, site: Option<Arc<Site>>) -> Link {
    Link {
        path,
        user,
        site,
        settings: Vec::new(),
        is_shut: false,
        is_hidden: false,
        local: vec!["192.168.0.0/16".parse().unwrap()],
        calls: without_limits(),
        last_ends: LAST_ENDS,
    }
}

/// Of the engine itself.
fn without_limits() -> calls::Settings {
    calls::Settings {
        most_minutes: u32::MAX,
        most_overseas_minutes: u32::MAX,
        ..calls::Settings::default()
    }
}

fn bench_of(folder: TempDir, link: Link, disk: (MadeUp, Kept<MadeUp>), clock: Clock) -> Bench {
    // Nobody is at its other end.
    bench_with(folder, link, disk, clock, voicemail::begin().0)
}

fn bench_with(
    folder: TempDir,
    link: Link,
    (files, kept): (MadeUp, Kept<MadeUp>),
    clock: Clock,
    voicemail: Voicemail,
) -> Bench {
    let path = link.path.clone();
    let (to_exchange, tasks) = queue(&Crowd::default(), || {});
    let memory = Memory::default();
    let (disk, disk_thread) = disk(kept, clock);
    let journal = test_support::journal(&disk);
    let tickets = Tickets::default();
    let wakes = Wakes::default();
    let link = LinkThread {
        link,
        clock,
        to_exchange,
        memory: memory.clone(),
        disk,
        journal: journal.clone(),
        wakes: wakes.clone(),
        voicemail,
        tickets: tickets.clone(),
    };
    let (end, ended) = oneshot::channel();
    let link_thread = thread::spawn(move || {
        let runtime = crate::new_runtime().unwrap();
        link.run(&runtime, ended, &Pulse::default());
    });
    Bench {
        _end: end,
        journal,
        wakes,
        _threads: Threads(vec![link_thread, thread::spawn(|| disk_thread.run())]),
        tasks,
        memory,
        files,
        path,
        clock,
        tickets,
        _folder: folder,
    }
}

impl Bench {
    fn task(&self) -> Task {
        let start = Instant::now();
        loop {
            if let Some(task) = self.tasks.next() {
                return task;
            }
            assert!(start.elapsed() < LONG, "nothing for the exchange");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// The server, after both have greeted each other.
    fn server(&self) -> Server {
        let mut server = Server::connect(&self.path);
        assert!(matches!(server.hear(), Some(Event::Hello { .. })));
        server.greet();
        assert!(matches!(self.task(), Task::ServerHere(true)));
        server
    }

    fn status(&self, server: &mut Server) -> EngineStatus {
        server.say(&Order::Status);
        // It reads all the time, because a lot of the journal can come before the answer.
        let heard = thread::scope(|scope| {
            let heard = scope.spawn(|| server.hear());
            let Task::Look(say) = self.task() else {
                panic!("not a question");
            };
            say.send(Seen::default()).unwrap();
            heard.join().unwrap()
        });
        let Some(Event::Status(status)) = heard else {
            panic!("not a status");
        };
        *status
    }

    /// The exchange and the network both use what the server has sent.
    fn use_site(&self, expected: ComesFrom) -> Arc<Site> {
        let task = self.task();
        let Task::Site(site, from, use_it) = task else {
            panic!("not a site: {task:?}");
        };
        assert_eq!(from, expected);
        for _ in 0..USERS_OF_A_SITE {
            use_it.try_send(()).unwrap();
        }
        site
    }
}

fn apply(site: Site) -> Order {
    let allow = Allow::default();
    let site = Box::new(site);
    Order::Apply { site, allow }
}

fn rejected(revision: u64, row: &str, start: &str, event: Option<Event>) {
    let Some(Event::Rejected { revision: r, why }) = event else {
        panic!("{event:?}");
    };
    assert_eq!((r, why.len()), (revision, 1), "{why:?}");
    assert_eq!(&*why[0].row, row);
    assert!(why[0].rule.starts_with(start), "{why:?}");
}

/// What the exchange had while no server was there is for nobody: that call rings without a push.
#[test]
fn the_server_hears_whose_apps_a_push_has_to_wake_while_it_is_there() {
    let bench = bench(own_user(), Some(site()));
    let call =
        |n: u8| CallId::parse(&format!("0b7e5f1c-3f5e-4c3f-9a51-6f0a1d2c3b{n:02x}")).unwrap();
    let ring = |n: u8| Event::Ring {
        call: call(n),
        extension: ExtensionId::parse(&"7".repeat(32)).unwrap(),
    };
    let over = Event::RingOver {
        call: call(2),
        answered: true,
    };
    bench.wakes.add(ring(1));
    let mut server = bench.server();
    bench.wakes.add(ring(2));
    bench.wakes.add(over.clone());
    assert_eq!(server.hear(), Some(ring(2)));
    assert_eq!(server.hear(), Some(over));

    drop(server);
    assert!(matches!(bench.task(), Task::ServerHere(false)));
    bench.wakes.add(ring(3));
    let mut server = bench.server();
    // Each one leaves when it comes, and not when the thread looks around the next time.
    let start = Instant::now();
    for n in 4..24 {
        bench.wakes.add(ring(n));
        assert_eq!(server.hear(), Some(ring(n)));
    }
    let time = start.elapsed();
    assert!(time < 5 * LISTEN_EVERY, "{time:?}");
}

/// An answer can wait for the disk, or for all threads to use a site. A phone that has to be
/// woken has only seconds, so the server hears of it before the answer.
#[test]
fn a_push_does_not_wait_behind_an_answer() {
    let bench = bench(own_user(), Some(site()));
    let mut server = bench.server();
    let mut new = site();
    new.revision = 8;
    server.say(&apply(new));
    let Task::Site(_, ComesFrom::Server, use_it) = bench.task() else {
        panic!("not a site");
    };
    let call = CallId::parse("0b7e5f1c-3f5e-4c3f-9a51-6f0a1d2c3b01").unwrap();
    let extension = ExtensionId::parse(&"7".repeat(32)).unwrap();
    let ring = Event::Ring { call, extension };
    let over = Event::RingOver {
        call,
        answered: false,
    };
    for event in [ring, over] {
        bench.wakes.add(event.clone());
        assert_eq!(server.hear(), Some(event));
    }
    use_it.try_send(()).unwrap();
    server.entries();
    use_it.try_send(()).unwrap();
    let (revision, saved) = (8, true);
    assert_eq!(server.hear(), Some(Event::Applied { revision, saved }));
}

/// A server that was away for long gets a lot of the journal. Somebody's phone rings now.
#[test]
fn a_push_does_not_wait_behind_the_journal() {
    let journal = test_support::journal(&crate::disk::begin(Duration::ZERO).0);
    journal.hello(journal.id(), None, &Each::default());
    let entry = || Entry::LimitReached {
        limit: "calls".into(),
        device: None,
    };
    for _ in 0..2 {
        journal.add(Store::Calls, entry(), types::Timestamp::UNIX_EPOCH);
    }
    let wakes = Wakes::default();
    let ring = Event::Ring {
        call: CallId::parse("0b7e5f1c-3f5e-4c3f-9a51-6f0a1d2c3b4e").unwrap(),
        extension: ExtensionId::parse(&"7".repeat(32)).unwrap(),
    };
    let ring_itself = link::write(&ring).unwrap();
    let next = |has_greeted| next_to_say(has_greeted, &wakes, &journal).ok().unwrap();

    wakes.add(ring);
    // For the exchange a server is only there once it has greeted. Until then the push stays.
    let first = next(false).unwrap();
    assert_ne!(first, ring_itself);
    assert_eq!(next(true).as_ref(), Some(&ring_itself));
    let second = next(true).unwrap();
    assert!(second != first && second != ring_itself);
}

#[test]
fn the_engine_greets_first_and_says_what_it_uses() {
    let old = site();
    let bench = bench(own_user(), Some(old.clone()));
    let mut hello = Event::Hello {
        protocol: 1,
        formats: vec![1],
        database: Some(old.database),
        revision: 7,
        set_aside: None,
        journal: bench.journal.id(),
        uses_lines: true,
    };
    let mut server = Server::connect(&bench.path);
    assert_eq!(server.hear().as_ref(), Some(&hello));
    server.greet();
    assert!(matches!(bench.task(), Task::ServerHere(true)));
    server.say(&apply(Site { revision: 8, ..old }));
    bench.use_site(ComesFrom::Server);
    assert!(matches!(server.hear(), Some(Event::Applied { .. })));
    // The next connection hears of the new one.
    drop(server);
    let Event::Hello { revision, .. } = &mut hello else {
        unreachable!()
    };
    *revision = 8;
    assert_eq!(Server::connect(&bench.path).hear(), Some(hello));
}

#[test]
fn before_there_is_a_site_it_says_so() {
    let bench = bench(own_user(), None);
    let mut server = Server::connect(&bench.path);
    let hello = server.hear();
    let Some(Event::Hello {
        database, revision, ..
    }) = hello
    else {
        panic!("{hello:?}");
    };
    assert_eq!((database, revision), (None, 0));
}

#[test]
fn nobody_else_gets_in() {
    let bench = bench(own_user() + 1, Some(site()));
    for _ in 0..3 {
        let mut server = Server::connect(&bench.path);
        // Not even the greeting.
        assert_eq!(server.hear(), None);
    }
    assert!(bench.tasks.next().is_none());
}

/// The server is another user, and it is the kernel that says who connects.
#[test]
fn everybody_may_knock() {
    let bench = bench(own_user(), None);
    drop(Server::connect(&bench.path));
    let mode = fs::metadata(&bench.path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o666);
}

#[test]
fn a_second_connection_is_closed_while_the_first_one_lives() {
    let bench = bench(own_user(), None);
    let mut first = bench.server();
    for _ in 0..3 {
        assert_eq!(Server::connect(&bench.path).hear(), None);
    }
    bench.status(&mut first);
}

/// A server that starts again must not be taken for a second one.
#[test]
fn the_next_connection_is_open_as_soon_as_the_last_one_has_ended() {
    let bench = bench(own_user(), None);
    for _ in 0..50 {
        let server = bench.server();
        drop(server);
        // The next loop connects at once, and then the exchange has heard of both.
        let mut next = Server::connect(&bench.path);
        assert!(matches!(next.hear(), Some(Event::Hello { .. })));
        assert!(matches!(bench.task(), Task::ServerHere(false)));
        next.greet();
        assert!(matches!(bench.task(), Task::ServerHere(true)));
        drop(next);
        assert!(matches!(bench.task(), Task::ServerHere(false)));
    }
}

/// A busy machine can take longer than `LAST_ENDS` to do anything at all. So the door waits far
/// longer here, and what is held is that it waits, and not how quick this machine is. That it
/// does not wait for ever is held by `a_second_connection_is_closed_while_the_first_one_lives`.
#[test]
fn a_server_that_comes_back_waits_for_the_end_of_its_last_question() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    let files = MadeUp::default();
    let kept = Kept::open_somewhere(files.clone());
    let link = Link {
        last_ends: LONG,
        ..link_at(path, own_user(), None)
    };
    let bench = bench_of(folder, link, (files, kept), Clock::start());
    let mut server = bench.server();
    server.say(&Order::Status);
    let Task::Look(say) = bench.task() else {
        panic!("not a question");
    };
    drop(server);
    let mut next = Server::connect(&bench.path);
    // By then the door has seen the next one, and the question is still open.
    thread::sleep(Duration::from_millis(50));
    say.send(Seen::default()).unwrap();
    assert!(matches!(next.hear(), Some(Event::Hello { .. })));
}

#[test]
fn both_sides_have_to_say_that_they_are_alive() {
    let bench = bench(own_user(), None);
    // As long as it says something, it stays. Half a message is something as well.
    let mut talks = Server::connect(&bench.path);
    assert!(matches!(talks.hear(), Some(Event::Hello { .. })));
    let start = Instant::now();
    let alive = link::write(&Order::Alive).unwrap();
    for part in alive.chunks(alive.len().div_ceil(4)) {
        thread::sleep(ALIVE_EVERY);
        talks.write(part);
        assert_eq!(talks.next(), Some(Event::Alive));
    }
    assert!(start.elapsed() > SILENT_AFTER);
    // Then it says nothing any more.
    let start = Instant::now();
    while let Some(event) = talks.next() {
        assert_eq!(event, Event::Alive);
        assert!(start.elapsed() < LONG, "it waits for ever");
    }
    let time = start.elapsed();
    let expected = SILENT_AFTER - Duration::from_millis(200)..SILENT_AFTER + ALIVE_EVERY;
    assert!(expected.contains(&time), "{time:?}");
}

#[test]
fn a_site_is_applied_once_all_threads_use_it() {
    let bench = bench(own_user(), Some(site()));
    let mut server = bench.server();
    let mut new = site();
    new.revision = 8;
    new.extensions[1].devices.clear();
    server.say(&apply(new.clone()));
    let Task::Site(found, ComesFrom::Server, use_it) = bench.task() else {
        panic!("not a site");
    };
    assert_eq!(*found, new);
    use_it.try_send(()).unwrap();
    server.entries();
    use_it.try_send(()).unwrap();
    let (revision, saved) = (8, true);
    assert_eq!(server.hear(), Some(Event::Applied { revision, saved }));
    assert!(bench.status(&mut server).saved);
}

/// The phones that are in it work, and those that are not are out. Only the next start would not
/// know of it.
#[test]
fn a_site_that_cannot_be_saved_is_used_all_the_same() {
    let bench = bench(own_user(), Some(site()));
    let files = bench.files.clone();
    let mut server = bench.server();
    assert!(!bench.status(&mut server).saved);
    let mut apply_next = |revision, saved| {
        server.say(&apply(Site { revision, ..site() }));
        assert_eq!(bench.use_site(ComesFrom::Server).revision, revision);
        let mut heard = Vec::new();
        while !matches!(heard.last(), Some(Event::Applied { .. })) {
            heard.push(server.next().unwrap());
        }
        assert_eq!(heard.pop(), Some(Event::Applied { revision, saved }));
        let status = bench.status(&mut server);
        assert_eq!((status.revision, status.saved), (revision, saved));
        heard.len()
    };
    apply_next(8, true);
    // A full one says so at once.
    files.fail(0..usize::MAX);
    apply_next(9, false);
    files.fail(0..0);
    apply_next(10, true);
    // One that hangs does not say anything. The server hears in the meantime that we are here.
    let hangs = files.hang();
    let alive = (11..15).map(|revision| apply_next(revision, false));
    assert!(alive.sum::<usize>() >= 2);
    drop(hangs);
    let start = Instant::now();
    while !bench.status(&mut server).saved {
        assert!(start.elapsed() < LONG, "it is never saved");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_site_that_the_others_did_not_take_is_refused() {
    let bench = bench(own_user(), Some(site()));
    let mut server = bench.server();
    for uses in 0..USERS_OF_A_SITE {
        server.say(&apply(Site {
            revision: 8,
            ..site()
        }));
        let Task::Site(_, _, use_it) = bench.task() else {
            panic!("not a site");
        };
        for _ in 0..uses {
            use_it.try_send(()).unwrap();
        }
        drop(use_it);
        rejected(8, "site", "The engine has too much to do", server.hear());
    }
}

/// Nothing of it reaches the threads that carry calls.
#[test]
fn a_site_with_a_mistake_is_refused_by_this_thread_alone() {
    let bench = bench(own_user(), Some(site()));
    let mut server = bench.server();

    let mut broken = site();
    broken.emergency[0].trunk = TrunkId(9);
    server.say(&apply(broken));
    rejected(7, "emergency route 1", "", server.hear());

    let mut other = site();
    other.database = types::DatabaseId::generate(&mut types::Repeatable::new(6));
    server.say(&apply(other.clone()));
    rejected(7, "site", "This is the site of another", server.hear());

    // What cannot even be read says no secret.
    let mut json = serde_json::to_value(apply(site())).unwrap();
    json["Apply"]["site"]["extensions"][0]["devices"][0]["digest"] = "hunter2".into();
    server.say_json(&json);
    rejected(7, "site", "a value is not what it has to be", server.hear());

    // It would be on the disk as the newest one, and its apps would stay away.
    let revision = 0;
    server.say(&apply(Site { revision, ..site() }));
    rejected(0, "site", IS_A_REST, server.hear());
    assert!(!bench.files.all().iter().any(|path| path == "devices.json"));

    // As large as it can be. Nobody looks at each row of that.
    let mut large = site();
    let extension = large.extensions[0].clone();
    large.extensions = vec![extension.clone(); 6_000];
    let order = apply(large);
    assert!(link::write(&order).unwrap().len() > types::limits::APPLY_BYTES / 2);
    server.say(&order);
    let Some(Event::Rejected { why, .. }) = server.hear() else {
        panic!("not refused");
    };
    let rules: Vec<_> = why.iter().map(|broken| &*broken.rule).collect();
    let too_many = [
        "There can be at most 500 extensions.",
        "There can be at most 1000 devices.",
    ];
    assert_eq!(rules, too_many);

    // Wrong from the first row to the last.
    let mut wrong = site();
    wrong.extensions = vec![extension; types::limits::EXTENSIONS];
    server.say(&apply(wrong));
    let Some(Event::Rejected { why, .. }) = server.hear() else {
        panic!("not refused");
    };
    assert_eq!(why.len(), types::limits::BROKEN_ROWS_TOLD);
    assert!(bench.tasks.next().is_none());

    // The connection has seen all this and still works.
    let site = Box::new(other);
    let allow = Allow {
        other_database: true,
        ..Allow::default()
    };
    server.say(&Order::Apply { site, allow });
    bench.use_site(ComesFrom::Server);
    assert!(matches!(server.hear(), Some(Event::Applied { .. })));
}

#[test]
fn what_is_usually_an_accident_needs_a_word_from_the_server() {
    let old = site();
    let mut empty = old.clone();
    empty.extensions.iter_mut().for_each(|e| e.devices.clear());
    let mut other = old.clone();
    other.database = types::DatabaseId::generate(&mut types::Repeatable::new(6));
    let mut helpless = old.clone();
    helpless.emergency.clear();
    let none = Allow::default();
    let phones = Allow {
        remove_all_phones: true,
        ..none
    };
    let database = Allow {
        other_database: true,
        ..none
    };
    let emergency = Allow {
        remove_emergency: true,
        ..none
    };
    for (new, needs, rule) in [
        (&empty, phones, "This would remove every phone."),
        (&other, database, "This is the site of another database."),
        (&helpless, emergency, "This would remove the last route"),
    ] {
        for allow in [none, phones, database, emergency] {
            let found = accidents(Some(&old), new, allow);
            if allow == needs {
                assert_eq!(found, []);
            } else {
                assert_eq!(found.len(), 1, "{found:?}");
                assert_eq!(&*found[0].row, "site");
                assert!(found[0].rule.starts_with(rule), "{found:?}");
            }
        }
        // Nothing gets lost that was not there.
        assert_eq!(accidents(None, new, none), []);
        assert_eq!(accidents(Some(new), new, none), []);
    }
    let mut fewer = old.clone();
    fewer.extensions.truncate(1);
    assert_eq!(accidents(Some(&old), &fewer, none), []);
    // All three at once, each with its own reason.
    let all = Site {
        database: other.database,
        emergency: Vec::new(),
        ..empty
    };
    assert_eq!(accidents(Some(&old), &all, none).len(), 3);
}

/// The other office would still have help, but would send it to the wrong address.
#[test]
fn each_office_keeps_a_route_to_emergency_services() {
    let mut old = site();
    old.offices.push(Office {
        id: OfficeId(2),
        ..old.offices[0].clone()
    });
    // The second and the third are in the other office.
    for (id, office) in [(2, 2), (3, 2)] {
        old.trunks.push(Trunk {
            id: TrunkId(id),
            office: OfficeId(office),
            ..old.trunks[0].clone()
        });
        old.emergency.push(EmergencyRoute {
            trunk: TrunkId(id),
            ..old.emergency[0].clone()
        });
    }
    let found = |kept: &[u32], allow| {
        let mut new = old.clone();
        new.emergency.retain(|route| kept.contains(&route.trunk.0));
        let found = accidents(Some(&old), &new, allow);
        let rules = found.into_iter().map(|Broken { row, rule }| {
            assert_eq!(&*row, "site");
            String::from(rule)
        });
        rules.collect::<Vec<_>>()
    };
    let last_of = |office: u32| {
        format!("This would remove the last route to emergency services of office {office}.")
    };
    let none = Allow::default();
    assert_eq!(found(&[1, 2], none), Vec::<String>::new());
    assert_eq!(found(&[1, 3], none), Vec::<String>::new());
    assert_eq!(found(&[1], none), [last_of(2)]);
    assert_eq!(found(&[2, 3], none), [last_of(1)]);
    assert_eq!(found(&[], none), [last_of(1), last_of(2)]);
    let allowed = Allow {
        remove_emergency: true,
        ..none
    };
    assert_eq!(found(&[], allowed), Vec::<String>::new());
    // A trunk that moves takes its route along.
    let mut moved = old.clone();
    moved.trunks[0].office = OfficeId(2);
    assert_eq!(accidents(Some(&old), &moved, none).len(), 1);
}

#[test]
fn the_status_says_how_things_are() {
    let offices = |emergency| {
        let office = OfficeId(1);
        vec![OfficeStatus { office, emergency }]
    };
    for (site, warnings, offices) in [
        (
            None,
            vec![
                NO_SITE.into(),
                NOBODY_CAN_SIGN_IN.into(),
                STRANGERS_MAY_CALL.into(),
            ],
            vec![],
        ),
        (
            Some(site()),
            vec![],
            offices(EmergencyState::NoTrunkAnswers),
        ),
        (
            Some(Site {
                emergency: Vec::new(),
                ..site()
            }),
            vec![],
            offices(EmergencyState::NoRoute),
        ),
    ] {
        let revision = site.as_ref().map_or(0, |site| site.revision);
        let bench = bench(own_user(), site);
        let mut server = bench.server();
        server.say(&Order::Status);
        let Task::Look(say) = bench.task() else {
            panic!("not a question");
        };
        let phones = vec![signed_in(DeviceId::parse("d3f9c2a81b7e4d605").unwrap())];
        let dropped = vec![("203.0.113.9".parse().unwrap(), 7)];
        // As long as there is no site here, signalling still has one.
        let lines = vec![line(1, TrunkState::NoReply)];
        let has_site = revision > 0;
        say.send(Seen {
            legs: 4,
            emergency_legs: 2,
            phones: phones.clone(),
            lines: lines.clone(),
            on_lines: OnLines {
                minutes: 90,
                overseas_minutes: 8,
                lines: Vec::new(),
            },
            dropped: dropped.clone(),
            strangers_may_call_anyway: !has_site,
        })
        .unwrap();
        let Some(Event::Status(status)) = server.hear() else {
            panic!("not a status");
        };
        assert!(status.memory_kb < 1_000_000);
        assert!(status.memory_kb > 0 || !cfg!(target_os = "linux"));
        assert!(status.processor_ms <= processor_ms());
        assert_eq!(
            *status,
            EngineStatus {
                version: env!("CARGO_PKG_VERSION").into(),
                revision,
                saved: false,
                takes_apps: true,
                takes_messages: false,
                legs: 4,
                emergency_legs: 2,
                memory_kb: status.memory_kb,
                processor_ms: status.processor_ms,
                phones,
                lines: if has_site { lines } else { vec![] },
                offices,
                minutes: 90,
                overseas_minutes: 8,
                dropped,
                warnings,
            }
        );
    }
}

fn line(n: u32, state: TrunkState) -> LineStatus {
    LineStatus {
        trunk: TrunkId(n),
        state,
        since: Timestamp::UNIX_EPOCH,
        calls: 0,
        minutes: 0,
        seen_at: None,
        seen_port: None,
        unlisted: Vec::new(),
        unknown: Vec::new(),
        lacks_password: false,
        signed_in_elsewhere: false,
        held_back: false,
        why_failed: None,
    }
}

/// Only signalling knows how a line is, only the exchange how much there is on it, and only the site
/// what it lacks.
#[test]
fn the_status_has_the_lines_of_the_site() {
    let mut site = with_three_lines([4; 3], [&[]; 3]);
    site.trunks[1].sign_in.as_mut().unwrap().password = TrunkPassword::Kept;
    site.trunks[2].sign_in = None;
    let address = |n: u8| std::net::IpAddr::from([203, 0, 113, n]);
    // The last one was removed a moment ago.
    let mut lines = [1, 2, 3, 4].map(|n| line(n, TrunkState::Ready));
    lines[2].unlisted = [30, 9, 31].map(address).into();
    let unknown = vec![types::Dialled::parse("0755501234").unwrap()];
    let on_line = |n, calls, minutes, unknown: &[_]| OnLine {
        trunk: TrunkId(n),
        calls,
        minutes,
        unknown: unknown.into(),
        unlisted: (1..=9).map(address).collect(),
    };
    let on_lines = OnLines {
        lines: vec![on_line(4, 9, 9, &[]), on_line(3, 2, 70, &unknown)],
        ..OnLines::default()
    };
    let of_site = of_site(&site, lines.clone().into(), &on_lines);
    let mut expected = lines;
    expected[1].lacks_password = true;
    (expected[2].calls, expected[2].minutes) = (2, 70);
    expected[2].unknown = unknown;
    // The last ones, and first of all those from which calls would come.
    let unlisted = [2, 3, 4, 5, 6, 7, 8, 30, 9, 31];
    expected[2].unlisted = unlisted.map(address).into();
    assert_eq!(of_site, expected[..3]);
}

#[test]
fn the_status_says_whether_a_line_for_help_answers() {
    use EmergencyState::{LineAnswers, NoRoute, NoTrunkAnswers, OtherOffice};
    use TrunkState::{NoAddress, NoReply, Ready, SignInFailed};
    // The first line belongs to the first office, and the others to the second one. The third has no
    // route.
    let mut site = with_three_lines([4; 3], [&[]; 3]);
    let second = Office {
        id: OfficeId(2),
        ..site.offices[0].clone()
    };
    site.offices.push(second);
    for line in &mut site.trunks[1..] {
        line.office = OfficeId(2);
    }
    let of = |site: &Site, states: &[TrunkState]| {
        let lines = (1..).zip(states).map(|(n, state)| line(n, *state));
        let offices = offices(site, &lines.collect::<Vec<_>>()).into_iter();
        offices.map(|it| (it.office.0, it.emergency)).collect()
    };
    let is = |first, second| vec![(1, first), (2, second)];
    for (states, expected) in [
        (&[Ready, Ready, Ready][..], is(LineAnswers, LineAnswers)),
        (&[Ready, NoReply, Ready], is(LineAnswers, OtherOffice)),
        (&[SignInFailed, Ready], is(OtherOffice, LineAnswers)),
        (
            &[NoAddress, NoReply, Ready],
            is(NoTrunkAnswers, NoTrunkAnswers),
        ),
        // Nobody knows anything of them yet.
        (&[], is(NoTrunkAnswers, NoTrunkAnswers)),
    ] {
        let offices: Vec<_> = of(&site, states);
        assert_eq!(offices, expected, "{states:?}");
    }
    site.emergency.clear();
    let offices: Vec<_> = of(&site, &[Ready, Ready]);
    assert_eq!(offices, is(NoRoute, NoRoute));
}

/// Without a line that signs in, a copy does no harm.
#[test]
fn the_status_says_that_this_machine_is_a_copy_if_a_line_signs_in() {
    let disk = disk::Report {
        about_machine: Some("This is a copy."),
        ..disk::Report::default()
    };
    let warnings = |site: &Site| {
        let facts = Facts {
            site: Some(site),
            ..nothing(&disk)
        };
        facts.warnings()
    };
    let mut site = site();
    assert_eq!(*warnings(&site), ["This is a copy.".into()]);
    site.trunks[0].sign_in.as_mut().unwrap().register = false;
    assert_eq!(*warnings(&site), []);
    site.trunks[0].sign_in = None;
    assert_eq!(*warnings(&site), []);
    site.trunks.clear();
    assert_eq!(*warnings(&site), []);
}

/// The pages show the limits of the site, and somebody would wonder why nobody can call outside.
#[test]
fn a_smaller_limit_of_the_engine_is_told() {
    let site = site();
    let told = |most_minutes, most_overseas_minutes, site: &Site| {
        let settings = calls::Settings {
            most_minutes,
            most_overseas_minutes,
            ..calls::Settings::default()
        };
        about_minutes(&settings, Some(site))
    };
    assert_eq!(told(1000, 30, &site), [""; 0]);
    assert_eq!(told(999, 30, &site), [FEWER_MINUTES]);
    assert_eq!(told(1000, 29, &site), [FEWER_OVERSEAS_MINUTES]);
    assert_eq!(told(0, 0, &site), [NO_MINUTES, FEWER_OVERSEAS_MINUTES]);
    let mut at_home = site.clone();
    at_home.spending.as_mut().unwrap().overseas.clear();
    assert_eq!(told(0, 0, &at_home), [NO_MINUTES]);
    let without_lines = Site {
        trunks: Vec::new(),
        ..site
    };
    assert_eq!(told(0, 0, &without_lines), [""; 0]);
    assert_eq!(about_minutes(&calls::Settings::default(), None), [""; 0]);
}

#[test]
fn work_takes_time_of_the_processor() {
    let (before, start) = (processor_ms(), Instant::now());
    while processor_ms() < before + 20 {
        assert!(start.elapsed() < LONG, "it stands still");
    }
}

#[test]
fn the_status_warns_of_a_lack_of_memory() {
    let bench = bench(own_user(), Some(site()));
    let mut server = bench.server();
    let meter = Meter {
        memory: bench.memory.clone(),
        crowd: Crowd::default(),
        clock: Clock::start(),
        used: || Some(400 * 1024 * 1024),
    };
    meter.look();
    assert_eq!(
        *bench.status(&mut server).warnings,
        [memory::Level::Short.warning().unwrap().into()]
    );
}

#[test]
fn the_status_says_that_the_disk_is_full() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    let files = MadeUp::default();
    files.limit(1024 * 1024);
    let kept = Kept::open_somewhere(files.clone());
    let clock = Clock::start();
    let site = Some(Arc::new(site()));
    let bench = bench_on(folder, path, own_user(), site, (files, kept), clock);
    let mut server = bench.server();
    let start = Instant::now();
    while *bench.status(&mut server).warnings != [DISK_IS_FULL.into()] {
        assert!(start.elapsed() < LONG, "it does not say so");
    }
}

#[test]
fn the_status_says_that_the_kept_site_breaks_a_rule() {
    let files = MadeUp::default();
    let mut kept = Kept::open_somewhere(files.clone());
    let mut broken = site();
    broken.emergency[0].trunk = TrunkId(9);
    kept.uses(Duration::ZERO, sent(Arc::new(broken)));
    kept.end(Duration::ZERO);
    let mut kept = Kept::open_somewhere(files.clone());
    let site = kept.choose();
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    let clock = Clock::start();
    let bench = bench_on(folder, path, own_user(), site, (files, kept), clock);
    let warnings = bench.status(&mut bench.server()).warnings;
    let expected = format!("{BREAKS_A_RULE} emergency route 1: ");
    assert!(warnings.len() == 1 && warnings[0].starts_with(&expected));
}

#[test]
fn the_status_says_what_the_disk_does_not_take() {
    let files = MadeUp::default();
    let mut kept = Kept::open_somewhere(files.clone());
    files.fail(0..usize::MAX);
    let site = Arc::new(site());
    kept.uses(Duration::ZERO, sent(Arc::clone(&site)));
    let (folder, clock) = (TempDir::new().unwrap(), Clock::start());
    let path = folder.path().join("engine.sock");
    let bench = bench_on(folder, path, own_user(), Some(site), (files, kept), clock);
    let status = bench.status(&mut bench.server());
    assert!(!status.saved);
    assert_eq!(*status.warnings, [DISK_IS_BEHIND.into()]);
}

#[test]
fn the_status_says_how_the_last_starts_have_ended() {
    let clock = Clock::start();
    let open = |files: &MadeUp| Kept::open(files.clone(), None, RELEASE, clock.now());
    let warnings_with = |mut kept: Kept<MadeUp>, files: MadeUp| {
        let site = kept.choose();
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("engine.sock");
        let bench = bench_on(folder, path, own_user(), site, (files, kept), clock);
        bench.status(&mut bench.server()).warnings
    };
    let warnings = |files: MadeUp| warnings_with(open(&files), files);
    let files = MadeUp::default();
    let mut kept = open(&files);
    kept.uses(Duration::ZERO, sent(Arc::new(site())));
    kept.due(Duration::from_secs(60));
    let revision = 8;
    kept.announce(sent(Arc::new(Site { revision, ..site() })));
    let (failed, aside) = (format!("{HAS_FAILED} 1"), format!("{SET_ASIDE} 8"));
    assert_eq!(*warnings(files), [failed.into(), aside.into()]);

    let files = MadeUp::default();
    for _ in 0..4 {
        open(&files);
    }
    let failed = format!("{HAS_FAILED} 4");
    let expected: [Box<str>; 4] =
        [NO_SITE, NOBODY_CAN_SIGN_IN, READS_NOTHING, &failed].map(Box::from);
    assert_eq!(*warnings(files), expected);

    // Nobody but a person can bring a site now.
    let files = MadeUp::default();
    for _ in 0..4 {
        let mut kept = open(&files);
        kept.choose();
        kept.announce(sent(Arc::new(Site { revision, ..site() })));
    }
    let (failed, aside) = (format!("{HAS_FAILED} 4"), format!("{SET_ASIDE} 8"));
    let expected: [Box<str>; 4] =
        [NO_OTHER_SITE, NOBODY_CAN_SIGN_IN, &failed, &aside].map(Box::from);
    assert_eq!(*warnings(files), expected);

    // That start was long ago.
    let files = MadeUp::default();
    Kept::open_somewhere(files.clone());
    let kept = Kept::open_somewhere(files.clone());
    assert_eq!(kept.failed_at().len(), 1);
    let expected = [NO_SITE.into(), NOBODY_CAN_SIGN_IN.into()];
    assert_eq!(*warnings_with(kept, files), expected);
}

/// Whatever has gone wrong with the disk, this is what the people in the office notice of it.
#[test]
fn the_status_says_so_while_the_engine_knows_no_phones() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    let files = MadeUp::default();
    let mut kept = Kept::open_somewhere(files.clone());
    kept.uses(Duration::ZERO, sent(Arc::new(site())));
    kept.end(Duration::ZERO);
    files.damage("devices.json", |bytes| bytes.truncate(100));
    let mut kept = Kept::open_somewhere(files.clone());
    let site_of_disk = kept.choose();
    let bench = bench_on(
        folder,
        path,
        own_user(),
        site_of_disk,
        (files, kept),
        Clock::start(),
    );
    let mut server = bench.server();
    for _ in 0..2 {
        let status = bench.status(&mut server);
        assert_eq!((status.revision, status.saved), (0, true));
        assert_eq!(*status.warnings, [NOBODY_CAN_SIGN_IN.into()]);
    }
    server.say(&apply(site()));
    bench.use_site(ComesFrom::Server);
    assert!(matches!(server.hear(), Some(Event::Applied { .. })));
    assert!(bench.status(&mut server).warnings.is_empty());
}

/// What is left of an older site can have none of the phones that are still there. The newest one
/// says which phones there are, also if it has none.
#[test]
fn the_status_says_when_nobody_can_sign_in() {
    let disk = disk::Report::default();
    let warnings = |revision, has_phones: bool| {
        let mut site = Site { revision, ..site() };
        if !has_phones {
            site.extensions.iter_mut().for_each(|it| it.devices.clear());
        }
        let facts = Facts {
            site: Some(&site),
            ..nothing(&disk)
        };
        facts.warnings()
    };
    assert_eq!(*warnings(0, false), [NOBODY_CAN_SIGN_IN.into()]);
    for (revision, has_phones) in [(0, true), (7, false), (7, true)] {
        assert_eq!(*warnings(revision, has_phones), []);
    }
}

/// The only desk phone has gone to the workshop, which has the number that Zoë had in the site that
/// is still on the disk.
#[test]
fn the_status_says_which_numbers_have_moved() {
    let mut newest = site();
    newest.revision = 8;
    let mut workshop = newest.extensions[0].clone();
    workshop.id = types::ExtensionId::generate(&mut types::Repeatable::new(6));
    workshop.number = newest.extensions[1].number.clone();
    newest.extensions[0].devices.clear();
    newest.extensions[1].number = ExtensionNumber::parse("104").unwrap();
    newest.extensions.push(workshop);

    let files = MadeUp::default();
    let mut kept = Kept::open_somewhere(files.clone());
    kept.uses(Duration::ZERO, sent(Arc::new(site())));
    kept.due(Duration::from_secs(60));
    kept.uses(Duration::from_secs(60), sent(Arc::new(newest)));
    kept.end(Duration::from_secs(61));
    files.damage("sites/1/current.json", |bytes| bytes.push(b' '));
    let mut kept = Kept::open_somewhere(files.clone());
    let site_of_disk = kept.choose();
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    let clock = Clock::start();
    let user = own_user();
    let bench = bench_on(folder, path, user, site_of_disk, (files, kept), clock);
    let warnings = bench.status(&mut bench.server()).warnings;
    assert_eq!(*warnings, [format!("{RENUMBERED} 102").into()]);
}

#[test]
fn the_status_says_which_desk_phones_are_in_no_office() {
    let mut site = site();
    let second = Office {
        id: OfficeId(2),
        networks: vec!["192.168.2.0/24".parse().unwrap()],
        ..site.offices[0].clone()
    };
    site.offices.push(second);
    site.extensions[0].devices[0].office = None;
    let device = site.extensions[0].devices[0].id.clone();
    let disk = disk::Report::default();
    let warnings = |site: &Site, address: &str| {
        let phones = [PhoneStatus {
            address: Where::Direct(address.parse().unwrap()),
            ..signed_in(device.clone())
        }];
        let facts = Facts {
            site: Some(site),
            phones: &phones,
            ..nothing(&disk)
        };
        facts.warnings()
    };
    assert_eq!(*warnings(&site, "192.168.2.7"), []);
    let expected = [format!("{WITHOUT_OFFICE} 101").into()];
    assert_eq!(*warnings(&site, "192.168.3.7"), expected);
    site.offices.truncate(1);
    assert_eq!(*warnings(&site, "192.168.3.7"), []);
}

/// There is nothing to warn of but that there is no site.
fn nothing(disk: &disk::Report) -> Facts<'_> {
    /// Without any limit of the engine.
    const FREE: calls::Settings = calls::Settings {
        ring: None,
        longest_call: limits::LONGEST_CALL,
        most_minutes: u32::MAX,
        most_overseas_minutes: u32::MAX,
    };
    Facts {
        site: None,
        phones: &[],
        level: Level::default(),
        disk,
        journal: journal::Report {
            lost: Each::default(),
            is_server_wrong: false,
            leaves_some: false,
            is_in_memory: false,
        },
        settings: &[],
        is_shut: false,
        is_hidden: false,
        local: &[],
        calls: &FREE,
        strangers_may_call_anyway: false,
        now: Timestamp::UNIX_EPOCH,
    }
}

/// Otherwise the connection would end at each question, just when somebody has to look at it.
#[test]
fn a_status_has_room_for_everything_that_can_go_wrong_at_once() {
    let mut site = link::sample::largest();
    // What is left of it.
    site.revision = 0;
    let devices = site.extensions.iter_mut().flat_map(|it| &mut it.devices);
    for device in devices {
        device.kind = types::DeviceKind::Desk;
    }
    let line = "n".repeat(40);
    for trunk in &mut site.trunks {
        trunk.name = DisplayName::parse(&line).unwrap();
        trunk.calls = 1;
        trunk.sign_in.as_mut().unwrap().register = true;
    }
    let everywhere: [Net; 2] = ["0.0.0.0/0", "::/0"].map(|net| net.parse().unwrap());
    let anywhere: IpAddr = "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff".parse().unwrap();
    let longest = "\u{10ffff}".repeat(1000);
    let devices = site.extensions.iter().flat_map(|it| &it.devices);
    let phones: Vec<_> = devices
        .enumerate()
        .map(|(n, device)| PhoneStatus {
            address: Where::Direct(anywhere),
            also_at: (n < limits::SECOND_PLACES_TOLD).then_some(anywhere),
            since: "2026-12-25T01:02:03.123456789Z".parse().unwrap(),
            model: types::PhoneModel::of(&"m".repeat(limits::MODEL_CHARACTERS)),
            replies: Some(false),
            ..signed_in(device.id.clone())
        })
        .collect();
    assert_eq!(phones.len(), limits::DEVICES);
    let renumbered = site.extensions.iter().map(|it| Renumbered {
        extension: it.id,
        name: it.name.clone(),
        before: it.number.clone(),
        now: it.number.clone(),
    });
    // Here and below each field is written out, so that nobody can forget a new one.
    let disk = disk::Report {
        has_read: true,
        saved: None,
        failed_with: Some(u64::MAX),
        can_try: true,
        breaks: Some(longest.as_str().into()),
        renumbered: renumbered.collect(),
        failed_at: vec![Timestamp::UNIX_EPOCH; 100],
        reads_nothing: true,
        is_full: true,
        is_behind: true,
        is_slow: true,
        about_machine: Some("This is a copy."),
    };
    // Two about tests, two about numbers that are none, one about the list of networks and one about
    // the room for what waits to leave. A list cannot hold this machine and be missing as well.
    let settings: [Box<str>; 6] = [longest.as_str(); 6].map(Box::from);
    let with_list = Facts {
        site: Some(&site),
        phones: &phones,
        level: Level::Short,
        disk: &disk,
        journal: journal::Report {
            lost: Each {
                calls: u64::MAX,
                emergency: u64::MAX,
                lines: u64::MAX,
            },
            is_server_wrong: true,
            leaves_some: true,
            is_in_memory: true,
        },
        settings: &settings,
        is_shut: false,
        is_hidden: true,
        local: &everywhere,
        calls: &calls::Settings::default(),
        strangers_may_call_anyway: true,
        now: Timestamp::UNIX_EPOCH,
    };
    // Everything but that there is no site, or one in which nobody can sign in.
    assert_eq!(with_list.warnings().len(), 27);
    let without_list = Facts {
        settings: &settings[..5],
        is_shut: true,
        ..with_list
    };
    let warnings = without_list.warnings();
    assert_eq!(warnings.len(), 27);
    assert!(warnings.len() <= limits::WARNINGS_TOLD);
    let length = warnings.iter().map(|it| it.chars().count()).max();
    assert!(length <= Some(WARNING_CHARACTERS), "{length:?}");
    for whole in [
        Level::Short.warning().unwrap(),
        NO_WAY_IN,
        DISK_IS_FULL,
        DISK_IS_BEHIND,
        DISK_IS_SLOW,
        READS_NOTHING,
        STRANGERS_MAY_CALL,
        SERVER_IS_WRONG,
        ONLY_IN_MEMORY,
        LEAVES_SOME,
        NO_MINUTES,
        FEWER_OVERSEAS_MINUTES,
        "This is a copy.",
    ] {
        assert!(warnings.contains(&whole.into()), "{whole}");
    }
    let ten = "900000, 900001, 900002, 900003, 900004, 900005, 900006, 900007, 900008, 900009";
    for start in [RENUMBERED, WITHOUT_OFFICE] {
        let whole = format!("{start} {ten} and 490 more").into();
        assert!(warnings.contains(&whole), "{warnings:?}");
    }
    let most = u64::MAX;
    let lost =
        format!("{JOURNAL_WAS_FULL} {most} about 000, {most} about lines, {most} about calls");
    assert!(warnings.contains(&lost.into()), "{warnings:?}");
    for start in [SMALL_LINES, WIDE_LINES, HIDDEN_FROM_LINES] {
        let whole = format!("{start} {line}, {line} and 18 more").into();
        assert!(warnings.contains(&whole), "{warnings:?}");
    }

    let line = |n| LineStatus {
        trunk: TrunkId(u32::MAX - n),
        state: TrunkState::NoReply,
        since: Timestamp::UNIX_EPOCH,
        calls: u16::MAX,
        minutes: u32::MAX,
        seen_at: Some(anywhere),
        seen_port: Some(u16::MAX),
        unlisted: vec![anywhere; limits::STRANGE_THINGS_TOLD],
        unknown: vec![
            types::Dialled::parse(&"7".repeat(limits::DIALLED_CHARACTERS)).unwrap();
            limits::STRANGE_THINGS_TOLD
        ],
        lacks_password: false,
        signed_in_elsewhere: false,
        held_back: false,
        why_failed: Some("w".repeat(limits::WHY_FAILED_CHARACTERS).into()),
    };
    let lines = 0..u32::try_from(limits::TRUNKS).unwrap();
    let status = Event::Status(Box::new(EngineStatus {
        version: env!("CARGO_PKG_VERSION").into(),
        revision: u64::MAX,
        saved: false,
        takes_apps: false,
        takes_messages: false,
        legs: u16::MAX,
        emergency_legs: u16::MAX,
        memory_kb: u32::MAX,
        processor_ms: u64::MAX,
        phones,
        lines: lines.map(line).collect(),
        offices: offices(&site, &[]),
        minutes: u32::MAX,
        overseas_minutes: u32::MAX,
        dropped: vec![(anywhere, u32::MAX); limits::DROPPED_SENDERS_TOLD],
        warnings,
    }));
    println!("{} bytes", link::write(&status).unwrap().len());
}

fn ended(n: u32) -> Entry {
    Entry::Ended {
        record: test_support::record(),
        rang: n,
        talked: 0,
        why: types::Cause::HungUp,
    }
}

impl Bench {
    fn add(&self, n: u32) {
        let now = types::Timestamp::UNIX_EPOCH;
        self.journal.add(Store::Calls, ended(n), now);
    }

    /// A server that says what it has of the journal.
    fn server_with(&self, calls: u64, lines: u64) -> Server {
        let mut server = Server::connect(&self.path);
        let Some(Event::Hello { journal, .. }) = server.hear() else {
            panic!("no greeting");
        };
        let seen = Each {
            calls,
            emergency: 0,
            lines,
        };
        server.greet_with(Some(journal), &seen);
        server
    }

    /// The first one of this engine, which has the news of its start.
    fn first_server(&self) -> Server {
        let mut server = self.server_with(0, 0);
        for store in [Store::Lines, Store::Calls] {
            let seq = 1;
            assert_eq!(server.entry(), Some((store, seq, Entry::Started)));
            server.say(&Order::Seen { store, seq });
        }
        server
    }
}

/// It may confirm an entry before the engine has done anything else after sending it.
#[test]
fn a_server_can_be_as_quick_as_it_wants() {
    let bench = bench(own_user(), None);
    let mut server = bench.first_server();
    let journal = bench.journal.clone();
    let makes = thread::spawn(move || {
        for n in 0..2_000 {
            let now = types::Timestamp::UNIX_EPOCH;
            journal.add(Store::Calls, ended(n), now);
        }
    });
    let store = Store::Calls;
    for n in 0..2_000 {
        let seq = u64::from(n) + 2;
        assert_eq!(server.entry(), Some((store, seq, ended(n))));
        server.say(&Order::Seen { store, seq });
    }
    makes.join().unwrap();
    // Nothing is left, and nobody has thought that the server is wrong.
    drop(server);
    assert_eq!(bench.server_with(2_001, 1).entries(), []);
    let report = bench.journal.report(types::Timestamp::UNIX_EPOCH);
    assert!(!report.is_server_wrong && report.lost == Each::default());
}

/// Somebody may be trying to call for help.
#[test]
fn the_server_hears_of_an_entry_at_once() {
    let bench = bench(own_user(), None);
    let mut server = bench.first_server();
    let start = Instant::now();
    for n in 0..20 {
        bench.add(n);
        let expected = (Store::Calls, u64::from(n) + 2, ended(n));
        assert_eq!(server.entry(), Some(expected));
    }
    // It takes far less, also on a busy machine, unless the thread looks only by itself.
    assert!(start.elapsed() < LONG / 2, "{:?}", start.elapsed());
}

/// The server cannot use half an entry, but it can have got all of it before the engine knows.
#[test]
fn an_entry_on_a_connection_that_breaks_comes_again_unless_the_server_has_it() {
    let bench = bench(own_user(), None);
    let id = bench.journal.id();
    let mut server = bench.first_server();
    bench.add(0);
    server.read(20);
    drop(server);
    let store = Store::Calls;
    assert_eq!(bench.server_with(1, 1).entry(), Some((store, 2, ended(0))));
    // This one has saved it, and the engine never heard so.
    assert_eq!(bench.server_with(2, 1).entries(), []);
    assert_eq!(bench.journal.id(), id);
    bench.add(1);
    assert_eq!(bench.server_with(2, 1).entry(), Some((store, 3, ended(1))));
}

/// The site has nothing to do with it: a phone that was stolen still has to be removed.
#[test]
fn a_server_that_has_too_much_gets_no_entries_and_everything_else() {
    let bench = bench(own_user(), Some(site()));
    let mut server = bench.server_with(u64::MAX, 0);
    assert_eq!(server.entries(), []);
    let old = site();
    server.say(&apply(Site { revision: 8, ..old }));
    while !matches!(bench.task(), Task::ServerHere(true)) {}
    bench.use_site(ComesFrom::Server);
    assert!(matches!(server.hear(), Some(Event::Applied { .. })));
    assert_eq!(
        *bench.status(&mut server).warnings,
        [SERVER_IS_WRONG.into()]
    );
    drop(server);
    let mut server = bench.first_server();
    while !matches!(bench.task(), Task::ServerHere(true)) {}
    assert!(bench.status(&mut server).warnings.is_empty());
}

#[test]
fn the_status_says_how_much_of_the_journal_is_lost() {
    let bench = bench(own_user(), Some(site()));
    let now = Clock::start().now().wall;
    let mut server = bench.server();
    // Of the calls and of the lines, the news of the start is the first that goes. A store that has
    // lost nothing is not named.
    for (store, entries, expected) in [
        (Store::Calls, 10_002, "3 about calls"),
        (Store::Emergency, 10_002, "2 about 000, 3 about calls"),
        (
            Store::Lines,
            10_000,
            "2 about 000, 1 about lines, 3 about calls",
        ),
    ] {
        for n in 0..entries {
            bench.journal.add(store, ended(n), now);
        }
        let expected = format!("{JOURNAL_WAS_FULL} {expected}");
        let warnings = bench.status(&mut server).warnings;
        assert_eq!(*warnings, [expected.into()]);
    }
}

#[test]
fn what_it_does_not_know_is_passed_over() {
    let bench = bench(own_user(), None);
    let mut server = bench.server();
    for json in [
        serde_json::json!({ "Dial": { "number": "000" } }),
        serde_json::json!({ "Read": "/etc/passwd" }),
        serde_json::json!("Reboot"),
    ] {
        server.say_json(&json);
    }
    let (store, seq) = (Store::Calls, 9);
    server.say(&Order::Seen { store, seq });
    // The first that anyone hears of all this is this question.
    bench.status(&mut server);
}

/// The server must not wait for an answer that never comes.
#[test]
fn a_ticket_for_a_browser_is_refused() {
    let bench = bench(own_user(), Some(site()));
    let mut server = bench.server();
    let request = types::RequestId(3);
    server.say(&Order::Ticket {
        request,
        device: DeviceId::parse("d3f9c2a81b7e4d605").unwrap(),
        hash: types::KeyHash::of("example-ticket"),
    });
    // This one is a desk phone.
    let failed = Some("The engine has no site with this browser in it.".into());
    assert_eq!(server.hear(), Some(Event::Done { request, failed }));

    // With a page of the site there is nothing to say no to.
    let mut site = site();
    let page = DeviceId::parse("d00000000000000c3").unwrap();
    let mut device = site.extensions[0].devices[0].clone();
    (device.id, device.kind) = (page.clone(), DeviceKind::Browser);
    // It has no password, and stands in no office.
    (device.digest, device.office) = (None, None);
    site.extensions[0].devices.push(device);
    let ticket = types::KeyHash::of("example-ticket");
    server.say(&Order::Ticket {
        request,
        device: page.clone(),
        hash: ticket,
    });
    assert!(matches!(
        server.hear(),
        Some(Event::Done {
            failed: Some(_),
            ..
        })
    ));
    site.revision += 1;
    server.say(&apply(site));
    bench.use_site(ComesFrom::Server);
    assert!(matches!(server.hear(), Some(Event::Applied { .. })));
    server.say(&Order::Ticket {
        request,
        device: page.clone(),
        hash: ticket,
    });
    let failed = None;
    assert_eq!(server.hear(), Some(Event::Done { request, failed }));
    let now = bench.clock.now().since_start;
    assert_eq!(bench.tickets.take(now, ticket), Some(page));
    assert!(bench.tasks.next().is_none());
}

/// The thread for voicemail with a folder of its own, somebody who has left two messages there,
/// and the link in front of it.
struct Mailbox {
    bench: Bench,
    folder: TempDir,
    extension: ExtensionId,
    messages: [types::MessageId; 2],
}

impl Mailbox {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        let (voicemail, opening) = voicemail::begin();
        let (to_exchange, heard) = queue(&Crowd::default(), || {});
        let clock = Clock::start();
        let at = folder.path().to_owned();
        thread::spawn(move || {
            let world = (clock, Memory::default());
            opening.run(&at, 1_000_000_000, world, to_exchange);
        });
        let next = || {
            let start = Instant::now();
            loop {
                match heard.next() {
                    Some(calls::Input::Message(event)) => return event,
                    Some(other) => panic!("{other:?}"),
                    None => assert!(start.elapsed() < LONG, "nothing from the mailboxes"),
                }
                thread::sleep(Duration::from_millis(1));
            }
        };
        // Nobody of the site, or nothing of it could be erased.
        let extension = ExtensionId::parse(&"7".repeat(32)).unwrap();
        let messages = [1, 2].map(|n| {
            let leg = test_support::leg(Lane::Ordinary, n);
            voicemail.order(types::MessageOrder::Begin {
                leg,
                record: test_support::record(),
                extension,
                number: None,
                device: None,
            });
            assert_eq!(next(), types::MessageEvent::Go { leg });
            let sound = (0..150).map(|packet| ::sound::Recorded {
                leg,
                at: packet * 160,
                sound: vec![0x2a; 160],
            });
            voicemail.sound(sound);
            voicemail.order(types::MessageOrder::End { leg });
            match next() {
                types::MessageEvent::Left { message, .. } => message,
                other => panic!("{other:?}"),
            }
        });
        let socket = TempDir::new().unwrap();
        let path = socket.path().join("engine.sock");
        let files = MadeUp::default();
        let kept = Kept::open_somewhere(files.clone());
        let link = link_at(path, own_user(), Some(Arc::new(site())));
        let bench = bench_with(socket, link, (files, kept), clock, voicemail);
        Self {
            bench,
            folder,
            extension,
            messages,
        }
    }

    /// What is there of this message: the sound, and whether somebody has heard it.
    fn has(&self, message: types::MessageId) -> Option<bool> {
        let of = |kind: &str| {
            let name = format!("{}/{message}.{kind}", self.extension);
            std::fs::read(self.folder.path().join(name)).ok()
        };
        let (sound, sheet) = (of("wav"), of("json"));
        assert_eq!(sound.is_some(), sheet.is_some(), "half a message");
        let sheet: serde_json::Value = serde_json::from_slice(&sheet?).unwrap();
        assert!(sound?.len() > 16_000);
        sheet["heard"].as_bool()
    }

    fn asks(&self, server: &mut Server, order: Order) -> Option<Box<str>> {
        server.say(&order);
        match server.hear() {
            Some(Event::Done { failed, .. }) => failed,
            other => panic!("{other:?}"),
        }
    }
}

/// What the server asks is done to the message that it names, and to no other.
#[test]
fn the_server_marks_deletes_and_erases_what_callers_have_left() {
    let mailbox = Mailbox::new();
    let mut server = mailbox.bench.server();
    let (extension, [first, second]) = (mailbox.extension, mailbox.messages);
    assert_eq!([first, second].map(|it| mailbox.has(it)), [Some(false); 2]);

    let request = types::RequestId(1);
    let heard = Order::MarkHeard {
        request,
        extension,
        message: second,
    };
    assert_eq!(mailbox.asks(&mut server, heard), None);
    let both = [first, second].map(|it| mailbox.has(it));
    assert_eq!(both, [Some(false), Some(true)]);

    let request = types::RequestId(2);
    let delete = Order::DeleteMessage {
        request,
        extension,
        message: first,
    };
    assert_eq!(mailbox.asks(&mut server, delete), None);
    let both = [first, second].map(|it| mailbox.has(it));
    assert_eq!(both, [None, Some(true)]);

    let request = types::RequestId(3);
    let erase = Order::EraseMessages { request, extension };
    assert_eq!(mailbox.asks(&mut server, erase), None);
    assert_eq!(mailbox.has(second), None);
    let left = std::fs::read_dir(mailbox.folder.path().join(extension.to_string()));
    let is_empty = match left {
        Ok(mut left) => left.next().is_none(),
        Err(_) => true,
    };
    assert!(is_empty, "something of the mailbox is left");
}

/// The server may go by another database, or by an older copy of this one.
#[test]
fn the_mailbox_of_an_extension_that_is_here_is_not_erased() {
    let bench = bench(own_user(), Some(site()));
    let mut server = bench.server();
    let mut site = site();
    site.revision += 1;
    let extension = site.extensions[0].id;
    server.say(&apply(site));
    bench.use_site(ComesFrom::Server);
    assert!(matches!(server.hear(), Some(Event::Applied { .. })));
    let request = types::RequestId(4);
    server.say(&Order::EraseMessages { request, extension });
    let failed = Some("The engine has a site with this extension in it.".into());
    assert_eq!(server.hear(), Some(Event::Done { request, failed }));
    assert!(bench.tasks.next().is_none());
}

/// Not even the exchange hears of a server that this engine cannot understand.
#[test]
fn no_order_counts_before_a_greeting_in_our_version() {
    let bench = bench(own_user(), Some(site()));
    let hello = |protocol| Order::Hello {
        protocol,
        journal: None,
        calls_seen: 0,
        emergency_seen: 0,
        lines_seen: 0,
    };
    let (store, seq) = (Store::Calls, 9);
    let new = Site {
        revision: 8,
        ..site()
    };
    for first in [
        apply(new.clone()),
        Order::Status,
        Order::Seen { store, seq },
        hello(PROTOCOL + 1),
        hello(0),
    ] {
        let mut server = Server::connect(&bench.path);
        assert!(matches!(server.hear(), Some(Event::Hello { .. })));
        // A sign of life says nothing about the version.
        server.say(&Order::Alive);
        server.say(&first);
        assert_eq!(server.hear(), None, "{first:?}");
    }
    // Nor does one that cannot be read, or that comes later.
    let mut server = Server::connect(&bench.path);
    server.say_json(&serde_json::json!("Reboot"));
    assert!(matches!(server.hear(), Some(Event::Hello { .. })));
    assert_eq!(server.hear(), None);
    assert!(bench.tasks.next().is_none());
    let mut server = bench.server();
    server.say(&hello(PROTOCOL + 1));
    assert_eq!(server.hear(), None);
    assert!(matches!(bench.task(), Task::ServerHere(false)));

    let mut server = bench.server();
    server.greet();
    server.say(&apply(new));
    bench.use_site(ComesFrom::Server);
    assert!(matches!(server.hear(), Some(Event::Applied { .. })));
}

#[test]
fn a_length_that_nobody_may_send_ends_the_connection() {
    let bench = bench(own_user(), None);
    let too_long = u32::try_from(types::limits::APPLY_BYTES).unwrap() + 1;
    for length in [0, too_long, u32::MAX] {
        let mut server = bench.server();
        server.write(&length.to_be_bytes());
        assert_eq!(server.hear(), None);
        assert!(matches!(bench.task(), Task::ServerHere(false)));
    }
}

#[test]
fn a_socket_of_an_earlier_run_is_replaced_and_nothing_else() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    assert!(Stream::connect(&path).is_err());
    drop(bench_at(folder, path, own_user(), None).server());

    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    fs::write(&path, "a file of someone").unwrap();
    let bench = bench_at(folder, path, own_user(), None);
    thread::sleep(TRY_AGAIN + TRY_AGAIN / 2);
    assert_eq!(fs::read(&bench.path).unwrap(), b"a file of someone");
    // It goes on trying.
    fs::remove_file(&bench.path).unwrap();
    bench.server();
}

#[test]
fn it_ends_when_the_exchange_has_ended_also_with_a_server() {
    let bench = bench(own_user(), None);
    let mut server = bench.server();
    drop(bench);
    assert_eq!(server.hear(), None);
}

#[test]
fn what_the_server_wants_belongs_to_no_leg() {
    let task = Task::ServerHere(true);
    assert_eq!((task.leg(), task.lane()), (None, Lane::Ordinary));
    assert!(!task.is_ending());
}

/// If the engine fails with it, the next start has to know with which one.
#[test]
fn a_new_site_is_written_down_before_anyone_uses_it() {
    let files = MadeUp::default();
    let mut kept = Kept::open_somewhere(files.clone());
    let before = Arc::new(site());
    kept.uses(Duration::ZERO, sent(Arc::clone(&before)));
    let (folder, clock) = (TempDir::new().unwrap(), Clock::start());
    let path = folder.path().join("engine.sock");
    let bench = bench_on(folder, path, own_user(), Some(before), (files, kept), clock);
    let would_blame = || {
        let files = bench.files.power_cut(&mut types::Repeatable::new(1));
        Kept::open_somewhere(files).failed_with()
    };
    let mut server = bench.server();
    for (revision, is_taken) in [(8, true), (9, false)] {
        server.say(&apply(Site { revision, ..site() }));
        let Task::Site(_, _, use_it) = bench.task() else {
            panic!("not a site");
        };
        assert_eq!(would_blame(), Some(revision));
        for _ in 0..USERS_OF_A_SITE {
            let _ = is_taken.then(|| use_it.try_send(()).unwrap());
        }
        drop(use_it);
        let heard = server.hear();
        assert_eq!(matches!(heard, Some(Event::Applied { .. })), is_taken);
        let start = Instant::now();
        while would_blame().is_some() {
            assert!(start.elapsed() < LONG, "the note stays");
            thread::sleep(Duration::from_millis(1));
        }
    }
}

fn known(server: &mut Server) -> (u64, Option<u64>) {
    let Some(Event::Hello {
        revision,
        set_aside,
        ..
    }) = server.hear()
    else {
        panic!("no greeting");
    };
    (revision, set_aside)
}

#[test]
fn with_only_a_small_site_it_tries_the_last_one_again_when_nobody_calls() {
    let files = MadeUp::default();
    let mut kept = Kept::open_somewhere(files.clone());
    kept.uses(Duration::ZERO, sent(Arc::new(site())));
    let begin = || {
        let mut kept = Kept::open_somewhere(files.clone());
        let site = kept.choose();
        (kept, site)
    };
    let mut starts = (0..20).map(|_| begin());
    let is_small = starts.find(|(_, site)| site.as_ref().unwrap().revision == 0);
    let (kept, small) = is_small.expect("it always has a whole one");
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    let clock = Clock::started(Duration::from_secs(10 * 60));
    let bench = bench_on(folder, path, own_user(), small, (files, kept), clock);
    let mut server = Server::connect(&bench.path);
    assert_eq!(known(&mut server), (0, Some(7)));

    for (legs, emergency_legs) in [(1, 0), (0, 1), (0, 0)] {
        let Task::Look(say) = bench.task() else {
            panic!("it does not ask whether anyone calls");
        };
        let seen = Seen {
            legs,
            emergency_legs,
            ..Seen::default()
        };
        say.send(seen).unwrap();
        server.say(&Order::Alive);
    }
    let again = bench.use_site(ComesFrom::Disk);
    // Without its apps, it is not the one of the server.
    assert_eq!((again.revision, again.groups.len()), (0, 1));
    drop(server);
    let mut server = Server::connect(&bench.path);
    assert_eq!(known(&mut server), (0, Some(7)));
}

/// The server decides by what the engine has said, so it has to hear of each change.
#[test]
fn the_server_hears_that_another_release_works_with_what_is_left() {
    let files = MadeUp::default();
    let mut kept = Kept::open_somewhere(files.clone());
    kept.uses(Duration::ZERO, sent(Arc::new(site())));
    for _ in 0..4 {
        Kept::open_somewhere(files.clone()).choose();
    }
    let read = files::read_json(&files, "starts.json", 1024 * 1024);
    let mut record: serde_json::Value = read.unwrap().unwrap();
    record["release"] = "another".into();
    files::replace_json(&files, "starts.json", &record).unwrap();

    let mut kept = Kept::open_somewhere(files.clone());
    let site = kept.choose();
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    let almost_a_minute = Clock::started(Duration::from_secs(57));
    let disk = (files, kept);
    let bench = bench_on(folder, path, own_user(), site, disk, almost_a_minute);
    let mut server = Server::connect(&bench.path);
    assert_eq!(known(&mut server), (0, Some(7)));
    // The server is not silent, and the connection ends all the same.
    let start = Instant::now();
    while let Some(event) = server.next() {
        assert_eq!(event, Event::Alive);
        assert!(start.elapsed() < LONG, "it goes on");
        server.say(&Order::Alive);
    }
    let mut server = Server::connect(&bench.path);
    assert_eq!(known(&mut server), (0, None));
}

/// A disk with a site that the engine does not know: it was too slow, or the engine has failed again
/// and again while it was reading.
fn not_read(files: &MadeUp, reads_nothing: bool) -> Kept<MadeUp> {
    let mut kept = Kept::open_somewhere(files.clone());
    kept.uses(Duration::ZERO, sent(Arc::new(site())));
    if !reads_nothing {
        kept.came_too_late(Duration::ZERO);
        return kept;
    }
    for _ in 0..4 {
        Kept::open_somewhere(files.clone());
    }
    let mut kept = Kept::open_somewhere(files.clone());
    assert!(kept.choose().is_none() && kept.reads_nothing());
    kept
}

/// The next site, from a server that cannot read the password of the line any more.
fn without_password() -> Site {
    let mut next = site();
    next.revision += 1;
    next.trunks[0].sign_in.as_mut().unwrap().password = TrunkPassword::Kept;
    next
}

/// The server can have lost its key, and a phone has to be removed all the same.
#[test]
fn a_password_that_the_server_cannot_read_stays_in_use_and_on_the_disk() {
    let bench = bench(own_user(), Some(site()));
    let mut server = bench.server();
    server.say(&apply(without_password()));
    let used = bench.use_site(ComesFrom::Server);
    assert!(matches!(server.hear(), Some(Event::Applied { .. })));
    assert_eq!(used.trunks, site().trunks);
    let files = bench.files.power_cut(&mut types::Repeatable::new(1));
    let read = Kept::open_somewhere(files).choose().unwrap();
    assert_eq!((read.revision, &read.trunks), (8, &site().trunks));

    // It goes to nobody else.
    let mut elsewhere = without_password();
    elsewhere.revision += 1;
    elsewhere.trunks[0].server = "sip.other.example".into();
    server.say(&apply(elsewhere.clone()));
    assert_eq!(*bench.use_site(ComesFrom::Server), elsewhere);
    assert!(matches!(server.hear(), Some(Event::Applied { .. })));
}

/// Or the engine would forget one that it has. If it can read nothing, waiting would not help.
#[test]
fn a_site_without_a_password_waits_until_the_disk_was_read() {
    for reads_nothing in [false, true] {
        let files = MadeUp::default();
        let kept = not_read(&files, reads_nothing);
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("engine.sock");
        let disk = (files, kept);
        let bench = bench_on(folder, path, own_user(), None, disk, Clock::start());
        let mut server = bench.server();
        let next = without_password();
        server.say(&apply(next.clone()));
        if reads_nothing {
            assert_eq!(*bench.use_site(ComesFrom::Server), next);
            assert!(matches!(server.hear(), Some(Event::Applied { .. })));
        } else {
            let start = "The engine has not read its disk yet";
            rejected(next.revision, "site", start, server.hear());
        }
    }
}

/// A server that has lost its phones could otherwise take away those that the disk still has.
#[test]
fn a_site_without_phones_waits_while_nobody_knows_what_is_on_the_disk() {
    let mut empty = site();
    empty.database = types::DatabaseId::generate(&mut types::Repeatable::new(6));
    empty.extensions.iter_mut().for_each(|e| e.devices.clear());
    let has_lost_them = Allow {
        remove_all_phones: true,
        ..Allow::default()
    };
    let is_meant = Allow {
        other_database: true,
        ..has_lost_them
    };
    let goods = [(&empty, is_meant), (&site(), Allow::default())];
    for (reads_nothing, (good, allow)) in [false, true]
        .into_iter()
        .flat_map(|it| goods.map(|good| (it, good)))
    {
        let files = MadeUp::default();
        let kept = not_read(&files, reads_nothing);
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("engine.sock");
        let disk = (files, kept);
        let bench = bench_on(folder, path, own_user(), None, disk, Clock::start());
        let mut server = bench.server();
        let mut apply = |site: &Site, allow| {
            let site = Box::new(site.clone());
            server.say(&Order::Apply { site, allow });
            thread::scope(|scope| {
                let answer = scope.spawn(|| server.hear());
                while !answer.is_finished() {
                    match bench.tasks.next() {
                        Some(Task::Site(_, _, use_it)) => {
                            for _ in 0..USERS_OF_A_SITE {
                                use_it.try_send(()).unwrap();
                            }
                        }
                        // Somebody calls, so it does not use the other one by itself.
                        Some(Task::Look(say)) => {
                            let legs = 1;
                            let seen = Seen::default();
                            say.send(Seen { legs, ..seen }).unwrap();
                        }
                        _ => thread::sleep(Duration::from_millis(1)),
                    }
                }
                answer.join().unwrap()
            })
        };
        let start = "The engine does not know yet which site is on its disk";
        let answer = apply(&empty, has_lost_them);
        rejected(empty.revision, "site", start, answer);
        let answer = apply(good, allow);
        assert!(matches!(answer, Some(Event::Applied { .. })), "{answer:?}");
    }
}

/// It is in use then, whether anyone hears of it or not.
#[test]
fn a_site_is_applied_to_the_end_although_the_server_has_gone() {
    let bench = bench(own_user(), Some(site()));
    let mut server = bench.server();
    let revision = 8;
    server.say(&apply(Site { revision, ..site() }));
    let Task::Site(_, _, use_it) = bench.task() else {
        panic!("not a site");
    };
    drop(server);
    // Until the engine has noticed.
    assert!(matches!(bench.task(), Task::ServerHere(false)));
    for _ in 0..USERS_OF_A_SITE {
        use_it.try_send(()).unwrap();
    }
    let start = Instant::now();
    loop {
        let mut server = Server::connect(&bench.path);
        let Some(Event::Hello { revision: 8, .. }) = server.hear() else {
            assert!(start.elapsed() < LONG, "it has forgotten what is in use");
            continue;
        };
        break;
    }
}

/// The last one is the thread of the disk, which never runs.
fn desk(is_shut: bool) -> (Arc<Desk>, Receiver<Task>, impl Sized) {
    let (to_exchange, tasks) = queue(&Crowd::default(), || {});
    let clock = Clock::start();
    let (disk, thread) = disk(Kept::open_somewhere(MadeUp::default()), clock);
    let desk = Desk {
        journal: test_support::journal(&disk),
        wakes: Wakes::default(),
        clock,
        turned_away: Mutex::default(),
        not_used: Mutex::default(),
        site: Mutex::default(),
        settings: Vec::new(),
        is_shut,
        is_hidden: false,
        local: Vec::new(),
        calls: calls::Settings::default(),
        to_exchange,
        memory: Memory::default(),
        disk,
        voicemail: voicemail::begin().0,
        changing: tokio::sync::Mutex::default(),
        tickets: Tickets::default(),
    };
    (Arc::new(desk), tasks, thread)
}

/// Three lines, of which only the first two have a route for 000.
fn with_three_lines(calls: [u16; 3], networks: [&[&str]; 3]) -> Site {
    let mut site = site();
    let first = site.trunks.remove(0);
    let lines = calls.into_iter().zip(networks).zip(1..);
    for ((calls, networks), n) in lines {
        site.trunks.push(Trunk {
            id: TrunkId(n),
            name: DisplayName::parse(&format!("Line {n}")).unwrap(),
            networks: networks.iter().map(|net| net.parse().unwrap()).collect(),
            calls,
            ..first.clone()
        });
    }
    let first = site.emergency.remove(0);
    let routes = [1, 2].map(|n| EmergencyRoute {
        trunk: TrunkId(n),
        ..first.clone()
    });
    site.emergency.extend(routes);
    site
}

#[test]
fn the_status_names_the_lines_that_two_calls_for_help_can_fill() {
    let disk = disk::Report::default();
    let warnings = |calls| {
        let site = with_three_lines(calls, [&[]; 3]);
        let facts = Facts {
            site: Some(&site),
            ..nothing(&disk)
        };
        facts.warnings()
    };
    let enough = limits::CALLS_PER_TRUNK_WITHOUT_WARNING;
    assert!(SMALL_LINES.contains(&format!("fewer than {enough} ")));
    let told = |names: &str| [Box::<str>::from(format!("{SMALL_LINES} {names}"))];
    // The last one has no route, so nobody counts on it for 000.
    assert_eq!(*warnings([enough, enough, 1]), []);
    assert_eq!(*warnings([enough - 1, enough, 1]), told("Line 1"));
    assert_eq!(*warnings([1, 2, 1]), told("Line 1, Line 2"));
}

/// Signalling decides whose addresses they are. Here it only has to be the same.
#[test]
fn the_status_names_the_lines_with_the_addresses_of_an_office() {
    let disk = disk::Report::default();
    let warnings = |networks, local: &[&str]| {
        let site = with_three_lines([100; 3], networks);
        let local = local.iter().map(|net| net.parse().unwrap());
        let facts = Facts {
            site: Some(&site),
            local: &local.collect::<Vec<Net>>(),
            ..nothing(&disk)
        };
        facts.warnings()
    };
    let most = limits::LOCAL_ADDRESSES_PER_TRUNK;
    assert!(WIDE_LINES.contains(&format!("more than {most} ")));
    let told = |names: &str| [Box::<str>::from(format!("{WIDE_LINES} {names}"))];
    let (adapter, office) = (["192.168.1.0/30"], ["192.168.1.0/24"]);
    let (outside, local) = (["203.0.113.0/24"], ["192.168.0.0/16"]);
    assert_eq!(*warnings([&adapter, &outside, &outside], &local), []);
    // Also without a route: it is about who calls, and not about which way.
    let two = [&office[..], &adapter, &office];
    assert_eq!(*warnings(two, &local), told("Line 1, Line 3"));
    // If the phones are elsewhere, there is nothing to say.
    assert_eq!(*warnings(two, &[]), []);
    assert_eq!(*warnings(two, &["10.0.0.0/8"]), []);

    // The server hears of it as well.
    let bench = bench(own_user(), Some(with_three_lines([100; 3], two)));
    let warnings = bench.status(&mut bench.server()).warnings;
    assert!(
        warnings.contains(&told("Line 1, Line 3")[0]),
        "{warnings:?}"
    );
}

#[test]
fn the_status_names_the_lines_that_are_told_an_address_of_no_use() {
    let disk = disk::Report::default();
    let warnings = |is_hidden, inside: [bool; 3]| {
        let mut site = with_three_lines([100; 3], [&[]; 3]);
        for (line, inside) in site.trunks.iter_mut().zip(inside) {
            line.inside = inside;
        }
        let facts = Facts {
            site: Some(&site),
            is_hidden,
            ..nothing(&disk)
        };
        facts.warnings()
    };
    let told = |names: &str| [Box::<str>::from(format!("{HIDDEN_FROM_LINES} {names}"))];
    assert_eq!(*warnings(false, [false; 3]), []);
    // Their providers are reached through a network of our own.
    assert_eq!(*warnings(true, [true; 3]), []);
    assert_eq!(*warnings(true, [true, false, true]), told("Line 2"));
    let all = told("Line 1, Line 2 and 1 more");
    assert_eq!(*warnings(true, [false; 3]), all);

    // The server hears of it as well.
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("engine.sock");
    let site = with_three_lines([100; 3], [&[]; 3]);
    let link = Link {
        is_hidden: true,
        ..link_at(path, own_user(), Some(Arc::new(site)))
    };
    let files = MadeUp::default();
    let kept = Kept::open_somewhere(files.clone());
    let bench = bench_of(folder, link, (files, kept), Clock::start());
    let warnings = bench.status(&mut bench.server()).warnings;
    assert!(warnings.contains(&all[0]), "{warnings:?}");
}

fn only(kind: DeviceKind) -> Site {
    let mut site = site();
    let devices = site.extensions.iter_mut().flat_map(|it| &mut it.devices);
    devices.for_each(|device| device.kind = kind);
    site
}

#[test]
fn the_status_says_when_no_desk_phone_can_connect() {
    let disk = disk::Report::default();
    let warnings = |is_shut, kind| {
        let site = only(kind);
        let facts = Facts {
            site: Some(&site),
            is_shut,
            ..nothing(&disk)
        };
        facts.warnings()
    };
    assert_eq!(*warnings(true, DeviceKind::Desk), [NO_WAY_IN.into()]);
    assert_eq!(*warnings(false, DeviceKind::Desk), []);
    for kind in [DeviceKind::App, DeviceKind::Browser] {
        assert_eq!(*warnings(true, kind), []);
    }
}

#[test]
fn the_log_says_once_when_no_desk_phone_can_connect() {
    let runtime = crate::new_runtime().unwrap();
    let said = |is_shut, kinds: &[DeviceKind]| {
        let (desk, tasks, _thread) = desk(is_shut);
        let said = log_of(|| {
            for kind in kinds {
                let site = Arc::new(only(*kind));
                let both_use_it = async {
                    let Some(Task::Site(_, _, use_it)) = tasks.next() else {
                        panic!("not a site");
                    };
                    for _ in 0..USERS_OF_A_SITE {
                        use_it.try_send(()).unwrap();
                    }
                };
                let hand_over = desk.hand_over(&site, ComesFrom::Server);
                let handed_over = async { tokio::join!(hand_over, both_use_it) };
                assert!(runtime.block_on(handed_over).0);
            }
        });
        said.matches(NO_WAY_IN).count()
    };
    let (app, phone) = (DeviceKind::App, DeviceKind::Desk);
    assert_eq!(said(true, &[app]), 0);
    assert_eq!(said(true, &[app, phone, phone]), 1);
    assert_eq!(said(true, &[phone, app, phone]), 2);
    assert_eq!(said(false, &[phone]), 0);
}

#[test]
fn the_log_has_only_the_beginning_of_the_name_of_a_phone_in_a_refused_site() {
    let (desk, _tasks, _thread) = desk(false);
    let mut broken = site();
    broken.extensions[0].devices[0].digest = None;
    let runtime = crate::new_runtime().unwrap();
    let mut answer = None;
    let said = log_of(|| {
        let applied = desk.apply(broken, Allow::default());
        answer = Some(runtime.block_on(applied));
    });
    let Some(Event::Rejected { why, .. }) = answer else {
        panic!("it takes a site with a broken row");
    };
    // The server has to know which one to leave out.
    assert_eq!(&*why[0].row, "device d3f9c2a81b7e4d605");
    assert!(said.contains("device d3f9...: "), "{said}");
    assert!(!said.contains("d3f9c2a81b7e4d605"), "{said}");
}

/// A server with a fault could otherwise push everything else out of the log.
#[test]
fn whatever_the_server_says_the_log_stays_short() {
    let (desk, _tasks, _thread) = desk(false);
    let told = desk.journal.id();
    let mut here = Some(Here::new(&desk));
    let runtime = crate::new_runtime().unwrap();
    let said = log_of(|| {
        for revision in 0..100 {
            let why = || "it makes no sense".into();
            let site = Unreadable::Site {
                revision,
                why: why(),
            };
            let answer = desk.answer(Err(site), told, &mut here);
            let answer = runtime.block_on(answer).unwrap();
            assert!(matches!(answer, Some(Event::Rejected { .. })));
            let other = Unreadable::Other { why: why() };
            let answer = desk.answer(Err(other), told, &mut here);
            assert_eq!(runtime.block_on(answer).unwrap(), None);
        }
    });
    assert_eq!(said.lines().count(), 1, "{said}");
}
