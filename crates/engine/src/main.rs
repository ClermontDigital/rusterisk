//! Makes the calls. Gives `calls`, `sip` and `sound` their sockets, clock and threads.
//!
//! Three threads do the work. The network speaks SIP, the exchange decides about calls, and the
//! sound is passed on by a thread that does nothing else. They share nothing but queues.

mod complaints;
mod exchange;
mod network;
mod queue;
mod settings;
mod sound;
#[cfg(test)]
mod test_support;
mod world;

use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    process::ExitCode,
    sync::Arc,
    thread,
};

use crate::{
    exchange::{ExchangeThread, Rules, bell},
    network::{NetworkThread, Signalling},
    queue::queue,
    settings::{Settings, StartError},
    sound::{Bridge, Ports, SoundThread},
    world::{Clock, SystemRandom},
};
use ::sound::Sound;
use calls::Exchange;
use sip::Sip;
use thiserror::Error;
use tokio::{
    net::UdpSocket,
    runtime::{self, Runtime},
    signal::unix::{SignalKind, signal},
    sync::Notify,
};
use tracing::info;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Not through the log, which a setting can turn off.
            eprintln!("rusterisk-engine: {error}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, Error)]
enum EngineError {
    #[error("cannot start: {0}")]
    Start(#[from] StartError),
    #[error("the {thread} thread failed: {reason}")]
    Failed {
        thread: &'static str,
        reason: String,
    },
}

fn run() -> Result<(), EngineError> {
    let settings = Settings::from_env()?;
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_ansi(false))
        .with(settings.log.clone())
        .init();
    let runtime = runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(StartError::System)?;
    // Before anything else, so that a signal that comes during the start is not lost.
    let stop = {
        let _inside = runtime.enter();
        signals().map_err(StartError::System)?
    };
    let engine = Engine::open(&settings, &runtime)?;
    info!("ready for calls");
    engine.run(runtime, stop)
}

/// Ends when the system or a person asks the engine to stop.
fn signals() -> io::Result<impl Future<Output = ()> + Send + 'static> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        info!("stopping");
    })
}

/// Everything that is open and ready, before the threads begin.
struct Engine<R, S, B> {
    clock: Clock,
    rules: R,
    signalling: S,
    bridge: B,
    socket: UdpSocket,
    ports: Ports,
}

impl Engine<Exchange, Sip, Sound> {
    fn open(settings: &Settings, runtime: &Runtime) -> Result<Self, StartError> {
        let site = Arc::new(settings::read_site(&settings.site_file)?);
        let address = settings
            .address
            .map_or_else(settings::default_address, Ok)?;
        let office = SocketAddr::from((address, settings.phone_port));
        let listen = settings.listen.unwrap_or(address);
        settings::allow_open_files(settings.sound_ports.len())?;
        let (socket, ports) = open_ports(settings, listen, runtime)?;
        let random = || SystemRandom::new().map_err(StartError::System);
        info!(
            address = %office,
            %listen,
            revision = site.revision,
            extensions = site.extensions.len(),
            sound_ports = ?settings.sound_ports,
            "everything is open"
        );
        let sip_settings = sip::Settings {
            office,
            local: settings.local.clone(),
            emergency_without_sign_in: settings.emergency_without_sign_in,
        };
        let sound_settings = ::sound::Settings {
            office: address.into(),
            local: settings.local.clone(),
            ports: settings.sound_ports.clone().step_by(2).collect(),
        };
        Ok(Self {
            clock: Clock::start(),
            rules: Exchange::new(
                settings.calls.clone(),
                Arc::clone(&site),
                Box::new(random()?),
            ),
            signalling: Sip::new(sip_settings, site, Box::new(random()?)),
            bridge: Sound::new(sound_settings, Box::new(random()?)),
            socket,
            ports,
        })
    }
}

fn open_ports(
    settings: &Settings,
    listen: Ipv4Addr,
    runtime: &Runtime,
) -> Result<(UdpSocket, Ports), StartError> {
    let socket = settings::open_port(listen, settings.phone_port)?;
    let _inside = runtime.enter();
    let socket = UdpSocket::from_std(socket).map_err(StartError::System)?;
    Ok((socket, Ports::open(listen, settings.sound_ports.clone())?))
}

impl<R: Rules, S: Signalling, B: Bridge> Engine<R, S, B> {
    /// Works until `stop` ends, or until one of the threads fails. Then the others end as well,
    /// because each of them notices when the queue that it reads is over.
    fn run(
        self,
        runtime: Runtime,
        stop: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), EngineError> {
        let (bell, rung) = bell();
        let other_bell = bell.clone();
        let network_rung = Arc::new(Notify::new());
        let ring_network = Arc::clone(&network_rung);
        let waker = self.ports.waker()?;

        let (to_exchange, signals) = queue(move || bell.ring());
        let (sound_to_exchange, sounds) = queue(move || other_bell.ring());
        let (to_network, network_orders) = queue(move || ring_network.notify_one());
        let (to_sound, sound_orders) = queue(move || {
            // It fails only if the thread is so far behind that it is awake anyway.
            let _ = waker.wake();
        });

        let exchange = ExchangeThread {
            rules: self.rules,
            clock: self.clock,
            rung,
            signals,
            sounds,
            to_network,
            to_sound,
        };
        let sound = SoundThread {
            bridge: self.bridge,
            clock: self.clock,
            ports: self.ports,
            orders: sound_orders,
            to_exchange: sound_to_exchange,
        };
        let network = NetworkThread {
            signalling: self.signalling,
            clock: self.clock,
            socket: self.socket,
            rung: network_rung,
            orders: network_orders,
            to_exchange,
        };
        let threads = [
            Thread::start("exchange", move || {
                exchange.run();
                Ok(())
            })?,
            Thread::start("sound", move || sound.run())?,
            Thread::start("network", move || {
                runtime.block_on(network.run(stop));
                Ok(())
            })?,
        ];
        // Waits for all of them, and tells the first that failed.
        let ends = threads.map(Thread::end);
        ends.into_iter().collect()
    }
}

struct Thread {
    name: &'static str,
    handle: thread::JoinHandle<io::Result<()>>,
}

impl Thread {
    fn start(
        name: &'static str,
        work: impl FnOnce() -> io::Result<()> + Send + 'static,
    ) -> Result<Self, StartError> {
        let builder = thread::Builder::new().name(name.into());
        let handle = builder.spawn(work).map_err(StartError::System)?;
        Ok(Self { name, handle })
    }

    fn end(self) -> Result<(), EngineError> {
        let reason = match self.handle.join() {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(error)) => error.to_string(),
            // What it said is in the log already.
            Err(_) => "it panicked".into(),
        };
        let thread = self.name;
        Err(EngineError::Failed { thread, reason })
    }
}

#[cfg(test)]
mod tests;
