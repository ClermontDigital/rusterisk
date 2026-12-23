//! The connection to Asterisk's control port.
//!
//! One task owns the connection. It signs in, checks now and then that Asterisk still answers,
//! and connects again when it does not. Everything else asks it to do things through `Control`.

mod protocol;

use std::{future::Future, io, pin::Pin, sync::Arc, time::Duration};

use thiserror::Error;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at, sleep, timeout},
};
use tracing::{debug, info, warn};

use self::protocol::{Action, Decoder, HeaderValue, Message, MessageTooLong};
pub use self::protocol::{Module, UnsafeHeader};
use crate::backoff::Backoff;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Connected,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ControlError {
    #[error("Asterisk is unreachable")]
    Unreachable,
    #[error("Asterisk refused: {0:?}")]
    Refused(String),
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What the rest of the service needs from Asterisk. Tests put a fake one behind this.
pub trait Control: Send + Sync + 'static {
    /// Asks Asterisk to read a module's configuration again. Success means that it was told and
    /// has finished trying, not that it uses the new configuration: if it finds a mistake it keeps
    /// the old one and only logs that. While it is still starting, it answers at once and does it
    /// later.
    fn reload(&self, module: Module) -> BoxFuture<'_, Result<(), ControlError>>;
    fn status(&self) -> watch::Receiver<Status>;
}

#[derive(Debug, Clone)]
pub struct AmiTiming {
    /// For connecting and signing in together.
    pub connect: Duration,
    /// For one answer. A reload with many devices takes a while.
    pub answer: Duration,
    pub ping_every: Duration,
    pub retry_first: Duration,
    pub retry_longest: Duration,
}

impl Default for AmiTiming {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(5),
            answer: Duration::from_secs(15),
            ping_every: Duration::from_secs(15),
            retry_first: Duration::from_millis(250),
            retry_longest: Duration::from_secs(10),
        }
    }
}

struct Reload {
    module: Module,
    done: oneshot::Sender<Result<(), ControlError>>,
}

pub struct AmiClient {
    requests: mpsc::Sender<Reload>,
    status: watch::Receiver<Status>,
}

impl AmiClient {
    /// The task ends when the client is dropped.
    pub fn start(
        addr: String,
        username: &'static str,
        secret: &str,
        timing: AmiTiming,
    ) -> Result<(Arc<Self>, JoinHandle<()>), UnsafeHeader> {
        let (requests, inbox) = mpsc::channel(8);
        let (report, status) = watch::channel(Status::Unreachable);
        let task = Task {
            addr,
            username,
            secret: HeaderValue::new(secret)?,
            timing,
            inbox,
            report,
        };
        Ok((
            Arc::new(Self { requests, status }),
            tokio::spawn(task.run()),
        ))
    }
}

impl Control for AmiClient {
    fn reload(&self, module: Module) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let (done, answer) = oneshot::channel();
            self.requests
                .send(Reload { module, done })
                .await
                .map_err(|_| ControlError::Unreachable)?;
            answer.await.unwrap_or(Err(ControlError::Unreachable))
        })
    }

    fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }
}

/// Why a connection ended.
#[derive(Debug, Error)]
enum Broken {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("no answer in time")]
    Timeout,
    #[error("{0}")]
    TooLong(#[from] MessageTooLong),
    #[error("this is not an Asterisk control port")]
    NotAsterisk,
    #[error(
        "Asterisk refused the sign-in: {0:?}. If its files changed while it ran, restart Asterisk"
    )]
    SignIn(String),
}

struct Task {
    addr: String,
    username: &'static str,
    secret: HeaderValue,
    timing: AmiTiming,
    inbox: mpsc::Receiver<Reload>,
    report: watch::Sender<Status>,
}

impl Task {
    async fn run(mut self) {
        let mut backoff = Backoff::new(self.timing.retry_first, self.timing.retry_longest);
        let mut last_problem = String::new();
        loop {
            let connect = Connection::open(&self.addr, self.username, &self.secret);
            let connect = timeout(self.timing.connect, connect);
            let Some(attempt) = refuse_while(&mut self.inbox, connect).await else {
                return;
            };
            let problem = match attempt.unwrap_or(Err(Broken::Timeout)) {
                Ok(mut connection) => {
                    info!(addr = self.addr, "connected to Asterisk");
                    last_problem.clear();
                    let connected_at = Instant::now();
                    self.report.send_replace(Status::Connected);
                    let ended = self.serve(&mut connection).await;
                    self.report.send_replace(Status::Unreachable);
                    // A connection that lasted was a good one, so start again quickly.
                    if connected_at.elapsed() > self.timing.retry_longest {
                        backoff.reset();
                    }
                    match ended {
                        Ok(()) => return,
                        Err(problem) => problem,
                    }
                }
                Err(problem) => problem,
            };
            // One line for each new problem, not one for each attempt.
            let problem = problem.to_string();
            if problem == last_problem {
                debug!(addr = self.addr, problem, "still no connection to Asterisk");
            } else {
                warn!(
                    addr = self.addr,
                    problem, "no connection to Asterisk, trying again"
                );
                last_problem = problem;
            }
            if refuse_while(&mut self.inbox, sleep(backoff.next_wait()))
                .await
                .is_none()
            {
                return;
            }
        }
    }

    /// Uses the connection until it breaks. `Ok` means nobody needs it any more.
    async fn serve(&mut self, connection: &mut Connection) -> Result<(), Broken> {
        let first = Instant::now() + self.timing.ping_every;
        let mut ping = interval_at(first, self.timing.ping_every);
        ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                request = self.inbox.recv() => {
                    let Some(Reload { module, done }) = request else {
                        return Ok(());
                    };
                    let answer = connection
                        .ask(&Action::Reload(module), self.timing.answer)
                        .await?;
                    // The caller may have stopped waiting.
                    let _ = done.send(accepted(&answer).map_err(ControlError::Refused));
                }
                _ = ping.tick() => {
                    connection.ask(&Action::Ping, self.timing.answer).await?;
                }
                // Notices at once when Asterisk stops. Anything it says unasked is ignored.
                message = connection.read() => {
                    message?;
                }
            }
        }
    }
}

/// Waits for `work`, and tells anyone who asks in the meantime that there is no connection.
/// `None` means nobody can ask any more.
async fn refuse_while<T>(
    inbox: &mut mpsc::Receiver<Reload>,
    work: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(work);
    loop {
        tokio::select! {
            result = &mut work => return Some(result),
            request = inbox.recv() => {
                let _ = request?.done.send(Err(ControlError::Unreachable));
            }
        }
    }
}

struct Connection {
    stream: TcpStream,
    decoder: Decoder,
    last_id: u64,
}

impl Connection {
    /// The caller limits the time this takes.
    async fn open(
        addr: &str,
        username: &'static str,
        secret: &HeaderValue,
    ) -> Result<Self, Broken> {
        let stream = TcpStream::connect(addr).await?;
        stream.set_nodelay(true)?;
        let mut connection = Self {
            stream,
            decoder: Decoder::default(),
            last_id: 0,
        };
        let greeting = loop {
            if let Some(line) = connection.decoder.line()? {
                break line;
            }
            connection.receive().await?;
        };
        // The secret is sent next, so be sure of who is listening.
        if !greeting.starts_with("Asterisk Call Manager/") {
            return Err(Broken::NotAsterisk);
        }
        let answer = connection
            .exchange(&Action::Login { username, secret })
            .await?;
        accepted(&answer).map_err(Broken::SignIn)?;
        Ok(connection)
    }

    async fn ask(&mut self, action: &Action<'_>, limit: Duration) -> Result<Message, Broken> {
        timeout(limit, self.exchange(action))
            .await
            .unwrap_or(Err(Broken::Timeout))
    }

    /// Sends one action and waits for the answer to it, passing over everything else.
    async fn exchange(&mut self, action: &Action<'_>) -> Result<Message, Broken> {
        self.last_id += 1;
        self.stream.write_all(&action.encode(self.last_id)).await?;
        let id = self.last_id.to_string();
        loop {
            let message = self.read().await?;
            if message.get("Response").is_some() && message.get("ActionID") == Some(&id) {
                return Ok(message);
            }
        }
    }

    /// Losing interest in the result does not lose any data.
    async fn read(&mut self) -> Result<Message, Broken> {
        loop {
            if let Some(message) = self.decoder.message()? {
                return Ok(message);
            }
            self.receive().await?;
        }
    }

    async fn receive(&mut self) -> Result<(), Broken> {
        let mut bytes = [0; 4096];
        match self.stream.read(&mut bytes).await? {
            0 => Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
            count => {
                self.decoder.push(&bytes[..count]);
                Ok(())
            }
        }
    }
}

fn accepted(answer: &Message) -> Result<(), String> {
    if answer.get("Response") == Some("Success") {
        Ok(())
    } else {
        Err(answer
            .get("Message")
            .unwrap_or("no reason given")
            .to_owned())
    }
}
