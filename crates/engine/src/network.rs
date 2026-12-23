//! The thread that speaks SIP with phones.

use std::{io, net::SocketAddr, pin::pin, sync::Arc, time::Duration};

use calls::Input;
use sip::{Out, Path, Sip};
use tokio::{net::UdpSocket, sync::Notify, time};
use tracing::{error, warn};
use types::{Now, SignalOrder, limits::SIP_BYTES_UDP};

use crate::{
    complaints::Complaints,
    queue::{Receiver, Sender},
    world::Clock,
};

/// How many messages are read before orders and timers get their turn again.
const PACKETS_IN_A_ROW: usize = 64;
/// How long phones have to hear that their calls have ended, when the engine stops. It is enough
/// for one repeat.
pub const GOODBYE: Duration = Duration::from_secs(1);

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
    pub to_exchange: Sender<Input>,
    /// `GOODBYE`, except in tests.
    pub goodbye: Duration,
}

impl<S: Signalling> NetworkThread<S> {
    /// Ends when the exchange has ended. Once `stop` has ended, the exchange ends all calls, and
    /// this goes on until the phones know it.
    pub async fn run(mut self, stop: impl Future<Output = ()>) {
        let mut stop = pin!(stop);
        // When this ends, counted from the start, once it was asked to stop.
        let mut end = None;
        let mut out = Out::default();
        let mut troubles = Troubles::default();
        // One byte more than allowed, so that `Sip` sees which messages are too long.
        let mut bytes = vec![0; SIP_BYTES_UDP + 1];
        while !self.orders.is_over() && !self.has_come(end) {
            let due = self.signalling.next_due();
            let next = [due, end].into_iter().flatten().min();
            tokio::select! {
                biased;
                () = &mut stop, if end.is_none() => {
                    // If there is no room for it, the exchange hangs and cannot end calls anyway.
                    let _ = self.to_exchange.send(Input::Stop);
                    end = Some(self.clock.now().since_start.saturating_add(self.goodbye));
                }
                () = self.rung.notified() => {}
                () = wait(next.map(|next| self.clock.until(next))) => {}
                // What is wrong with the socket shows when it is read.
                _ = self.socket.readable() => {}
            }
            while let Some(order) = self.orders.next() {
                self.signalling.order(self.clock.now(), order, &mut out);
                self.pass_on(&mut out, &mut troubles);
            }
            self.read(&mut bytes, &mut out, &mut troubles);
            if self.has_come(due) {
                self.signalling.due(self.clock.now(), &mut out);
                self.pass_on(&mut out, &mut troubles);
            }
        }
    }

    fn has_come(&self, time: Option<Duration>) -> bool {
        time.is_some_and(|time| self.clock.until(time).is_zero())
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
            if self.to_exchange.send(Input::Signal(event)).is_err()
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

#[cfg(test)]
mod tests {
    use types::{Cause, Gone, Lane, SignalEvent};

    use super::*;
    use crate::{
        queue::queue,
        test_support::{Diary, HERE, LONG, hear, leg, phone},
    };

    #[derive(Debug, PartialEq, Eq)]
    enum Told {
        Received(Path, usize),
        Order(u64),
        Due,
    }

    /// Answers each message with its length and an event. At the first one, it gives itself an
    /// order and a timer.
    struct StandIn {
        told: Diary<Told>,
        order_itself: Option<Sender<SignalOrder>>,
        due: Option<Duration>,
    }

    impl Signalling for StandIn {
        fn received(&mut self, now: Now, path: Path, bytes: &[u8], out: &mut Out) {
            self.told.add(Told::Received(path, bytes.len()));
            let answer = bytes.len().to_string();
            out.packets.push((path, answer.into()));
            let (leg, why) = (leg(Lane::Ordinary, 1), Gone::HungUp);
            out.events.push(SignalEvent::Gone { leg, why });
            if let Some(orders) = self.order_itself.take() {
                orders.send(order(Lane::Ordinary, 1)).unwrap();
                orders.send(order(Lane::Emergency, 2)).unwrap();
                self.due = Some(now.since_start);
            }
        }

        fn order(&mut self, _: Now, order: SignalOrder, _: &mut Out) {
            let SignalOrder::End { leg, .. } = order else {
                unreachable!()
            };
            self.told.add(Told::Order(leg.n));
        }

        fn due(&mut self, _: Now, _: &mut Out) {
            self.due = None;
            self.told.add(Told::Due);
        }

        fn next_due(&self) -> Option<Duration> {
            self.due
        }
    }

    fn order(lane: Lane, n: u64) -> SignalOrder {
        let why = Cause::HungUp;
        SignalOrder::End {
            leg: leg(lane, n),
            why,
        }
    }

    struct Bench {
        told: Diary<Told>,
        address: SocketAddr,
        events: Receiver<Input>,
        thread: NetworkThread<StandIn>,
    }

    /// With `orders`, the test keeps the exchange's end. Without, the stand-in has it until the
    /// first message comes.
    async fn bench(gives_itself_orders: bool) -> (Bench, Option<Sender<SignalOrder>>) {
        let rung = Arc::new(Notify::new());
        let ring = Arc::clone(&rung);
        let (order, orders) = queue(move || ring.notify_one());
        let (to_exchange, events) = queue(|| {});
        let socket = UdpSocket::bind((HERE, 0)).await.unwrap();
        let address = socket.local_addr().unwrap();
        let told = Diary::default();
        let (inside, outside) = if gives_itself_orders {
            (Some(order), None)
        } else {
            (None, Some(order))
        };
        let thread = NetworkThread {
            signalling: StandIn {
                told: told.clone(),
                order_itself: inside,
                due: None,
            },
            clock: Clock::start(),
            socket,
            rung,
            orders,
            to_exchange,
            goodbye: Duration::from_millis(40),
        };
        let bench = Bench {
            told,
            address,
            events,
            thread,
        };
        (bench, outside)
    }

    #[tokio::test]
    async fn messages_come_in_whole_and_answers_go_back() {
        let (bench, orders) = bench(false).await;
        let (phone, from) = phone();
        // The last two are too long, and `Sip` has to see that.
        let sent = [0, 1, SIP_BYTES_UDP, SIP_BYTES_UDP + 1, SIP_BYTES_UDP + 500];
        for length in sent {
            phone.send_to(&vec![b'x'; length], bench.address).unwrap();
        }
        let answers = tokio::task::spawn_blocking(move || {
            let answers = sent.map(|_| hear(&phone));
            drop(orders);
            answers
        });
        bench.thread.run(std::future::pending()).await;
        let expected = [0, 1, SIP_BYTES_UDP, SIP_BYTES_UDP + 1, SIP_BYTES_UDP + 1];
        let remote = from;
        let path = Path::Udp { socket: 0, remote };
        let told = expected.map(|length| Told::Received(path, length));
        assert_eq!(bench.told.take(), told);
        let answers = answers.await.unwrap();
        assert_eq!(
            answers,
            expected.map(|n| (n.to_string().into(), bench.address))
        );
        assert_eq!(std::iter::from_fn(|| bench.events.next()).count(), 5);
        assert!(bench.events.is_over());
    }

    #[tokio::test]
    async fn a_flood_of_messages_holds_up_neither_orders_nor_timers() {
        let (bench, _) = bench(true).await;
        let (phone, _) = phone();
        for _ in 0..150 {
            phone.send_to(b"x", bench.address).unwrap();
        }
        // The queue is over once both orders are taken, so the thread ends by itself.
        let run = bench.thread.run(std::future::pending());
        time::timeout(LONG, run).await.unwrap();
        let told = bench.told.take();
        let place = |entry| told.iter().position(|told| *told == entry).unwrap();
        assert_eq!(place(Told::Order(2)) + 1, place(Told::Order(1)));
        assert!(place(Told::Order(1)) <= PACKETS_IN_A_ROW + 2);
        assert!(place(Told::Due) <= 2 * PACKETS_IN_A_ROW + 3);
    }

    #[tokio::test]
    async fn a_timer_runs_without_any_message() {
        let (mut bench, orders) = bench(false).await;
        let due = Duration::from_millis(40);
        bench.thread.signalling.due = Some(due);
        let clock = bench.thread.clock;
        let run = bench.thread.run(std::future::pending());
        let told = bench.told.clone();
        let watch = async move {
            while told.0.lock().unwrap().is_empty() {
                time::sleep(Duration::from_millis(1)).await;
            }
            assert!(clock.now().since_start >= due);
            drop(orders);
        };
        time::timeout(LONG, async { tokio::join!(run, watch) })
            .await
            .unwrap();
        assert_eq!(bench.told.take(), [Told::Due]);
    }

    #[tokio::test]
    async fn it_ends_when_the_exchange_has_ended() {
        let (bench, orders) = bench(false).await;
        let end = async { drop(orders) };
        let run = bench.thread.run(std::future::pending());
        time::timeout(LONG, async { tokio::join!(run, end) })
            .await
            .unwrap();
        assert!(bench.events.is_over());
    }

    #[tokio::test]
    async fn when_asked_to_stop_it_tells_the_exchange_and_goes_on_for_a_moment() {
        let (bench, orders) = bench(false).await;
        let (clock, goodbye) = (bench.thread.clock, bench.thread.goodbye);
        let (phone, _) = phone();
        let (address, told, events) = (bench.address, bench.told, bench.events);
        let run = bench.thread.run(std::future::ready(()));
        let exchange = async {
            while events.next() != Some(Input::Stop) {
                time::sleep(Duration::from_millis(1)).await;
            }
            // The end of a call, and the answer of the phone to it.
            orders
                .as_ref()
                .unwrap()
                .send(order(Lane::Ordinary, 1))
                .unwrap();
            phone.send_to(b"x", address).unwrap();
        };
        time::timeout(LONG, async { tokio::join!(run, exchange) })
            .await
            .unwrap();
        assert!(clock.now().since_start >= goodbye);
        let told = told.take();
        assert_eq!(told.first(), Some(&Told::Order(1)));
        assert!(
            matches!(told.get(1..), Some([Told::Received(..)])),
            "{told:?}"
        );
    }
}
