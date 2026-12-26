//! Accepts connections, with limits on how many there are and how long they may stay silent.
//!
//! They come from the front, a program of its own that ends TLS and shares its places out among the
//! clients. In front of each connection it writes one line that says whose it is. `crates/preface`
//! has the form of that line.

mod connection;
pub mod listener;
#[cfg(test)]
mod tests;

use std::{
    error::Error,
    future::Future,
    io,
    pin::pin,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use axum::Router;
use hyper::{
    body::Incoming,
    server::conn::http1,
    service::{Service, service_fn},
};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    server::graceful::{GracefulShutdown, Watcher},
    service::TowerToHyperService,
};
use tokio::{
    sync::{AcquireError, OwnedSemaphorePermit, Semaphore, watch},
    time::{Instant, sleep, timeout},
};
use tracing::{debug, info, warn};

use self::{
    connection::{Connection, first_line},
    listener::{Listener, Peer, Stream},
};
use crate::{
    api::{LINES_FOR_STRANGERS, door::Client, limit::LogLimit},
    complaints::Complaints,
};

/// The first line of a request with all its headers. More gets `431`, and so do more headers.
const LONGEST_HEAD: usize = 16 * 1024;
const MOST_HEADERS: usize = 64;

/// Most likely there are no file handles left, which trying again at once does not help.
const ACCEPT_AGAIN_AFTER: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub struct HttpLimits {
    /// Connections open at once. The next one waits until another is closed.
    pub connections: usize,
    /// How many of them the front can have, so that the health check always gets in. The front has
    /// 256 places for its clients. It gives one to somebody new at once, and here a connection that
    /// it has just closed can still be open.
    pub for_front: usize,
    /// How many more connections of the front wait for a place, and for how long. They hold none
    /// meanwhile. One more is closed at once.
    pub waiting: usize,
    pub place: Duration,
    /// Requests of one client at the same time, and those of them that are still arriving. One more
    /// is refused.
    pub requests_per_address: usize,
    pub arriving_per_address: usize,
    /// For the line that says whose connection it is. The front writes it at once.
    pub first_line: Duration,
    /// For the head of a request to arrive. Also how long a connection may stay open unused.
    pub head: Duration,
    /// For a client to read some more of its answer, and for it to have all of it.
    pub progress: Duration,
    pub answer: Duration,
    /// Requests worked on at once for the admin.
    pub requests: usize,
    /// The same for phones. A stolen one must not be able to delay its own removal.
    pub phones: usize,
    /// The same for pairing, which anyone can use up.
    pub pairings: usize,
}

impl Default for HttpLimits {
    fn default() -> Self {
        Self {
            connections: 272,
            for_front: 264,
            waiting: 128,
            place: Duration::from_secs(1),
            requests_per_address: 64,
            arriving_per_address: 32,
            first_line: Duration::from_secs(1),
            head: Duration::from_secs(10),
            progress: Duration::from_secs(30),
            answer: Duration::from_secs(600),
            requests: 64,
            phones: 64,
            pairings: 16,
        }
    }
}

/// Answers requests until `stop` is done, then finishes the ones in progress.
pub async fn serve<L: Listener>(
    listener: L,
    app: Router,
    limits: HttpLimits,
    stop: impl Future<Output = ()>,
) {
    let places = Arc::new(Places::new(&limits));
    let talk = Arc::new(Talk::new(app, limits));
    let (mut failed, mut strangers) = <(Complaints, Complaints)>::default();
    let mut full = Complaints::default();
    let connections = GracefulShutdown::new();
    let mut stop = pin!(stop);
    loop {
        let (stream, peer, place) = tokio::select! {
            () = &mut stop => break,
            accepted = accept(&listener, &places.all) => match accepted {
                Ok(accepted) => accepted,
                // The other side was gone before we got to it.
                Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => continue,
                Err(error) => {
                    failed.add(&format!("cannot accept a connection: {error}"));
                    sleep(ACCEPT_AGAIN_AFTER).await;
                    continue;
                }
            },
        };
        if peer == Peer::Stranger {
            strangers
                .add("closed a connection of a user that is neither the front nor this server");
            continue;
        }
        let connection = talk.clone().with(stream, peer, connections.watcher());
        let of_front = (peer == Peer::Front).then(|| places.for_front.clone().try_acquire_owned());
        let Ok(of_front) = of_front.transpose() else {
            // The next one can be the health check, so nothing here waits for the front.
            drop(place);
            let Ok(waiting) = places.waiting.clone().try_acquire_owned() else {
                places.are_too_few();
                continue;
            };
            let places = places.clone();
            tokio::spawn(async move {
                let Some(held) = places.one_for_front().await else {
                    return;
                };
                drop(waiting);
                connection.await;
                drop(held);
            });
            continue;
        };
        if places.all.available_permits() == 0 {
            full.add("every place for a connection is taken, so the next one has to wait");
        }
        tokio::spawn(async move {
            connection.await;
            drop((place, of_front));
        });
    }
    // Refuse new connections while the last requests are finished.
    drop(listener);
    places.close();
    connections.shutdown().await;
}

/// The places for connections.
struct Places {
    /// Those of the front too.
    all: Arc<Semaphore>,
    for_front: Arc<Semaphore>,
    /// For connections that have none of these yet.
    waiting: Arc<Semaphore>,
    wait: Duration,
    crowded: Mutex<Complaints>,
}

impl Places {
    fn new(limits: &HttpLimits) -> Self {
        let places = |count| Arc::new(Semaphore::new(count));
        Self {
            all: places(limits.connections),
            for_front: places(limits.for_front),
            waiting: places(limits.waiting),
            wait: limits.place,
            crowded: Mutex::default(),
        }
    }

    /// Whoever has waited longest gets the next one. `None` if there is none in time, or if the
    /// server stops.
    async fn one_for_front(&self) -> Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)> {
        let both = async {
            let of_front = self.for_front.clone().acquire_owned().await?;
            let place = self.all.clone().acquire_owned().await?;
            Ok::<_, AcquireError>((place, of_front))
        };
        let in_time = timeout(self.wait, both).await;
        if in_time.is_err() {
            self.are_too_few();
        }
        in_time.ok()?.ok()
    }

    fn are_too_few(&self) {
        let mut crowded = self.crowded.lock().unwrap_or_else(PoisonError::into_inner);
        crowded.add("closed a connection from the front, which has all of its places already");
    }

    /// Whoever still waits gets none.
    fn close(&self) {
        self.for_front.close();
        self.all.close();
    }
}

async fn accept<L: Listener>(
    listener: &L,
    places: &Arc<Semaphore>,
) -> io::Result<(L::Stream, Peer, OwnedSemaphorePermit)> {
    let place = places.clone().acquire_owned().await;
    let place = place.map_err(io::Error::other)?;
    let (stream, peer) = listener.accept().await?;
    Ok((stream, peer, place))
}

/// What every connection needs.
struct Talk {
    app: Router,
    http: http1::Builder,
    limits: HttpLimits,
    /// The log must not grow with what strangers do.
    lines: LogLimit,
}

impl Talk {
    fn new(app: Router, limits: HttpLimits) -> Self {
        let mut http = http1::Builder::new();
        http.timer(TokioTimer::new())
            .header_read_timeout(limits.head)
            .max_buf_size(LONGEST_HEAD)
            .max_headers(MOST_HEADERS);
        Self {
            app,
            http,
            limits,
            lines: LogLimit::new(LINES_FOR_STRANGERS),
        }
    }

    async fn with(self: Arc<Self>, mut stream: impl Stream, peer: Peer, watcher: Watcher) {
        let (address, first) = match peer {
            Peer::Client(address) => (address, Vec::new()),
            _ => match timeout(self.limits.first_line, first_line(&mut stream)).await {
                Ok(Ok((preface, first))) => ((*preface.client.ip()).into(), first),
                Ok(Err(error)) => return self.says_nothing(&error),
                Err(_) => return self.says_nothing(&io::ErrorKind::TimedOut.into()),
            },
        };
        let client = Client {
            address,
            is_own: peer == Peer::Own,
        };
        let app = TowerToHyperService::new(self.app.clone());
        let (begin, began) = watch::channel(Instant::now());
        let service = service_fn(move |mut request: hyper::Request<Incoming>| {
            request.extensions_mut().insert(client);
            let answer = app.call(request);
            let begin = begin.clone();
            async move {
                let answer = answer.await;
                begin.send_replace(Instant::now());
                answer
            }
        });
        let stream = Connection::new(stream, first, self.limits.clone(), began);
        let connection = self.http.serve_connection(TokioIo::new(stream), service);
        let Err(error) = watcher.watch(connection).await else {
            return;
        };
        let Some(limit) = limit(&error) else {
            debug!(%error, "a connection ended early");
            return;
        };
        if let Some(left_out) = self.lines.line(Instant::now().into_std()) {
            info!(%address, limit, left_out, "closed a connection");
        }
    }

    /// Nobody knows whose connection it was.
    fn says_nothing(&self, error: &io::Error) {
        if let Some(left_out) = self.lines.line(Instant::now().into_std()) {
            warn!(%error, left_out, "closed a connection that did not say whose it is");
        }
    }
}

/// Which of the limits here ended a connection, if it was one of them. A connection that is not
/// used any more ends as well, and nobody has to know.
fn limit(error: &hyper::Error) -> Option<&'static str> {
    if error.is_parse_too_large() {
        return Some("head");
    }
    let cause = error.source()?.downcast_ref::<io::Error>()?;
    (cause.kind() == io::ErrorKind::TimedOut).then_some("answer")
}
