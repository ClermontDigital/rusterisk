//! Makes the calls. Gives `calls`, `sip` and `sound` their sockets, clock and threads.
//!
//! Three threads do the work. The network speaks SIP, the exchange decides about calls, and the
//! sound is passed on by a thread that does nothing else. A fourth one talks to the server, a fifth
//! one has the connections of apps and of pages, a sixth one writes to the disk, and a seventh one
//! takes messages down. They share nothing but queues, and the tickets of pages. The main thread sees
//! to it that all of them move on, except the two that may have to wait for a disk.

// Tests have addresses of this machine, and no names.
#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod addresses;
mod apps;
mod complaints;
mod disk;
mod early;
mod exchange;
mod files;
mod health;
mod hours;
mod journal;
mod kept;
mod link;
mod log;
mod lookups;
mod memory;
mod names;
mod network;
mod panics;
mod queue;
mod settings;
mod share;
mod sockets;
mod sound;
#[cfg(test)]
mod test_support;
mod voicemail;
mod wakes;
mod watchdog;
mod world;

use std::{
    env,
    io::{self, Write},
    iter, mem,
    net::{self, IpAddr, SocketAddr},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    thread,
    time::Duration,
};

use crate::{
    addresses::Lookout,
    apps::{Entrance, Tickets},
    disk::{AtStart, Before, Disk, Found},
    early::Early,
    exchange::{ExchangeThread, Rules, bell},
    files::{Folder, InUse, lock_beside},
    hours::Hours,
    journal::{Book, Journal},
    kept::Machine,
    link::{DISK_IS_SLOW, LAST_ENDS, Link, LinkThread, about_minutes, no_site, no_way_in},
    log::{Lines, Log},
    lookups::{Lookups, Ours, named_in},
    memory::{Memory, Meter, Used},
    names::NameServers,
    network::{GOODBYE, NetworkThread, Signalling},
    queue::{Crowd, queue},
    settings::{Mark, Settings, StartError, mark},
    sockets::Sockets,
    sound::{Bridge, Ports, SoundThread},
    wakes::Wakes,
    watchdog::{APPS, EXCHANGE, LINK, LOOK_EVERY, LOOKS, NETWORK, Pulse, SOUND, Watchdog},
    world::{Clock, SystemRandom},
};
use ::link::Site;
use ::sound::Sound;
use calls::Exchange;
use sealed::Identity;
use sip::Sip;
use thiserror::Error;
use tokio::{
    runtime::{self, Runtime},
    signal::unix::{SignalKind, signal},
    sync::{Notify, mpsc, oneshot, watch},
    time,
};
use tracing::{error, info, warn};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use types::{
    DatabaseId,
    limits::{APP_CONNECTIONS, KEYLESS_CONNECTIONS, PROXY_USER, SERVER_USER, TRUNKS},
};

/// How the program ends if nobody knows what it was asked for.
const WRONG_USE: u8 = 2;
/// How it ends if another engine has the same volume.
const OTHER_ENGINE: u8 = 3;

/// For the last lines. If nobody reads them, the engine ends all the same.
const LAST_LINES: Duration = Duration::from_secs(1);

/// Waits for them when it goes, so also after a panic of the main thread.
struct LastLines<'a>(&'a Log);

impl Drop for LastLines<'_> {
    fn drop(&mut self) {
        self.0.finish(LAST_LINES);
    }
}

fn main() -> ExitCode {
    // Before anything is read or opened, so that no word can start a second engine.
    let asked: Vec<_> = env::args_os().skip(1).collect();
    match asked.as_slice() {
        [] => with_log(io::stdout(), run),
        [word] if word == "healthcheck" => match health::check(Path::new("/proc")) {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                eprintln!("{why}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("usage: rusterisk-engine [healthcheck]");
            WRONG_USE.into()
        }
    }
}

fn with_log(
    output: impl Write + Send + 'static,
    run: impl FnOnce(&Log) -> Result<(), EngineError>,
) -> ExitCode {
    let log = Log::default();
    if let Err(error) = log.write_to(output) {
        eprintln!("rusterisk-engine: cannot start: {error}");
        return ExitCode::FAILURE;
    }
    let _last_lines = LastLines(&log);
    let ended = run(&log);
    if let Err(error) = &ended {
        // If a site breaks several rules, each of them has its own line.
        let text = format!("rusterisk-engine: {error}");
        text.lines().for_each(|line| log.say(line));
    }
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(EngineError::Start(StartError::InUse(_))) => OTHER_ENGINE.into(),
        Err(_) => ExitCode::FAILURE,
    }
}

/// The times that the main thread goes by.
#[derive(Debug, Clone, Copy)]
struct Patience {
    /// Between two looks at the other threads.
    look_every: Duration,
    /// How long the engine has to end, once it was asked to or one of its threads has failed.
    longest_end: Duration,
}

/// What an engine says that someone has built by hand with the feature `faults`, its own or the one
/// of a single part.
const IS_FOR_TESTS: Option<&str> = if types::HAS_FAULTS {
    Some("This engine is built for tests. Whoever dials some numbers breaks it: not for an office")
} else {
    None
};

/// Docker waits for 10 seconds and then kills it.
const PATIENCE: Patience = Patience {
    look_every: LOOK_EVERY,
    longest_end: Duration::from_secs(5),
};
/// How long a start waits for the disk in all. Some take minutes when a machine starts.
const LONGEST_READ: Duration = Duration::from_secs(10);
/// Between two attempts to open the ports.
const TRY_AGAIN: Duration = Duration::from_secs(1);
/// How many more attempts there are while somebody else has a port. When two engines start in the
/// same moment, one can get the folder and the other the ports, and that one ends at once.
const MORE_ATTEMPTS: u32 = 3;
/// When a thread hangs, the others get only this long to tell the phones. The engine has to be back
/// soon.
const END_AFTER_HANG: Duration = Duration::from_secs(2);

#[derive(Debug, Error)]
enum EngineError {
    #[error("cannot start: {0}")]
    Start(#[from] StartError),
    #[error("the {thread} thread failed: {reason}")]
    Failed {
        thread: &'static str,
        reason: String,
    },
    #[error("ended without waiting for the calls, because it was asked twice")]
    AskedTwice,
    #[error("ended by force, because a thread does not end by itself")]
    Hangs,
    #[error("ended by force, because the {0} thread did not move on")]
    Hung(&'static str),
}

fn run(log: &Log) -> Result<(), EngineError> {
    panics::limit(log.clone());
    let settings = Settings::from_env()?;
    let lines = tracing_subscriber::fmt::layer().with_ansi(false);
    tracing_subscriber::registry()
        .with(lines.with_writer(Lines(log.clone())))
        .with(settings.log.clone())
        .init();
    for warning in warnings(&settings) {
        warn!("{warning}");
    }
    // Before anything else, so that a signal that comes during the start is not lost. This thread
    // only listens to them, so that it still hears one when another thread hangs.
    let listener = new_runtime()?;
    let asked = listener.block_on(async { signals() });
    let mut asked = asked.map_err(StartError::System)?;
    // Always before the folder: if two engines that start in the same moment had one of them each,
    // both would end. This thread has it until the engine ends.
    let in_use = |InUse| StartError::InUse(settings.socket.clone());
    let _alone = lock_beside(&settings.socket).map_err(in_use)?;
    let mut threads = Threads::default();
    let machine = Machine {
        here: world::machine(),
        confirmed: settings.machine.clone(),
    };
    let (disk, at_start) = threads.start_disk(settings.data.clone(), machine)?;
    let prepared = prepare(&settings, at_start, &mut asked, Clock::start);
    let Some(prepared) = listener.block_on(prepared)? else {
        listener.block_on(threads.give_up(disk));
        return Ok(());
    };
    let runtime = new_runtime()?;
    let users = (SERVER_USER, PROXY_USER);
    let engine = Engine::open(&settings, prepared, disk, &runtime, users)?;
    let work = engine.start(threads, runtime, GOODBYE)?;
    info!("ready for calls");
    listener.block_on(work.watch(asked, PATIENCE))
}

/// For the log and for the status.
fn warnings(settings: &Settings) -> impl Iterator<Item = Box<str>> {
    let about_settings = settings.warning();
    about_settings
        .into_iter()
        .chain(settings.about_numbers())
        .chain(IS_FOR_TESTS.map(Box::from))
}

/// Whether whoever calls for help in vain hears what to do. As long as there is no recording, an
/// engine that is built for tests can play notes in its place.
fn has_sentence(settings: &Settings) -> bool {
    if ::sound::HAS_SENTENCE || !settings.wants_notes {
        return ::sound::HAS_SENTENCE;
    }
    if types::HAS_FAULTS {
        warn!("whoever calls for help in vain hears notes in place of a sentence");
    } else {
        warn!("notes in place of a sentence need an engine that is built for tests");
    }
    types::HAS_FAULTS
}

fn for_signalling(settings: &Settings, office: SocketAddr) -> sip::Settings {
    sip::Settings {
        office,
        public: settings.external.map(IpAddr::from),
        local: settings.local.clone(),
        emergency_without_sign_in: settings.emergency_without_sign_in,
        // The disk says later whether they may.
        signs_in: false,
    }
}

fn for_sound(settings: &Settings, office: IpAddr) -> ::sound::Settings {
    ::sound::Settings {
        office,
        public: settings.external.map(IpAddr::from),
        local: settings.local.clone(),
        ports: settings.ports_of_legs(),
        app_port: settings.app_sound_port,
    }
}

/// Without an identity nobody can call from an app or a page. Everybody else can.
fn with_apps(sound: Sound, clock: Clock) -> Sound {
    match Identity::new(clock.began()) {
        Ok(identity) => sound.with_apps(Arc::new(identity)),
        Err(error) => {
            error!(%error, "calls from apps and from browsers have no sound");
            sound
        }
    }
}

fn new_runtime() -> Result<Runtime, StartError> {
    let mut builder = runtime::Builder::new_current_thread();
    builder.enable_all().build().map_err(StartError::System)
}

/// Gives something each time the system or a person asks the engine to stop.
fn signals() -> io::Result<mpsc::Receiver<()>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let (ask, asked) = mpsc::channel(2);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
            // More than two are not needed.
            let _ = ask.try_send(());
        }
    });
    Ok(asked)
}

/// What only the machine can give. If something of it is missing, no site is to blame.
struct Opened {
    /// What phones are told.
    office: SocketAddr,
    socket: net::UdpSocket,
    lines: Vec<net::UdpSocket>,
    /// What `make_room` says.
    room: Option<&'static str>,
    ports: Ports,
}

impl Opened {
    fn new(settings: &Settings) -> Result<Self, StartError> {
        let address = settings
            .address
            .map_or_else(settings::default_address, Ok)?;
        let office = SocketAddr::from((address, settings.phone_port));
        let listen = settings.listen.unwrap_or(address);
        let line_ports = settings.line_ports.clone().into_iter().flatten();
        let ports = settings.sound_ports.len() + line_ports.clone().count() + 1;
        settings::allow_open_files(ports + APP_CONNECTIONS + KEYLESS_CONNECTIONS)?;
        let socket = settings::open_port(listen, settings.phone_port)?;
        let lines = line_ports.map(|port| settings::open_port(listen, port));
        let lines = lines.collect::<Result<Vec<_>, _>>()?;
        mark(iter::once(&socket).chain(&lines), Mark::Signalling);
        let room = share::make_room(&socket);
        share::make_room_for_lines(&lines);
        let ports = Ports::open(
            listen,
            settings.sound_ports.clone(),
            settings.app_sound_port,
        )?;
        Ok(Self {
            office,
            socket,
            lines,
            room,
            ports,
        })
    }

    fn say(&self, settings: &Settings) {
        let local: Vec<String> = settings.local.iter().map(ToString::to_string).collect();
        let external = settings.external.map(|address| address.to_string());
        info!(
            address = %self.office,
            // Lines outside are told this one.
            external_address = external.as_deref().unwrap_or("not set"),
            listen = %settings.listen.map_or(self.office.ip(), IpAddr::from),
            place = ?settings.place,
            ?local,
            line_ports = settings.line_ports.as_ref().map(tracing::field::debug),
            sound_ports = ?settings.sound_ports,
            app_sound_port = settings.app_sound_port,
            enough_for = ?settings.room(),
            "everything is open"
        );
    }
}

/// Tries again as long as this machine does not have its address yet, and a few times if somebody
/// else has a port.
async fn once_it_can<T>(mut open: impl FnMut() -> Result<T, StartError>) -> Result<T, StartError> {
    let (mut is_told, mut attempts) = (false, 0..MORE_ATTEMPTS);
    loop {
        match open() {
            Err(error) if error.may_pass() => {
                if !mem::replace(&mut is_told, true) {
                    warn!("waiting for the network: {error}");
                }
            }
            Err(error) if error.is_taken() && attempts.next().is_some() => {
                warn!("trying again in a moment: {error}");
            }
            opened => return opened,
        }
        time::sleep(TRY_AGAIN).await;
    }
}

/// Opens the ports, and hears meanwhile whether another engine has the folder. So whoever calls
/// while the disk does not answer waits in an open port. If it was shut, this machine would say so,
/// and a phone gives up at once.
async fn open_meanwhile<T>(
    at_start: &mut AtStart,
    folder: &Path,
    open: impl FnMut() -> Result<T, StartError>,
) -> Result<T, StartError> {
    let in_use = |InUse| StartError::InUse(folder.into());
    let alone = async { at_start.open().await.map_err(in_use) };
    // Another engine with the folder often has the ports as well, and the folder says more. So a
    // port that cannot be opened waits for that answer.
    let ports = async { Ok(once_it_can(open).await) };
    let (opened, ()) = tokio::try_join!(ports, alone)?;
    opened
}

/// What the engine has before it begins.
struct Prepared {
    opened: Opened,
    early: Vec<Early>,
    clock: Clock,
    found: Found,
}

impl Prepared {
    async fn new(
        settings: &Settings,
        mut at_start: AtStart,
        clock: impl FnOnce() -> Clock,
    ) -> Result<Self, StartError> {
        let open = || -> Result<_, StartError> {
            let opened = Opened::new(settings)?;
            let socket = opened.socket.try_clone().map_err(StartError::System)?;
            let (begin, begins) = oneshot::channel();
            let early = early::read(socket, settings.local.clone(), begins);
            Ok((opened, begin, tokio::spawn(early)))
        };
        let (opened, begin, early) = open_meanwhile(&mut at_start, &settings.data, open).await?;
        opened.say(settings);
        let from_file = settings.site_file.as_deref().map(settings::read_site);
        let from_file = from_file.transpose()?;
        // Only from here on, it counts as a start.
        let clock = clock();
        let found = at_start.read(clock, from_file.is_none()).await;
        let mut found = found.unwrap_or_else(|| {
            warn!("{DISK_IS_SLOW}");
            Found::default()
        });
        if let Some(site) = from_file {
            found.site = Some(Arc::new(site));
        }
        drop(begin);
        Ok(Self {
            opened,
            early: early.await.unwrap_or_default(),
            clock,
            found,
        })
    }
}

/// `None`: somebody has asked it to stop before it had everything.
async fn prepare(
    settings: &Settings,
    at_start: AtStart,
    asked: &mut mpsc::Receiver<()>,
    clock: impl FnOnce() -> Clock,
) -> Result<Option<Prepared>, StartError> {
    tokio::select! {
        prepared = Prepared::new(settings, at_start, clock) => prepared.map(Some),
        _ = asked.recv() => Ok(None),
    }
}

/// Everything that is open and ready, before the threads begin.
struct Engine<R, S, B> {
    clock: Clock,
    rules: R,
    signalling: S,
    bridge: B,
    sockets: Sockets,
    early: Vec<Early>,
    ports: Ports,
    link: Link,
    /// Where apps and pages come in.
    apps: Entrance,
    before: Before,
    disk: Disk,
    journal: Journal,
    used: Used,
    lookout: Lookout,
    /// The addresses of this machine that the settings name.
    own: Vec<IpAddr>,
    /// The folder for messages, and how many bytes they may take.
    voicemail: (PathBuf, u64),
}

impl Engine<Exchange, Sip, Sound> {
    /// Only `server` can connect as the server, and only `front` can bring apps and pages.
    fn open(
        settings: &Settings,
        prepared: Prepared,
        disk: Disk,
        runtime: &Runtime,
        (server, front): (u32, u32),
    ) -> Result<Self, StartError> {
        let random = || SystemRandom::new().map_err(StartError::System);
        let Prepared {
            opened,
            early,
            clock,
            found,
        } = prepared;
        let site = match &found.site {
            Some(site) => Arc::clone(site),
            None => {
                warn!("{}", no_site(&disk.report()));
                // Until the server has brought one.
                Arc::new(Site::empty(DatabaseId::generate(&mut random()?)))
            }
        };
        let (revision, extensions) = (site.revision, site.extensions.len());
        info!(revision, extensions, "beginning with this site");
        let Opened {
            office,
            socket,
            lines,
            room,
            ports,
        } = opened;
        let route = settings::default_address().ok();
        let about_networks = settings.warning_at(office.ip(), route);
        if let Some(warning) = about_networks {
            warn!("{warning}");
        }
        let is_shut = settings.is_shut();
        if let Some(warning) = no_way_in(is_shut, Some(site.as_ref())) {
            warn!("{warning}");
        }
        for warning in about_minutes(&settings.calls, Some(site.as_ref())) {
            warn!("{warning}");
        }
        let book = Book::new(found.journal, Box::new(random()?), clock.now().wall);
        let _inside = runtime.enter();
        let sockets = Sockets::new(socket, lines).map_err(StartError::System)?;
        let sound = Sound::new(for_sound(settings, office.ip()), Box::new(random()?));
        Ok(Self {
            clock,
            rules: Exchange::new(
                settings.calls.clone(),
                Arc::clone(&site),
                Box::new(random()?),
            )
            .with_sentence(has_sentence(settings))
            .with_messages(true),
            signalling: Sip::new(for_signalling(settings, office), site, Box::new(random()?)),
            bridge: with_apps(sound, clock),
            sockets,
            early,
            ports,
            link: Link {
                path: settings.socket.clone(),
                user: server,
                site: found.site,
                settings: warnings(settings)
                    .chain(about_networks.into_iter().chain(room).map(Box::from))
                    .collect(),
                is_shut,
                is_hidden: settings.is_hidden(office.ip()),
                local: settings.local.clone(),
                calls: settings.calls.clone(),
                last_ends: LAST_ENDS,
            },
            apps: Entrance {
                path: settings.apps_socket.clone(),
                user: front,
            },
            before: found.before,
            journal: Journal::new(book, disk.clone()),
            disk,
            used: memory::used,
            lookout: Lookout::begin(addresses::here, clock),
            own: iter::once(office.ip())
                .chain(settings.external.map(IpAddr::from))
                .collect(),
            voicemail: (settings.voicemail.clone(), settings.voicemail_bytes),
        })
    }
}

impl<R: Rules, S: Signalling, B: Bridge> Engine<R, S, B> {
    fn start(
        self,
        mut threads: Threads,
        runtime: Runtime,
        goodbye: Duration,
    ) -> Result<Work, StartError> {
        let (bell, rung) = bell();
        let [bell_for_sound, bell_for_link, bell_for_voicemail] = [(); 3].map(|()| bell.clone());
        let network_rung = Arc::new(Notify::new());
        let ring_network = Arc::clone(&network_rung);
        let waker = self.ports.waker();

        let (crowd, memory) = (Crowd::default(), Memory::default());
        let (to_exchange, from_network) = queue(&crowd, move || bell.ring());
        let (sound_to_exchange, from_sound) = queue(&crowd, move || bell_for_sound.ring());
        let (link_to_exchange, from_link) = queue(&crowd, move || bell_for_link.ring());
        let (voicemail_to_exchange, from_voicemail) =
            queue(&crowd, move || bell_for_voicemail.ring());
        let (to_network, network_orders) = queue(&crowd, move || ring_network.notify_one());
        let (to_sound, sound_orders) = queue(&crowd, move || {
            // It fails only if the thread is so far behind that it is awake anyway.
            let _ = waker.wake();
        });
        let (voicemail, opening) = voicemail::begin();
        let for_voicemail = memory.clone();
        let (folder, most) = self.voicemail;
        let clock = self.clock;
        threads.start_unwatched("voicemail", move || {
            opening.run(&folder, most, (clock, for_voicemail), voicemail_to_exchange);
            Ok(())
        })?;
        let (stop, stopped) = oneshot::channel();
        // The link ends when the exchange has ended, also by a panic.
        let (keep_link, end_link) = oneshot::channel();

        let wakes = Wakes::default();
        let exchange = ExchangeThread {
            rules: self.rules,
            clock: self.clock,
            rung,
            from_network,
            from_sound,
            from_link,
            from_voicemail,
            to_network,
            to_sound,
            memory: memory.clone(),
            journal: self.journal.clone(),
            disk: self.disk.clone(),
            hours: Hours::of(self.link.site.clone()),
            voicemail: voicemail.clone(),
            wakes: wakes.clone(),
        };
        let sound = SoundThread {
            bridge: self.bridge,
            clock: self.clock,
            ports: self.ports,
            orders: sound_orders,
            to_exchange: sound_to_exchange,
            addresses: self.lookout.news(),
            voicemail: voicemail.clone(),
        };
        // Without a port, no line needs to know where its server is.
        let site = self.link.site.as_deref();
        let site = site.filter(|_| self.sockets.has_lines());
        let (names, wanted) = watch::channel(site.map(named_in).unwrap_or_default());
        let (say_found, found) = mpsc::channel(TRUNKS);
        let ours = Ours {
            addresses: self.own,
            machine: self.lookout.news(),
            networks: self.link.local.clone(),
        };
        let lookups = Lookups::new(NameServers::of_this_machine(), ours, wanted, say_found);
        let tickets = Tickets::default();
        let times = (self.clock, apps::TIMES);
        let (apps, apps_thread) =
            apps::begin(self.apps, times, tickets.clone(), self.link.site.clone());
        let network = NetworkThread {
            signalling: self.signalling,
            clock: self.clock,
            sockets: self.sockets,
            apps,
            has_room: share::half_is_free,
            rung: network_rung,
            orders: network_orders,
            to_exchange,
            crowd: crowd.clone(),
            goodbye,
            before: self.before,
            early: self.early,
            has_site: self.link.site.is_some(),
            addresses: self.lookout.news(),
            names,
            found,
            disk: self.disk.clone(),
            state: network::State::default(),
        };
        let link = LinkThread {
            link: self.link,
            clock: self.clock,
            to_exchange: link_to_exchange,
            memory: memory.clone(),
            disk: self.disk.clone(),
            journal: self.journal,
            wakes,
            voicemail,
            tickets,
        };
        let meter = Meter {
            memory,
            crowd,
            clock: self.clock,
            used: self.used,
        };
        let (link_runtime, apps_runtime) = (new_runtime()?, new_runtime()?);
        threads.start(EXCHANGE, move |pulse| {
            let _keep_link: oneshot::Sender<()> = keep_link;
            exchange.run(pulse)
        })?;
        threads.start(LINK, move |pulse| {
            link.run(&link_runtime, end_link, pulse);
            Ok(())
        })?;
        threads.start(SOUND, move |pulse| sound.run(pulse))?;
        threads.start(APPS, move |pulse| {
            apps_thread.run(&apps_runtime, pulse);
            Ok(())
        })?;
        threads.start(NETWORK, move |pulse| {
            // If nobody can ask any more, that counts as asking.
            let stopped = async { stopped.await.unwrap_or_default() };
            runtime.block_on(network.run(stopped, pulse));
            Ok(())
        })?;
        Ok(Work {
            threads,
            stop,
            meter,
            lookout: self.lookout,
            lookups,
            disk: self.disk,
        })
    }
}

/// Looks after the threads, the memory and the addresses of this machine. Ends when a thread hangs,
/// and gives its name.
async fn look_after(
    watchdog: &mut Watchdog,
    meter: &Meter,
    lookout: &mut Lookout,
    every: Duration,
) -> &'static str {
    loop {
        // Counted from the last look, so that after a pause there are not several at once.
        time::sleep(every).await;
        meter.look();
        lookout.look();
        if let Some(thread) = watchdog.look() {
            return thread;
        }
    }
}

/// When one of them ends, the others end as well, because each of them notices when the queue that
/// it reads is over.
struct Threads {
    all: Vec<(&'static str, thread::JoinHandle<io::Result<()>>)>,
    /// Each thread has a copy, and says so when it ends, also by a panic.
    end: mpsc::Sender<()>,
    ended: mpsc::Receiver<()>,
    watchdog: Watchdog,
}

struct SaysWhenItEnds(mpsc::Sender<()>);

impl Drop for SaysWhenItEnds {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

impl Default for Threads {
    fn default() -> Self {
        let (end, ended) = mpsc::channel(8);
        Self {
            all: Vec::new(),
            end,
            ended,
            watchdog: Watchdog::new(LOOKS),
        }
    }
}

impl Threads {
    /// The first of them, because nobody else may wait for a disk without a limit.
    fn start_disk(
        &mut self,
        folder: PathBuf,
        machine: Machine,
    ) -> Result<(Disk, AtStart), StartError> {
        let (disk, opening, at_start) = disk::begin(LONGEST_READ);
        let opening = opening.on(machine);
        self.start_unwatched("disk", move || {
            let opened = opening.run(|| Folder::open(&folder), world::release);
            opened.map_err(|InUse| io::Error::other("another engine has the same folder"))
        })?;
        Ok((disk, at_start))
    }

    fn start(
        &mut self,
        name: &'static str,
        work: impl FnOnce(&Pulse) -> io::Result<()> + Send + 'static,
    ) -> Result<(), StartError> {
        let pulse = self.watchdog.watch(name);
        self.start_unwatched(name, move || work(&pulse))
    }

    /// For a thread that may hang without ending the engine.
    fn start_unwatched(
        &mut self,
        name: &'static str,
        work: impl FnOnce() -> io::Result<()> + Send + 'static,
    ) -> Result<(), StartError> {
        let end = SaysWhenItEnds(self.end.clone());
        let builder = thread::Builder::new().name(name.into());
        let handle = builder.spawn(move || {
            let _end = end;
            work()
        });
        self.all.push((name, handle.map_err(StartError::System)?));
        Ok(())
    }

    /// The engine does not begin after all.
    async fn give_up(self, disk: Disk) {
        info!("stopping");
        // The next start has to know that nobody is to blame.
        disk.end();
        drop(disk);
        let Self { end, mut ended, .. } = self;
        drop(end);
        let all = async { while ended.recv().await.is_some() {} };
        let _ = time::timeout(PATIENCE.longest_end, all).await;
    }
}

/// The engine, once it takes calls.
struct Work {
    threads: Threads,
    stop: oneshot::Sender<()>,
    meter: Meter,
    lookout: Lookout,
    lookups: Lookups<NameServers>,
    disk: Disk,
}

impl Work {
    /// Waits until it is asked to stop or a thread fails or hangs, and then until all threads have
    /// ended.
    async fn watch(
        self,
        mut asked: mpsc::Receiver<()>,
        patience: Patience,
    ) -> Result<(), EngineError> {
        let Self {
            threads,
            stop,
            meter,
            mut lookout,
            lookups,
            disk,
        } = self;
        // Beside this, because a name server can take long. It ends with the network.
        tokio::spawn(lookups.run());
        let Threads {
            all,
            end,
            mut ended,
            mut watchdog,
        } = threads;
        drop(end);
        let hung = tokio::select! {
            _ = asked.recv() => {
                // Now, because Docker may kill it before it has ended.
                disk.end();
                None
            }
            // The others follow.
            _ = ended.recv() => None,
            thread = look_after(&mut watchdog, &meter, &mut lookout, patience.look_every) => {
                Some(thread)
            }
        };
        // Its thread goes on as long as there is a copy of this.
        drop(disk);
        let _ = stop.send(());
        let mut longest_end = patience.longest_end;
        if hung.is_some() {
            longest_end = longest_end.min(END_AFTER_HANG);
        }
        tokio::select! {
            () = async { while ended.recv().await.is_some() {} } => {}
            _ = asked.recv() => return Err(EngineError::AskedTwice),
            () = time::sleep(longest_end) => {
                return Err(hung.map_or(EngineError::Hangs, EngineError::Hung));
            }
        }
        // It has ended after all, but nobody knows what it did in the meantime.
        if let Some(thread) = hung {
            return Err(EngineError::Hung(thread));
        }
        // Waits for all of them, and tells the first that failed.
        let ends = all.into_iter().map(|(thread, handle)| {
            let reason = match handle.join() {
                Ok(Ok(())) => return Ok(()),
                Ok(Err(error)) => error.to_string(),
                // What it said is in the log already.
                Err(_) => "it panicked".into(),
            };
            Err(EngineError::Failed { thread, reason })
        });
        ends.collect::<Vec<_>>().into_iter().collect()
    }
}

#[cfg(test)]
mod tests;
