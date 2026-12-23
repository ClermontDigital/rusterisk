//! All three threads together, with stand-ins for what they carry.

use std::time::{Duration, Instant};

use calls::{Input, Output};
use sip::Path;
use tokio::sync::oneshot;
use types::{Cause, Gone, Lane, Now, SignalEvent, SignalOrder, SoundEvent, SoundOrder};

use super::*;
use crate::test_support::{HERE, LONG, free_ports, hear, leg, phone};

/// Who panics when a message comes by.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    Exchange,
    Sound,
    Network,
}

/// A message goes from the network to the exchange, to the sound, back to the exchange and out
/// through the network.
struct StandIn {
    fault: Fault,
    asker: Option<Path>,
}

impl StandIn {
    fn new(fault: Fault) -> Self {
        let asker = None;
        Self { fault, asker }
    }

    fn passes(&self, here: Fault) {
        assert!(self.fault != here, "on purpose");
    }
}

impl Signalling for StandIn {
    fn received(&mut self, _: Now, path: Path, _: &[u8], out: &mut sip::Out) {
        self.asker = Some(path);
        let (leg, why) = (leg(Lane::Emergency, 1), Gone::HungUp);
        out.events.push(SignalEvent::Gone { leg, why });
    }

    fn order(&mut self, _: Now, _: SignalOrder, out: &mut sip::Out) {
        self.passes(Fault::Network);
        out.packets.push((self.asker.unwrap(), b"back".into()));
    }

    fn due(&mut self, _: Now, _: &mut sip::Out) {}

    fn next_due(&self) -> Option<Duration> {
        None
    }
}

impl Rules for StandIn {
    fn handle(&mut self, _: Now, input: Input, out: &mut Vec<Output>) {
        self.passes(Fault::Exchange);
        let leg = leg(Lane::Emergency, 1);
        out.push(match input {
            Input::Signal(_) => Output::Sound(SoundOrder::Close { leg }),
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
        self.passes(Fault::Sound);
        let leg = leg(Lane::Emergency, 1);
        out.events.push(SoundEvent::Failed { leg });
    }

    fn due(&mut self, _: Now, _: &mut ::sound::Out) {}

    fn next_due(&self) -> Option<Duration> {
        None
    }
}

struct Running {
    address: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    engine: thread::JoinHandle<Result<(), EngineError>>,
}

fn start(fault: Fault) -> Running {
    let runtime = runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let socket = runtime.block_on(UdpSocket::bind((HERE, 0))).unwrap();
    let address = socket.local_addr().unwrap();
    let engine = Engine {
        clock: Clock::start(),
        rules: StandIn::new(fault),
        signalling: StandIn::new(fault),
        bridge: StandIn::new(fault),
        socket,
        ports: free_ports(2).0,
    };
    let (stop, stopped) = oneshot::channel();
    let stopped = async {
        let _ = stopped.await;
    };
    let engine = thread::spawn(move || engine.run(runtime, stopped));
    Running {
        address,
        stop: Some(stop),
        engine,
    }
}

impl Running {
    /// It must end soon, and not only when the test is killed.
    fn end(self) -> Result<(), EngineError> {
        let start = Instant::now();
        while !self.engine.is_finished() {
            assert!(start.elapsed() < LONG, "the engine does not end");
            thread::sleep(Duration::from_millis(1));
        }
        self.engine.join().unwrap()
    }
}

#[test]
fn a_message_goes_through_all_threads_and_the_engine_stops_when_asked() {
    let mut running = start(Fault::None);
    let (phone, _) = phone();
    for _ in 0..20 {
        phone.send_to(b"x", running.address).unwrap();
        assert_eq!(hear(&phone), (b"back".into(), running.address));
    }
    assert!(!running.engine.is_finished());
    running.stop.take().unwrap().send(()).unwrap();
    running.end().unwrap();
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
        let error = running.end().unwrap_err().to_string();
        assert_eq!(error, format!("the {name} thread failed: it panicked"));
    }
}
