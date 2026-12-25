//! With a clock that only moves when nobody has anything to do.

use std::{
    os::unix::fs::MetadataExt,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

use axum::routing::get;
use rustix::{
    net::sockopt::socket_send_buffer_size,
    process::{Resource, Rlimit, getrlimit, setrlimit},
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::oneshot,
    task::JoinHandle,
    time::Instant,
};

use super::{
    listener::{Socket, WebUsers},
    *,
};
use crate::test_log::{Logged, capture};

const REQUEST: &str = "1 192.0.2.1 50000 1.3\nGET / HTTP/1.1\r\nHost: test\r\n\r\n";

struct Place {
    _dir: TempDir,
    path: PathBuf,
}

/// The front is whoever runs these tests.
fn open() -> (Place, Socket) {
    open_for(|front| WebUsers { front, own: 65_533 })
}

fn open_for(users: impl FnOnce(u32) -> WebUsers) -> (Place, Socket) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("web.sock");
    let here = std::fs::metadata(dir.path()).unwrap().uid();
    let socket = Socket::open(&path, users(here)).unwrap();
    (Place { _dir: dir, path }, socket)
}

impl Place {
    /// A server whose only answer has this many bytes.
    fn with(length: usize) -> Self {
        let (place, socket) = open();
        let app = Router::new().route("/", get(async move || vec![0_u8; length]));
        let forever = std::future::pending();
        tokio::spawn(serve(socket, app, HttpLimits::default(), forever));
        place
    }

    async fn ask(&self) -> UnixStream {
        let mut stream = UnixStream::connect(&self.path).await.unwrap();
        stream.write_all(REQUEST.as_bytes()).await.unwrap();
        stream
    }
}

/// Much more than the kernel keeps for one client.
const MUCH: usize = 1024 * 1024;

/// Reads 4 KB every 2 seconds until the end, and says how much it was.
async fn read_slowly(stream: &mut UnixStream) -> usize {
    let mut length = 0;
    loop {
        sleep(Duration::from_secs(2)).await;
        match stream.read(&mut [0; 4096]).await {
            Ok(0) | Err(_) => return length,
            Ok(more) => length += more,
        }
    }
}

#[tokio::test]
async fn it_replaces_an_old_socket_and_nothing_else() {
    let (place, old) = open();
    drop(old);
    let users = WebUsers::default();
    let _new = Socket::open(&place.path, users).unwrap();
    // The users of the front and of the server. Whoever may knock is another question.
    assert_eq!((users.front, users.own), (10_003, 10_001));
    let mode = std::fs::metadata(&place.path).unwrap().mode();
    assert_eq!(mode & 0o777, 0o666);

    std::fs::remove_file(&place.path).unwrap();
    std::fs::write(&place.path, "a file").unwrap();
    assert!(Socket::open(&place.path, users).is_err());
    assert_eq!(std::fs::read(&place.path).unwrap(), b"a file");
}

/// Goes wrong a few times first.
struct Unwell {
    socket: Socket,
    fails: AtomicU32,
}

impl Listener for Unwell {
    type Stream = UnixStream;

    async fn accept(&self) -> io::Result<(UnixStream, Peer)> {
        if self.fails.load(Ordering::Relaxed) > 0 {
            self.fails.fetch_sub(1, Ordering::Relaxed);
            return Err(io::Error::other("no more file handles"));
        }
        self.socket.accept().await
    }
}

#[tokio::test(start_paused = true)]
async fn it_soon_tries_again_when_it_cannot_accept() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let (place, socket) = open();
    let listener = Unwell {
        socket,
        fails: AtomicU32::new(10),
    };
    let app = Router::new().route("/", get(async || "here"));
    let forever = std::future::pending();
    tokio::spawn(serve(listener, app, HttpLimits::default(), forever));
    let start = Instant::now();
    let mut stream = place.ask().await;
    let mut answer = [0; 15];
    stream.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"HTTP/1.1 200 OK");
    let took = start.elapsed();
    assert!(took >= Duration::from_secs(1), "{took:?}");
    assert!(took < Duration::from_millis(1100), "{took:?}");
    // It can go on like this for hours.
    assert_eq!(logged.text().lines().count(), 1, "{}", logged.text());
}

/// Otherwise the kernel keeps more for each client that does not read.
#[tokio::test]
async fn the_kernel_keeps_little_for_a_slow_client() {
    let (place, socket) = open();
    let _client = place.ask().await;
    let (stream, peer) = socket.accept().await.unwrap();
    assert_eq!(peer, Peer::Front);
    let size = socket_send_buffer_size(&stream).unwrap();
    let most = 64 * 1024;
    assert_eq!(
        size,
        if cfg!(target_os = "linux") {
            most
        } else {
            most / 2
        }
    );
    // And that is really all.
    let mut taken = 0;
    stream.writable().await.unwrap();
    while let Ok(more) = stream.try_write(&[0; 100 * 1024]) {
        taken += more;
    }
    println!("The kernel takes {taken} bytes before the client has read any.");
    assert!((most / 4..=most).contains(&taken), "{taken}");
}

/// The log says that places have run out, and does not fill up with it.
#[tokio::test(start_paused = true)]
async fn the_log_says_when_every_place_is_taken() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let (place, socket) = open();
    let app = Router::new().route("/", get(async || "here"));
    let limits = HttpLimits {
        connections: 2,
        ..HttpLimits::default()
    };
    tokio::spawn(serve(socket, app, limits, std::future::pending()));
    let mut first = place.ask().await;
    first.read_exact(&mut [0; 15]).await.unwrap();
    assert_eq!(logged.text(), "");
    for _ in 0..3 {
        let mut second = place.ask().await;
        second.read_exact(&mut [0; 15]).await.unwrap();
    }
    let log = logged.text();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("every place for a connection is taken"));
}

/// The tests are only one user, so the front and this server's own commands have a socket each.
struct Both {
    front: Socket,
    own: Socket,
}

impl Listener for Both {
    type Stream = UnixStream;

    async fn accept(&self) -> io::Result<(UnixStream, Peer)> {
        tokio::select! {
            accepted = self.front.accept() => accepted,
            accepted = self.own.accept() => accepted,
        }
    }
}

/// Nothing took any time.
const AT_ONCE: Duration = Duration::from_millis(100);

/// A server with a page that takes 20 seconds, and the ways to it for the front and for the
/// server's own commands.
struct Office {
    front: Place,
    own: Place,
    stop: oneshot::Sender<()>,
    serves: JoinHandle<()>,
}

impl Office {
    fn with(limits: HttpLimits) -> Self {
        allow_open_files();
        let (front_place, front) = open();
        let (own_place, own) = open_for(|own| WebUsers { front: 65_533, own });
        let app = Router::new()
            .route("/", get(async || "here"))
            .route("/slow", get(async || sleep(Duration::from_secs(20)).await));
        let (stop, stopped) = oneshot::channel::<()>();
        let stopped = async move { drop(stopped.await) };
        Self {
            front: front_place,
            own: own_place,
            stop,
            serves: tokio::spawn(serve(Both { front, own }, app, limits, stopped)),
        }
    }

    /// A connection of the front that keeps its place for 20 seconds, whatever becomes of it: the
    /// next request has begun already.
    async fn is_busy(&self) -> UnixStream {
        let mut stream = UnixStream::connect(&self.front.path).await.unwrap();
        let request = REQUEST.replace("GET /", "GET /slow") + "G";
        stream.write_all(request.as_bytes()).await.unwrap();
        stream
    }
}

/// Both ends of each connection are here, and other tests run at the same time. Many systems allow
/// a program 1,024 open files, and some only 256, unless it asks.
fn allow_open_files() {
    const NEEDED: u64 = 4096;
    let Rlimit { current, maximum } = getrlimit(Resource::Nofile);
    if current.is_some_and(|current| current < NEEDED) {
        let current = Some(maximum.map_or(NEEDED, |maximum| maximum.min(NEEDED)));
        setrlimit(Resource::Nofile, Rlimit { current, maximum }).unwrap();
    }
}

/// Connections that have an answer and stay open.
async fn answered(place: &Place, count: usize) -> Vec<UnixStream> {
    let mut open = Vec::new();
    for _ in 0..count {
        let mut stream = place.ask().await;
        assert!(is_answered(&mut stream).await);
        open.push(stream);
    }
    open
}

async fn is_answered(stream: &mut UnixStream) -> bool {
    let mut answer = [0; 15];
    let answered = stream.read_exact(&mut answer).await;
    answered.is_ok() && &answer == b"HTTP/1.1 200 OK"
}

/// Without a word.
async fn is_closed(stream: &mut UnixStream) -> bool {
    stream.read(&mut [0]).await.unwrap_or_default() == 0
}

/// How many lines say that the front has too many.
fn lines(logged: &Logged) -> usize {
    let line = "closed a connection from the front";
    logged.text().matches(line).count()
}

#[tokio::test(start_paused = true)]
async fn a_connection_of_the_front_gets_the_place_of_one_that_ends_after_it_came() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let office = Office::with(HttpLimits::default());
    let mut open = answered(&office.front, 264).await;
    let start = Instant::now();
    // Whoever has got a place does not count among those that wait.
    for _ in 0..3 {
        let mut new = Vec::new();
        for _ in 0..100 {
            new.push(office.front.ask().await);
        }
        open.drain(..100);
        for stream in &mut new {
            assert!(is_answered(stream).await);
        }
        open.extend(new);
    }
    assert!(start.elapsed() < AT_ONCE, "{:?}", start.elapsed());
    assert_eq!(logged.text(), "");

    // By now each of them had to wait, and each has a place like any other.
    assert!(is_closed(&mut office.front.ask().await).await);
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(lines(&logged), 1, "{}", logged.text());
    let _own = answered(&office.own, 8).await;
    let log = logged.text();
    let full = "every place for a connection is taken";
    assert!(log.contains(full), "{log}");
}

/// Whatever the front does, and however many of its clients have gone again.
#[tokio::test(start_paused = true)]
async fn the_front_leaves_room_for_the_health_check() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let office = Office::with(HttpLimits::default());
    let mut busy = Vec::new();
    for _ in 0..264 {
        busy.push(office.is_busy().await);
    }
    sleep(Duration::from_millis(1)).await;
    assert_eq!(logged.text(), "");
    drop(busy);

    let start = Instant::now();
    let mut new = Vec::new();
    for _ in 0..200 {
        let mut stream = UnixStream::connect(&office.front.path).await.unwrap();
        let _ = stream.write_all(REQUEST.as_bytes()).await;
        new.push(stream);
    }
    for stream in &mut new[128..] {
        assert!(is_closed(stream).await);
    }
    // While the others wait.
    let own = answered(&office.own, 8).await;
    assert!(start.elapsed() < AT_ONCE, "{:?}", start.elapsed());
    for stream in &mut new[..128] {
        assert!(is_closed(stream).await);
        let took = start.elapsed();
        assert!(took >= Duration::from_secs(1), "{took:?}");
        assert!(took < Duration::from_secs(1) + AT_ONCE, "{took:?}");
    }
    assert_eq!(lines(&logged), 1, "{}", logged.text());

    // All the places come back, also those for waiting.
    drop((new, own));
    sleep(Duration::from_secs(20)).await;
    let start = Instant::now();
    let open = answered(&office.front, 264).await;
    drop(answered(&office.own, 8).await);
    let mut last = Vec::new();
    for _ in 0..128 {
        last.push(office.front.ask().await);
    }
    drop(open);
    for stream in &mut last {
        assert!(is_answered(stream).await);
    }
    assert!(start.elapsed() < AT_ONCE, "{:?}", start.elapsed());
}

/// It needs one of the front's places and one of them all, and does not wait a second for each.
#[tokio::test(start_paused = true)]
async fn a_connection_of_the_front_waits_a_second_in_all() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let office = Office::with(HttpLimits {
        connections: 3,
        for_front: 2,
        ..HttpLimits::default()
    });
    let mut open = answered(&office.front, 2).await;

    let start = Instant::now();
    let mut waits = office.front.ask().await;
    sleep(Duration::from_millis(1)).await;
    let _own = answered(&office.own, 1).await;
    sleep(Duration::from_millis(500)).await;
    // The server keeps this place for the next one that comes.
    open.pop();
    assert!(is_closed(&mut waits).await);
    let took = start.elapsed();
    assert!(took >= Duration::from_secs(1), "{took:?}");
    assert!(took < Duration::from_secs(1) + AT_ONCE, "{took:?}");
    assert_eq!(lines(&logged), 1, "{}", logged.text());
    answered(&office.front, 1).await;
}

/// The wait for a place is not taken from the time for the first line.
#[tokio::test(start_paused = true)]
async fn the_time_for_the_first_line_begins_with_the_place() {
    let office = Office::with(HttpLimits {
        for_front: 1,
        ..HttpLimits::default()
    });
    let first = answered(&office.front, 1).await;
    let mut next = UnixStream::connect(&office.front.path).await.unwrap();
    sleep(Duration::from_millis(900)).await;
    drop(first);
    sleep(Duration::from_millis(900)).await;
    next.write_all(REQUEST.as_bytes()).await.unwrap();
    assert!(is_answered(&mut next).await);
}

#[tokio::test(start_paused = true)]
async fn whoever_waits_for_a_place_does_not_hold_up_the_end() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let office = Office::with(HttpLimits {
        for_front: 1,
        ..HttpLimits::default()
    });
    let _busy = office.is_busy().await;
    let start = Instant::now();
    let mut waiting = Vec::new();
    for _ in 0..3 {
        waiting.push(office.front.ask().await);
    }
    sleep(Duration::from_millis(1)).await;
    office.stop.send(()).unwrap();
    for stream in &mut waiting {
        assert!(is_closed(stream).await);
    }
    assert!(start.elapsed() < AT_ONCE, "{:?}", start.elapsed());
    // Only the request in progress is waited for.
    office.serves.await.unwrap();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(20) + AT_ONCE, "{took:?}");
    assert_eq!(logged.text(), "");
}

/// Nobody else has any business here, so whoever looks after the machine should know.
#[tokio::test(start_paused = true)]
async fn the_log_says_when_another_user_knocks() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let (place, _) = open();
    let socket = Socket::open(&place.path, WebUsers::default()).unwrap();
    let limits = HttpLimits::default();
    tokio::spawn(serve(socket, Router::new(), limits, std::future::pending()));
    for _ in 0..3 {
        let mut stream = UnixStream::connect(&place.path).await.unwrap();
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    }
    let log = logged.text();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("neither the front nor this server"), "{log}");
}

#[tokio::test(start_paused = true)]
async fn a_place_is_only_for_those_who_say_what_they_want() {
    let place = Place::with(1);
    for (said, seconds) in [
        ("", 1),
        ("1 192.0.2.1 50", 1),
        ("1 192.0.2.1 50000 1.3\n", 10),
        ("1 192.0.2.1 50000 1.3\nGET / HT", 10),
        // It can ask again, but not whenever it likes.
        (REQUEST, 10),
    ] {
        let start = Instant::now();
        let mut stream = UnixStream::connect(&place.path).await.unwrap();
        stream.write_all(said.as_bytes()).await.unwrap();
        let minute = Duration::from_secs(60);
        let _ = timeout(minute, stream.read_to_end(&mut Vec::new())).await;
        let took = start.elapsed();
        let wanted = Duration::from_secs(seconds);
        assert!(took >= wanted, "{said:?}: {took:?}");
        assert!(
            took < wanted + Duration::from_millis(100),
            "{said:?}: {took:?}"
        );
    }
}

/// It gives up its place, whatever it still wants.
#[tokio::test(start_paused = true)]
async fn a_client_that_does_not_read_is_closed() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let place = Place::with(MUCH);
    let mut stream = place.ask().await;
    sleep(Duration::from_secs(29)).await;
    assert_eq!(logged.text(), "");
    sleep(Duration::from_secs(2)).await;
    let log = logged.text();
    assert!(log.contains("address=192.0.2.1 limit=\"answer\""), "{log}");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    assert!(answer.len() < MUCH, "{}", answer.len());
}

/// Slower than any line that people still use, but it always goes on.
#[tokio::test(start_paused = true)]
async fn a_client_that_reads_slowly_gets_everything() {
    let place = Place::with(MUCH);
    let start = Instant::now();
    let length = read_slowly(&mut place.ask().await).await;
    assert!(length > MUCH, "{length} after {:?}", start.elapsed());
}

#[tokio::test(start_paused = true)]
async fn no_answer_takes_longer_than_ten_minutes() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let place = Place::with(4 * MUCH);
    let start = Instant::now();
    let length = read_slowly(&mut place.ask().await).await;
    assert!(length < 4 * MUCH, "{length}");
    let log = logged.text();
    assert!(log.contains("limit=\"answer\""), "{log}");
    // What the kernel still had can be read after that.
    let took = start.elapsed().as_secs();
    assert!((600..800).contains(&took), "{took}");
}

/// The ten minutes are for each answer, and not for the connection.
#[tokio::test(start_paused = true)]
async fn a_page_can_stay_open_and_ask_again_and_again() {
    let place = Place::with(MUCH);
    let mut stream = place.ask().await;
    let (_, again) = REQUEST.split_once('\n').unwrap();
    for _ in 0..130 {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.unwrap());
        }
        stream.read_exact(&mut vec![0; MUCH]).await.unwrap();
        sleep(Duration::from_secs(5)).await;
        stream.write_all(again.as_bytes()).await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn the_log_says_whose_head_was_too_large() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let place = Place::with(1);
    let mut stream = UnixStream::connect(&place.path).await.unwrap();
    let request = format!("1 192.0.2.7 50000 1.3\nGET /{}", "x".repeat(17_000));
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    assert!(answer.starts_with(b"HTTP/1.1 431"), "{answer:?}");
    let log = logged.text();
    assert!(log.contains("address=192.0.2.7 limit=\"head\""), "{log}");
}

/// Anyone can do this without end, and the log is on the same disk as the database.
#[tokio::test(start_paused = true)]
async fn closed_connections_cannot_fill_the_log() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let place = Place::with(1);
    let request = format!("1 192.0.2.7 50000 1.3\nGET /{}", "x".repeat(17_000));
    let ask = async || {
        let mut stream = UnixStream::connect(&place.path).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let _ = stream.read_to_end(&mut Vec::new()).await;
    };
    for _ in 0..100 {
        ask().await;
    }
    assert_eq!(logged.text().lines().count(), 60);
    sleep(Duration::from_secs(61)).await;
    ask().await;
    let log = logged.text();
    assert_eq!(log.lines().count(), 61);
    assert!(log.ends_with("left_out=40\n"), "{log}");
}
