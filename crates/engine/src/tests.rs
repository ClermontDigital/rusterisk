//! All threads together, with stand-ins for what they carry.

mod whole;

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use calls::{Input, Output};
use sip::Path;
use types::{
    Caller, Cause, DeviceId, Dialled, Gone, Lane, Now, SignalEvent, SignalOrder, SoundEvent,
    SoundOrder,
};

use super::*;
use crate::{
    exchange::STALL,
    test_support::{HERE, LONG, free_ports, hear, leg, own_user, phone},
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
}

impl StandIn {
    fn new(fault: Fault) -> Self {
        Self {
            fault,
            hangs: Arc::default(),
            asker: None,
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
                from: Caller::Stranger,
                address: HERE.into(),
                dialled: Dialled::parse(STALL).unwrap(),
                sdp: None,
            },
            _ => SignalEvent::Gone { leg, why },
        });
    }

    fn order(&mut self, _: Now, _: SignalOrder, out: &mut sip::Out) {
        self.passes(Fault::Network, Fault::NetworkHangs);
        out.packets.push((self.asker.unwrap(), b"back".into()));
    }

    fn due(&mut self, _: Now, _: &mut sip::Out) {}

    fn next_due(&self) -> Option<Duration> {
        None
    }

    fn site(&mut self, _: Now, _: Arc<Site>, _: &mut sip::Out) {}

    fn registered(&self, _: Now) -> Vec<DeviceId> {
        Vec::new()
    }

    fn busy(&mut self, _: bool) {}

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
}

/// The longest that the engine may take to end.
const LONGEST: Duration = Duration::from_millis(500);
/// Long enough for each thread to beat in between.
const LOOK: Duration = Duration::from_millis(600);

struct Running {
    address: SocketAddr,
    ask: mpsc::Sender<()>,
    hangs: Arc<AtomicBool>,
    engine: thread::JoinHandle<Result<(), EngineError>>,
}

fn start(fault: Fault) -> Running {
    let runtime = new_runtime().unwrap();
    let socket = runtime.block_on(UdpSocket::bind((HERE, 0))).unwrap();
    let address = socket.local_addr().unwrap();
    let stand_in = StandIn::new(fault);
    let hangs = Arc::clone(&stand_in.hangs);
    let folder = tempfile::TempDir::new().unwrap();
    let engine = Engine {
        clock: Clock::start(),
        rules: stand_in.clone(),
        signalling: stand_in.clone(),
        bridge: stand_in,
        socket,
        ports: free_ports(2).0,
        link: Link {
            path: folder.path().join("engine.sock"),
            user: own_user(),
            journal: JournalId::generate(&mut types::Repeatable::new(1)),
            site: None,
        },
    };
    let (ask, asked) = mpsc::channel(2);
    let engine = thread::spawn(move || {
        let _folder = folder;
        let threads = engine.start(runtime, LONG)?;
        let patience = Patience {
            look_every: LOOK,
            longest_end: LONGEST,
        };
        new_runtime()?.block_on(threads.watch(asked, patience))
    });
    Running {
        address,
        ask,
        hangs,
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

#[test]
fn a_message_goes_through_all_threads_and_the_engine_stops_when_asked() {
    let running = start(Fault::None);
    let (phone, _) = phone();
    for _ in 0..20 {
        phone.send_to(b"x", running.address).unwrap();
        assert_eq!(hear(&phone), (b"back".into(), running.address));
    }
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
        while !running.hangs.load(Ordering::SeqCst) {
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
