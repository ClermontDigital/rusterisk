//! All threads together, with stand-ins for what they carry.

mod whole;

use std::{
    net::IpAddr,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use calls::{Input, Output};
use sip::{Home, Path};
use tempfile::TempDir;
use tokio::net::UdpSocket;
use types::{
    Caller, Cause, DeviceId, Dialled, Gone, Lane, LegId, Now, Repeatable, SignalEvent, SignalOrder,
    SoundEvent, SoundOrder, WayIn, Where,
};

use super::*;
use crate::{
    addresses::{Addresses, Ask},
    exchange::STALL,
    files::made_up::MadeUp,
    kept::{Kept, Places},
    link::ComesFrom,
    test_support::{self, HERE, LONG, RELEASE, free_ports, hear, leg, own_user, phone, record},
    watchdog::WATCHED,
};

/// Who fails when a message comes by.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    Exchange,
    ExchangeHangs,
    Sound,
    SoundHangs,
    Network,
    NetworkHangs,
}

/// A message goes from the network to the exchange, to the sound, back to the exchange and out
/// through the network.
#[derive(Clone)]
struct StandIn {
    fault: Fault,
    hangs: Arc<AtomicBool>,
    asker: Option<Path>,
    legs: Arc<AtomicUsize>,
    refuses: Arc<AtomicBool>,
    machine: Arc<Mutex<Addresses>>,
}

impl StandIn {
    fn new(fault: Fault) -> Self {
        Self {
            fault,
            hangs: Arc::default(),
            asker: None,
            legs: Arc::default(),
            refuses: Arc::default(),
            machine: Arc::default(),
        }
    }

    fn passes(&self, breaks: Fault, hangs: Fault) {
        assert!(self.fault != breaks, "on purpose");
        if self.fault == hangs {
            self.hangs.store(true, Ordering::SeqCst);
            loop {
                thread::park();
            }
        }
    }
}

impl Signalling for StandIn {
    fn received(&mut self, _: Now, path: Path, _: &[u8], out: &mut sip::Out) {
        self.asker = Some(path);
        let (leg, why) = (leg(Lane::Emergency, 1), Gone::HungUp);
        out.events.push(match self.fault {
            // The exchange has a number for this.
            Fault::ExchangeHangs => SignalEvent::Called {
                leg,
                record: record(),
                from: Caller::Stranger(WayIn::LocalNetwork),
                address: Where::Direct(HERE.into()),
                is_at_home: false,
                dialled: Dialled::parse(STALL).unwrap(),
                unknown: None,
                shown: None,
                sdp: None,
            },
            _ => SignalEvent::Gone { leg, why },
        });
    }

    fn opened(&mut self, _: Now, _: u64, _: (&DeviceId, IpAddr), _: &mut sip::Out) -> bool {
        false
    }

    fn closed(&mut self, _: Now, _: u64, _: bool, _: &mut sip::Out) {}

    fn order(&mut self, _: Now, _: SignalOrder, out: &mut sip::Out) {
        self.passes(Fault::Network, Fault::NetworkHangs);
        out.packets.push((self.asker.unwrap(), b"back".into()));
    }

    fn due(&mut self, _: Now, _: &mut sip::Out) {}

    fn next_due(&self) -> Option<Duration> {
        None
    }

    fn not_heard(&mut self, _: Now, _: SignalEvent, _: &mut sip::Out) {}

    fn tell_all(&mut self, _: Now, _: &mut sip::Out) {}

    fn site(&mut self, _: Now, _: Arc<Site>, _: ComesFrom, _: &mut sip::Out) {}

    fn phones(&self, _: Now) -> Vec<::link::PhoneStatus> {
        Vec::new()
    }

    fn lines(&self, _: Now) -> Vec<::link::LineStatus> {
        Vec::new()
    }

    fn machine(&mut self, _: Addresses) {}

    fn line_is_at(&mut self, _: Now, _: &sip::LineAt) {}

    fn may_sign_in(&mut self, _: Now, _: bool) {}

    fn sign_lines_out(&mut self, _: Now, _: &mut sip::Out) {}

    fn lines_leaving(&self) -> usize {
        0
    }

    fn places(&self, _: Now) -> Places {
        Places::default()
    }

    fn restore(&mut self, _: Now, _: Places, _: &mut sip::Out) {}

    fn is_at_home(&self, _: &DeviceId, _: Where) -> bool {
        false
    }

    fn knows(&self, _: IpAddr) -> bool {
        false
    }

    fn gone(&mut self) -> Vec<IpAddr> {
        Vec::new()
    }

    fn dropped(&self) -> Vec<(IpAddr, u32)> {
        Vec::new()
    }

    fn strangers_may_call_anyway(&self) -> bool {
        false
    }

    fn legs(&self) -> usize {
        0
    }

    fn open(&self) -> Vec<LegId> {
        Vec::new()
    }

    fn take(&mut self, new_calls: sip::NewCalls) {
        let refuses = new_calls != sip::NewCalls::All;
        self.refuses.store(refuses, Ordering::SeqCst);
    }

    fn recover(&mut self, _: &mut sip::Out) {
        panic!("again");
    }
}

impl Rules for StandIn {
    fn handle(&mut self, _: Now, input: Input, out: &mut Vec<Output>) {
        assert!(self.fault != Fault::Exchange, "on purpose");
        let leg = leg(Lane::Emergency, 1);
        out.push(match input {
            Input::Signal(_) => Output::Sound(SoundOrder::Close { leg }),
            // There is no call to end.
            Input::Stop => return,
            _ => {
                let why = Cause::HungUp;
                Output::Signal(SignalOrder::End { leg, why })
            }
        });
    }

    fn next_due(&self) -> Option<Duration> {
        None
    }

    fn legs(&self, lane: Lane) -> usize {
        match lane {
            Lane::Ordinary => self.legs.load(Ordering::SeqCst),
            Lane::Emergency => 0,
        }
    }
}

impl Bridge for StandIn {
    fn received(&mut self, _: Now, _: u16, _: SocketAddr, _: &mut [u8], _: &mut ::sound::Out) {}

    fn order(&mut self, _: Now, _: SoundOrder, out: &mut ::sound::Out) {
        self.passes(Fault::Sound, Fault::SoundHangs);
        let leg = leg(Lane::Emergency, 1);
        out.events.push(SoundEvent::Failed { leg });
    }

    fn due(&mut self, _: Now, _: &mut ::sound::Out) {}

    fn next_due(&self) -> Option<Duration> {
        None
    }

    fn machine(&mut self, addresses: &Addresses) {
        self.machine.lock().unwrap().clone_from(addresses);
    }
}

/// The longest that the engine may take to end. It has to write to a disk that other tests use too.
const LONGEST: Duration = Duration::from_secs(3);
/// Long enough for each thread to beat in between.
const LOOK: Duration = Duration::from_millis(600);

struct Running {
    address: SocketAddr,
    ask: mpsc::Sender<()>,
    stand_in: StandIn,
    engine: thread::JoinHandle<Result<(), EngineError>>,
}

fn start(fault: Fault) -> Running {
    start_with(StandIn::new(fault), Clock::start(), || None)
}

type MadeUpEngine = Engine<StandIn, StandIn, StandIn>;

/// Everything that is there before the threads start, but for the one of the disk.
fn open(stand_in: StandIn, clock: Clock, used: Used) -> (TempDir, Threads, Runtime, MadeUpEngine) {
    let runtime = new_runtime().unwrap();
    let socket = runtime.block_on(UdpSocket::bind((HERE, 0))).unwrap();
    let folder = TempDir::new().unwrap();
    let mut threads = Threads::default();
    let disk = threads.start_disk(folder.path().into(), Machine::default());
    let (disk, at_start) = disk.unwrap();
    assert!(runtime.block_on(at_start.read(clock, true)).is_some());
    let engine = Engine {
        clock,
        rules: stand_in.clone(),
        signalling: stand_in.clone(),
        bridge: stand_in,
        sockets: Sockets {
            phones: socket,
            lines: Vec::new(),
        },
        ports: free_ports(2).0,
        link: Link {
            path: folder.path().join("engine.sock"),
            user: own_user(),
            site: None,
            settings: Vec::new(),
            is_shut: false,
            is_hidden: false,
            local: Vec::new(),
            calls: calls::Settings::default(),
            last_ends: crate::link::LAST_ENDS,
        },
        apps: Entrance {
            path: folder.path().join("ws.sock"),
            user: own_user(),
        },
        before: Before::default(),
        early: Vec::new(),
        journal: test_support::journal(&disk),
        disk,
        used,
        lookout: lookout(clock),
        own: vec![HERE.into()],
        voicemail: (folder.path().join("voicemail"), u64::MAX),
    };
    (folder, threads, runtime, engine)
}

fn start_with(stand_in: StandIn, clock: Clock, used: Used) -> Running {
    let (folder, threads, runtime, engine) = open(stand_in.clone(), clock, used);
    let address = engine.sockets.phones.local_addr().unwrap();
    let (ask, asked) = mpsc::channel(2);
    let engine = thread::spawn(move || {
        let _folder = folder;
        let work = engine.start(threads, runtime, LONG)?;
        let patience = Patience {
            look_every: LOOK,
            longest_end: LONGEST,
        };
        new_runtime()?.block_on(work.watch(asked, patience))
    });
    Running {
        address,
        ask,
        stand_in,
        engine,
    }
}

impl Running {
    /// How it ended, and how long that took.
    fn end(self) -> (Result<(), EngineError>, Duration) {
        let start = Instant::now();
        while !self.engine.is_finished() {
            assert!(start.elapsed() < LONG, "the engine does not end");
            thread::sleep(Duration::from_millis(1));
        }
        (self.engine.join().unwrap(), start.elapsed())
    }
}

/// The health check goes by both.
#[test]
fn everything_is_open_before_the_threads_start_and_the_network_is_the_last_one() {
    let stand_in = StandIn::new(Fault::None);
    let (_folder, threads, runtime, engine) = open(stand_in, Clock::start(), || None);
    let names = |threads: &Threads| threads.all.iter().map(|it| it.0).collect::<Vec<_>>();
    assert_eq!(names(&threads), ["disk"]);
    let port = engine.sockets.phones.local_addr().unwrap();
    assert!(net::UdpSocket::bind(port).is_err(), "it is not open");
    let work = engine.start(threads, runtime, LONG).unwrap();
    let all = names(&work.threads);
    // The first two may wait for a disk.
    assert_eq!(all[..2], ["disk", "voicemail"]);
    assert_eq!(all[2..], ["exchange", "link", "sound", "apps", "network"]);
    assert_eq!(all[2..], WATCHED);

    let (ask, asked) = mpsc::channel(2);
    ask.try_send(()).unwrap();
    let runtime = new_runtime().unwrap();
    runtime.block_on(work.watch(asked, PATIENCE)).unwrap();
}

#[test]
fn a_message_goes_through_all_threads_and_the_engine_stops_when_asked() {
    let running = start(Fault::None);
    let (phone, _) = phone();
    let start = Instant::now();
    for _ in 0..20 {
        phone.send_to(b"x", running.address).unwrap();
        assert_eq!(hear(&phone), (b"back".into(), running.address));
    }
    // It takes far less, also on a busy machine, unless one thread waits for another until it looks
    // by itself.
    let time = start.elapsed();
    assert!(time < Duration::from_secs(3), "{time:?}");
    assert!(!running.engine.is_finished());
    running.ask.try_send(()).unwrap();
    let (end, time) = running.end();
    end.unwrap();
    // There is no call, so nobody has to be told and there is nothing to wait for.
    assert!(time < LONGEST, "{time:?}");
}

#[test]
fn a_panic_in_one_thread_ends_the_engine_and_names_the_thread() {
    for (fault, name) in [
        (Fault::Exchange, "exchange"),
        (Fault::Sound, "sound"),
        (Fault::Network, "network"),
    ] {
        let running = start(fault);
        let (phone, _) = phone();
        phone.send_to(b"x", running.address).unwrap();
        let error = running.end().0.unwrap_err().to_string();
        assert_eq!(error, format!("the {name} thread failed: it panicked"));
    }
}

#[test]
fn a_thread_that_hangs_cannot_keep_the_engine_from_ending() {
    let hang = || {
        let running = start(Fault::SoundHangs);
        let (phone, _) = phone();
        phone.send_to(b"x", running.address).unwrap();
        while !running.stand_in.hangs.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
        running.ask.try_send(()).unwrap();
        running
    };
    let (end, time) = hang().end();
    assert!(matches!(end, Err(EngineError::Hangs)), "{end:?}");
    assert!(time >= LONGEST, "{time:?}");

    // Whoever asks a second time does not want to wait.
    let running = hang();
    running.ask.try_send(()).unwrap();
    let (end, time) = running.end();
    assert!(matches!(end, Err(EngineError::AskedTwice)), "{end:?}");
    assert!(time < LONGEST, "{time:?}");
}

#[test]
fn a_thread_that_hangs_ends_the_engine_and_one_that_waits_does_not() {
    let idle = start(Fault::None);
    let hung = [
        (Fault::ExchangeHangs, "exchange"),
        (Fault::SoundHangs, "sound"),
        (Fault::NetworkHangs, "network"),
    ];
    let (phone, _) = phone();
    let hung = hung.map(|(fault, name)| {
        let running = start(fault);
        phone.send_to(b"x", running.address).unwrap();
        (running, name)
    });
    for (running, name) in hung {
        let (end, _) = running.end();
        assert!(
            matches!(end, Err(EngineError::Hung(thread)) if thread == name),
            "{name}: {end:?}"
        );
    }
    // All this time, nothing came for this one.
    phone.send_to(b"x", idle.address).unwrap();
    assert_eq!(hear(&phone), (b"back".into(), idle.address));
    idle.ask.try_send(()).unwrap();
    idle.end().0.unwrap();
}

#[test]
fn a_lack_of_memory_ends_the_engine_as_soon_as_no_call_is_up() {
    let stand_in = StandIn::new(Fault::None);
    stand_in.legs.store(2, Ordering::SeqCst);
    let clock = Clock::started(Duration::from_secs(60 * 60));
    let running = start_with(stand_in, clock, || Some(400 * 1024 * 1024));
    let (phone, _) = phone();
    let start = Instant::now();
    // The network looks at this each time when a message comes.
    while !running.stand_in.refuses.load(Ordering::SeqCst) {
        assert!(start.elapsed() < LONG, "new calls are not refused");
        phone.send_to(b"x", running.address).unwrap();
        assert_eq!(hear(&phone), (b"back".into(), running.address));
    }
    thread::sleep(LOOK);
    assert!(!running.engine.is_finished());
    running.stand_in.legs.store(0, Ordering::SeqCst);
    let error = running.end().0.unwrap_err().to_string();
    let expected = "the exchange thread failed: memory was short, so it starts again";
    assert_eq!(error, expected);
}

/// It is far behind when the main thread ends.
struct SlowOutput(std::sync::mpsc::Sender<Vec<u8>>);

impl Write for SlowOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        thread::sleep(Duration::from_millis(20));
        self.0.send(bytes.into()).unwrap();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_last_words_are_out_however_the_main_thread_ends() {
    type Run = fn(&Log) -> Result<(), EngineError>;
    let ends: [(Run, &str); 3] = [
        (
            |log| {
                log.say("stopping");
                Ok(())
            },
            "stopping\n",
        ),
        (
            |_| Err(EngineError::Hangs),
            "rusterisk-engine: ended by force, because a thread does not end by itself\n",
        ),
        (
            |log| {
                log.say("this is why");
                panic!("on purpose");
            },
            "this is why\n",
        ),
    ];
    for (run, expected) in ends {
        let (written, writes) = std::sync::mpsc::channel();
        let _ = thread::spawn(move || with_log(SlowOutput(written), run)).join();
        let said: Vec<u8> = writes.try_iter().flatten().collect();
        assert_eq!(String::from_utf8(said).unwrap(), expected);
    }
}

fn lookout(clock: Clock) -> Lookout {
    Lookout::begin(|| Ok(Addresses::new()), clock)
}

/// The main thread asks for them, and only the one for sound needs them.
#[test]
fn sound_hears_which_addresses_this_machine_has() {
    static TIMES: AtomicUsize = AtomicUsize::new(0);
    let ask: Ask = || {
        let n = TIMES.fetch_add(1, Ordering::SeqCst);
        let all = [HERE.into(), IpAddr::from([10, 50, 0, 2])];
        Ok(all.into_iter().take(n + 1).collect())
    };
    let (stand_in, clock) = (StandIn::new(Fault::None), Clock::start());
    let (_folder, threads, runtime, mut engine) = open(stand_in.clone(), clock, || None);
    let lookout = Lookout::begin(ask, clock);
    engine.lookout = lookout.due();
    let work = engine.start(threads, runtime, LONG).unwrap();
    let wait_for = |count: usize| {
        let start = Instant::now();
        while stand_in.machine.lock().unwrap().len() != count {
            assert!(
                start.elapsed() < LONG,
                "sound does not know {count} of them"
            );
            thread::sleep(Duration::from_millis(1));
        }
    };
    wait_for(1);
    let (ask, asked) = mpsc::channel(1);
    let patience = Patience {
        look_every: LOOK,
        longest_end: LONGEST,
    };
    let end = thread::spawn(move || new_runtime().unwrap().block_on(work.watch(asked, patience)));
    wait_for(2);
    ask.try_send(()).unwrap();
    end.join().unwrap().unwrap();
}

fn meter() -> Meter {
    Meter {
        memory: Memory::default(),
        crowd: Crowd::default(),
        clock: Clock::start(),
        used: || None,
    }
}

/// They end at once, because no network wants to know anything.
fn no_lookups() -> Lookups<NameServers> {
    let ours = Ours {
        addresses: Vec::new(),
        machine: watch::channel(Addresses::new()).1,
        networks: Vec::new(),
    };
    let (names, found) = (watch::channel(Vec::new()).1, mpsc::channel(1).0);
    Lookups::new(NameServers::of_this_machine(), ours, names, found)
}

/// Nobody is to blame for that, also if the engine has not begun yet, or does not come to its end.
#[test]
fn the_next_start_knows_that_somebody_has_asked_it_to_stop() {
    let runtime = new_runtime().unwrap();
    let begin = || {
        let (files, mut threads) = (MadeUp::default(), Threads::default());
        let (disk, opening, at_start) = disk::begin(LONG);
        let on_it = files.clone();
        let run = move || {
            let opened = opening.run(|| Ok(on_it), || RELEASE.into());
            opened.map_err(|InUse| io::Error::other("in use"))
        };
        threads.start_unwatched("disk", run).unwrap();
        let found = runtime.block_on(at_start.read(Clock::start(), true));
        assert!(found.is_some());
        (files, threads, disk)
    };
    let has_failed = |files: &MadeUp| {
        let files = files.power_cut(&mut Repeatable::new(1));
        !Kept::open_somewhere(files).failed_at().is_empty()
    };
    let (files, threads, disk) = begin();
    assert!(has_failed(&files));
    runtime.block_on(threads.give_up(disk));
    assert!(!has_failed(&files));

    let (files, mut threads, disk) = begin();
    let hangs = |_: &Pulse| -> io::Result<()> {
        loop {
            thread::park();
        }
    };
    threads.start("hangs", hangs).unwrap();
    let (ask, asked) = mpsc::channel(1);
    ask.try_send(()).unwrap();
    let work = Work {
        threads,
        stop: oneshot::channel().0,
        meter: meter(),
        lookout: lookout(Clock::start()),
        lookups: no_lookups(),
        disk,
    };
    let patience = Patience {
        look_every: LONG,
        longest_end: Duration::from_millis(100),
    };
    let end = runtime.block_on(work.watch(asked, patience));
    assert!(matches!(end, Err(EngineError::Hangs)), "{end:?}");
    let start = Instant::now();
    while has_failed(&files) {
        assert!(start.elapsed() < LONG, "nobody has written it down");
        thread::sleep(Duration::from_millis(1));
    }
}

/// Nobody knows what it did in the meantime, so the engine has to start again.
#[test]
fn a_thread_that_moves_on_too_late_is_no_good_end() {
    let (stop, stopped) = oneshot::channel();
    let mut threads = Threads::default();
    let (disk, ..) = disk::begin(LONG);
    let work = move |_: &Pulse| {
        let _ = stopped.blocking_recv();
        Ok(())
    };
    threads.start("slow", work).unwrap();
    let (_ask, asked) = mpsc::channel(1);
    let work = Work {
        threads,
        stop,
        meter: meter(),
        lookout: lookout(Clock::start()),
        lookups: no_lookups(),
        disk,
    };
    let patience = Patience {
        look_every: Duration::from_millis(10),
        longest_end: LONG,
    };
    let end = new_runtime().unwrap().block_on(work.watch(asked, patience));
    assert!(matches!(end, Err(EngineError::Hung("slow"))), "{end:?}");
}

/// Otherwise nobody can call for help until it does.
#[test]
fn it_opens_its_ports_before_the_disk_answers() {
    let (disk, opening, mut at_start) = disk::begin(10 * LONG);
    let (are_open, waits) = std::sync::mpsc::channel();
    let thread = thread::spawn(move || {
        let open = || {
            let _ = waits.recv();
            Ok(MadeUp::default())
        };
        opening.run(open, || RELEASE.into())
    });
    let ports = || {
        are_open.send(()).unwrap();
        Ok("open")
    };
    let opened = async {
        let folder = PathBuf::from("/folder");
        let open = open_meanwhile(&mut at_start, &folder, ports);
        time::timeout(LONG, open).await
    };
    let opened = new_runtime().unwrap().block_on(opened);
    assert_eq!(opened.unwrap().unwrap(), "open");
    drop((disk, at_start));
    thread.join().unwrap().unwrap();
}

#[test]
fn a_good_disk_hardly_holds_up_a_start() {
    let folder = TempDir::new().unwrap();
    // The first time there is nothing on it, and after that there is.
    for n in 1..=3 {
        let mut threads = Threads::default();
        let start = Instant::now();
        let disk = threads.start_disk(folder.path().into(), Machine::default());
        let (disk, mut at_start) = disk.unwrap();
        let runtime = new_runtime().unwrap();
        let found = runtime.block_on(async {
            let ports = || Ok(free_ports(8));
            let ports = open_meanwhile(&mut at_start, folder.path(), ports).await;
            assert!(ports.is_ok());
            at_start.read(Clock::start(), true).await
        });
        let time = start.elapsed();
        assert!(found.is_some());
        println!("start {n} on a good disk: {time:?}");
        assert!(time < LONGEST_READ / 2, "{time:?}");
        runtime.block_on(threads.give_up(disk));
    }
}

/// Then a person knows what to stop. It does not wait for a network either, or it could take the
/// ports of the first one when that comes.
#[test]
fn a_second_engine_ends_at_once_and_names_the_folder() {
    let folder = PathBuf::from("/folder");
    let starts = |is_second: bool, ports: &dyn Fn() -> Result<(), StartError>| {
        let (_disk, opening, mut at_start) = disk::begin(10 * LONG);
        let open = move || match is_second {
            true => Err(InUse),
            false => Ok(MadeUp::default()),
        };
        let thread = thread::spawn(move || opening.run(open, || RELEASE.into()));
        let opened = async {
            let open = open_meanwhile(&mut at_start, &folder, ports);
            time::timeout(LONG, open).await
        };
        let opened = new_runtime().unwrap().block_on(opened).unwrap();
        drop(at_start);
        assert_eq!(thread.join().unwrap().is_err(), is_second);
        opened
    };
    let fails = |kind: io::ErrorKind| {
        let (at, error) = ((HERE, 5060).into(), kind.into());
        Err(StartError::Port { at, error })
    };
    let is_taken = || fails(io::ErrorKind::AddrInUse);
    let ways: [&dyn Fn() -> Result<(), StartError>; 4] = [
        &|| Ok(()),
        &is_taken,
        // It does not try this one again.
        &|| fails(io::ErrorKind::PermissionDenied),
        &|| Err(StartError::NoAddress),
    ];
    for ports in ways {
        let why = starts(true, ports).unwrap_err();
        assert!(
            matches!(&why, StartError::InUse(named) if *named == folder),
            "{why}"
        );
    }
    starts(false, &|| Ok(())).unwrap();
    // Another program, or an engine with another folder.
    let why = starts(false, &is_taken).unwrap_err();
    assert!(matches!(why, StartError::Port { .. }), "{why}");
}

/// Opening the socket would take the server away from the first one.
#[test]
fn a_second_engine_leaves_the_server_to_the_first_one() {
    let folder = TempDir::new().unwrap();
    let settings = Settings {
        socket: folder.path().join("engine.sock"),
        ..whole::settings()
    };
    let _first = std::os::unix::net::UnixListener::bind(&settings.socket).unwrap();
    let (_disk, opening, at_start) = disk::begin(LONG);
    let open = || {
        // By now its ports are open.
        thread::sleep(Duration::from_millis(300));
        Err::<MadeUp, _>(InUse)
    };
    let thread = thread::spawn(move || opening.run(open, || RELEASE.into()));
    let prepared = Prepared::new(&settings, at_start, Clock::start);
    let why = new_runtime().unwrap().block_on(prepared).err();
    assert!(matches!(why, Some(StartError::InUse(_))), "{why:?}");
    assert!(thread.join().unwrap().is_err());
    std::os::unix::net::UnixStream::connect(&settings.socket).unwrap();
}

#[test]
fn it_starts_as_soon_as_the_machine_has_its_address() {
    let runtime = new_runtime().unwrap();
    let fails = |kind: io::ErrorKind| {
        let (at, error) = ((HERE, 5060).into(), kind.into());
        Err(StartError::Port { at, error })
    };
    let mut from_last = vec![
        Ok("open"),
        fails(io::ErrorKind::AddrNotAvailable),
        Err(StartError::NoAddress),
    ];
    let opened = runtime.block_on(once_it_can(|| from_last.pop().unwrap()));
    assert_eq!(opened.unwrap(), "open");
    // For anything else, a person has to do something.
    let mut from_last = vec![Ok("open"), fails(io::ErrorKind::PermissionDenied)];
    let opened = runtime.block_on(once_it_can(|| from_last.pop().unwrap()));
    assert!(matches!(opened, Err(StartError::Port { .. })));
}

/// When two engines start in the same moment, the one without the folder can have a port first, and
/// ends. If the other one did not wait for that, there would be none.
#[test]
fn it_waits_a_few_seconds_for_a_port_that_somebody_else_has() {
    let is_taken = |_| {
        let (at, error) = ((HERE, 5060).into(), io::ErrorKind::AddrInUse.into());
        Err(StartError::Port { at, error })
    };
    // Gives how many attempts it did not need as well.
    let open_after = async |times: usize| {
        let mut from_last = vec![Ok("open")];
        from_last.extend((0..times).map(is_taken));
        let opened = once_it_can(|| from_last.pop().unwrap()).await;
        (opened, from_last.len())
    };
    let start = Instant::now();
    let both = async { tokio::join!(open_after(3), open_after(5)) };
    let (soon, too_late) = new_runtime().unwrap().block_on(both);
    let time = start.elapsed();
    assert!(matches!(soon, (Ok("open"), 0)), "{soon:?}");
    assert!(
        matches!(too_late, (Err(StartError::Port { .. }), 2)),
        "{too_late:?}"
    );
    assert!((Duration::from_secs(2)..LONG).contains(&time), "{time:?}");
}

/// Otherwise the next one that starts would put the places of the phones aside, and then the site.
#[test]
fn a_start_that_ends_at_a_port_does_not_count() {
    let files = MadeUp::default();
    let site = Arc::new(whole::site(1, &["101"]));
    let mut kept = Kept::open_somewhere(files.clone());
    kept.uses(Duration::ZERO, test_support::sent(Arc::clone(&site)));
    let home = Home {
        device: site.extensions[0].devices[0].id.clone(),
        address: Where::Direct(HERE.into()),
        missing: Duration::ZERO,
    };
    let places = Places {
        homes: vec![home.clone()],
        ..Places::default()
    };
    kept.set_phones(Clock::start().now(), places);
    kept.end(Duration::ZERO);

    let (has_it, at) = phone();
    let settings = Settings {
        phone_port: at.port(),
        ..whole::settings()
    };
    let runtime = new_runtime().unwrap();
    let start = |patience| {
        let (disk, opening, at_start) = disk::begin(LONG);
        let on_it = files.clone();
        let thread = thread::spawn(move || opening.run(|| Ok(on_it), || RELEASE.into()));
        let prepared = Prepared::new(&settings, at_start, Clock::start);
        let prepared = runtime.block_on(async { time::timeout(patience, prepared).await });
        // Nobody asks it to end, as after a fault.
        drop(disk);
        thread.join().unwrap().unwrap();
        prepared
    };
    // While it tries again, somebody ends it. The last one gives up by itself.
    for _ in 0..3 {
        assert!(start(TRY_AGAIN / 4).is_err());
    }
    let why = start(LONG).unwrap().err();
    assert!(matches!(why, Some(StartError::Port { .. })), "{why:?}");
    drop(has_it);
    let found = start(LONG).unwrap().unwrap().found;
    assert_eq!(found.site, Some(site));
    assert_eq!(found.before.places.homes, [home]);
}
