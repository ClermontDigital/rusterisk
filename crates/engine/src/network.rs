//! The thread that speaks SIP with phones.

use std::{io, net::SocketAddr, pin::pin, sync::Arc, time::Duration};

use sip::{Out, Path, Sip};
use tokio::{net::UdpSocket, sync::Notify, time};
use tracing::{error, warn};
use types::{Now, SignalEvent, SignalOrder, limits::SIP_BYTES_UDP};

use crate::{
    complaints::Complaints,
    queue::{Receiver, Sender},
    world::Clock,
};

/// How many messages are read before orders and timers get their turn again.
const PACKETS_IN_A_ROW: usize = 64;

/// `sip::Sip`, or what stands in for it in tests.
pub trait Signalling: Send + 'static {
    fn received(&mut self, now: Now, path: Path, bytes: &[u8], out: &mut Out);
    fn order(&mut self, now: Now, order: SignalOrder, out: &mut Out);
    fn due(&mut self, now: Now, out: &mut Out);
    fn next_due(&self) -> Option<Duration>;
}

impl Signalling for Sip {
    fn received(&mut self, now: Now, path: Path, bytes: &[u8], out: &mut Out) {
        Sip::received(self, now, path, bytes, out);
    }

    fn order(&mut self, now: Now, order: SignalOrder, out: &mut Out) {
        Sip::order(self, now, order, out);
    }

    fn due(&mut self, now: Now, out: &mut Out) {
        Sip::due(self, now, out);
    }

    fn next_due(&self) -> Option<Duration> {
        Sip::next_due(self)
    }
}

pub struct NetworkThread<S> {
    pub signalling: S,
    pub clock: Clock,
    pub socket: UdpSocket,
    /// Rings when there is an order, or when the exchange has ended.
    pub rung: Arc<Notify>,
    pub orders: Receiver<SignalOrder>,
    pub to_exchange: Sender<SignalEvent>,
}

impl<S: Signalling> NetworkThread<S> {
    /// Ends when `stop` does, or when the exchange has ended.
    pub async fn run(mut self, stop: impl Future<Output = ()>) {
        let mut stop = pin!(stop);
        let mut out = Out::default();
        let mut troubles = Troubles::default();
        // One byte more than allowed, so that `Sip` sees which messages are too long.
        let mut bytes = vec![0; SIP_BYTES_UDP + 1];
        while !self.orders.is_over() {
            let due = self.signalling.next_due();
            tokio::select! {
                biased;
                () = &mut stop => break,
                () = self.rung.notified() => {}
                () = wait(due.map(|due| self.clock.until(due))) => {}
                // What is wrong with the socket shows when it is read.
                _ = self.socket.readable() => {}
            }
            while let Some(order) = self.orders.next() {
                self.signalling.order(self.clock.now(), order, &mut out);
                self.pass_on(&mut out, &mut troubles);
            }
            self.read(&mut bytes, &mut out, &mut troubles);
            if due.is_some_and(|due| self.clock.until(due).is_zero()) {
                self.signalling.due(self.clock.now(), &mut out);
                self.pass_on(&mut out, &mut troubles);
            }
        }
    }

    fn read(&mut self, bytes: &mut [u8], out: &mut Out, troubles: &mut Troubles) {
        for _ in 0..PACKETS_IN_A_ROW {
            match self.socket.try_recv_from(bytes) {
                Ok((length, remote)) => {
                    let path = Path::Udp { socket: 0, remote };
                    let packet = bytes.get(..length).unwrap_or_default();
                    self.signalling
                        .received(self.clock.now(), path, packet, out);
                    self.pass_on(out, troubles);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) => {
                    if let Some(unsaid) = troubles.reading.add(self.clock.now().since_start) {
                        warn!(unsaid, %error, "a message could not be read");
                    }
                    return;
                }
            }
        }
    }

    fn pass_on(&self, out: &mut Out, troubles: &mut Troubles) {
        for event in out.events.drain(..) {
            if self.to_exchange.send(event).is_err()
                && let Some(unsaid) = troubles.queue.add(self.clock.now().since_start)
            {
                error!(
                    unsaid,
                    "an event for the exchange did not fit into the queue and is lost"
                );
            }
        }
        for (path, packet) in out.packets.drain(..) {
            // A phone or `Sip` repeats what gets lost, so nothing waits here.
            if let Err(error) = self.send(path, &packet)
                && let Some(unsaid) = troubles.sending.add(self.clock.now().since_start)
            {
                warn!(unsaid, %error, "a message could not be sent");
            }
        }
        for connection in out.close.drain(..) {
            error!(connection, "there is no such connection to close");
        }
    }

    fn send(&self, path: Path, packet: &[u8]) -> io::Result<()> {
        let remote: SocketAddr = match path {
            Path::Udp { socket: 0, remote } => remote,
            Path::Udp { .. } | Path::App { .. } => {
                return Err(io::Error::other("there is no such way"));
            }
        };
        self.socket.try_send_to(packet, remote).map(|_| ())
    }
}

#[derive(Default)]
struct Troubles {
    queue: Complaints,
    reading: Complaints,
    sending: Complaints,
}

async fn wait(time: Option<Duration>) {
    match time {
        Some(time) => time::sleep(time).await,
        None => std::future::pending().await,
    }
}
