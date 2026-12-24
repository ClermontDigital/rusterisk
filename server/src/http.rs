//! Accepts connections, with limits on how many there are and how long they may stay silent.

use std::{future::Future, io, net::SocketAddr, pin::pin, sync::Arc, time::Duration};

use axum::{Router, extract::ConnectInfo};
use hyper::{
    body::Incoming,
    server::conn::http1,
    service::{Service, service_fn},
};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    server::graceful::GracefulShutdown,
    service::TowerToHyperService,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
    time::sleep,
};
use tracing::{debug, warn};

use crate::{
    api::{client::TrustedProxies, limit::AtOnce},
    complaints::Complaints,
};

#[derive(Debug, Clone)]
pub struct HttpLimits {
    /// Connections open at once. The next one waits until another is closed.
    pub connections: usize,
    /// Of those, from one address. One more is closed at once. Trusted proxies are not counted,
    /// because everyone comes through them.
    pub connections_per_address: usize,
    /// Requests of one client that are still arriving. This one also counts behind a proxy, and
    /// one more is refused.
    pub arriving_per_address: usize,
    /// For the head of a request to arrive. Also how long a connection may stay open unused.
    pub head: Duration,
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
            connections: 256,
            connections_per_address: 32,
            arriving_per_address: 32,
            head: Duration::from_secs(10),
            requests: 64,
            phones: 64,
            pairings: 16,
        }
    }
}

/// Answers requests until `stop` is done, then finishes the ones in progress.
pub async fn serve(
    listener: TcpListener,
    app: Router,
    limits: HttpLimits,
    proxies: TrustedProxies,
    stop: impl Future<Output = ()>,
) {
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(limits.head);
    let slots = Arc::new(Semaphore::new(limits.connections));
    let open = AtOnce::new(limits.connections_per_address);
    let mut complaints = Complaints::default();
    let connections = GracefulShutdown::new();
    let mut stop = pin!(stop);
    loop {
        let (stream, peer, slot) = tokio::select! {
            () = &mut stop => break,
            accepted = accept(&listener, &slots) => match accepted {
                Ok(accepted) => accepted,
                // The other side was gone before we got to it.
                Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => continue,
                Err(error) => {
                    // Most likely out of file handles, which trying again at once does not help.
                    warn!(%error, "cannot accept a connection");
                    sleep(Duration::from_secs(1)).await;
                    continue;
                }
            },
        };
        let address = peer.ip().to_canonical();
        let counted = if proxies.contains(address) {
            None
        } else {
            let counted = open.one_more(address);
            if counted.is_none() {
                complaints.add(&format!(
                    "closed a connection, because {address} has as many as one address can have. \
                     If that is your proxy, name it in RUSTERISK_TRUSTED_PROXIES"
                ));
                continue;
            }
            counted
        };
        let app = TowerToHyperService::new(app.clone());
        let service = service_fn(move |mut request: hyper::Request<Incoming>| {
            request.extensions_mut().insert(ConnectInfo(peer));
            app.call(request)
        });
        let connection = connections.watch(http.serve_connection(TokioIo::new(stream), service));
        tokio::spawn(async move {
            if let Err(error) = connection.await {
                debug!(%error, "a connection ended early");
            }
            drop((slot, counted));
        });
    }
    // Refuse new connections while the last requests are finished.
    drop(listener);
    connections.shutdown().await;
}

async fn accept(
    listener: &TcpListener,
    slots: &Arc<Semaphore>,
) -> io::Result<(TcpStream, SocketAddr, OwnedSemaphorePermit)> {
    let slot = slots.clone().acquire_owned().await;
    let slot = slot.map_err(io::Error::other)?;
    let (stream, peer) = listener.accept().await?;
    Ok((stream, peer, slot))
}

#[cfg(test)]
mod tests {
    use tokio::{io::AsyncReadExt, time::timeout};

    use super::*;
    use crate::test_log::capture;

    /// A proxy that the settings do not name looks like one busy client, and phones stop working
    /// when there are many.
    #[tokio::test]
    async fn too_many_connections_from_one_address_are_reported_once() {
        let (logged, _guard) = capture(tracing::Level::INFO);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let limits = HttpLimits {
            connections_per_address: 1,
            ..HttpLimits::default()
        };
        let proxies = TrustedProxies::default();
        let forever = std::future::pending();
        tokio::spawn(serve(listener, Router::new(), limits, proxies, forever));
        let _first = TcpStream::connect(addr).await.unwrap();
        for _ in 0..5 {
            let mut one_more = TcpStream::connect(addr).await.unwrap();
            let closed = timeout(Duration::from_secs(20), one_more.read(&mut [0])).await;
            assert!(matches!(closed.unwrap(), Ok(0) | Err(_)));
        }
        let log = logged.text();
        assert_eq!(log.lines().count(), 1, "{log}");
        assert!(log.contains("RUSTERISK_TRUSTED_PROXIES"), "{log}");
        assert!(log.contains("127.0.0.1"), "{log}");
    }
}
