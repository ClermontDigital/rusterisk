//! Makes the calls. Gives `calls`, `sip` and `sound` their sockets, clock and threads.
//!
//! Three threads do the work. The network speaks SIP, the exchange decides about calls, and the
//! sound is passed on by a thread that does nothing else. A fourth one talks to the server, and a
//! fifth one writes to the disk. They share nothing but queues. The main thread sees to it that all
//! of them move on, except the one that may have to wait for a disk.

mod complaints;
mod disk;
mod exchange;
mod files;
mod kept;
mod link;
mod memory;
mod network;
mod panics;
mod queue;
mod settings;
mod sound;
#[cfg(test)]
mod test_support;
mod watchdog;
mod world;

use std::{
    io, mem,
    net::{self, SocketAddr},
    process::ExitCode,
    sync::Arc,
    thread,
    time::Duration,
};

use crate::{
    disk::{Disk, disk},
    exchange::{ExchangeThread, Rules, bell},
    files::{Folder, InUse},
    kept::Kept,
    link::{Link, LinkThread, NO_SITE},
    memory::{Memory, Meter, Used},
    network::{GOODBYE, NetworkThread, Signalling},
    queue::{Crowd, queue},
    settings::{Mark, Settings, StartError, mark},
    sound::{Bridge, Ports, SoundThread},
    watchdog::{LOOK_EVERY, Pulse, Watchdog},
    world::{Clock, SystemRandom},
};
use ::link::Site;
use ::sound::Sound;
use calls::Exchange;
use sip::Sip;
use thiserror::Error;
use tokio::{
    net::UdpSocket,
    runtime::{self, Runtime},
    signal::unix::{SignalKind, signal},
    sync::{Notify, mpsc, oneshot},
    time,
};
use tracing::{info, warn};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use types::{DatabaseId, JournalId, Registration, limits::SERVER_USER};

/// How the program ends if another engine has the same volume.
const OTHER_ENGINE: u8 = 3;

fn main() -> ExitCode {
    let Err(error) = run() else {
        return ExitCode::SUCCESS;
    };
    // Not through the log, which a setting can turn off.
    eprintln!("rusterisk-engine: {error}");
    match error {
        EngineError::Start(StartError::InUse(_)) => OTHER_ENGINE.into(),
        _ => ExitCode::FAILURE,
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

/// Docker waits for 10 seconds and then kills it.
const PATIENCE: Patience = Patience {
    look_every: LOOK_EVERY,
    longest_end: Duration::from_secs(5),
};
/// Between two attempts to get the address of the office.
const TRY_AGAIN: Duration = Duration::from_secs(1);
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

fn run() -> Result<(), EngineError> {
    panics::limit();
    let settings = Settings::from_env()?;
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_ansi(false))
        .with(settings.log.clone())
        .init();
    // Before anything else, so that a signal that comes during the start is not lost. This thread
    // only listens to them, so that it still hears one when another thread hangs.
    let listener = new_runtime()?;
    let asked = listener.block_on(async { signals() });
    let mut asked = asked.map_err(StartError::System)?;
    let folder = open_folder(&settings)?;
    let opened = listener.block_on(async {
        tokio::select! {
            opened = once_it_can(|| Opened::new(&settings)) => Some(opened),
            _ = asked.recv() => None,
        }
    });
    let Some(opened) = opened.transpose()? else {
        info!("stopping");
        return Ok(());
    };
    let runtime = new_runtime()?;
    let engine = Engine::open(&settings, folder, opened, &runtime, SERVER_USER)?;
    info!("ready for calls");
    let threads = engine.start(runtime, GOODBYE)?;
    listener.block_on(threads.watch(asked, PATIENCE))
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

fn open_folder(settings: &Settings) -> Result<Folder, StartError> {
    let folder = Folder::open(&settings.data);
    folder.map_err(|InUse| StartError::InUse(settings.data.clone()))
}

/// What only the machine can give. If something of it is missing, no site is to blame.
struct Opened {
    /// What phones are told.
    office: SocketAddr,
    socket: net::UdpSocket,
    ports: Ports,
}

impl Opened {
    fn new(settings: &Settings) -> Result<Self, StartError> {
        let address = settings
            .address
            .map_or_else(settings::default_address, Ok)?;
        let office = SocketAddr::from((address, settings.phone_port));
        let listen = settings.listen.unwrap_or(address);
        settings::allow_open_files(settings.sound_ports.len())?;
        let socket = settings::open_port(listen, settings.phone_port)?;
        mark([&socket], Mark::Signalling);
        let ports = Ports::open(listen, settings.sound_ports.clone())?;
        info!(address = %office, %listen, sound_ports = ?settings.sound_ports, "everything is open");
        Ok(Self {
            office,
            socket,
            ports,
        })
    }
}

/// Tries again as long as this machine does not have its address yet.
async fn once_it_can<T>(mut open: impl FnMut() -> Result<T, StartError>) -> Result<T, StartError> {
    let mut is_told = false;
    loop {
        match open() {
            Err(error) if error.may_pass() => {
                if !mem::replace(&mut is_told, true) {
                    warn!("waiting for the network: {error}");
                }
            }
            opened => return opened,
        }
        time::sleep(TRY_AGAIN).await;
    }
}

/// Everything that is open and ready, before the threads begin.
struct Engine<R, S, B> {
    clock: Clock,
    rules: R,
    signalling: S,
    bridge: B,
    socket: UdpSocket,
    ports: Ports,
    link: Link,
    phones: Vec<Registration>,
    kept: Kept<Folder>,
    used: Used,
}

impl Engine<Exchange, Sip, Sound> {
    /// Only `server` can connect as the server.
    fn open(
        settings: &Settings,
        folder: Folder,
        opened: Opened,
        runtime: &Runtime,
        server: u32,
    ) -> Result<Self, StartError> {
        let random = || SystemRandom::new().map_err(StartError::System);
        let from_file = settings.site_file.as_deref().map(settings::read_site);
        let from_file = from_file.transpose()?;
        // Only from here on, it counts as a start.
        let clock = Clock::start();
        let (kept, in_use) = match from_file {
            Some(site) => (Kept::open_uncounted(folder), Some(Arc::new(site))),
            None => {
                let mut kept = Kept::open(folder, world::machine());
                let site = kept.choose();
                (kept, site)
            }
        };
        let phones = kept.read_phones(clock.now().wall);
        let site = match &in_use {
            Some(site) => Arc::clone(site),
            None => {
                warn!("{NO_SITE}");
                // Until the server has brought one.
                Arc::new(Site::empty(DatabaseId::generate(&mut random()?)))
            }
        };
        let (revision, extensions) = (site.revision, site.extensions.len());
        info!(revision, extensions, "beginning with this site");
        let Opened {
            office,
            socket,
            ports,
        } = opened;
        let _inside = runtime.enter();
        let socket = UdpSocket::from_std(socket).map_err(StartError::System)?;
        let sip_settings = sip::Settings {
            office,
            // There is no setting for it yet, and nothing that needs it.
            public: None,
            local: settings.local.clone(),
            emergency_without_sign_in: settings.emergency_without_sign_in,
        };
        let sound_settings = ::sound::Settings {
            office: office.ip(),
            public: None,
            local: settings.local.clone(),
            ports: settings.sound_ports.clone().step_by(2).collect(),
        };
        Ok(Self {
            clock,
            rules: Exchange::new(
                settings.calls.clone(),
                Arc::clone(&site),
                Box::new(random()?),
            ),
            signalling: Sip::new(sip_settings, site, Box::new(random()?)),
            bridge: Sound::new(sound_settings, Box::new(random()?)),
            socket,
            ports,
            link: Link {
                path: settings.socket.clone(),
                user: server,
                journal: JournalId::generate(&mut random()?),
                site: in_use,
            },
            phones,
            kept,
            used: memory::used,
        })
    }
}

impl<R: Rules, S: Signalling, B: Bridge> Engine<R, S, B> {
    fn start(self, runtime: Runtime, goodbye: Duration) -> Result<Threads, StartError> {
        let (bell, rung) = bell();
        let [bell_for_sound, bell_for_link] = [bell.clone(), bell.clone()];
        let network_rung = Arc::new(Notify::new());
        let ring_network = Arc::clone(&network_rung);
        let waker = self.ports.waker();

        let (crowd, memory) = (Crowd::default(), Memory::default());
        let (to_exchange, from_network) = queue(&crowd, move || bell.ring());
        let (sound_to_exchange, from_sound) = queue(&crowd, move || bell_for_sound.ring());
        let (link_to_exchange, from_link) = queue(&crowd, move || bell_for_link.ring());
        let (to_network, network_orders) = queue(&crowd, move || ring_network.notify_one());
        let (to_sound, sound_orders) = queue(&crowd, move || {
            // It fails only if the thread is so far behind that it is awake anyway.
            let _ = waker.wake();
        });
        let (stop, stopped) = oneshot::channel();
        // The link ends when the exchange has ended, also by a panic.
        let (keep_link, end_link) = oneshot::channel();

        let exchange = ExchangeThread {
            rules: self.rules,
            clock: self.clock,
            rung,
            from_network,
            from_sound,
            from_link,
            to_network,
            to_sound,
            memory: memory.clone(),
        };
        let sound = SoundThread {
            bridge: self.bridge,
            clock: self.clock,
            ports: self.ports,
            orders: sound_orders,
            to_exchange: sound_to_exchange,
        };
        let (disk, disk_thread) = disk(self.kept, self.clock);
        let network = NetworkThread {
            signalling: self.signalling,
            clock: self.clock,
            socket: self.socket,
            rung: network_rung,
            orders: network_orders,
            to_exchange,
            crowd: crowd.clone(),
            goodbye,
            were_here: self.phones,
            disk: disk.clone(),
            state: network::State::default(),
        };
        let link = LinkThread {
            link: self.link,
            clock: self.clock,
            to_exchange: link_to_exchange,
            memory: memory.clone(),
            disk: disk.clone(),
        };
        let meter = Meter {
            memory,
            crowd,
            clock: self.clock,
            used: self.used,
        };
        let link_runtime = new_runtime()?;
        let mut threads = Threads::new(stop, meter, disk);
        threads.start("exchange", move |pulse| {
            let _keep_link: oneshot::Sender<()> = keep_link;
            exchange.run(pulse)
        })?;
        threads.start("link", move |pulse| {
            link.run(&link_runtime, end_link, pulse);
            Ok(())
        })?;
        threads.start("sound", move |pulse| sound.run(pulse))?;
        threads.start("network", move |pulse| {
            // If nobody can ask any more, that counts as asking.
            let stopped = async { stopped.await.unwrap_or_default() };
            runtime.block_on(network.run(stopped, pulse));
            Ok(())
        })?;
        threads.start_unwatched("disk", move || {
            disk_thread.run();
            Ok(())
        })?;
        Ok(threads)
    }
}

/// Looks after the threads and the memory. Ends when a thread hangs, and gives its name.
async fn look_after(watchdog: &mut Watchdog, meter: &Meter, every: Duration) -> &'static str {
    loop {
        // Counted from the last look, so that after a pause there are not several at once.
        time::sleep(every).await;
        meter.look();
        if let Some(thread) = watchdog.look() {
            return thread;
        }
    }
}

/// The threads that work. When one of them ends, the others end as well, because each of them
/// notices when the queue that it reads is over.
struct Threads {
    all: Vec<(&'static str, thread::JoinHandle<io::Result<()>>)>,
    stop: oneshot::Sender<()>,
    /// Each thread has a copy, and says so when it ends, also by a panic.
    end: mpsc::Sender<()>,
    ended: mpsc::Receiver<()>,
    watchdog: Watchdog,
    meter: Meter,
    disk: Disk,
}

struct SaysWhenItEnds(mpsc::Sender<()>);

impl Drop for SaysWhenItEnds {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

impl Threads {
    fn new(stop: oneshot::Sender<()>, meter: Meter, disk: Disk) -> Self {
        let (end, ended) = mpsc::channel(8);
        Self {
            all: Vec::new(),
            stop,
            end,
            ended,
            watchdog: Watchdog::default(),
            meter,
            disk,
        }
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

    /// Waits until it is asked to stop or a thread fails or hangs, and then until all threads have
    /// ended.
    async fn watch(
        self,
        mut asked: mpsc::Receiver<()>,
        patience: Patience,
    ) -> Result<(), EngineError> {
        let Self {
            all,
            stop,
            end,
            mut ended,
            mut watchdog,
            meter,
            disk,
        } = self;
        drop(end);
        // Nothing is logged from here on. If nobody reads the log, whoever writes to it waits for
        // ever, and this is the thread that has to notice it.
        let hung = tokio::select! {
            _ = asked.recv() => {
                // Now, because Docker may kill it before it has ended.
                disk.end();
                None
            }
            // The others follow.
            _ = ended.recv() => None,
            thread = look_after(&mut watchdog, &meter, patience.look_every) => Some(thread),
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
