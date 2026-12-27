//! One connection, from the moment at which it has a place to its line in the log.

use std::{
    io::{self, IoSlice},
    net::SocketAddrV4,
    path::Path,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};

use preface::Preface;
use rustix::{io::Errno, net::sockopt};
use rustls::{ProtocolVersion, server::Acceptor};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf},
    net::{TcpStream, UnixStream},
    task::yield_now,
    time::{sleep, timeout_at},
};
use tokio_rustls::{LazyConfigAcceptor, server::TlsStream};

use crate::{
    Front, health,
    limits::{self, Numbers},
    opening::{Sorted, sort},
    passing::pass,
    places::{Finished, Mark},
    settings::Role,
    tls::{Answer, End, TooMuch, end_of},
};

/// A record of TLS begins with its kind, its version and its length.
const HEAD: usize = 5;

/// Where the records end in what a client sends, as far as their lengths say.
#[derive(Debug, Default)]
struct Records {
    head: [u8; HEAD],
    /// How much of the head has come.
    have: usize,
    /// How much of what follows the head has not come yet.
    body: usize,
}

impl Records {
    /// How many of the next bytes are of one kind: the rest of a head, or of what follows it.
    fn next(&self) -> usize {
        if self.have < HEAD {
            HEAD - self.have
        } else {
            self.body
        }
    }

    /// Takes note of bytes that have come, never more than `next` says. Gives whether a record
    /// has ended with them.
    fn came(&mut self, bytes: &[u8]) -> bool {
        if self.have < HEAD {
            let came = bytes.len().min(HEAD - self.have);
            for (place, byte) in self.head.iter_mut().skip(self.have).zip(bytes) {
                *place = *byte;
            }
            self.have += came;
            if self.have < HEAD {
                return false;
            }
            let [_, _, _, high, low] = self.head;
            self.body = usize::from(u16::from_be_bytes([high, low]));
        } else {
            self.body = self.body.saturating_sub(bytes.len());
        }
        if self.body > 0 {
            return false;
        }
        self.have = 0;
        true
    }
}

/// The connection of a client, which may send only so much until its handshake has ended.
///
/// Until then it gives what the client sends one record at a time, and after each record whoever
/// reads has to look at what it has got before more is taken. So nothing is taken for the
/// handshake that comes after it: a client may send its first words together with the end of
/// its handshake, and those are as long as it likes.
pub struct Counted {
    tcp: TcpStream,
    /// How many bytes it may still send. Nothing counts them once the handshake has ended.
    left: Option<usize>,
    records: Records,
    /// A record has ended, and nobody has looked at it yet.
    ended: bool,
}

impl Counted {
    fn new(tcp: TcpStream) -> Self {
        Self {
            tcp,
            left: Some(limits::HANDSHAKE_BYTES),
            records: Records::default(),
            ended: false,
        }
    }
}

impl AsyncRead for Counted {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let Some(left) = this.left else {
            return Pin::new(&mut this.tcp).poll_read(cx, buf);
        };
        if this.ended {
            // Whoever reads goes on at once if the handshake has not ended with that record.
            this.ended = false;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        if left == 0 {
            return Poll::Ready(Err(io::Error::other(TooMuch)));
        }
        // Never more than it may still send, so that the count is exact.
        let most = left.min(this.records.next()).min(buf.remaining());
        let mut some = ReadBuf::new(buf.initialize_unfilled_to(most));
        ready!(Pin::new(&mut this.tcp).poll_read(cx, &mut some))?;
        this.ended = this.records.came(some.filled());
        let read = some.filled().len();
        buf.advance(read);
        this.left = Some(left.saturating_sub(read));
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Counted {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().tcp).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().tcp).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().tcp).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().tcp).poll_shutdown(cx)
    }
}

/// A client whose handshake has ended.
pub type Client = TlsStream<Counted>;

/// A connection that has a place. However it ends, also by a fault of ours or because its place
/// went to somebody else, the place is given back and its line is written.
pub struct Visit {
    front: Arc<Front>,
    place: u64,
    mark: Arc<Mark>,
    peer: SocketAddrV4,
    began: Instant,
    tls: Option<preface::Tls>,
    end: End,
    /// It is the question whether the front is well, which comes from its own address.
    own: bool,
    /// What is left of a connection that has ended in the ordinary way.
    left: Option<std::net::TcpStream>,
}

impl Visit {
    pub fn new(
        front: Arc<Front>,
        place: u64,
        mark: Arc<Mark>,
        peer: SocketAddrV4,
        began: Instant,
    ) -> Self {
        Self {
            front,
            place,
            mark,
            peer,
            began,
            tls: None,
            // What it is, unless the connection gets as far as saying something else.
            end: End::Fault,
            own: health::own(peer),
            left: None,
        }
    }

    /// The connection has ended in the ordinary way: its client has been told that this is the
    /// end, and the kernel has everything that was for it. So it is not let go of yet. What
    /// the client has not confirmed has a moment more, outside the places.
    fn told(&mut self, client: Client) {
        let (counted, _) = client.into_inner();
        self.left = counted.tcp.into_std().ok();
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        let front = &self.front;
        front.places.leave(self.place);
        if let Some(left) = self.left.take() {
            front.leaving.keep(left, *self.peer.ip(), Instant::now());
        }
        if front.leaves() || self.own {
            // The front ends, and says once how many connections end with it. And the question
            // whether it is well comes all the time, so it has no line.
            return;
        }
        let end = if self.mark.pushed_out() {
            End::PushedOut
        } else {
            self.end
        };
        let lasted = self.began.elapsed();
        let word = end.word(front.role);
        front.log.connection(self.peer, self.tls, lasted, word);
    }
}

/// Everything about one connection.
pub async fn serve(mut visit: Visit, tcp: TcpStream) {
    let end = attend(&mut visit, tcp).await;
    visit.end = end;
}

/// A client that has gone without a word is noticed when it does not confirm what was sent.
#[cfg(target_os = "linux")]
fn notice_who_has_gone(tcp: &TcpStream, after: Duration) -> Result<(), Errno> {
    let after = u32::try_from(after.as_millis()).unwrap_or(u32::MAX);
    sockopt::set_tcp_user_timeout(tcp, after)
}

#[cfg(not(target_os = "linux"))]
fn notice_who_has_gone(_: &TcpStream, _: Duration) -> Result<(), Errno> {
    Ok(())
}

/// The client is told at once that the end of its handshake has arrived. The front gives no
/// tickets, so with the newer TLS it has nothing to send then that could carry this, and the
/// kernel would wait for 40 ms with it. A client that sends one piece at a time, as most do
/// unless they ask otherwise, would hold its first words back for as long.
#[cfg(target_os = "linux")]
fn confirm_at_once(tcp: &TcpStream) {
    let _ = sockopt::set_tcp_quickack(tcp, true);
}

#[cfg(not(target_os = "linux"))]
fn confirm_at_once(_: &TcpStream) {}

/// The engine or the server, if it takes the connection in time. Some desk phones wait for half
/// a minute after a try that failed, so a new client waits for a moment when the other side is
/// just starting.
pub async fn reach(socket: &Path) -> Option<UnixStream> {
    let until = tokio::time::Instant::now() + limits::AWAY;
    loop {
        match timeout_at(until, UnixStream::connect(socket)).await {
            Ok(Ok(backend)) => return Some(backend),
            Ok(Err(_)) => {}
            Err(_) => return None,
        }
        if tokio::time::Instant::now() + limits::AWAY_PAUSE >= until {
            return None;
        }
        sleep(limits::AWAY_PAUSE).await;
    }
}

/// Waits for a place behind the handshake, and says whether there is one. Only then is the
/// engine or the server reached. Where somebody else gives its place up, that place counts
/// until its holder has closed what it held behind the front, so there are never more
/// connections behind the front than it has places.
async fn place_behind(front: &Front, place: u64) -> bool {
    let until = tokio::time::Instant::now() + limits::GIVING_WAY;
    loop {
        match front.places.finish(place, front.places.since()) {
            Ok(Finished::Now) => return true,
            // The one that goes has its turn before this one asks again.
            Ok(Finished::Soon) if tokio::time::Instant::now() < until => yield_now().await,
            Ok(Finished::Soon) | Err(_) => return false,
        }
    }
}

/// How much waits in the kernel between the front and the engine or the server. Of a Unix
/// socket, the size for sending says how much waits for the other side, so the way back is for
/// the engine and the server to set: they ask for as much as the front asks for a client.
pub fn size(backend: &UnixStream, numbers: &Numbers) -> Result<(), Errno> {
    let there = sockopt::set_socket_send_buffer_size(backend, numbers.kernel_in);
    let back = sockopt::set_socket_recv_buffer_size(backend, numbers.kernel_out);
    there.and(back)
}

/// The handshake of a client, by the name that it asks for and within its time. Gives the
/// client and what it was answered, or how the connection has ended.
pub async fn greet(
    front: &Front,
    tcp: TcpStream,
    until: tokio::time::Instant,
) -> Result<(Client, Answer), End> {
    let hello = LazyConfigAcceptor::new(Acceptor::default(), Counted::new(tcp));
    let start = match timeout_at(until, hello).await {
        Err(_) => return Err(End::TooSlow),
        // Nothing of ours was shown yet, so nothing of ours was refused. An alert that comes
        // before a first message is no first message, and `rustls` says so.
        Ok(Err(error)) => return Err(end_of(&error).0),
        Ok(Ok(start)) => start,
    };
    // By the name that the client asks for, before anything is sent to it.
    let (config, answer) = front.tls().answer(&start.client_hello());
    let rest = start.into_stream_with(config, |tls| {
        // What goes to the client waits in `rustls`, and this is how much may wait there.
        tls.set_buffer_limit(Some(limits::WAITING));
    });
    let mut client = match (answer, timeout_at(until, rest).await) {
        // The client was told so, and has seen no certificate.
        (Answer::WrongName, _) => return Err(End::WrongName),
        (Answer::NoCertificate, _) => return Err(End::Fault),
        (_, Err(_)) => return Err(End::TooSlow),
        (_, Ok(Err(error))) => {
            let (end, refusal) = end_of(&error);
            if let Some(refusal) = refusal {
                front.refused(refusal);
            }
            return Err(end);
        }
        (_, Ok(Ok(client))) => client,
    };
    client.get_mut().0.left = None;
    confirm_at_once(&client.get_ref().0.tcp);
    Ok((client, answer))
}

async fn attend(visit: &mut Visit, tcp: TcpStream) -> End {
    let front = Arc::clone(&visit.front);
    // What a phone or a browser sends is small, and waits for nothing.
    let _ = tcp.set_nodelay(true);
    if let Err(error) = notice_who_has_gone(&tcp, front.numbers.user_timeout) {
        let what = "the time after which a client that has gone is noticed";
        front.kernel_refused(&front.no_time, what, error);
    }

    // The time counts from the moment at which the connection came.
    let until = tokio::time::Instant::from_std(visit.began) + limits::HANDSHAKE;
    let (mut client, answer) = match greet(&front, tcp, until).await {
        Ok(greeted) => greeted,
        Err(end) => return end,
    };
    let tls = match client.get_ref().1.protocol_version() {
        Some(ProtocolVersion::TLSv1_2) => preface::Tls::V1_2,
        Some(ProtocolVersion::TLSv1_3) => preface::Tls::V1_3,
        _ => return End::Fault,
    };
    visit.tls = Some(tls);
    if answer == Answer::Proof || visit.own {
        // The authority has seen what it came for, and so has the question whether the front is
        // well. Nothing is passed on behind a proof, and nothing from the front's own address.
        if let Ok(Ok(())) = timeout_at(until, client.shutdown()).await {
            visit.told(client);
        }
        return End::Closed;
    }

    if !place_behind(&front, visit.place).await {
        return End::TooMany;
    }
    let preface = Preface {
        client: visit.peer,
        tls,
    };
    // On the port for pages, the first words of a client say whether it wants to be a phone.
    let sorted = match front.apps.as_deref().filter(|_| front.role == Role::Web) {
        Some(apps) => sort(&front, apps, preface, &mut client).await,
        None => Sorted::Page,
    };
    let (backend, heard) = match sorted {
        Sorted::Phone(engine) => {
            // The engine has let it in, and decides from now on whether it stays: no stranger
            // who comes later takes this place.
            front.places.keep(visit.place);
            visit.mark.passes(front.places.since());
            (engine, true)
        }
        Sorted::Over(end, told) => {
            if told {
                visit.told(client);
            }
            return end;
        }
        Sorted::Page => {
            let Some(mut backend) = reach(&front.socket).await else {
                return End::Away;
            };
            if let Err(error) = size(&backend, front.numbers) {
                let what = "the size of what waits between it and the front";
                front.kernel_refused(&front.no_size, what, error);
            }
            // Who the client is, in one line. After it comes only what the client sends.
            if backend
                .write_all(preface::write(preface).as_bytes())
                .await
                .is_err()
            {
                return End::Away;
            }
            (backend, false)
        }
    };
    let (end, told) = pass(&front, &visit.mark, client, backend, heard).await;
    if let Some(client) = told {
        visit.told(client);
    }
    end
}

#[cfg(test)]
mod tests {
    use std::{future::pending, net::Ipv4Addr, path::PathBuf};

    use rustls::crypto::aws_lc_rs::default_provider;
    use tokio::runtime;

    use super::*;
    use crate::{
        certificates::Shown,
        log::Log,
        settings::Role,
        tls::{Tls, testing},
    };

    fn front() -> Arc<Front> {
        let nothing = Shown {
            certificate: None,
            proof: None,
        };
        let provider = Arc::new(default_provider());
        let tls = Tls::new(
            Role::Phones,
            "phones.pbx.example",
            None,
            &provider,
            &nothing,
        );
        let nowhere = PathBuf::from("/nowhere");
        let log = Log::new(steady::Log::default());
        Arc::new(Front::new(Role::Phones, nowhere, tls.unwrap(), log))
    }

    /// A connection that has just come and has its place.
    fn visit(front: &Arc<Front>, port: u16) -> Visit {
        let peer = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), port);
        let began = Instant::now();
        let (place, mark) = front.places.enter(*peer.ip(), began).unwrap();
        Visit::new(Arc::clone(front), place, mark, peer, began)
    }

    /// The kernel is told how long a client may leave unconfirmed what was sent to it, and
    /// has taken the number.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_kernel_knows_how_long_a_client_may_be_gone() {
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(async {
            let own = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
            let listener = tokio::net::TcpListener::bind(own).await.unwrap();
            let at = listener.local_addr().unwrap();
            let _client = TcpStream::connect(at).await.unwrap();
            let (tcp, _) = listener.accept().await.unwrap();
            for numbers in [&limits::PHONES, &limits::WEB] {
                assert_eq!(notice_who_has_gone(&tcp, numbers.user_timeout), Ok(()));
                let set = sockopt::tcp_user_timeout(&tcp).unwrap();
                assert_eq!(Duration::from_millis(set.into()), numbers.user_timeout);
            }
        });
    }

    #[test]
    fn records_end_where_their_lengths_say() {
        let mut records = Records::default();
        // A record of three bytes, one of none, and the beginning of a long one.
        let sent = [
            0x16, 3, 3, 0, 3, 7, 7, 7, 0x17, 3, 3, 0, 0, 0x17, 3, 3, 0x40, 0, 9,
        ];
        let (mut ends, mut at) = (Vec::new(), 0);
        while at < sent.len() {
            // Never more than is asked for, and here in pieces of two bytes at most.
            let some = records.next().min(2).min(sent.len() - at);
            assert!(some > 0);
            if records.came(&sent[at..at + some]) {
                ends.push(at + some);
            }
            at += some;
        }
        assert_eq!(ends, [8, 13]);
        assert_eq!(records.next(), 0x4000 - 1);
        // An end that comes in the middle of a record ends none.
        assert!(!records.came(&[]));
        assert_eq!(records.next(), 0x4000 - 1);
    }

    #[test]
    fn however_a_connection_ends_its_place_is_given_back() {
        let front = front();
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(async {
            // By a fault of ours, which ends this one connection and nothing else.
            let held = visit(&front, 1);
            assert_eq!(front.places.taken(), (1, 0));
            let task = tokio::spawn(async move {
                let held = held;
                assert_eq!(held.place, u64::MAX, "this fails, as a fault of ours would");
            });
            assert!(task.await.unwrap_err().is_panic());
            assert_eq!(front.places.taken(), (0, 0));

            // Because it is ended from outside, also before it has done anything.
            let held = visit(&front, 2);
            assert_eq!(front.places.taken(), (1, 0));
            let task = tokio::spawn(async move {
                let _held = held;
                pending::<()>().await;
            });
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            assert_eq!(front.places.taken(), (0, 0));

            // And after its handshake.
            let held = visit(&front, 3);
            assert_eq!(front.places.finish(held.place, 0), Ok(Finished::Now));
            assert_eq!(front.places.taken(), (0, 1));
            drop(held);
            assert_eq!(front.places.taken(), (0, 0));
        });
    }

    /// Behind pages every place is taken. A new connection has its place only when the one
    /// that goes for it has ended, and it reaches the server only then.
    #[test]
    fn a_new_page_waits_until_the_one_that_goes_for_it_has_ended() {
        let tls = testing::tls(Role::Web, false, false);
        let log = Log::new(steady::Log::default());
        let front = Arc::new(Front::new(Role::Web, PathBuf::from("/nowhere"), tls, log));
        let places = front.numbers.places;
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(async {
            let now = Instant::now();
            // From several addresses, because each has only so many handshakes in store.
            let mut held = Vec::new();
            for number in 0..places {
                let address = Ipv4Addr::new(192, 0, 2, u8::try_from(number / 50).unwrap());
                let (place, mark) = front.places.enter(address, now).unwrap();
                assert!(place_behind(&front, place).await);
                held.push((place, mark));
            }
            let new = Ipv4Addr::new(198, 51, 100, 1);
            let (place, _mark) = front.places.enter(new, now).unwrap();
            let waits = tokio::spawn({
                let front = Arc::clone(&front);
                async move { place_behind(&front, place).await }
            });
            // One of the others was told to go. A test has no connection that could end, so
            // it stays, and the new one waits.
            sleep(Duration::from_millis(100)).await;
            assert!(!waits.is_finished());
            let goes: Vec<u64> = held
                .iter()
                .filter(|(_, mark)| mark.pushed_out())
                .map(|(place, _)| *place)
                .collect();
            assert_eq!(goes.len(), 1);
            assert_eq!(front.places.taken(), (1, places));
            // It ends, and gives its place back as every connection does.
            front.places.leave(goes[0]);
            assert!(waits.await.unwrap());
            assert_eq!(front.places.taken(), (0, places));
        });
    }
}
