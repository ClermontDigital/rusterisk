//! The program in front. It ends TLS for desk phones or for pages, says in one line who the
//! client is, and passes the bytes on to the engine or to the server. It reads neither SIP nor
//! HTTP, and it keeps nothing.
//!
//! It runs twice, as `phones` and as `web`, and what differs between the two stands in
//! [`limits`].

// Whatever the front says goes through its log, which nobody waits for. A line that is printed
// waits for whoever reads the output, and that can be nobody for a long time.
#![deny(clippy::print_stdout, clippy::print_stderr)]
// Tests have addresses of this machine, and no names.
#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod certificates;
mod connection;
mod der;
mod health;
mod leaving;
pub mod limits;
mod log;
#[cfg(test)]
#[path = "../tests/support/made.rs"]
mod made;
mod opening;
mod panics;
mod passing;
mod places;
mod problem;
mod settings;
mod time;
mod tls;

use std::{
    env,
    fmt::{self, Display, Formatter},
    future::poll_fn,
    io,
    net::{SocketAddr, SocketAddrV4},
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    pin::Pin,
    process::{self, ExitCode},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
    thread,
    time::{Duration, Instant},
};

use rustix::{io::Errno, net::sockopt};
use rustls::crypto::{CryptoProvider, SecureRandom, aws_lc_rs::default_provider};
use steady::{Pulse, Watchdog};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream},
    runtime,
    signal::unix::{SignalKind, signal},
    task::yield_now,
    time::{sleep, timeout},
};

/// What the certificate program shares with the front, so that both say the same of a name and of a
/// file.
pub use crate::{
    certificates::{CURRENT, Life, PREVIOUS, PROOF, Refused, check, check_current, read},
    settings::{Role, StartError, client_name},
};

use crate::{
    certificates::{Keeper, Shown},
    connection::{Visit, serve},
    leaving::Leaving,
    limits::Numbers,
    log::Log,
    places::Places,
    problem::{Problem, Refusal, Writer},
    settings::Settings,
    tls::{End, Tls},
};

/// The names of the two threads that somebody looks after.
const LOOKING: &str = "certificates";
const PASSING: &str = "connections";
/// What the log says of the thread that looks at the certificates, when it has not moved on
/// for as many looks as a thread is given, and when it moves on again.
const STANDS: &str = "the look at the certificates stands still, as it does at a disk that does \
                      not answer. What is shown stays, and the front goes on";
const GOES_ON: &str = "the look at the certificates goes on";
// With none, the first look would call a thread one that hangs.
const _: () = assert!(limits::LOOKS > 0);

/// What all connections of a front share.
struct Front {
    role: Role,
    numbers: &'static Numbers,
    /// Where the engine or the server listens.
    socket: PathBuf,
    /// Where the engine listens for apps and pages that want to be phones, if they come here.
    apps: Option<PathBuf>,
    places: Places,
    /// Connections that have ended in the ordinary way, and are kept for a moment longer.
    leaving: Leaving,
    log: Log,
    problem: Problem,
    /// What a handshake needs, as it is since the last look at the certificates.
    tls: Mutex<Arc<Tls>>,
    leaves: AtomicBool,
    /// Whether the log knows that the kernel has refused a time or a size for a connection, or
    /// to keep nothing of one.
    no_time: AtomicBool,
    no_size: AtomicBool,
    no_letting_go: AtomicBool,
    /// Since when it runs.
    began: Instant,
}

impl Front {
    fn new(role: Role, socket: PathBuf, tls: Tls, log: Log) -> Self {
        let numbers = role.numbers();
        Self {
            role,
            numbers,
            socket,
            apps: None,
            // Behind desk phones the engine decides who stays. Behind pages nobody does.
            places: Places::new(numbers.places, role == Role::Web),
            leaving: Leaving::default(),
            log,
            problem: Problem::default(),
            tls: Mutex::new(Arc::new(tls)),
            leaves: AtomicBool::new(false),
            no_time: AtomicBool::new(false),
            no_size: AtomicBool::new(false),
            no_letting_go: AtomicBool::new(false),
            began: Instant::now(),
        }
    }

    fn tls(&self) -> Arc<Tls> {
        Arc::clone(&self.tls.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// A client has said that it does not take our certificate. Only desk phones are counted,
    /// because the words in the file are about them.
    fn refused(&self, refusal: Refusal) {
        if self.role == Role::Phones {
            self.problem.client_refused(refusal, time::now());
        }
    }

    /// The kernel has refused something that every connection is to have. The limits for
    /// memory and for time rest on it, so the log says so: once, because the next connection
    /// would say the same.
    fn kernel_refused(&self, said: &AtomicBool, what: &str, error: Errno) {
        if !said.swap(true, Ordering::Relaxed) {
            let error = io::Error::from(error);
            self.log.say(format_args!(
                "the kernel has refused {what}, and the front goes on without it: {error}"
            ));
        }
    }

    /// Whether the front is about to end.
    fn leaves(&self) -> bool {
        self.leaves.load(Ordering::Relaxed)
    }

    /// Whether it has run for long enough to count as well.
    fn settled(&self) -> bool {
        self.began.elapsed() >= limits::SETTLED
    }
}

/// Why the front has ended, when nobody asked it to.
#[derive(Debug)]
enum Failed {
    Start(StartError),
    Accepting,
    /// It was started with words that it does not know.
    Asked,
    /// The answer to the question whether the front is well.
    NotWell(String),
}

impl Display for Failed {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(error) => write!(f, "cannot start: {error}"),
            Self::Accepting => write!(f, "the part that takes new connections has failed"),
            Self::Asked => write!(f, "it knows no word after its name but {}", health::WORD),
            Self::NotWell(why) => write!(f, "not well: {why}"),
        }
    }
}

impl From<StartError> for Failed {
    fn from(error: StartError) -> Self {
        Self::Start(error)
    }
}

/// Looks at the certificates once a second, and writes the file about them. It has a thread of
/// its own, so that no connection ever waits for a disk.
struct Watcher {
    front: Arc<Front>,
    keeper: Keeper,
    writer: Writer,
    name: String,
    other_name: Option<String>,
    provider: Arc<CryptoProvider>,
}

impl Watcher {
    fn tls(&self, shown: &Shown) -> Result<Tls, rustls::Error> {
        let other_name = self.other_name.as_deref();
        Tls::new(
            self.front.role,
            &self.name,
            other_name,
            &self.provider,
            shown,
        )
    }

    fn look(&mut self) {
        let front = &self.front;
        let now = time::now();
        let look = self.keeper.look(now);
        for line in &look.says {
            front.log.say(line);
        }
        if let Some(shown) = &look.shown {
            match self.tls(shown) {
                // Whoever connects from now on gets it. Those who are there keep theirs.
                Ok(tls) => {
                    *front.tls.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(tls);
                }
                Err(error) => {
                    front.log.say(format_args!(
                        "what was shown before stays, because the new one cannot be: {error}"
                    ));
                }
            }
        }
        front.problem.looked(&look, now);
        if let Some(line) = self.writer.write(front.problem.text()) {
            front.log.say(line);
        }
    }
}

fn listen(at: SocketAddrV4, numbers: &Numbers) -> io::Result<TcpListener> {
    let socket = TcpSocket::new_v4()?;
    // A front that starts again has its port at once, also while old connections still end.
    socket.set_reuseaddr(true)?;
    // How much the kernel keeps for each client. Whoever connects gets these sizes from here.
    socket.set_recv_buffer_size(u32::try_from(numbers.kernel_in).unwrap_or(u32::MAX))?;
    socket.set_send_buffer_size(u32::try_from(numbers.kernel_out).unwrap_or(u32::MAX))?;
    // And when the front lets go of a connection, the kernel keeps nothing of it: unless the
    // client has ended it as well by then, it is reset. Whoever connects gets this from here
    // too, so there is no moment at which a connection is without it, and nothing takes it
    // back.
    socket.set_zero_linger()?;
    socket.bind(SocketAddr::V4(at))?;
    socket.listen(limits::BACKLOG)
}

/// Says to one connection what `listen` says for all of them: the kernel keeps nothing of it
/// once the front lets go of it. Linux hands that on from the listener, and there this changes
/// nothing. It is said to each connection as well, so that it does not rest on what a kernel
/// hands on.
fn keep_nothing(tcp: &TcpStream) -> Result<(), Errno> {
    sockopt::set_socket_linger(tcp, Some(Duration::ZERO))
}

/// Takes new connections for as long as the front runs.
async fn accept(front: Arc<Front>, listener: TcpListener) {
    let mut said: Option<Instant> = None;
    let mut taken: u32 = 0;
    let mut asked = health::Asked::default();
    loop {
        // However many come at once, only so many are taken before the connections that are
        // there go on.
        taken = taken.wrapping_add(1);
        if taken.is_multiple_of(limits::ROUND_NEW) {
            yield_now().await;
        }
        let (tcp, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            // The client has gone again already.
            Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => continue,
            Err(error) => {
                // The system has no more of something, most likely. That passes.
                if said.is_none_or(|said| said.elapsed() >= Duration::from_secs(1)) {
                    front.log.not_taken(&error);
                    said = Some(Instant::now());
                }
                sleep(limits::ACCEPT_PAUSE).await;
                continue;
            }
        };
        // Before anything else is done with it, so that one that is refused has it too.
        if let Err(error) = keep_nothing(&tcp) {
            let what = "the setting by which it keeps nothing of a connection that the front \
                        lets go of";
            front.kernel_refused(&front.no_letting_go, what, error);
        }
        let SocketAddr::V4(peer) = peer else {
            continue;
        };
        let began = Instant::now();
        // The question whether the front is well comes from its own address.
        let own = health::own(peer);
        if own && asked.one_more(began) {
            front.log.say(health::TOO_MANY);
        }
        if own && !front.settled() {
            // Not yet. It is closed without an answer, and whoever asks takes that as a no.
            continue;
        }
        match front.places.enter(*peer.ip(), began) {
            Ok((place, mark)) => {
                // From here on the place is given back whatever happens, also if the connection
                // loses it before it has done anything.
                let visit = Visit::new(Arc::clone(&front), place, mark, peer, began);
                let task = tokio::spawn(serve(visit, tcp));
                front.places.attach(place, task.abort_handle());
            }
            // The question has no line in the log, however it ends.
            Err(_) if own => {}
            Err(_) => {
                // Its address has used up its handshakes. It is closed before any TLS.
                let word = End::TooMany.word(front.role);
                front.log.connection(peer, None, Duration::ZERO, word);
            }
        }
    }
}

/// Whoever looks after the threads of a front.
struct Watch {
    /// A thread of these ends the front when it does not move on any more.
    ends: Watchdog,
    /// Of a thread of these the log only says that it stands still, and that it goes on.
    says: Watchdog,
    /// Whether the log has said that one of them stands still.
    stands: bool,
}

impl Watch {
    /// One look at all of them. Gives the name of a thread that ends the front, if one of
    /// those does not move on any more. Of one that waits for a disk the log says once that it
    /// stands still, and once that it goes on.
    fn look(&mut self, queue: &steady::Log) -> Option<&'static str> {
        if let Some(thread) = self.ends.look() {
            return Some(thread);
        }
        let still = self.says.look().is_some();
        if still != self.stands {
            self.stands = still;
            log::line(queue, if still { STANDS } else { GOES_ON });
        }
        None
    }
}

/// Looks after the threads again and again, each time after a while, until one that ends the
/// front does not move on any more. Gives its name.
fn watch(ends: Watchdog, says: Watchdog, every: Duration, queue: &steady::Log) -> &'static str {
    let stands = false;
    let mut watch = Watch { ends, says, stands };
    loop {
        thread::sleep(every);
        if let Some(thread) = watch.look(queue) {
            return thread;
        }
    }
}

/// The last words of a front that ends by force. A thread that hangs can hold nothing that
/// somebody else needs for this: the log has a queue, and this waits for its reader only for
/// a moment.
fn last_words_by_force(queue: &steady::Log, thread: &str) {
    log::line(
        queue,
        format_args!(
            "rusterisk-front: ends by force, because its {thread} thread does not move on"
        ),
    );
    queue.finish(limits::LAST_WORDS);
}

/// The end of a front of which a thread does not move on any more.
fn end_by_force(queue: &steady::Log, thread: &str) -> ! {
    last_words_by_force(queue, thread);
    process::exit(1)
}

/// Runs what a thread does again and again, and says before each time that the thread is there.
/// A fault in one round is one round. The next one comes all the same.
fn rounds(pulse: &Pulse, pause: Duration, mut round: impl FnMut()) -> ! {
    loop {
        pulse.beat();
        thread::sleep(pause);
        let _ = panic::catch_unwind(AssertUnwindSafe(&mut round));
    }
}

fn run(settings: Settings, queue: &steady::Log) -> Result<(), Failed> {
    settings::allow_open_files()?;
    let role = settings.role;
    let numbers = role.numbers();
    let at = settings.listen;
    let provider = Arc::new(default_provider());
    // The first random number of a program takes far longer than every later one, because
    // their source is made ready then. The front draws it before its port opens, so that its
    // first client does not wait for that.
    let mut drawn = [0_u8; 32];
    SecureRandom::fill(provider.secure_random, &mut drawn)
        .map_err(|_| StartError::System(io::Error::other("random numbers")))?;
    let nothing = Shown {
        certificate: None,
        proof: None,
    };
    let other_name = settings.other_name.as_deref();
    let tls = Tls::new(role, &settings.name, other_name, &provider, &nothing)
        .map_err(|error| StartError::System(io::Error::other(error)))?;
    let log = Log::new(queue.clone());
    let mut front = Front::new(role, settings.socket, tls, log);
    front.apps = settings.apps;
    let front = Arc::new(front);
    if settings.for_tests {
        let only = "runs with a setting that is only for tests, which no installed front has";
        front.log.say(only);
    }

    let mut watcher = Watcher {
        front: Arc::clone(&front),
        keeper: Keeper::new(role, &settings.name, &settings.tls, Arc::clone(&provider)),
        writer: Writer::new(&settings.problem),
        name: settings.name,
        other_name: settings.other_name,
        provider,
    };
    // Once before the port opens, so that the first client is shown what there is. If the disk
    // does not answer, the front waits here, and this line says where.
    let reads = "reads its certificates, and opens its port when it has";
    front.log.say(reads);
    watcher.look();

    // From here on somebody looks whether the two threads of the front move on. This one takes
    // clients and passes bytes on. If it hangs it does not come back, so the front ends and is
    // started anew. The other one looks at the certificates, and waits for a disk. A disk that
    // does not answer ends nothing: the next front would wait for the same disk before it opens
    // its port, and every connection would be over. So of that thread the log only says that
    // it stands still, and what is shown stays.
    let mut ends = Watchdog::new(limits::LOOKS);
    let mut says = Watchdog::new(limits::LOOKS);
    let (passing, looking) = (ends.watch(PASSING), says.watch(LOOKING));
    let looks = move || {
        rounds(&looking, limits::LOOK, || watcher.look());
    };
    let builder = thread::Builder::new().name(LOOKING.to_owned());
    builder.spawn(looks).map_err(StartError::System)?;
    let last_words = queue.clone();
    let watches = move || {
        let hangs = watch(ends, says, limits::WATCH, &last_words);
        end_by_force(&last_words, hangs);
    };
    let builder = thread::Builder::new().name("watchdog".to_owned());
    builder.spawn(watches).map_err(StartError::System)?;

    let mut runtime = runtime::Builder::new_current_thread();
    // After so many connections that went on, the thread looks at its clock and at what has
    // come. That is one round.
    let runtime = runtime.enable_all().event_interval(limits::ROUND).build();
    let runtime = runtime.map_err(StartError::System)?;
    let ended: Result<(), Failed> = runtime.block_on(async {
        let listener = listen(at, numbers).map_err(|error| StartError::Port { at, error })?;
        let at = listener.local_addr().map_err(StartError::System)?;
        let mut asked = signal(SignalKind::terminate()).map_err(StartError::System)?;
        let mut interrupted = signal(SignalKind::interrupt()).map_err(StartError::System)?;
        front
            .log
            .say(format_args!("ready as {} on {at}", role.as_str()));
        let mut accepting = tokio::spawn(accept(Arc::clone(&front), listener));
        loop {
            // Once in each round, also when there is nothing to do.
            passing.beat();
            // So that a count of lines that were left out does not wait for the next connection.
            front.log.look();
            // And those that have ended in the ordinary way do not wait for the next one either.
            front.leaving.look(Instant::now());
            let ends = poll_fn(|cx| {
                if asked.poll_recv(cx).is_ready() || interrupted.poll_recv(cx).is_ready() {
                    return Poll::Ready(Ok(()));
                }
                // It never ends by itself.
                Pin::new(&mut accepting)
                    .poll(cx)
                    .map(|_| Err(Failed::Accepting))
            });
            if let Ok(ended) = timeout(limits::BEAT, ends).await {
                break ended;
            }
        }
    });
    // The connections that are open end with the front, and it says so once for all of them.
    front.leaves.store(true, Ordering::Relaxed);
    front.log.end();
    if ended.is_ok() {
        let (before, after) = front.places.taken();
        let open = before + after;
        front.log.say(format_args!(
            "ends, and so do the connections that were open: {open}"
        ));
    }
    drop(runtime);
    ended
}

/// For the program in `fuzz/`, which looks for bytes in a file of certificates that the front
/// cannot take. Nothing else is built with this.
#[cfg(feature = "fuzz")]
pub fn fuzz_certificate_file(bytes: &[u8]) {
    certificates::fuzz(bytes);
}

/// Whatever way the program ends, its last lines get a moment to be read. So this is made
/// first and goes last, also when the thread that made it has a fault.
struct LastWords(steady::Log);

impl Drop for LastWords {
    fn drop(&mut self) {
        self.0.finish(limits::LAST_WORDS);
    }
}

/// What the first steps of the program have made. When it goes, the last lines get their
/// moment.
pub struct Begun {
    queue: steady::Log,
    _last_words: LastWords,
}

impl Begun {
    /// A line about the program itself, with the time before it.
    pub fn say(&self, text: impl Display) {
        log::line(&self.queue, text);
    }
}

/// The first steps of the program, in the order that counts: the thread that writes the log,
/// the moment that the last lines get, and then the hook, before anything else. From here on
/// no fault of ours writes for itself, in whatever thread it happens.
///
/// It is a function of its own for the one test that holds this, which needs a program of its
/// own, because a hook is for a whole program. Without the thread that writes there is nothing.
pub fn begin(output: impl io::Write + Send + 'static) -> Option<Begun> {
    let queue = steady::Log::default();
    queue.write_to(output).ok()?;
    let last_words = LastWords(queue.clone());
    panics::limit(queue.clone());
    Some(Begun {
        queue,
        _last_words: last_words,
    })
}

/// The whole program: reads the environment, runs until it is asked to end, and says why if it
/// ends for another reason. With the word `healthcheck` it asks the front that runs already
/// whether it is well, and ends with the answer.
pub fn main() -> ExitCode {
    let Some(begun) = begin(io::stderr()) else {
        // Without the thread that writes, nothing can be said.
        return ExitCode::FAILURE;
    };
    let queue = &begun.queue;

    let mut words = env::args_os().skip(1);
    let asks = match (words.next(), words.next()) {
        (None, _) => Ok(false),
        (Some(word), None) if word == health::WORD => Ok(true),
        _ => Err(Failed::Asked),
    };
    let ended = asks.and_then(|asks| {
        let settings = Settings::from_env()?;
        if asks {
            // The front that runs beside this program has the same environment.
            health::check(&settings).map_err(Failed::NotWell)
        } else {
            run(settings, queue)
        }
    });
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::line(queue, format_args!("rusterisk-front: {error}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;
    use crate::log::heard::Heard;

    /// One for each of the two threads that are looked after.
    fn watchdogs() -> (Watchdog, Watchdog) {
        let one = || Watchdog::new(limits::LOOKS);
        (one(), one())
    }

    /// What a front has said, without the time at which it said it.
    fn lines(said: &str) -> Vec<&str> {
        let texts = said.lines().map(|line| line.split_once(' ').unwrap().1);
        texts.collect()
    }

    /// Two threads are looked after. The one that passes bytes on stands still, and it is
    /// named after as many looks as a thread may stand still. Of the other one, which moves,
    /// nothing is said.
    #[test]
    fn a_thread_that_stands_still_is_named_and_one_that_moves_is_not() {
        let heard = Heard::reading();
        let (mut ends, mut says) = watchdogs();
        let (stands, moves) = (ends.watch(PASSING), says.watch(LOOKING));
        let mut watch = Watch {
            ends,
            says,
            stands: false,
        };
        stands.beat();
        // The first look sees that it has moved, and so many more see that it has not.
        for _ in 0..limits::LOOKS {
            moves.beat();
            assert_eq!(watch.look(&heard.queue), None);
        }
        moves.beat();
        assert_eq!(watch.look(&heard.queue), Some(PASSING));
        assert_eq!(heard.said(), "");
    }

    /// The thread that looks at the certificates may stand still for as long as a disk takes.
    /// The log says once that it does, and once that it goes on, and the front does not end
    /// for it.
    #[test]
    fn of_a_thread_that_waits_for_a_disk_the_log_only_says_so() {
        let heard = Heard::reading();
        let (mut ends, mut says) = watchdogs();
        let (passing, looking) = (ends.watch(PASSING), says.watch(LOOKING));
        let mut watch = Watch {
            ends,
            says,
            stands: false,
        };
        // For three times as many looks as a thread may stand still, each time.
        let mut goes_on = |looks_at_certificates: bool| {
            for _ in 0..3 * limits::LOOKS {
                passing.beat();
                if looks_at_certificates {
                    looking.beat();
                }
                assert_eq!(watch.look(&heard.queue), None);
            }
        };
        goes_on(false);
        goes_on(true);
        goes_on(false);
        // Now the other thread stands still as well, and that is the end.
        for _ in 1..limits::LOOKS {
            assert_eq!(watch.look(&heard.queue), None);
        }
        assert_eq!(watch.look(&heard.queue), Some(PASSING));
        assert_eq!(lines(&heard.said()), [STANDS, GOES_ON, STANDS]);
    }

    /// The looks come one after the other, each after its time, until a thread hangs. Here
    /// neither thread ever says that it is there.
    #[test]
    fn the_threads_are_looked_at_again_and_again_each_time_after_a_while() {
        let heard = Heard::reading();
        let (mut ends, mut says) = watchdogs();
        let (_passing, _looking) = (ends.watch(PASSING), says.watch(LOOKING));
        let every = Duration::from_millis(20);
        let began = Instant::now();
        assert_eq!(watch(ends, says, every, &heard.queue), PASSING);
        let took = began.elapsed();
        assert!(took >= every * limits::LOOKS, "{took:?}");
        // The other one stood still for as long, less one look: nothing is said of it yet.
        assert_eq!(heard.said(), "");
    }

    /// The two looks at a connection of which the kernel is to keep nothing: the kernel says
    /// so when it is asked, and the client is reset when the front just drops the connection,
    /// whatever the client does.
    fn nothing_is_kept(ours: TcpStream, client: &std::net::TcpStream) {
        assert_eq!(ours.linger().unwrap(), Some(Duration::ZERO));
        drop(ours);
        let end = leaving::testing::end_of(client);
        let reset = |error: &io::Error| error.kind() == io::ErrorKind::ConnectionReset;
        assert!(end.as_ref().is_err_and(reset), "{end:?}");
    }

    /// Whoever connects has it from the listener that the kernel keeps nothing of a
    /// connection once the front lets go of it, behind both fronts. Linux hands on what the
    /// listener was told as it is, and a front runs on Linux. Other systems make a time of
    /// their own of it.
    #[cfg(target_os = "linux")]
    #[test]
    fn what_the_front_lets_go_of_is_reset() {
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(async {
            for role in [Role::Phones, Role::Web] {
                let own = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
                let listener = listen(own, role.numbers()).unwrap();
                let at = listener.local_addr().unwrap();
                let client = leaving::testing::client_of(at);
                let (ours, _) = listener.accept().await.unwrap();
                nothing_is_kept(ours, &client);
            }
        });
    }

    /// Each connection is told the same itself as soon as it has come, so that this does not
    /// rest on what a kernel hands on. Here the listener was told nothing, and the connection
    /// that has been told is reset all the same.
    #[test]
    fn a_connection_that_is_told_so_itself_is_reset_as_well() {
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(async {
            let socket = TcpSocket::new_v4().unwrap();
            let own = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
            socket.bind(own).unwrap();
            let listener = socket.listen(1).unwrap();
            let at = listener.local_addr().unwrap();
            let client = leaving::testing::client_of(at);
            let (ours, _) = listener.accept().await.unwrap();
            assert_eq!(ours.linger().unwrap(), None);
            assert_eq!(keep_nothing(&ours), Ok(()));
            nothing_is_kept(ours, &client);
        });
    }

    fn ends_by_a_fault(queue: &steady::Log) {
        let _last_words = LastWords(queue.clone());
        log::line(queue, "the last words");
        panic::resume_unwind(Box::new("as a fault of the main thread would"));
    }

    /// Whoever reads the log takes a moment. The program waits for that, also when it ends by a
    /// fault of its main thread.
    #[test]
    fn however_the_program_ends_its_last_words_are_out_before() {
        let heard = Heard::deaf();
        heard.begin_slowly(Duration::from_millis(100));
        let queue = heard.queue.clone();
        let ended = panic::catch_unwind(AssertUnwindSafe(|| ends_by_a_fault(&queue)));
        assert!(ended.is_err());
        let out = heard.out();
        assert!(out.ends_with(" the last words\n"), "{out:?}");
    }

    /// The same for a front that ends by force: what it says about that is out before.
    #[test]
    fn a_front_that_ends_by_force_has_said_so_before() {
        let heard = Heard::deaf();
        heard.begin_slowly(Duration::from_millis(100));
        last_words_by_force(&heard.queue, PASSING);
        let out = heard.out();
        let end = "because its connections thread does not move on\n";
        assert!(out.ends_with(end), "{out:?}");
    }

    /// What the kernel refuses for one connection it refuses for the next one too, so each
    /// kind is said once.
    #[test]
    fn what_the_kernel_refuses_is_said_once() {
        let heard = Heard::reading();
        let shown = tls::testing::tls(Role::Phones, true, false);
        let log = Log::new(heard.queue.clone());
        let front = Front::new(Role::Phones, PathBuf::from("/nowhere"), shown, log);
        for _ in 0..3 {
            front.kernel_refused(&front.no_time, "a time", Errno::NOPROTOOPT);
        }
        front.kernel_refused(&front.no_size, "a size", Errno::NOPROTOOPT);
        let said = heard.said();
        assert_eq!(said.lines().count(), 2, "{said}");
        let both = said.contains("refused a time, ") && said.contains("refused a size, ");
        assert!(both, "{said}");
    }

    /// And when nobody reads the log, it ends all the same, a moment later.
    #[test]
    fn a_program_that_nobody_reads_ends_after_a_moment() {
        let heard = Heard::deaf();
        let began = Instant::now();
        let last_words = LastWords(heard.queue.clone());
        log::line(&heard.queue, "the last words");
        drop(last_words);
        let took = began.elapsed();
        let patience = limits::LAST_WORDS;
        assert!((patience..patience * 5).contains(&took), "{took:?}");
    }
}
