//! The thread that passes sound on. It does nothing else, because sound must not wait.

use std::{
    collections::BTreeSet,
    io,
    net::{Ipv4Addr, SocketAddr},
    ops::RangeInclusive,
    sync::Arc,
    time::Duration,
};

use calls::Input;
use mio::{Events, Interest, Poll, Token, Waker, net::UdpSocket};
use sound::{Out, Sound};
use tokio::sync::watch;
use tracing::{error, warn};
use types::{
    Now, SoundEvent, SoundOrder,
    limits::{APP_SOUND_PORT, SOUND_PACKET_BYTES},
};

use crate::{
    addresses::Addresses,
    complaints::Complaints,
    queue::{Full, Message, Receiver, Sender},
    settings::{Mark, StartError, mark, open_port},
    voicemail::Voicemail,
    watchdog::{self, Pulse},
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
    /// All that this machine has now.
    fn machine(&mut self, addresses: &Addresses);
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

    fn machine(&mut self, addresses: &Addresses) {
        Sound::machine(self, addresses.iter().copied());
    }
}

/// All ports for sound. They are open from the start, so that none can be missing for a call to
/// emergency services.
pub struct Ports {
    poll: Poll,
    /// Kept here too, because Linux forgets a call to wake up when the last owner goes.
    waker: Arc<Waker>,
    /// The place of a port in here is also its token. The last one is for the sound of all apps, and
    /// `Sound` knows it as `APP_SOUND_PORT`, whatever its number is.
    sockets: Vec<(u16, UdpSocket)>,
}

impl Ports {
    pub fn open(
        listen: Ipv4Addr,
        ports: RangeInclusive<u16>,
        app_port: u16,
    ) -> Result<Self, StartError> {
        let poll = Poll::new().map_err(StartError::System)?;
        let waker = Waker::new(poll.registry(), ORDERS).map_err(StartError::System)?;
        let mut sockets = Vec::with_capacity(ports.len() + 1);
        let all = ports.map(|port| (port, port));
        let all = all.chain([(APP_SOUND_PORT, app_port)]);
        for (place, (name, port)) in all.enumerate() {
            let mut socket = UdpSocket::from_std(open_port(listen, port)?);
            poll.registry()
                .register(&mut socket, Token(place), Interest::READABLE)
                .map_err(StartError::System)?;
            sockets.push((name, socket));
        }
        mark(sockets.iter().map(|(_, socket)| socket), Mark::Sound);
        Ok(Self {
            poll,
            waker: Arc::new(waker),
            sockets,
        })
    }

    /// Wakes the thread that has these ports.
    pub fn waker(&self) -> Arc<Waker> {
        Arc::clone(&self.waker)
    }

    fn send(&self, port: u16, to: SocketAddr, packet: &[u8]) -> io::Result<()> {
        let socket = self.sockets.split_last().and_then(|(apps, others)| {
            if port == APP_SOUND_PORT {
                return Some(apps);
            }
            // They are in order, one after the other.
            let place = others.binary_search_by_key(&port, |(port, _)| *port);
            others.get(place.ok()?)
        });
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
    pub to_exchange: Sender<Input>,
    pub addresses: watch::Receiver<Addresses>,
    pub voicemail: Voicemail,
}

impl<B: Bridge> SoundThread<B> {
    /// Ends when the exchange has ended.
    pub fn run(mut self, pulse: &Pulse) -> io::Result<()> {
        let mut events = Events::with_capacity(self.ports.sockets.len() + 1);
        let mut out = Out::default();
        let mut troubles = Troubles::default();
        // One byte more than allowed, to notice packets that are too long.
        let mut packet = [0; SOUND_PACKET_BYTES + 1];
        // The poll names a port once, when something comes. So the ports that were not read to
        // the end are kept here.
        let mut unread = BTreeSet::new();
        while !self.orders.is_over() {
            pulse.beat();
            // Before the first order, so that no line begins without them.
            if self.addresses.has_changed().unwrap_or_default() {
                self.bridge.machine(&self.addresses.borrow_and_update());
            }
            let due = self.bridge.next_due();
            let time = if unread.is_empty() {
                watchdog::wait(due.map(|due| self.clock.until(due)))
            } else {
                Duration::ZERO
            };
            if let Err(error) = self.ports.poll.poll(&mut events, Some(time))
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
        self.voicemail.sound(out.recorded.drain(..));
        for event in out.events.drain(..) {
            let Err(Full(event)) = self.to_exchange.send(Input::Sound(event)) else {
                continue;
            };
            if let Some(unsaid) = troubles.queue.add(self.clock.now().since_start) {
                error!(unsaid, "the queue to the exchange has no room for an event");
            }
            // A call can go on without knowing how a phone sounds.
            if let Input::Sound(SoundEvent::FirstSound { .. } | SoundEvent::Quiet { .. }) = event {
                continue;
            }
            // The exchange then ends the leg, here as well. For this there is always room.
            if let Some(leg) = event.leg().filter(|_| !event.is_ending()) {
                let failed = Input::Sound(SoundEvent::Failed { leg });
                let _ = self.to_exchange.send(failed);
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

#[cfg(test)]
mod tests {
    use types::Lane;

    use super::*;
    use crate::voicemail;
    use crate::{
        queue::{Crowd, queue},
        test_support::{Diary, HERE, LANES, free_ports, hear, leg, phone},
    };

    #[derive(Debug, PartialEq, Eq)]
    enum Told {
        Received(u16, SocketAddr, usize),
        Order(u64),
        Due,
        Machine(Addresses),
    }

    /// Sends each packet back from the port after the one it came to, with its first byte changed.
    struct StandIn {
        told: Diary<Told>,
        orders: Option<Sender<SoundOrder>>,
        /// Ends the thread after this many packets.
        most: usize,
        due: Option<Duration>,
    }

    impl Bridge for StandIn {
        fn received(
            &mut self,
            now: Now,
            port: u16,
            from: SocketAddr,
            packet: &mut [u8],
            out: &mut Out,
        ) {
            self.told.add(Told::Received(port, from, packet.len()));
            packet[0] = b'!';
            out.packets.push((port + 1, from, packet.to_vec()));
            let leg = leg(Lane::Ordinary, 1);
            out.events.push(SoundEvent::Failed { leg });
            self.most -= 1;
            if self.due.is_none() {
                self.due = Some(now.since_start);
                self.order_itself(1);
            }
            if self.most == 0 {
                self.orders = None;
            }
        }

        fn order(&mut self, _: Now, order: SoundOrder, _: &mut Out) {
            let SoundOrder::Close { leg } = order else {
                unreachable!()
            };
            self.told.add(Told::Order(leg.n));
        }

        fn due(&mut self, _: Now, _: &mut Out) {
            self.due = Some(Duration::MAX);
            self.told.add(Told::Due);
        }

        fn next_due(&self) -> Option<Duration> {
            self.due
        }

        fn machine(&mut self, addresses: &Addresses) {
            self.told.add(Told::Machine(addresses.clone()));
        }
    }

    impl StandIn {
        fn order_itself(&self, n: u64) {
            let leg = leg(Lane::Ordinary, n);
            let orders = self.orders.as_ref().unwrap();
            orders.send(SoundOrder::Close { leg }).unwrap();
        }
    }

    struct Bench {
        told: Diary<Told>,
        ports: RangeInclusive<u16>,
        events: Receiver<Input>,
        found: watch::Sender<Addresses>,
        thread: SoundThread<StandIn>,
    }

    /// The thread ends after `most` packets.
    fn bench(ports: u16, most: usize) -> Bench {
        let (open, ports) = free_ports(ports);
        let waker = open.waker();
        let crowd = Crowd::default();
        let (order, orders) = queue(&crowd, move || waker.wake().unwrap());
        let (to_exchange, events) = queue(&crowd, || {});
        let told = Diary::default();
        let (found, addresses) = watch::channel(Addresses::new());
        let thread = SoundThread {
            bridge: StandIn {
                told: told.clone(),
                orders: Some(order),
                most,
                due: None,
            },
            clock: Clock::start(),
            ports: open,
            orders,
            to_exchange,
            addresses,
            voicemail: voicemail::begin().0,
        };
        Bench {
            told,
            ports,
            events,
            found,
            thread,
        }
    }

    #[test]
    fn sound_comes_in_and_leaves_through_the_port_that_was_named() {
        let bench = bench(4, 3);
        let (phone, address) = phone();
        let second = bench.ports.start() + 2;
        let too_long = SOUND_PACKET_BYTES + 1;
        for length in [too_long, 1, too_long, 172, SOUND_PACKET_BYTES] {
            phone.send_to(&vec![b'x'; length], (HERE, second)).unwrap();
        }
        bench.thread.run(&Pulse::default()).unwrap();
        let received = bench.told.take().into_iter();
        let received = received.filter(|told| matches!(told, Told::Received(..)));
        // What is too long is dropped whole, and does not come in cut off.
        let expected = [1, 172, SOUND_PACKET_BYTES];
        assert_eq!(
            received.collect::<Vec<_>>(),
            expected.map(|length| Told::Received(second, address, length))
        );
        for length in expected {
            let (packet, from) = hear(&phone);
            assert_eq!((packet.len(), packet[0]), (length, b'!'));
            assert_eq!(from, (HERE, second + 1).into());
        }
        assert_eq!(std::iter::from_fn(|| bench.events.next()).count(), 3);
        assert!(bench.events.is_over());
    }

    /// `Sound` knows it by the usual number, also when a test has another one.
    #[test]
    fn the_sound_of_all_apps_has_a_port_of_its_own() {
        let bench = bench(4, 1);
        let app_port = bench.ports.end() + 1;
        let (app, address) = phone();
        app.send_to(b"x", (HERE, app_port)).unwrap();
        let ports = &bench.thread.ports;
        ports.send(APP_SOUND_PORT, address, b"for an app").unwrap();
        assert_eq!(hear(&app), (b"for an app".into(), (HERE, app_port).into()));
        for port in [*bench.ports.end(), *bench.ports.start()] {
            ports.send(port, address, b"from a leg").unwrap();
            assert_eq!(hear(&app), (b"from a leg".into(), (HERE, port).into()));
        }
        assert!(ports.send(app_port, address, b"x").is_err());
        bench.thread.run(&Pulse::default()).unwrap();
        let told = bench.told.take();
        assert!(told.contains(&Told::Received(APP_SOUND_PORT, address, 1)));
    }

    #[test]
    fn a_flood_at_one_port_holds_up_neither_another_port_nor_orders_nor_timers() {
        let bench = bench(4, 101);
        let (first, second) = (*bench.ports.start(), bench.ports.start() + 2);
        let (noisy, _) = phone();
        for _ in 0..100 {
            noisy.send_to(b"x", (HERE, first)).unwrap();
        }
        let (quiet, address) = phone();
        quiet.send_to(b"x", (HERE, second)).unwrap();
        bench.thread.run(&Pulse::default()).unwrap();
        let told = bench.told.take();
        let place = |entry| told.iter().position(|told| *told == entry).unwrap();
        // A few rounds, because the last packet may still be on its way when the first is read.
        let soon = 5 * PACKETS_IN_A_ROW;
        assert!(place(Told::Received(second, address, 1)) <= soon);
        assert!(place(Told::Order(1)) <= soon);
        assert!(place(Told::Due) <= soon);
        // The poll names a port only once, and still nothing was forgotten.
        assert_eq!(told.len(), 101 + 2);
    }

    #[test]
    fn what_does_not_fit_ends_its_leg() {
        for lane in LANES {
            let bench = bench(2, 1);
            let ready = |n| SoundEvent::Ready { leg: leg(lane, n) };
            let failed = |n| SoundEvent::Failed { leg: leg(lane, n) };
            let to_exchange = &bench.thread.to_exchange;
            while to_exchange.send(Input::Sound(ready(0))).is_ok() {}
            let since = Duration::ZERO;
            let mut out = Out {
                events: vec![
                    ready(5),
                    failed(6),
                    SoundEvent::FirstSound { leg: leg(lane, 7) },
                    SoundEvent::Quiet {
                        leg: leg(lane, 8),
                        since,
                    },
                ],
                ..Out::default()
            };
            bench.thread.pass_on(&mut out, &mut Troubles::default());
            let events = std::iter::from_fn(|| bench.events.next());
            let events: Vec<_> = events.filter(|e| *e != Input::Sound(ready(0))).collect();
            assert_eq!(events, [failed(5), failed(6)].map(Input::Sound));
        }
    }

    /// Otherwise a line could begin at an address that the bridge does not know as ours yet.
    #[test]
    fn it_knows_the_addresses_of_this_machine_before_anything_else() {
        let bench = bench(2, 1);
        bench.found.send([HERE.into()].into()).unwrap();
        bench.thread.bridge.order_itself(7);
        phone()
            .0
            .send_to(b"x", (HERE, *bench.ports.start()))
            .unwrap();
        bench.thread.run(&Pulse::default()).unwrap();
        let told = bench.told.take();
        assert_eq!(told[0], Told::Machine([HERE.into()].into()));
        let times = |told: &&Told| matches!(told, Told::Machine(_));
        assert_eq!(told.iter().filter(times).count(), 1);
    }

    #[test]
    fn it_ends_when_the_exchange_has_ended() {
        let mut bench = bench(2, usize::MAX);
        let orders = bench.thread.bridge.orders.take();
        let end = std::thread::spawn(move || drop(orders));
        bench.thread.run(&Pulse::default()).unwrap();
        end.join().unwrap();
        assert!(bench.events.is_over());
    }

    #[test]
    fn all_ports_are_marked() {
        let (open, _) = free_ports(4);
        let marks = open.sockets.iter();
        let marks = marks.map(|(_, socket)| socket2::SockRef::from(socket).tos_v4().unwrap());
        // With the one for apps.
        assert_eq!(marks.collect::<Vec<_>>(), [Mark::Sound as u32; 4 + 1]);
    }

    #[test]
    fn a_port_that_is_taken_is_named() {
        let (open, ports) = free_ports(4);
        let taken = ports.start() + 1;
        drop(open);
        let _taken = std::net::UdpSocket::bind((HERE, taken)).unwrap();
        let error = Ports::open(HERE, ports, 0).err().unwrap().to_string();
        let expected = format!("UDP port {taken} on 127.0.0.1 cannot be opened: ");
        assert!(error.starts_with(&expected), "{error}");
        assert!(error.contains("Another program uses it"), "{error}");
    }
}
