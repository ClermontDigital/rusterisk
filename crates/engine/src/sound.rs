//! The thread that passes sound on. It does nothing else, because sound must not wait.

use std::{
    collections::BTreeSet,
    io,
    net::{Ipv4Addr, SocketAddr},
    ops::RangeInclusive,
    time::Duration,
};

use mio::{Events, Interest, Poll, Token, Waker, net::UdpSocket};
use sound::{Out, Sound};
use tracing::{error, warn};
use types::{Now, SoundEvent, SoundOrder, limits::SOUND_PACKET_BYTES};

use crate::{
    complaints::Complaints,
    queue::{Receiver, Sender},
    settings::{StartError, open_port},
    world::Clock,
};

/// How many packets one port may have before all others get their turn.
const PACKETS_IN_A_ROW: usize = 8;
const ORDERS: Token = Token(usize::MAX);

/// `sound::Sound`, or what stands in for it in tests.
pub trait Bridge: Send + 'static {
    fn received(&mut self, now: Now, port: u16, from: SocketAddr, packet: &mut [u8], out: &mut Out);
    fn order(&mut self, now: Now, order: SoundOrder, out: &mut Out);
    fn due(&mut self, now: Now, out: &mut Out);
    fn next_due(&self) -> Option<Duration>;
}

impl Bridge for Sound {
    fn received(
        &mut self,
        now: Now,
        port: u16,
        from: SocketAddr,
        packet: &mut [u8],
        out: &mut Out,
    ) {
        Sound::received(self, now, port, from, packet, out);
    }

    fn order(&mut self, now: Now, order: SoundOrder, out: &mut Out) {
        Sound::order(self, now, order, out);
    }

    fn due(&mut self, now: Now, out: &mut Out) {
        Sound::due(self, now, out);
    }

    fn next_due(&self) -> Option<Duration> {
        Sound::next_due(self)
    }
}

/// All ports for sound. They are open from the start, so that none can be missing for a call to
/// emergency services.
pub struct Ports {
    poll: Poll,
    /// The place of a port in here is also its token.
    sockets: Vec<(u16, UdpSocket)>,
}

impl Ports {
    pub fn open(listen: Ipv4Addr, ports: RangeInclusive<u16>) -> Result<Self, StartError> {
        let poll = Poll::new().map_err(StartError::System)?;
        let mut sockets = Vec::with_capacity(ports.len());
        for (place, port) in ports.enumerate() {
            let mut socket = UdpSocket::from_std(open_port(listen, port)?);
            poll.registry()
                .register(&mut socket, Token(place), Interest::READABLE)
                .map_err(StartError::System)?;
            sockets.push((port, socket));
        }
        Ok(Self { poll, sockets })
    }

    /// Wakes the thread that has these ports.
    pub fn waker(&self) -> Result<Waker, StartError> {
        Waker::new(self.poll.registry(), ORDERS).map_err(StartError::System)
    }

    fn send(&self, port: u16, to: SocketAddr, packet: &[u8]) -> io::Result<()> {
        // They are in order, one after the other.
        let place = self.sockets.binary_search_by_key(&port, |(port, _)| *port);
        let socket = place.ok().and_then(|place| self.sockets.get(place));
        let Some((_, socket)) = socket else {
            return Err(io::Error::other("there is no such port"));
        };
        socket.send_to(packet, to).map(|_| ())
    }
}

pub struct SoundThread<B> {
    pub bridge: B,
    pub clock: Clock,
    pub ports: Ports,
    pub orders: Receiver<SoundOrder>,
    pub to_exchange: Sender<SoundEvent>,
}

impl<B: Bridge> SoundThread<B> {
    /// Ends when the exchange has ended.
    pub fn run(mut self) -> io::Result<()> {
        let mut events = Events::with_capacity(self.ports.sockets.len() + 1);
        let mut out = Out::default();
        let mut troubles = Troubles::default();
        // One byte more than allowed, to notice packets that are too long.
        let mut packet = [0; SOUND_PACKET_BYTES + 1];
        // The poll names a port once, when something comes. So the ports that were not read to
        // the end are kept here.
        let mut unread = BTreeSet::new();
        while !self.orders.is_over() {
            let due = self.bridge.next_due();
            let time = if unread.is_empty() {
                due.map(|due| self.clock.until(due))
            } else {
                Some(Duration::ZERO)
            };
            if let Err(error) = self.ports.poll.poll(&mut events, time)
                && error.kind() != io::ErrorKind::Interrupted
            {
                return Err(error);
            }
            let named = events.iter().map(|event| event.token());
            unread.extend(named.filter(|token| *token != ORDERS));
            while let Some(order) = self.orders.next() {
                self.bridge.order(self.clock.now(), order, &mut out);
                self.pass_on(&mut out, &mut troubles);
            }
            unread.retain(|token| self.read(*token, &mut packet, &mut out, &mut troubles));
            if due.is_some_and(|due| self.clock.until(due).is_zero()) {
                self.bridge.due(self.clock.now(), &mut out);
                self.pass_on(&mut out, &mut troubles);
            }
        }
        Ok(())
    }

    /// Whether there may be more to read.
    fn read(
        &mut self,
        token: Token,
        packet: &mut [u8],
        out: &mut Out,
        troubles: &mut Troubles,
    ) -> bool {
        for _ in 0..PACKETS_IN_A_ROW {
            let Some((port, socket)) = self.ports.sockets.get(token.0) else {
                return false;
            };
            match socket.recv_from(packet) {
                Ok((length, _)) if length > SOUND_PACKET_BYTES => {}
                Ok((length, from)) => {
                    let packet = packet.get_mut(..length).unwrap_or_default();
                    let now = self.clock.now();
                    self.bridge.received(now, *port, from, packet, out);
                    self.pass_on(out, troubles);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return false,
                Err(error) => {
                    if let Some(unsaid) = troubles.reading.add(self.clock.now().since_start) {
                        warn!(unsaid, port, %error, "sound could not be read");
                    }
                }
            }
        }
        true
    }

    fn pass_on(&self, out: &mut Out, troubles: &mut Troubles) {
        for (port, to, packet) in out.packets.drain(..) {
            // Sound that comes late is worth nothing, so nothing waits here.
            if let Err(error) = self.ports.send(port, to, &packet)
                && let Some(unsaid) = troubles.sending.add(self.clock.now().since_start)
            {
                warn!(unsaid, port, %error, "sound could not be sent");
            }
        }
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
    }
}

#[derive(Default)]
struct Troubles {
    queue: Complaints,
    reading: Complaints,
    sending: Complaints,
}
