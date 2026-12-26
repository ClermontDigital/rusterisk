//! The engine as it is, with a server that changes what it works with. Outside of this program
//! that needs the user ID of the server.

#[path = "../../tests/support/phone.rs"]
#[allow(dead_code)]
mod phone;

use std::{
    net::{Ipv4Addr, UdpSocket as Socket},
    panic::{AssertUnwindSafe, catch_unwind},
};

use ::link::{Allow, EngineStatus, Entry, Event, Order, Store};
use tempfile::TempDir;
use types::{DatabaseId, DeviceId, DeviceKind, KeyHash, Secret, SipDigest};

use self::phone::{Dialog, Phone, id_of, password_of};
use super::*;
use crate::{
    files::{Files, made_up::MadeUp},
    journal::Each,
    kept::Kept,
    settings::Place,
    share::LITTLE_ROOM,
    test_support::{Server, sent},
};

struct Office {
    folder: TempDir,
    phones: SocketAddr,
    ask: mpsc::Sender<()>,
    engine: thread::JoinHandle<Result<(), EngineError>>,
}

/// Every phone has the password that `Phone` knows.
pub fn site(revision: u64, numbers: &[&str]) -> Site {
    let extensions = numbers.iter().map(|number| {
        let id = DeviceId::parse(&id_of(number)).unwrap();
        let digest = SipDigest::new(&id, &Secret::parse(&password_of(number)).unwrap());
        serde_json::json!({
            "id": format!("{number:0>32}"), "number": number, "name": number,
            "takes_messages": false, "shows": null, "minutes_a_day": null, "seconds": 30,
            "then": null, "away": false, "devices": [{
                "id": id, "kind": "Desk", "digest": digest.expose(), "connection_key": null,
                "can_wake": false, "office": null
            }]
        })
    });
    let site = serde_json::json!({
        "format": 1, "database": "5f0c6d1e2b3a49788796a5b4c3d2e1f0", "revision": revision,
        "zone": "Australia/Brisbane", "trunks": [], "numbers": [], "emergency": [], "allowed": [],
        "groups": [], "schedules": [], "origins": [],
        "offices": [{ "id": 1, "name": "Office", "networks": [], "area_code": "07" }],
        "extensions": extensions.collect::<Vec<_>>()
    });
    serde_json::from_value(site).unwrap()
}

/// Without a site, and with ports that are free.
pub fn settings() -> Settings {
    let (ports, all) = free_ports(10);
    drop(ports);
    let (first, app_sound_port) = all.into_inner();
    let phone_port = app_sound_port - 1;
    Settings {
        site_file: None,
        address: Some(HERE),
        listen: None,
        external: None,
        place: Place::Office,
        local: vec!["127.0.0.0/8".parse().unwrap()],
        machine: None,
        line_ports: None,
        emergency_without_sign_in: true,
        log: "off".parse().unwrap(),
        phone_port,
        sound_ports: first..=phone_port - 1,
        app_sound_port,
        socket: "/nowhere/engine.sock".into(),
        apps_socket: "/nowhere/ws.sock".into(),
        data: "/nowhere".into(),
        voicemail: "/nowhere".into(),
        voicemail_bytes: u64::MAX,
        calls: calls::Settings::default(),
        no_numbers: Vec::new(),
        wants_notes: false,
        for_tests: Vec::new(),
    }
}

impl Office {
    /// With a site from a file, or without any.
    fn open(site: Option<Site>) -> Self {
        Self::open_with(settings(), site, |exchange| exchange)
    }

    fn open_with<R: Rules>(
        settings: Settings,
        site: Option<Site>,
        change: impl FnOnce(Exchange) -> R + Send + 'static,
    ) -> Self {
        let folder = TempDir::new().unwrap();
        std::fs::create_dir(folder.path().join("data")).unwrap();
        Self::open_in(folder, settings, site, change)
    }

    /// With what an earlier engine has kept in this folder.
    fn open_in<R: Rules>(
        folder: TempDir,
        settings: Settings,
        site: Option<Site>,
        change: impl FnOnce(Exchange) -> R + Send + 'static,
    ) -> Self {
        Self::open_after(Duration::ZERO, folder, settings, site, change)
    }

    /// As if it had run for so long already.
    fn open_after<R: Rules>(
        time: Duration,
        folder: TempDir,
        settings: Settings,
        site: Option<Site>,
        change: impl FnOnce(Exchange) -> R + Send + 'static,
    ) -> Self {
        let mut threads = Threads::default();
        let machine = Machine {
            here: None,
            confirmed: settings.machine.clone(),
        };
        let disk = threads.start_disk(folder.path().join("data"), machine);
        Self::open_on(threads, disk.unwrap(), time, folder, settings, site, change)
    }

    /// The disk answers only once the other end is gone.
    fn open_slowly<R: Rules>(
        patience: Duration,
        folder: TempDir,
        settings: Settings,
        site: Option<Site>,
        change: impl FnOnce(Exchange) -> R + Send + 'static,
    ) -> (Self, impl Sized) {
        let (disk, opening, at_start) = disk::begin(patience);
        let (answers, waits) = std::sync::mpsc::channel::<()>();
        let data = folder.path().join("data");
        let open = move || {
            let _ = waits.recv();
            Folder::open(&data)
        };
        let run = move || {
            let opened = opening.run(open, || RELEASE.into());
            opened.map_err(|InUse| io::Error::other("in use"))
        };
        let mut threads = Threads::default();
        threads.start_unwatched("disk", run).unwrap();
        let (disk, time) = ((disk, at_start), Duration::ZERO);
        let office = Self::open_on(threads, disk, time, folder, settings, site, change);
        (office, answers)
    }

    fn open_on<R: Rules>(
        threads: Threads,
        (disk, at_start): (Disk, AtStart),
        time: Duration,
        folder: TempDir,
        settings: Settings,
        site: Option<Site>,
        change: impl FnOnce(Exchange) -> R + Send + 'static,
    ) -> Self {
        let site_file = site.map(|site| {
            has_no_line(&site);
            let file = folder.path().join("site.json");
            std::fs::write(&file, serde_json::to_vec(&site).unwrap()).unwrap();
            file
        });
        // One for the server, if the test does not name another.
        let socket = match settings.socket.starts_with("/nowhere") {
            true => folder.path().join("engine.sock"),
            false => settings.socket.clone(),
        };
        let settings = Settings {
            site_file,
            socket,
            apps_socket: folder.path().join("ws.sock"),
            data: folder.path().join("data"),
            ..settings
        };
        let phones = (HERE, settings.phone_port).into();
        let (ask, mut asked) = mpsc::channel(2);
        let engine = thread::spawn(move || {
            let runtime = new_runtime()?;
            let clock = || Clock::started(time);
            let prepared = prepare(&settings, at_start, &mut asked, clock);
            let Some(prepared) = runtime.block_on(prepared)? else {
                runtime.block_on(threads.give_up(disk));
                return Ok(());
            };
            let users = (own_user(), own_user());
            let engine = Engine::open(&settings, prepared, disk, &runtime, users)?;
            assert_eq!(engine.link.local, settings.local);
            let engine = Engine {
                rules: change(engine.rules),
                clock: engine.clock,
                signalling: engine.signalling,
                bridge: engine.bridge,
                sockets: engine.sockets,
                ports: engine.ports,
                link: engine.link,
                apps: engine.apps,
                before: engine.before,
                early: engine.early,
                disk: engine.disk,
                journal: engine.journal,
                used: engine.used,
                lookout: engine.lookout,
                own: engine.own,
                voicemail: engine.voicemail,
            };
            let work = engine.start(threads, runtime, GOODBYE)?;
            new_runtime()?.block_on(work.watch(asked, PATIENCE))
        });
        Self {
            folder,
            phones,
            ask,
            engine,
        }
    }

    fn server(&self) -> (Server, Option<Event>) {
        let mut server = Server::connect(&self.folder.path().join("engine.sock"));
        let hello = server.hear();
        server.greet();
        (server, hello)
    }

    fn close(self) -> TempDir {
        self.ask.try_send(()).unwrap();
        self.engine.join().unwrap().unwrap();
        self.folder
    }
}

/// The engine here is a real one, in the network of whoever runs the tests, and phones call 000. So
/// no site may lead anywhere.
fn has_no_line(site: &Site) {
    assert!(site.trunks.is_empty(), "this site has a line");
}

/// An engine that begins on this disk finds this site.
fn keep<F: Files>(kept: &mut Kept<F>, site: Site) {
    has_no_line(&site);
    kept.uses(Duration::ZERO, sent(Arc::new(site)));
}

fn apply(server: &mut Server, site: Site, allow: Allow) -> Option<Event> {
    has_no_line(&site);
    let site = Box::new(site);
    server.say(&Order::Apply { site, allow });
    server.hear()
}

fn applied(revision: u64) -> Option<Event> {
    let saved = true;
    Some(Event::Applied { revision, saved })
}

fn ask(server: &mut Server) -> EngineStatus {
    server.say(&Order::Status);
    let Some(Event::Status(status)) = server.hear() else {
        panic!("not a status");
    };
    *status
}

/// Among other things.
fn warns(server: &mut Server, start: &str) {
    let warnings = ask(server).warnings;
    let is_there = warnings.iter().any(|it| it.starts_with(start));
    assert!(is_there, "{warnings:?}");
}

/// A call that both have answered, as the caller knows it.
fn connect(caller: &mut Phone, other: &mut Phone) -> Dialog {
    let mut call = caller.call(&other.number);
    let invited = other.expect("INVITE ");
    let (_, to) = other.called(&invited);
    other.answer(&invited, "200 OK", &to, &other.sdp());
    let answer = caller.expect("SIP/2.0 200");
    caller.confirm(&mut call, &answer);
    other.expect("ACK ");
    call
}

/// The phones that have signed in, and of how many things the status warns. Not of this machine.
fn status(server: &mut Server) -> (Vec<String>, usize) {
    let status = ask(server);
    let phones = status.phones.iter().map(|phone| phone.device.to_string());
    let mut phones: Vec<_> = phones.collect();
    phones.sort();
    let warnings = status.warnings.iter().filter(|it| ***it != *LITTLE_ROOM);
    (phones, warnings.count())
}

#[test]
fn no_engine_here_gets_a_line() {
    let why = |run: &mut dyn FnMut()| {
        let panic = catch_unwind(AssertUnwindSafe(run)).unwrap_err();
        *panic.downcast::<&str>().unwrap()
    };
    let mut open = || drop(Office::open(Some(test_support::site())));
    assert_eq!(why(&mut open), "this site has a line");
    let mut kept = Kept::open_somewhere(MadeUp::default());
    let mut put_there = || keep(&mut kept, test_support::site());
    assert_eq!(why(&mut put_there), "this site has a line");
    let office = Office::open(None);
    let (mut server, _) = office.server();
    let mut send = || {
        apply(&mut server, test_support::site(), Allow::default());
    };
    assert_eq!(why(&mut send), "this site has a line");
    drop(server);
    office.close();
}

#[test]
fn an_office_without_a_file_works_as_soon_as_the_server_has_sent_a_site() {
    let office = Office::open(None);
    let (mut server, _) = office.server();
    // There is no site, so nobody can sign in.
    assert_eq!(status(&mut server), (vec![], 2));
    let [mut first, mut second] = ["101", "102"].map(|number| Phone::new(number, office.phones));
    // After a refusal some phones wait for long. Without a reply they soon ask again.
    first.register();
    for _ in 0..2 {
        status(&mut server);
    }
    first.hears_nothing();

    // Everyone begins with a site without phones.
    for (revision, numbers) in [(1, &[][..]), (2, &["101", "102"])] {
        let new = site(revision, numbers);
        let answer = apply(&mut server, new, Allow::default());
        assert_eq!(answer, applied(revision));
    }
    first.sign_in();
    second.sign_in();
    let both = ["101", "102"].map(id_of).to_vec();
    assert_eq!(status(&mut server), (both, 0));
    // It takes far less, also on a busy machine, unless one thread waits for another until it looks
    // by itself.
    let start = Instant::now();
    for _ in 0..20 {
        status(&mut server);
    }
    let time = start.elapsed();
    assert!(time < Duration::from_secs(3), "{time:?}");
    // Without the server, calls go on.
    drop(server);
    first.call("102");
    second.expect("INVITE ");
    office.close();
}

/// The server may be down for days, and a phone may sign in again only after an hour.
#[test]
fn after_a_restart_the_phones_work_without_the_server() {
    let numbers = ["101", "102"];
    let settings = settings();
    let office = Office::open_with(settings.clone(), None, |exchange| exchange);
    let (mut server, _) = office.server();
    let new = site(3, &numbers);
    assert_eq!(apply(&mut server, new, Allow::default()), applied(3));
    assert!(ask(&mut server).saved);
    let [mut first, second] = numbers.map(|number| {
        let mut phone = Phone::new(number, office.phones);
        phone.sign_in();
        phone
    });
    let folder = office.close();

    let office = Office::open_in(folder, settings, None, |exchange| exchange);
    let (mut server, hello) = office.server();
    let is_the_same = matches!(hello, Some(Event::Hello { revision: 3, .. }));
    assert!(is_the_same, "{hello:?}");
    assert!(ask(&mut server).saved);
    drop(server);
    first.call("102");
    second.expect("INVITE ");
    office.close();
}

/// The server is away during a call, and the engine starts again before it is back.
#[test]
fn the_server_gets_every_entry_once_also_after_a_restart() {
    let numbers = ["101", "102"];
    let settings = settings();
    let office = Office::open_with(settings.clone(), None, |exchange| exchange);
    let (mut server, _) = office.server();
    let new = site(3, &numbers);
    assert_eq!(apply(&mut server, new, Allow::default()), applied(3));
    drop(server);
    let [mut first, mut second] = numbers.map(|number| {
        let mut phone = Phone::new(number, office.phones);
        phone.sign_in();
        phone
    });
    let mut call = connect(&mut first, &mut second);
    first.hang_up(&mut call);
    second.is_hung_up();
    let folder = office.close();

    // It has never confirmed anything.
    let office = Office::open_in(folder, settings.clone(), None, |exchange| exchange);
    let mut server = Server::connect(&office.folder.path().join("engine.sock"));
    let Some(Event::Hello { journal, .. }) = server.hear() else {
        panic!("no greeting");
    };
    server.greet_with(Some(journal), &Each::default());
    let entries = server.entries();
    let of = |store| {
        let ours = entries.iter().filter(move |(its, ..)| *its == store);
        ours.map(|(_, seq, entry)| (*seq, entry))
            .collect::<Vec<_>>()
    };
    let (calls, lines) = (of(Store::Calls), of(Store::Lines));
    assert!(
        matches!(
            calls.iter().map(|(_, entry)| *entry).collect::<Vec<_>>()[..],
            [
                Entry::Started,
                Entry::Began { .. },
                Entry::Rings { .. },
                Entry::Answered { .. },
                Entry::Ended { .. },
                Entry::Started,
            ]
        ),
        "{calls:?}"
    );
    assert_eq!(lines.len(), 2);
    assert!(calls.is_sorted_by_key(|(seq, _)| *seq));
    let seen = Each {
        calls: calls.last().unwrap().0,
        emergency: 0,
        lines: lines.last().unwrap().0,
    };
    let folder = office.close();

    // Now it says that it has them, and nothing comes again but the news of this start.
    let office = Office::open_in(folder, settings, None, |exchange| exchange);
    let mut server = Server::connect(&office.folder.path().join("engine.sock"));
    let hello = server.hear();
    let is_the_same = matches!(hello, Some(Event::Hello { journal: its, .. }) if its == journal);
    assert!(is_the_same, "{hello:?}");
    server.greet_with(Some(journal), &seen);
    for (store, seq, entry) in server.entries() {
        assert_eq!(entry, Entry::Started);
        assert!(seq > *seen.get(store));
    }
    office.close();
}

/// Nobody can call for help until the engine has started.
#[test]
fn a_disk_that_hangs_does_not_keep_the_engine_from_starting() {
    let start = |files: &MadeUp, patience| {
        let mut kept = Kept::open_somewhere(files.clone());
        keep(&mut kept, site(3, &["101"]));
        kept.end(Duration::ZERO);
        let (disk, opening, at_start) = disk::begin(patience);
        let (mut threads, files) = (Threads::default(), files.clone());
        let hangs = Box::leak(Box::new(files.clone())).hang();
        let run = move || {
            opening
                .run(|| Ok(files), || RELEASE.into())
                .map_err(|InUse| io::Error::other("in use"))
        };
        threads.start_unwatched("disk", run).unwrap();
        let (folder, disk) = (TempDir::new().unwrap(), (disk, at_start));
        let time = Duration::ZERO;
        let office = Office::open_on(threads, disk, time, folder, settings(), None, |it| it);
        (office, hangs)
    };
    let (office, hangs) = start(&MadeUp::default(), Duration::from_millis(50));
    let (mut server, hello) = office.server();
    assert!(
        matches!(hello, Some(Event::Hello { revision: 0, .. })),
        "{hello:?}"
    );
    // There is no site, and the status says why, and that nobody can sign in. The journal is only
    // in memory now.
    let begin = Instant::now();
    while status(&mut server).1 != 4 {
        assert!(begin.elapsed() < LONG, "{:?}", ask(&mut server).warnings);
        thread::sleep(Duration::from_millis(10));
    }
    // A server that has lost its phones as well does not know that this is not its engine.
    let refuses = |server: &mut Server, start: &str| {
        let allow = Allow {
            remove_all_phones: true,
            ..Allow::default()
        };
        let empty = Site {
            database: DatabaseId::generate(&mut Repeatable::new(6)),
            ..site(9, &[])
        };
        let Some(Event::Rejected { why, .. }) = apply(server, empty, allow) else {
            panic!("it takes a site without phones");
        };
        assert!(why[0].rule.starts_with(start), "{why:?}");
    };
    refuses(&mut server, "The engine does not know yet");
    drop((server, hangs));
    let begin = Instant::now();
    let mut server = loop {
        let (server, hello) = office.server();
        if matches!(hello, Some(Event::Hello { revision: 3, .. })) {
            break server;
        }
        assert!(begin.elapsed() < LONG, "it stays without phones");
        thread::sleep(Duration::from_millis(100));
    };
    refuses(&mut server, "This is the site of another database");
    // It stays there, also once the disk is well.
    warns(&mut server, "The engine could not read its journal");
    Phone::new("101", office.phones).sign_in();
    office.close();

    // It hears that it has to stop, also while it waits.
    let (office, _hangs) = start(&MadeUp::default(), 10 * LONG);
    let begin = Instant::now();
    office.close();
    assert!(begin.elapsed() < LONG, "{:?}", begin.elapsed());
}

/// What comes to the exchange about calls for help.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    Call,
    /// So many entries from before the start.
    Earlier(usize),
}

struct Hears {
    exchange: Exchange,
    heard: std::sync::mpsc::Sender<Heard>,
}

impl Rules for Hears {
    fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>) {
        let heard = match &input {
            Input::Signal(SignalEvent::Called { .. }) => Some(Heard::Call),
            Input::Attempts(earlier) => Some(Heard::Earlier(earlier.len())),
            _ => None,
        };
        if let Some(heard) = heard {
            self.heard.send(heard).unwrap();
        }
        self.exchange.handle(now, input, out);
    }

    fn next_due(&self) -> Option<Duration> {
        self.exchange.next_due()
    }

    fn legs(&self, lane: Lane) -> usize {
        self.exchange.legs(lane)
    }
}

/// There is no line, so each call for help has its answer at once.
fn call_for_help(phone: &mut Phone) {
    let call = phone.call("000");
    let refused = phone.expect("SIP/2.0 503");
    phone.accept_refusal(&call, &refused);
}

/// With an engine that has written down one call for help, and that has ended.
fn after_a_call_for_help(settings: &Settings) -> (TempDir, Phone) {
    let office = Office::open_with(settings.clone(), Some(site(1, &["101"])), |it| it);
    // Its phones can call when the server can connect.
    office.server();
    let mut phone = Phone::new("101", office.phones);
    call_for_help(&mut phone);
    (office.close(), phone)
}

/// Somebody who dials 000, and has only sent the first message.
struct Caller000 {
    socket: Socket,
    message: String,
}

impl Caller000 {
    fn new(engine: SocketAddr) -> Self {
        let socket = Socket::bind((HERE, 0)).unwrap();
        // So it hears when this machine says that nobody has the port.
        socket.connect(engine).unwrap();
        let own = socket.local_addr().unwrap();
        let message = format!(
            "INVITE sip:000@{engine} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {own};branch=z9hG4bKfirst;rport\r\n\
             Max-Forwards: 70\r\n\
             From: <sip:visitor@{engine}>;tag=visitor\r\n\
             To: <sip:000@{engine}>\r\n\
             Call-ID: first\r\n\
             CSeq: 1 INVITE\r\n\
             Contact: <sip:visitor@{own}>\r\n\
             Content-Length: 0\r\n\r\n"
        );
        Self { socket, message }
    }

    /// Sends it, and gives what comes in this time.
    fn dial(&self, wait: Duration) -> io::Result<String> {
        self.socket.send(self.message.as_bytes())?;
        self.hear(wait)
    }

    fn hear(&self, wait: Duration) -> io::Result<String> {
        self.socket.set_read_timeout(Some(wait)).unwrap();
        let mut bytes = [0; 2000];
        let length = self.socket.recv(&mut bytes)?;
        Ok(String::from_utf8(bytes[..length].into()).unwrap())
    }
}

/// If the port was shut, this machine would say so, and a phone gives up at once.
#[test]
fn whoever_calls_for_help_while_the_disk_does_not_answer_waits_in_the_port() {
    let settings = settings();
    let (folder, mut phone) = after_a_call_for_help(&settings);
    let (heard, hears) = std::sync::mpsc::channel();
    let with_ears = move |exchange| Hears { exchange, heard };
    let site = Some(site(1, &["101"]));
    let patience = 10 * LONG;
    let (office, answers) = Office::open_slowly(patience, folder, settings, site, with_ears);
    // As after a power cut, all phones want to sign in first. Together that is more than the port
    // has room for.
    let others = Caller000 {
        message: format!("REGISTER sip:{HERE} SIP/2.0\r\nX: {:01000}\r\n\r\n", 0),
        ..Caller000::new(office.phones)
    };
    let start = Instant::now();
    loop {
        let error = others.dial(Duration::from_millis(100)).unwrap_err();
        if error.kind() != io::ErrorKind::ConnectionRefused {
            break;
        }
        if start.elapsed() > LONG {
            // An engine that has not got its ports ends once the disk has answered.
            drop(answers);
            thread::sleep(LONG / 10);
            let ended = office.engine.is_finished().then(|| office.engine.join());
            panic!("the port stays shut: {ended:?}");
        }
        thread::sleep(Duration::from_millis(10));
    }
    for _ in 0..30 {
        for _ in 0..10 {
            others.socket.send(others.message.as_bytes()).unwrap();
        }
        thread::sleep(Duration::from_millis(10));
    }
    let caller = Caller000::new(office.phones);
    let error = caller.dial(Duration::from_millis(100)).unwrap_err();
    assert_ne!(error.kind(), io::ErrorKind::ConnectionRefused);
    // Only its ports are open. Its threads have not begun, and the health check goes by those. The
    // file of the socket is still there from the engine before, but nobody listens on it.
    let socket = office.folder.path().join("engine.sock");
    let error = std::os::unix::net::UnixStream::connect(socket).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);

    drop(answers);
    let answer = caller.hear(LONG).unwrap();
    assert!(answer.starts_with("SIP/2.0 401 "), "{answer}");
    call_for_help(&mut phone);
    office.close();
    let heard: Vec<_> = hears.iter().collect();
    assert_eq!(heard, [Heard::Earlier(1), Heard::Call]);
}

#[test]
fn a_call_for_help_does_not_wait_for_those_from_before_the_start() {
    let settings = settings();
    let (folder, mut phone) = after_a_call_for_help(&settings);
    let (heard, hears) = std::sync::mpsc::channel();
    let with_ears = move |exchange| Hears { exchange, heard };
    let site = Some(site(1, &["101"]));
    let patience = Duration::from_millis(50);
    let (office, answers) = Office::open_slowly(patience, folder, settings, site, with_ears);
    office.server();
    call_for_help(&mut phone);
    assert_eq!(hears.recv_timeout(LONG), Ok(Heard::Call));
    assert!(hears.try_recv().is_err());
    // They come once the disk has said what is on it.
    drop(answers);
    assert_eq!(hears.recv_timeout(2 * LONG), Ok(Heard::Earlier(1)));
    office.close();
}

/// The first one may have the calls of these phones, and knows who they are. It has the server as
/// well, also for the next time that it connects.
#[test]
fn a_second_engine_with_the_same_folder_answers_nobody() {
    let first = Office::open(Some(site(1, &["101"])));
    first.server();
    let data = first.folder.path().join("data");
    let settings = Settings {
        socket: first.folder.path().join("engine.sock"),
        ..settings()
    };
    for _ in 0..5 {
        let mut threads = Threads::default();
        let disk = threads.start_disk(data.clone(), Machine::default());
        let (folder, site) = (TempDir::new().unwrap(), Some(site(1, &["101"])));
        let time = Duration::ZERO;
        let settings = settings.clone();
        let second = Office::open_on(threads, disk.unwrap(), time, folder, settings, site, |it| {
            it
        });
        let caller = Caller000::new(second.phones);
        while !second.engine.is_finished() {
            let answer = caller.dial(Duration::from_millis(1));
            assert!(answer.is_err(), "{answer:?}");
        }
        assert!(caller.dial(Duration::from_millis(50)).is_err());
        let error = second.engine.join().unwrap().unwrap_err();
        let is_in_use = matches!(error, EngineError::Start(StartError::InUse(_)));
        assert!(is_in_use, "{error}");
        let (_server, hello) = first.server();
        assert!(matches!(hello, Some(Event::Hello { .. })), "{hello:?}");
    }
    first.close();
}

#[test]
fn it_says_when_the_server_cannot_get_everything_that_is_on_the_disk() {
    let office = Office::open(None);
    // Once the server can connect, the journal has begun.
    drop(office.server());
    let folder = office.close();
    let names = folder.path().join("data").join("journal-id");
    assert!(names.exists());
    std::fs::write(names, "?").unwrap();
    let office = Office::open_in(folder, settings(), None, |exchange| exchange);
    warns(&mut office.server().0, "On the disk of the engine");
    office.close();
}

#[test]
fn it_says_when_a_setting_for_tests_was_left_behind() {
    let settings = Settings {
        for_tests: vec!["RUSTERISK_TEST_RING_SECONDS"],
        ..settings()
    };
    let office = Office::open_with(settings, None, |exchange| exchange);
    let mut server = office.server().0;
    warns(&mut server, "Settings are used that are only for tests");
    drop(server);
    office.close();
}

/// How much there is depends on the machine that runs this.
#[test]
fn it_says_when_the_system_gives_little_room_for_what_waits_to_leave() {
    let expected = share::make_room(&Socket::bind((HERE, 0)).unwrap());
    let office = Office::open(None);
    let warnings = ask(&mut office.server().0).warnings;
    let told = warnings.iter().any(|it| **it == *LITTLE_ROOM);
    assert_eq!(told, expected.is_some(), "{warnings:?}");
    office.close();
}

#[test]
fn signalling_and_sound_know_the_address_outside() {
    for external in [None, Some(Ipv4Addr::new(203, 0, 113, 7))] {
        let settings = Settings {
            external,
            ..settings()
        };
        let office = (HERE, settings.phone_port).into();
        let signalling = for_signalling(&settings, office);
        let sound = for_sound(&settings, HERE.into());
        let external = external.map(IpAddr::from);
        assert_eq!([signalling.public, sound.public], [external; 2]);
        assert_eq!((signalling.office, sound.office), (office, HERE.into()));
    }
}

#[test]
fn only_an_engine_that_is_built_for_tests_plays_notes_in_place_of_a_sentence() {
    assert_eq!(has_sentence(&settings()), ::sound::HAS_SENTENCE);
    let settings = Settings {
        wants_notes: true,
        ..settings()
    };
    let expected = ::sound::HAS_SENTENCE || types::HAS_FAULTS;
    assert_eq!(has_sentence(&settings), expected);
}

#[test]
fn it_says_what_should_not_be_in_the_list_of_local_networks() {
    let (own, public) = ("127.0.0.0/8", "203.0.113.0/24");
    for (place, local, expected) in [
        (Place::Office, &[own][..], None),
        (Place::Office, &[own, public], Some("a public network.")),
        (Place::Cloud, &[own], Some("the address of this machine.")),
        (
            Place::Cloud,
            &[own, public],
            Some("the address of this machine and a public network."),
        ),
    ] {
        let settings = Settings {
            place,
            local: local.iter().map(|net| net.parse().unwrap()).collect(),
            ..settings()
        };
        let office = Office::open_with(settings, None, |exchange| exchange);
        let warnings = ask(&mut office.server().0).warnings;
        let told = warnings.iter();
        let mut told = told.filter_map(|it| it.strip_prefix("RUSTERISK_LOCAL_NETS has "));
        let has = told.next();
        assert_eq!(has.is_some(), expected.is_some(), "{warnings:?}");
        assert!(has.is_none_or(|it| it.starts_with(expected.unwrap())));
        assert_eq!(told.next(), None);
        office.close();
    }
}

#[test]
fn it_says_while_a_setting_about_calls_for_help_does_not_hold() {
    for (emergency_without_sign_in, expected) in [(false, true), (true, false)] {
        let settings = Settings {
            emergency_without_sign_in,
            ..settings()
        };
        let office = Office::open_with(settings, None, |exchange| exchange);
        let mut server = office.server().0;
        let is_told = |server: &mut Server| {
            let warnings = ask(server).warnings;
            let start = "RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN is `no`, but";
            warnings.iter().any(|it| it.starts_with(start))
        };
        assert_eq!(is_told(&mut server), expected);
        let answer = apply(&mut server, site(1, &["101"]), Allow::default());
        assert_eq!(answer, applied(1));
        assert!(!is_told(&mut server));
        drop(server);
        office.close();
    }
}

#[test]
fn it_says_without_an_ipv4_network_that_no_desk_phone_can_connect() {
    for (place, local) in [
        (Place::Cloud, vec![]),
        (Place::Office, vec!["fd00::/8".parse().unwrap()]),
    ] {
        let settings = Settings {
            place,
            local,
            ..settings()
        };
        let office = Office::open_with(settings, None, |exchange| exchange);
        let mut server = office.server().0;
        let is_told = |server: &mut Server| {
            let warnings = ask(server).warnings;
            let start = "No desk phone can connect, and none can call 000:";
            warnings.iter().any(|it| it.starts_with(start))
        };
        assert!(!is_told(&mut server));
        let answer = apply(&mut server, site(1, &["101"]), Allow::default());
        assert_eq!(answer, applied(1));
        assert!(is_told(&mut server));
        let allow = Allow {
            remove_all_phones: true,
            ..Allow::default()
        };
        assert_eq!(apply(&mut server, site(2, &[]), allow), applied(2));
        assert!(!is_told(&mut server));
        drop(server);
        office.close();
    }
}

/// It was kept by a release with other rules. Every part has to live with that.
#[test]
fn a_kept_site_that_breaks_many_rules_still_has_phones() {
    let mut broken = site(3, &["101", "102", "102"]);
    broken.zone = "Nowhere".into();
    broken.offices.clear();
    broken.extensions[1].shows = Some(types::FullNumber::parse("+61733334444").unwrap());
    let mut nobody = site(3, &["103"]).extensions;
    nobody[0].devices[0].digest = None;
    broken.extensions.append(&mut nobody);
    assert!(::link::check(&broken).unwrap_err().len() > 3);
    let folder = TempDir::new().unwrap();
    let data = folder.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let files = Folder::open(&data).unwrap();
    let mut kept = Kept::open(files, world::boot(), RELEASE, Clock::start().now());
    keep(&mut kept, broken);
    kept.end(Duration::ZERO);
    drop(kept);

    let office = Office::open_in(folder, settings(), None, |exchange| exchange);
    let (mut server, _) = office.server();
    let [mut first, mut second] = ["101", "102"].map(|number| Phone::new(number, office.phones));
    first.sign_in();
    second.sign_in();
    connect(&mut first, &mut second);
    assert_eq!(status(&mut server).1, 1);
    office.close();
}

/// The server is down, and the engine has failed with the site again and again. Now it works, for
/// example because the memory of the machine was the reason.
#[test]
fn without_phones_it_tries_the_last_site_again_by_itself() {
    let folder = TempDir::new().unwrap();
    let data = folder.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let release = world::release();
    let begin = || {
        let files = Folder::open(&data).unwrap();
        let mut kept = Kept::open(files, world::boot(), &release, Clock::start().now());
        let site = kept.choose();
        (kept, site)
    };
    let (mut kept, _) = begin();
    keep(&mut kept, site(3, &["101"]));
    drop(kept);
    assert!((0..20).any(|_| begin().1.is_none()), "it always has a site");

    let settings = settings();
    let ten_minutes = Duration::from_secs(10 * 60);
    let office = Office::open_after(ten_minutes, folder, settings, None, |exchange| exchange);
    let start = Instant::now();
    loop {
        // Its apps are missing, so for the server this is not its site.
        let (mut server, hello) = office.server();
        let is_told = matches!(
            hello,
            Some(Event::Hello {
                revision: 0,
                set_aside: Some(3),
                ..
            })
        );
        assert!(is_told, "{hello:?}");
        let warnings = ask(&mut server).warnings;
        if !warnings.iter().any(|it| it.contains("there are no phones")) {
            break;
        }
        assert!(start.elapsed() < LONG, "it stays without phones");
        thread::sleep(Duration::from_millis(100));
    }
    Phone::new("101", office.phones).sign_in();
    office.close();
}

#[test]
fn a_site_of_the_server_takes_the_place_of_the_one_from_the_file() {
    let office = Office::open(Some(site(5, &["101", "102"])));
    // Whatever that site does, it says nothing about the one that the engine has kept.
    let record = office.folder.path().join("data/starts.json");
    let (mut server, hello) = office.server();
    assert!(!record.exists());
    let Some(Event::Hello { revision: 5, .. }) = hello else {
        panic!("{hello:?}");
    };
    let [mut first, mut second] = ["101", "102"].map(|number| Phone::new(number, office.phones));
    first.sign_in();
    second.sign_in();

    // By the same rules as every later one.
    let refused = apply(&mut server, site(6, &[]), Allow::default());
    assert!(
        matches!(refused, Some(Event::Rejected { .. })),
        "{refused:?}"
    );
    let mut other = site(6, &["101", "103"]);
    other.database = DatabaseId::generate(&mut types::Repeatable::new(1));
    let refused = apply(&mut server, other.clone(), Allow::default());
    assert!(
        matches!(refused, Some(Event::Rejected { .. })),
        "{refused:?}"
    );
    let both = ["101", "102"].map(id_of).to_vec();
    assert_eq!(status(&mut server).0, both);

    let allow = Allow {
        other_database: true,
        ..Allow::default()
    };
    assert_eq!(apply(&mut server, other, allow), applied(6));
    assert!(record.exists());
    // The phone that is not in it is out at once, and the new one gets in.
    assert_eq!(status(&mut server).0, [id_of("101")]);
    second.is_refused();
    let mut third = Phone::new("103", office.phones);
    third.sign_in();
    first.call("103");
    third.expect("INVITE ");
    office.close();
}

/// So that the owner sees a network that is missing in the settings, or someone who should not get
/// that far.
#[test]
fn the_status_says_who_tries_from_where_no_phone_can_be() {
    let settings = Settings {
        local: vec!["10.0.0.0/8".parse().unwrap()],
        ..settings()
    };
    let office = Office::open_with(settings, None, |exchange| exchange);
    let (mut server, _) = office.server();
    assert_eq!(ask(&mut server).dropped, []);
    let stranger = Socket::bind((HERE, 0)).unwrap();
    for _ in 0..3 {
        stranger.send_to(b"OPTIONS", office.phones).unwrap();
    }
    let start = Instant::now();
    let expected = [(IpAddr::from(HERE), 3)];
    while ask(&mut server).dropped != expected {
        assert!(start.elapsed() < LONG, "{:?}", ask(&mut server).dropped);
        thread::sleep(Duration::from_millis(1));
    }
    office.close();
}

/// With a port for each of two lines.
fn with_line_ports() -> Settings {
    let (ports, lines) = free_ports(2);
    drop(ports);
    Settings {
        line_ports: Some(lines),
        ..settings()
    }
}

#[test]
fn what_it_says_to_phones_and_on_lines_is_marked_as_signalling() {
    let settings = with_line_ports();
    let opened = Opened::new(&settings).unwrap();
    let ports = opened
        .lines
        .iter()
        .map(|it| it.local_addr().unwrap().port());
    assert!(ports.eq(settings.line_ports.unwrap()));
    for socket in iter::once(&opened.socket).chain(&opened.lines) {
        let socket = socket2::SockRef::from(socket);
        assert_eq!(socket.tos_v4().unwrap(), Mark::Signalling as u32);
    }
}

/// They are open to the internet from the start, whether there is a line or not. So nobody there
/// hears that this is a telephone system, not even whoever calls for help. A phone does.
#[test]
fn a_port_without_a_line_says_nothing() {
    let settings = with_line_ports();
    let lines = settings.line_ports.clone().unwrap();
    let office = Office::open_with(settings, Some(site(1, &["101"])), |it| it);
    office.server();
    for port in lines {
        let caller = Caller000::new((HERE, port).into());
        let error = caller.dial(Duration::from_millis(100)).unwrap_err();
        let is_silent = [io::ErrorKind::WouldBlock, io::ErrorKind::TimedOut];
        assert!(is_silent.contains(&error.kind()), "{error}");
    }
    let answer = Caller000::new(office.phones).dial(LONG).unwrap();
    assert!(answer.starts_with("SIP/2.0 "), "{answer}");
    office.close();
}

/// A phone that somebody has lost must not go on listening, and the other one must not wait for it.
#[test]
fn a_phone_that_is_removed_loses_its_call_at_once() {
    let numbers = ["101", "102", "103"];
    let office = Office::open(Some(site(1, &numbers)));
    let (mut server, _) = office.server();
    let [mut first, mut second, third] = numbers.map(|number| {
        let mut phone = Phone::new(number, office.phones);
        phone.sign_in();
        phone
    });
    connect(&mut first, &mut second);
    let status = ask(&mut server);
    assert_eq!((status.legs, status.emergency_legs), (2, 0));

    let start = Instant::now();
    let answer = apply(&mut server, site(2, &["101", "103"]), Allow::default());
    assert_eq!(answer, applied(2));
    first.is_hung_up();
    second.is_hung_up();
    let time = start.elapsed();
    assert!(time < types::limits::REMOVED_WITHIN / 2, "{time:?}");
    assert_eq!(ask(&mut server).legs, 0);
    second.is_refused();
    first.call("103");
    third.expect("INVITE ");
    office.close();
}

/// The engine cannot send a push itself. So the server hears whose app one has to wake, and when
/// that is over.
#[test]
fn the_server_hears_whose_app_a_push_has_to_wake_and_that_the_call_was_taken() {
    let mut site = site(1, &["101", "102"]);
    let extension = site.extensions[1].id;
    let mut app = site.extensions[1].devices[0].clone();
    app.id = DeviceId::parse(&id_of("109")).unwrap();
    app.kind = DeviceKind::App;
    app.connection_key = Some(KeyHash::of("the key of an app"));
    app.can_wake = true;
    site.extensions[1].devices.push(app);
    ::link::check(&site).unwrap();

    let office = Office::open(Some(site));
    let (mut server, _) = office.server();
    let [mut first, mut second] = ["101", "102"].map(|number| {
        let mut phone = Phone::new(number, office.phones);
        phone.sign_in();
        phone
    });
    // The answer comes after the exchange has heard that the server is there.
    ask(&mut server);
    connect(&mut first, &mut second);
    let Some(Event::Ring {
        call,
        extension: whose,
    }) = server.hear()
    else {
        panic!("nobody is to be woken");
    };
    assert_eq!(whose, extension);
    let answered = true;
    assert_eq!(server.hear(), Some(Event::RingOver { call, answered }));

    // Without the server nobody can be woken, and the next one hears nothing of the call before.
    drop(server);
    let (mut server, _) = office.server();
    assert_eq!(ask(&mut server).legs, 2);
    office.close();
}

/// An exchange with queues that lose something.
struct Loses {
    exchange: Exchange,
    is_lost: fn(&Output) -> bool,
}

impl Rules for Loses {
    fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>) {
        self.exchange.handle(now, input, out);
        out.retain(|order| !(self.is_lost)(order));
    }

    fn next_due(&self) -> Option<Duration> {
        self.exchange.next_due()
    }

    fn legs(&self, lane: Lane) -> usize {
        self.exchange.legs(lane)
    }
}

/// Every 10 seconds, the exchange tells the others which legs there are.
#[test]
fn a_leg_that_only_one_side_knows_does_not_stay() {
    let open = |is_lost: fn(&Output) -> bool| {
        let site = site(1, &["101", "102"]);
        let loses = move |exchange| Loses { exchange, is_lost };
        let office = Office::open_with(settings(), Some(site), loses);
        // Its phones can sign in when the server can connect.
        office.server();
        let phones = ["101", "102"].map(|number| {
            let mut phone = Phone::new(number, office.phones);
            phone.sign_in();
            // The legs may be too young the first time.
            phone.waits(Duration::from_secs(25));
            phone
        });
        (office, phones)
    };
    // Both at once, because it takes so long.
    let (no_end, [mut first, mut second]) = open(|order| {
        matches!(
            order,
            Output::Signal(SignalOrder::End { .. }) | Output::Sound(SoundOrder::Close { .. })
        )
    });
    let (no_sound, [mut third, _fourth]) =
        open(|order| matches!(order, Output::Sound(SoundOrder::Open { .. })));

    // Together they use up all ports for sound.
    for _ in 0..2 {
        let mut call = connect(&mut first, &mut second);
        first.hang_up(&mut call);
    }
    third.call("102");
    second.is_hung_up();
    second.is_hung_up();
    connect(&mut first, &mut second);
    no_end.close();
    third.expect("SIP/2.0 500");
    no_sound.close();
}

/// An exchange that fails as a whole, and not only in one call.
struct Fails {
    exchange: Exchange,
    now: Arc<AtomicBool>,
}

impl Rules for Fails {
    fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>) {
        self.exchange.handle(now, input, out);
    }

    fn next_due(&self) -> Option<Duration> {
        assert!(!self.now.load(Ordering::SeqCst), "on purpose");
        self.exchange.next_due()
    }

    fn legs(&self, lane: Lane) -> usize {
        self.exchange.legs(lane)
    }
}

/// The exchange cannot tell them any more.
#[test]
fn phones_hear_that_their_call_is_over_when_the_exchange_has_failed() {
    let fails = Arc::new(AtomicBool::new(false));
    let now = Arc::clone(&fails);
    let numbers = ["101", "102", "103", "104"];
    let site = Some(site(1, &numbers));
    let office = Office::open_with(settings(), site, |exchange| Fails { exchange, now });
    // Its phones can sign in when the server can connect.
    office.server();
    let [mut first, mut second, mut third, mut fourth] = numbers.map(|number| {
        let mut phone = Phone::new(number, office.phones);
        phone.sign_in();
        phone
    });
    connect(&mut first, &mut second);
    third.call("104");
    let invited = fourth.expect("INVITE ");
    let (_, to) = fourth.called(&invited);
    fourth.answer(&invited, "180 Ringing", &to, "");
    third.expect("SIP/2.0 180");
    fails.store(true, Ordering::SeqCst);
    // These two have only just begun. "Ringing" comes again until then, because it can get lost.
    let mut said = third.next();
    while said.start.starts_with("SIP/2.0 180") {
        said = third.next();
    }
    assert!(said.start.starts_with("SIP/2.0 500"), "{}", said.start);
    fourth.expect("CANCEL ");
    for phone in [&first, &second] {
        let bye = phone.expect("BYE ");
        // Nobody has answered it, so it comes once more.
        let again = phone.expect("BYE ");
        assert_eq!(bye.header("via"), again.header("via"));
    }
    let error = office.engine.join().unwrap().unwrap_err().to_string();
    assert_eq!(error, "the exchange thread failed: it panicked");
}

/// Then there is no time for a second goodbye, because the engine has to be back soon.
#[test]
fn phones_hear_that_their_call_is_over_when_the_exchange_hangs() {
    let numbers = ["101", "102", "103", "104"];
    let office = Office::open(Some(site(1, &numbers)));
    office.server();
    let [mut first, mut second, mut third, mut fourth] = numbers.map(|number| {
        let mut phone = Phone::new(number, office.phones);
        phone.sign_in();
        phone.waits(2 * LONG);
        phone
    });
    connect(&mut first, &mut second);
    third.call(STALL);
    // Nobody has noticed it by then, so this call is taken in, and nobody hears of it.
    thread::sleep(Duration::from_secs(2));
    fourth.call("000");
    // With any other code, some phones hold back the next call for help.
    fourth.expect("SIP/2.0 503");
    third.expect("SIP/2.0 500");
    first.is_hung_up();
    second.is_hung_up();
    let error = office.engine.join().unwrap().unwrap_err().to_string();
    assert!(
        error.contains("the exchange thread did not move on"),
        "{error}"
    );
}
