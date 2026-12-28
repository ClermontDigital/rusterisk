//! Passes on what a client and the engine or the server say to each other.
//!
//! Nothing is kept here that the other side has not taken. What a client has sent lies in
//! `rustls` once, and no more is read from the client until the engine or the server has taken
//! it. What goes to a client waits in `rustls` once, and no more is taken from the engine or the
//! server until the kernel has it. So whoever is slow makes the other side wait, and the front
//! holds one piece of at most 16 KB each way.
//!
//! And however much waits for one connection, it passes on only so much at a time, each way.
//! Then the other connections have their turn, and the thread looks at its clock.
//!
//! When one side ends, what waits for the other one is still sent, for a while. So a server
//! that answers before it has read a whole question, and ends, has its answer passed on. But a
//! desk phone that the engine has closed gives its place back whether it has taken what was
//! sent to it or not: at once when nothing waits for it, and within a second when a piece
//! does. And a piece that waits for a desk phone has only so long. A browser that has ended
//! gives its place back at once: its connection to the server is closed with it, both ways.
//!
//! A client that could be told that this is the end, with everything that was for it in the
//! kernel, has ended in the ordinary way, and is given back to whoever called. Every other
//! connection is let go of here, and the kernel keeps nothing of it.

use std::{
    future::poll_fn,
    io,
    mem::MaybeUninit,
    os::fd::AsFd,
    pin::{Pin, pin},
    task::{Context, Poll},
};

use tokio::{
    io::{AsyncBufRead, AsyncRead, AsyncWrite, ReadBuf},
    net::UnixStream,
    time::{Instant, Sleep, sleep_until},
};

use crate::{
    Front,
    connection::Client,
    limits,
    places::Mark,
    settings::Role,
    tls::{End, end_of},
};

/// The way from the client to the engine or the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Up {
    /// What the client sends is passed on.
    Open,
    /// The client has ended, and the engine or the server is told so.
    Ending,
    /// The engine or the server has ended. What the client still sends has nobody to go to.
    Dropped,
    /// Nothing comes this way any more.
    Over,
}

/// The way from the engine or the server to the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Down {
    /// What the engine or the server sends is passed on.
    Open,
    /// The engine or the server has ended. What waits is sent, and the client is told so.
    Ending,
    /// Nothing goes this way any more.
    Over,
}

/// What one step on the way up has found.
enum Came {
    /// The engine or the server has taken so many bytes.
    Taken(usize),
    ClientEnded,
    ClientFailed(io::Error),
    /// The engine or the server takes nothing more.
    BackendEnded,
}

struct Passing<'a> {
    front: &'a Front,
    mark: &'a Mark,
    client: Client,
    backend: UnixStream,
    up: Up,
    down: Down,
    /// Whether the client has said anything since its handshake.
    heard: bool,
    /// When a byte last passed.
    last: Instant,
    /// When it is over at the latest, once one side has ended.
    until: Option<Instant>,
    /// Since when a piece waits for a desk phone that has not taken it.
    waits: Option<Instant>,
    /// The client has been told that this is the end, and the kernel has all that was for it.
    told: bool,
    /// The clock has to be set anew.
    set: bool,
    /// How much went each way since this connection last let the others go on.
    went_up: usize,
    went_down: usize,
}

/// Passes bytes on both ways until the connection ends, and says how it ended. Gives the
/// client back if it has ended in the ordinary way. `heard`: the client has said something
/// already, which the front has taken.
pub async fn pass(
    front: &Front,
    mark: &Mark,
    client: Client,
    backend: UnixStream,
    heard: bool,
) -> (End, Option<Client>) {
    let now = Instant::now();
    let mut passing = Passing {
        front,
        mark,
        client,
        backend,
        up: Up::Open,
        down: Down::Open,
        heard,
        last: now,
        until: None,
        waits: None,
        told: false,
        set: false,
        went_up: 0,
        went_down: 0,
    };
    let mut clock = pin!(sleep_until(now + front.numbers.silence));
    let end = poll_fn(|cx| passing.poll(cx, clock.as_mut())).await;
    (end, passing.told.then_some(passing.client))
}

/// Whether the other end of a socket has closed it, or takes and sends nothing more. The kernel
/// is asked, and no byte is taken from the socket for it. So this serves for any socket of a
/// connection, whatever waits in it.
#[cfg(target_os = "linux")]
fn has_ended(socket: &impl AsFd) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let ended = PollFlags::RDHUP | PollFlags::HUP | PollFlags::ERR;
    let mut asked = [PollFd::new(socket, PollFlags::RDHUP)];
    // Without waiting.
    let found = poll(&mut asked, Some(&Timespec::default()));
    found.is_ok() && asked.iter().any(|one| one.revents().intersects(ended))
}

/// Other systems are not asked. There the end is seen when the socket is read the next time.
#[cfg(not(target_os = "linux"))]
fn has_ended(_: &impl AsFd) -> bool {
    false
}

impl Passing<'_> {
    fn poll(&mut self, cx: &mut Context<'_>, mut clock: Pin<&mut Sleep>) -> Poll<End> {
        // A new round for this connection.
        (self.went_up, self.went_down) = (0, 0);
        loop {
            let before = (self.up, self.down);
            if let Some(end) = self.go_up(cx) {
                return Poll::Ready(end);
            }
            if let Some(end) = self.go_down(cx) {
                return Poll::Ready(end);
            }
            if (self.up, self.down) == (Up::Over, Down::Over) {
                return Poll::Ready(End::Closed);
            }
            if (self.up, self.down) != before {
                // What has changed on one way can let the other one go on.
                continue;
            }

            // Both ways wait. The clock says for how long at most.
            let now = Instant::now();
            if self.until.is_some_and(|until| now >= until) {
                return Poll::Ready(End::Closed);
            }
            let silent = self.last + self.front.numbers.silence;
            if now >= silent {
                return Poll::Ready(End::Silent);
            }
            let mut next = self.until.map_or(silent, |until| until.min(silent));
            if let Some(since) = self.waits {
                // The piece has only so long. And the clock comes soon, so that the engine is
                // asked again.
                let taken_by = since + limits::TAKING;
                if now >= taken_by {
                    return Poll::Ready(End::TooSlow);
                }
                next = next.min(taken_by).min(now + limits::ASKING);
            }
            // It is set anew only when it has run out, and not for every byte that passes.
            if self.set || clock.is_elapsed() {
                clock.as_mut().reset(next);
                self.set = false;
            }
            if clock.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
        }
    }

    /// Whether one way has passed on as much as a round allows. If so, the connection asks to
    /// be called again, which is after the others that have something to do.
    ///
    /// That bounds a round in bytes. Where the pieces are very small it is tokio that ends
    /// the round before: a task has only so many operations in one turn (128 in tokio 1.55), and
    /// is then told to wait, which comes to the same. So a connection must never be served
    /// inside `tokio::task::unconstrained`, which takes that bound away.
    fn rests(went: usize, cx: &mut Context<'_>) -> bool {
        if went < limits::ROUND_BYTES {
            return false;
        }
        cx.waker().wake_by_ref();
        true
    }

    fn passed(&mut self) {
        self.last = Instant::now();
        // For the one who decides which connection gives way.
        self.mark.passes(self.front.places.since());
    }

    /// One side has ended. What waits is still sent, but not for long.
    fn ends(&mut self) {
        if self.until.is_none() {
            self.until = Some(Instant::now() + limits::ENDING);
            self.set = true;
        }
    }

    /// What it is called when reading from the client fails.
    fn failed(&self, error: &io::Error) -> End {
        match end_of(error) {
            // A client may say only now that it does not take our certificate.
            (end, Some(refusal)) if !self.heard => {
                self.front.refused(refusal);
                end
            }
            (_, Some(_)) => End::Closed,
            (end, None) => end,
        }
    }

    /// A piece waits for a client that has not taken it. Behind desk phones, and for a phone
    /// among the pages that the engine has let in, the engine decides who stays. So the front
    /// asks whether the engine still holds the connection, each time that it comes here and
    /// within a second in any case, and the piece has a time of its own.
    fn piece_waits(&mut self, cx: &mut Context<'_>) -> Option<End> {
        if self.front.role != Role::Phones && !self.mark.is_kept() {
            return None;
        }
        if self.waits.is_none() {
            self.waits = Some(Instant::now());
            self.set = true;
        }
        // If nothing waits at the engine's end, the next thing that happens there calls this
        // connection. If something waits there, the clock does.
        let _ = self.backend.poll_read_ready(cx);
        if has_ended(&self.backend) {
            // The engine has ended it, perhaps because it threw a stranger out, and a stranger
            // shall not keep a place by not reading. The piece that waits does not arrive, so
            // the phone is not told the end either.
            return Some(End::Closed);
        }
        None
    }

    /// Tells the client that this is the end, as far as the kernel takes that now, and notes
    /// whether it took all of it.
    fn tell(&mut self, cx: &mut Context<'_>) {
        let told = Pin::new(&mut self.client).poll_shutdown(cx);
        self.told = matches!(told, Poll::Ready(Ok(())));
    }

    /// The engine or the server has said all that it had to say, and all of it has gone on.
    fn backend_ended(&mut self, cx: &mut Context<'_>) -> Option<End> {
        if self.front.role == Role::Phones || self.mark.is_kept() {
            // The engine has ended it, and the front does not wait for the client. The phone
            // is told the end, and has a moment to take that and what the engine said last.
            // Among the pages that holds for a phone that the engine has let in: nobody takes
            // its place here, so it must not have it for longer than the engine says.
            self.tell(cx);
            return Some(End::Closed);
        }
        self.down = Down::Ending;
        if self.up == Up::Open {
            self.up = Up::Dropped;
        }
        self.ends();
        None
    }

    /// Goes on from the client to the engine or the server as far as it can. Gives the end of
    /// the connection, if this was it.
    fn go_up(&mut self, cx: &mut Context<'_>) -> Option<End> {
        loop {
            match self.up {
                Up::Open => {
                    if Self::rests(self.went_up, cx) {
                        return None;
                    }
                    // What has come lies in `rustls` until the other side has taken it.
                    let came = match Pin::new(&mut self.client).poll_fill_buf(cx) {
                        Poll::Pending => return None,
                        Poll::Ready(Ok([])) => Came::ClientEnded,
                        Poll::Ready(Ok(bytes)) => {
                            match Pin::new(&mut self.backend).poll_write(cx, bytes) {
                                Poll::Pending => return None,
                                Poll::Ready(Ok(0) | Err(_)) => Came::BackendEnded,
                                Poll::Ready(Ok(taken)) => Came::Taken(taken),
                            }
                        }
                        // It has gone without saying so, as many do.
                        Poll::Ready(Err(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                            Came::ClientEnded
                        }
                        Poll::Ready(Err(error)) => Came::ClientFailed(error),
                    };
                    match came {
                        Came::Taken(taken) => {
                            Pin::new(&mut self.client).consume(taken);
                            self.heard = true;
                            self.went_up = self.went_up.saturating_add(taken);
                            self.passed();
                        }
                        Came::ClientEnded => {
                            if self.front.role == Role::Web {
                                // All that the client has sent has gone on. Behind pages its
                                // place counts until the server's side is closed too, so that
                                // side is closed now, both ways, and nothing more is waited for.
                                // The client is told that this is the end, if the kernel takes
                                // that now.
                                self.tell(cx);
                                return Some(End::Closed);
                            }
                            self.up = Up::Ending;
                            self.ends();
                        }
                        Came::ClientFailed(error) => return Some(self.failed(&error)),
                        Came::BackendEnded => {
                            // The engine or the server takes nothing more. Only this way is
                            // over: what was said before that end is still on the way down,
                            // and is passed on until that way ends by itself. So a phone that
                            // says something in the moment in which the engine ends still
                            // gets what the engine said last.
                            self.up = Up::Dropped;
                            self.ends();
                        }
                    }
                }
                Up::Ending => match Pin::new(&mut self.backend).poll_shutdown(cx) {
                    Poll::Pending => return None,
                    Poll::Ready(_) => self.up = Up::Over,
                },
                Up::Dropped => {
                    if Self::rests(self.went_up, cx) {
                        return None;
                    }
                    // Until the client has seen that it is over. Closing before that can cost
                    // it the last of what was sent to it.
                    let came = match Pin::new(&mut self.client).poll_fill_buf(cx) {
                        Poll::Pending => return None,
                        Poll::Ready(Ok([]) | Err(_)) => None,
                        Poll::Ready(Ok(bytes)) => Some(bytes.len()),
                    };
                    match came {
                        Some(dropped) => {
                            Pin::new(&mut self.client).consume(dropped);
                            self.went_up = self.went_up.saturating_add(dropped);
                        }
                        None => self.up = Up::Over,
                    }
                }
                Up::Over => return None,
            }
        }
    }

    /// Goes on from the engine or the server to the client as far as it can. Gives the end of
    /// the connection, if this was it.
    fn go_down(&mut self, cx: &mut Context<'_>) -> Option<End> {
        loop {
            match self.down {
                Down::Open => {
                    // The last piece first. No other one is taken while it waits.
                    if self.client.get_ref().1.wants_write() {
                        match Pin::new(&mut self.client).poll_flush(cx) {
                            Poll::Pending => return self.piece_waits(cx),
                            // The client has gone.
                            Poll::Ready(Err(_)) => return Some(End::Closed),
                            Poll::Ready(Ok(())) => {}
                        }
                    }
                    self.waits = None;
                    if Self::rests(self.went_down, cx) {
                        return None;
                    }
                    // A piece stands here only for the moment in which it goes into `rustls`.
                    let mut space = [MaybeUninit::<u8>::uninit(); limits::PIECE];
                    let mut piece = ReadBuf::uninit(&mut space);
                    match Pin::new(&mut self.backend).poll_read(cx, &mut piece) {
                        Poll::Pending => return None,
                        Poll::Ready(Ok(())) if !piece.filled().is_empty() => {}
                        Poll::Ready(_) => {
                            if let Some(end) = self.backend_ended(cx) {
                                return Some(end);
                            }
                            continue;
                        }
                    }
                    let piece = piece.filled();
                    match Pin::new(&mut self.client).poll_write(cx, piece) {
                        Poll::Ready(Ok(taken)) if taken == piece.len() => {
                            self.went_down = self.went_down.saturating_add(taken);
                            self.passed();
                        }
                        Poll::Ready(Err(_)) => return Some(End::Closed),
                        // `rustls` took nothing, though nothing of an earlier piece waited in
                        // it. When it is time for new keys, it changes them within this same
                        // call and then takes the piece. It cannot do so while the client is in
                        // the middle of a message of its own, which the rules of TLS forbid at
                        // that moment, and it has told the client so.
                        Poll::Pending => return Some(End::NotTls),
                        // It took a part. A piece leaves room for what `rustls` itself may put
                        // before it, so that is a fault of ours.
                        Poll::Ready(Ok(_)) => return Some(End::Fault),
                    }
                }
                Down::Ending => match Pin::new(&mut self.client).poll_shutdown(cx) {
                    Poll::Pending => return None,
                    Poll::Ready(told) => {
                        self.told = told.is_ok();
                        self.down = Down::Over;
                    }
                },
                Down::Over => return None,
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, SocketAddr, TcpStream},
        os::unix::net::UnixStream as Behind,
        path::PathBuf,
        sync::Arc,
        task::Waker,
        thread,
        time::Duration,
    };

    use rustix::net::sockopt;
    use rustls::{ClientConnection, Stream, pki_types::ServerName};
    use tokio::{net::TcpSocket, runtime, time::sleep};

    use super::*;
    use crate::{connection::greet, health, log::Log, tls::testing};

    /// Far longer than anything here takes. Reached only when a test fails.
    pub const LONG: Duration = Duration::from_secs(10);

    /// Everything that has arrived behind the front, without waiting for more.
    fn arrived(behind: &mut Behind) -> usize {
        let (mut all, mut some) = (0, vec![0; 64 * 1024]);
        loop {
            match behind.read(&mut some) {
                Ok(0) => return all,
                Ok(more) => all += more,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return all,
                Err(error) => panic!("{error}"),
            }
        }
    }

    /// Whether the other side has ended is seen without reading, and whatever waits to be
    /// read. What waits is still there afterwards. It is so for both kinds of socket that a
    /// connection has.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_end_of_the_other_side_is_seen_without_reading() {
        use std::net::{Shutdown, TcpListener};

        let waits = b"something that waits";
        let (mut ours, mut theirs) = Behind::pair().unwrap();
        assert!(!has_ended(&ours));
        theirs.write_all(waits).unwrap();
        assert!(!has_ended(&ours));
        // It says that it sends nothing more.
        theirs.shutdown(Shutdown::Write).unwrap();
        assert!(has_ended(&ours));
        let mut came = Vec::new();
        ours.read_to_end(&mut came).unwrap();
        assert_eq!(came, waits);

        // It closes, once with nothing left to read and once with something.
        for unread in [false, true] {
            let (mut ours, mut theirs) = Behind::pair().unwrap();
            theirs.write_all(waits).unwrap();
            if unread {
                ours.write_all(b"never read").unwrap();
            }
            assert!(!has_ended(&ours));
            drop(theirs);
            assert!(has_ended(&ours));
            let mut came = vec![0; waits.len()];
            ours.read_exact(&mut came).unwrap();
            assert_eq!(came, waits);
        }

        // A connection to a client is asked in the same way.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (ours, _) = listener.accept().unwrap();
        client.write_all(waits).unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(!has_ended(&ours));
        client.shutdown(Shutdown::Write).unwrap();
        let began = std::time::Instant::now();
        while !has_ended(&ours) {
            assert!(began.elapsed() < LONG, "the end of a client is not seen");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// What a client of these tests speaks through.
    pub type Speaks<'a> = Stream<'a, ClientConnection, TcpStream>;

    /// A front that leads nowhere.
    pub fn a_front(role: Role) -> Front {
        let tls = testing::tls(role, true, false);
        let log = Log::new(steady::Log::default());
        Front::new(role, PathBuf::from("/nowhere"), tls, log)
    }

    /// A client connects to the front and asks for the name of that front. After the handshake
    /// it does what it is told, in a thread of its own. Gives the front's end of the connection
    /// and that thread. The kernel keeps so much for the connection each way, if that is said.
    pub async fn greeted<T: Send + 'static>(
        front: &Front,
        keeps: Option<u32>,
        does: impl FnOnce(&mut Speaks<'_>) -> T + Send + 'static,
    ) -> (Client, thread::JoinHandle<T>) {
        let name = match front.role {
            Role::Phones => testing::PHONES_NAME,
            Role::Web => testing::NAME,
        };
        let socket = TcpSocket::new_v4().unwrap();
        if let Some(keeps) = keeps {
            socket.set_recv_buffer_size(keeps).unwrap();
            socket.set_send_buffer_size(keeps).unwrap();
        }
        let own = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        socket.bind(own).unwrap();
        let listener = socket.listen(1).unwrap();
        let at = listener.local_addr().unwrap();
        let thread = thread::spawn(move || {
            let mut tcp = TcpStream::connect(at).unwrap();
            let name = ServerName::try_from(name).unwrap();
            let config = Arc::new(health::config().unwrap());
            let mut connection = ClientConnection::new(config, name).unwrap();
            does(&mut Stream::new(&mut connection, &mut tcp))
        });
        let (tcp, _) = listener.accept().await.unwrap();
        let Ok((ours, _)) = greet(front, tcp, Instant::now() + LONG).await else {
            panic!("the handshake has failed");
        };
        (ours, thread)
    }

    /// A place for a connection from this machine.
    pub fn place(front: &Front) -> Arc<Mark> {
        let entered = front
            .places
            .enter(Ipv4Addr::LOCALHOST, std::time::Instant::now());
        let Ok((_, mark)) = entered else {
            panic!("there was no place");
        };
        mark
    }

    /// The engine says something and ends, and the kernel takes all of it. So the phone could
    /// be told that this is the end, and the connection is given back, as one that has ended in
    /// the ordinary way. Nobody has let go of it, and the phone gets what the engine said last.
    #[test]
    fn a_phone_that_was_told_the_end_is_given_back() {
        let front = a_front(Role::Phones);
        let (question, answer) = (b"a question", b"what the engine says last");
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(async {
            let (client, phone) = greeted(&front, None, move |tls| {
                tls.write_all(question).unwrap();
                // Until the front says that this is the end, as TLS has it.
                let mut came = Vec::new();
                tls.read_to_end(&mut came).unwrap();
                came
            })
            .await;
            let (backend, mut behind) = Behind::pair().unwrap();
            backend.set_nonblocking(true).unwrap();
            let backend = UnixStream::from_std(backend).unwrap();
            let mark = place(&front);
            let engine = thread::spawn(move || {
                let mut asked = vec![0; question.len()];
                behind.read_exact(&mut asked).unwrap();
                behind.write_all(answer).unwrap();
                // It ends here.
                asked
            });
            let (end, told) = pass(&front, &mark, client, backend, false).await;
            assert_eq!(end, End::Closed);
            assert!(told.is_some());
            assert_eq!(engine.join().unwrap(), question);
            assert_eq!(phone.join().unwrap(), answer);
        });
    }

    /// A phone that the engine has let in among the pages gives way to nobody. So it has its
    /// place for as long as the engine has it, and not until its client closes.
    #[test]
    fn a_phone_among_the_pages_ends_when_the_engine_does() {
        let front = a_front(Role::Web);
        let answer = b"what the engine says last";
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(async {
            let (over, is_over) = std::sync::mpsc::channel::<()>();
            let (client, phone) = greeted(&front, None, move |tls| {
                let mut came = vec![0; answer.len()];
                tls.read_exact(&mut came).unwrap();
                // It does not close by itself.
                let _ = is_over.recv_timeout(LONG);
                came
            })
            .await;
            let (backend, mut behind) = Behind::pair().unwrap();
            backend.set_nonblocking(true).unwrap();
            let backend = UnixStream::from_std(backend).unwrap();
            let began = std::time::Instant::now();
            let (id, mark) = front.places.enter(Ipv4Addr::LOCALHOST, began).unwrap();
            assert!(front.places.finish(id, 1).is_ok());
            front.places.keep(id);
            behind.write_all(answer).unwrap();
            drop(behind);
            let (end, told) = pass(&front, &mark, client, backend, true).await;
            assert_eq!(end, End::Closed);
            assert!(told.is_some());
            // Nobody has waited for the app to close.
            assert!(began.elapsed() < limits::ENDING / 2);
            over.send(()).unwrap();
            assert_eq!(phone.join().unwrap(), answer);
        });
    }

    /// Nor does it keep its place by not taking what the engine has sent it. Only Linux is
    /// asked whether the engine has ended while a piece waits, see `has_ended`.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_phone_among_the_pages_that_takes_nothing_ends_when_the_engine_does() {
        let front = a_front(Role::Web);
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(async {
            let (over, is_over) = std::sync::mpsc::channel::<()>();
            // The kernel keeps little on the way to it, so that a piece soon waits.
            let (client, phone) = greeted(&front, Some(4096), move |tls| {
                tls.flush().unwrap();
                // It reads nothing, and does not close by itself.
                let _ = is_over.recv_timeout(LONG);
            })
            .await;
            let (backend, mut behind) = Behind::pair().unwrap();
            backend.set_nonblocking(true).unwrap();
            let backend = UnixStream::from_std(backend).unwrap();
            let began = std::time::Instant::now();
            let (id, mark) = front.places.enter(Ipv4Addr::LOCALHOST, began).unwrap();
            assert!(front.places.finish(id, 1).is_ok());
            front.places.keep(id);
            // The engine sends more than anybody takes, and gives up after a second.
            let engine = thread::spawn(move || {
                let second = Some(Duration::from_secs(1));
                behind.set_write_timeout(second).unwrap();
                let all = behind.write_all(&vec![7; 4 * 1024 * 1024]);
                assert!(all.is_err(), "the phone has taken everything");
            });
            let (end, _) = pass(&front, &mark, client, backend, true).await;
            assert_eq!(end, End::Closed);
            assert!(began.elapsed() < limits::TAKING / 2);
            engine.join().unwrap();
            over.send(()).unwrap();
            phone.join().unwrap();
        });
    }

    /// The engine says its last words and ends, and the phone says something in the same
    /// moment. Both have happened before the front looks at the connection for the first time,
    /// so it finds what the phone said first, and that the engine takes nothing more. Gives
    /// how the connection ended, whether the phone was told the end, and what the phone got.
    fn as_the_engine_ends(last_words: Vec<u8>) -> (End, bool, io::Result<Vec<u8>>) {
        let front = a_front(Role::Phones);
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(async {
            let (said, has_said) = std::sync::mpsc::channel();
            // The kernel keeps much on both sides of the front, so that it takes all of the
            // last words at once, however fast the phone is.
            let much = 1024 * 1024;
            let (client, phone) = greeted(&front, Some(much), move |tls| {
                tls.write_all(b"one more question").unwrap();
                tls.flush().unwrap();
                said.send(()).unwrap();
                // Until the front says that this is the end, as TLS has it, or lets go.
                let mut came = Vec::new();
                tls.read_to_end(&mut came).map(|_| came)
            })
            .await;
            let (backend, mut behind) = Behind::pair().unwrap();
            let much = 1024 * 1024;
            sockopt::set_socket_send_buffer_size(&behind, much).unwrap();
            sockopt::set_socket_recv_buffer_size(&backend, much).unwrap();
            backend.set_nonblocking(true).unwrap();
            let backend = UnixStream::from_std(backend).unwrap();
            let mark = place(&front);
            behind.write_all(&last_words).unwrap();
            drop(behind);
            has_said.recv_timeout(LONG).unwrap();
            sleep(Duration::from_millis(300)).await;

            let (end, told) = pass(&front, &mark, client, backend, false).await;
            let told = told.is_some();
            (end, told, phone.join().unwrap())
        })
    }

    /// What the engine said last still goes to a phone that says something as the engine ends,
    /// before the phone is told the end.
    #[test]
    fn a_phone_that_says_something_as_the_engine_ends_gets_what_the_engine_said_last() {
        let last_words = b"what the engine says last".to_vec();
        let (end, told, came) = as_the_engine_ends(last_words.clone());
        assert_eq!((end, told), (End::Closed, true));
        assert_eq!(came.unwrap(), last_words);
    }

    /// The same when the engine said more than goes in one round. The way to the phone goes on
    /// in the next round, until it comes to the end of the engine by itself.
    #[test]
    fn what_the_engine_said_last_may_be_more_than_goes_in_one_round() {
        let last_words = vec![7; limits::ROUND_BYTES + 2 * limits::PIECE];
        let (end, told, came) = as_the_engine_ends(last_words.clone());
        assert_eq!((end, told), (End::Closed, true));
        let all = came.is_ok_and(|came| came == last_words);
        assert!(all, "the phone did not get all of it");
    }

    /// A client sends far more than one round takes, and all of it waits in the kernel. The
    /// connection passes on what a round allows, and asks to be called again.
    #[test]
    fn one_connection_passes_on_only_so_much_in_one_round() {
        let front = a_front(Role::Web);
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(async {
            // The kernel keeps much for this connection, so that it is the front that decides
            // how much goes on.
            let (client, sender) = greeted(&front, Some(1024 * 1024), |tls| {
                // Until the front has gone, which is long before it has taken all of this.
                let _ = tls.write_all(&vec![7; 4 * 1024 * 1024]);
            })
            .await;
            let (backend, mut behind) = Behind::pair().unwrap();
            // Behind the front the kernel keeps much as well. By itself it keeps less than
            // one round on some systems, and then it would not be the front that decides.
            let much = 1024 * 1024;
            sockopt::set_socket_send_buffer_size(&backend, much).unwrap();
            sockopt::set_socket_recv_buffer_size(&behind, much).unwrap();
            backend.set_nonblocking(true).unwrap();
            behind.set_nonblocking(true).unwrap();
            let backend = UnixStream::from_std(backend).unwrap();
            let mark = place(&front);
            let now = Instant::now();
            let mut passing = Passing {
                front: &front,
                mark: &mark,
                client,
                backend,
                up: Up::Open,
                down: Down::Open,
                heard: false,
                last: now,
                until: None,
                waits: None,
                told: false,
                set: false,
                went_up: 0,
                went_down: 0,
            };
            let mut clock = pin!(sleep_until(now + front.numbers.silence));
            let most = limits::ROUND_BYTES + limits::WAITING;
            for _ in 0..2 {
                // What the client sends piles up meanwhile.
                sleep(Duration::from_millis(500)).await;
                let mut cx = Context::from_waker(Waker::noop());
                assert!(passing.poll(&mut cx, clock.as_mut()).is_pending());
                let went = arrived(&mut behind);
                assert!(
                    (limits::ROUND_BYTES..most).contains(&went),
                    "{went} bytes in one round"
                );
            }
            drop(passing);
            sender.join().unwrap();
        });
    }
}
