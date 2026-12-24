//! The program in front. It ends TLS for desk phones or for pages, says in one line who the
//! client is, and passes the bytes on to the engine or to the server. It reads neither SIP nor
//! HTTP, and it keeps nothing.
//!
//! It runs twice, as `phones` and as `web`, and what differs between the two stands in
//! [`limits`].

mod certificates;
mod connection;
mod der;
mod health;
pub mod limits;
mod log;
#[cfg(test)]
#[path = "../tests/support/made.rs"]
mod made;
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
    process::ExitCode,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
    thread,
    time::{Duration, Instant},
};

use rustls::crypto::{CryptoProvider, SecureRandom, aws_lc_rs::default_provider};
use tokio::{
    net::{TcpListener, TcpSocket},
    runtime,
    signal::unix::{SignalKind, signal},
    time::sleep,
};

use crate::{
    certificates::{Keeper, Shown},
    connection::{Visit, serve},
    limits::Numbers,
    log::Log,
    places::Places,
    problem::{Problem, Refusal, Writer},
    settings::{Role, Settings, StartError},
    tls::{End, Tls},
};

/// What all connections of a front share.
struct Front {
    role: Role,
    numbers: &'static Numbers,
    /// Where the engine or the server listens.
    socket: PathBuf,
    places: Places,
    log: Log,
    problem: Problem,
    /// What a handshake needs, as it is since the last look at the certificates.
    tls: Mutex<Arc<Tls>>,
    leaves: AtomicBool,
    /// Since when it runs.
    began: Instant,
}

impl Front {
    fn new(role: Role, socket: PathBuf, tls: Tls) -> Self {
        let numbers = role.numbers();
        Self {
            role,
            numbers,
            socket,
            // Behind desk phones the engine decides who stays. Behind pages nobody does.
            places: Places::new(numbers.places, role == Role::Web),
            log: Log::default(),
            problem: Problem::default(),
            tls: Mutex::new(Arc::new(tls)),
            leaves: AtomicBool::new(false),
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
        front.log.look();
    }
}

fn listen(at: SocketAddrV4, numbers: &Numbers) -> io::Result<TcpListener> {
    let socket = TcpSocket::new_v4()?;
    // A front that starts again has its port at once, also while old connections still end.
    socket.set_reuseaddr(true)?;
    // How much the kernel keeps for each client. Whoever connects gets these sizes from here.
    socket.set_recv_buffer_size(u32::try_from(numbers.kernel_in).unwrap_or(u32::MAX))?;
    socket.set_send_buffer_size(u32::try_from(numbers.kernel_out).unwrap_or(u32::MAX))?;
    socket.bind(SocketAddr::V4(at))?;
    socket.listen(limits::BACKLOG)
}

/// Takes new connections for as long as the front runs.
async fn accept(front: Arc<Front>, listener: TcpListener) {
    let mut said: Option<Instant> = None;
    loop {
        let (tcp, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            // The client has gone again already.
            Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => continue,
            Err(error) => {
                // The system has no more of something, most likely. That passes.
                if said.is_none_or(|said| said.elapsed() >= Duration::from_secs(1)) {
                    front
                        .log
                        .say(format_args!("a connection cannot be taken: {error}"));
                    said = Some(Instant::now());
                }
                sleep(limits::ACCEPT_PAUSE).await;
                continue;
            }
        };
        let SocketAddr::V4(peer) = peer else {
            continue;
        };
        let began = Instant::now();
        // The question whether the front is well comes from its own address.
        let own = health::own(peer);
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

fn run(settings: Settings) -> Result<(), Failed> {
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
    let front = Arc::new(Front::new(role, settings.socket, tls));

    // A fault of ours says where it was, and nothing of what it had in its hands.
    panic::set_hook(Box::new(|fault| match fault.location() {
        Some(place) => log::fault(place),
        None => log::fault("a place that is not known"),
    }));

    let mut watcher = Watcher {
        front: Arc::clone(&front),
        keeper: Keeper::new(role, &settings.name, &settings.tls, Arc::clone(&provider)),
        writer: Writer::new(&settings.problem),
        name: settings.name,
        other_name: settings.other_name,
        provider,
    };
    // Once before the port opens, so that the first client is shown what there is.
    watcher.look();
    let watching = thread::Builder::new().name("certificates".to_owned());
    watching
        .spawn(move || {
            loop {
                thread::sleep(limits::LOOK);
                // A look that fails is one look. The next one comes all the same.
                let _ = panic::catch_unwind(AssertUnwindSafe(|| watcher.look()));
            }
        })
        .map_err(StartError::System)?;

    let runtime = runtime::Builder::new_current_thread().enable_all().build();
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
        poll_fn(|cx| {
            if asked.poll_recv(cx).is_ready() || interrupted.poll_recv(cx).is_ready() {
                return Poll::Ready(Ok(()));
            }
            // It never ends by itself.
            Pin::new(&mut accepting)
                .poll(cx)
                .map(|_| Err(Failed::Accepting))
        })
        .await
    });
    // The connections that are open end with the front, and it says so once for all of them.
    front.leaves.store(true, Ordering::Relaxed);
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

/// The whole program: reads the environment, runs until it is asked to end, and says why if it
/// ends for another reason. With the word `healthcheck` it asks the front that runs already
/// whether it is well, and ends with the answer.
pub fn main() -> ExitCode {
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
            run(settings)
        }
    });
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            Log::default().say(format_args!("rusterisk-front: {error}"));
            ExitCode::FAILURE
        }
    }
}
