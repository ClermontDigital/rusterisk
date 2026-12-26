//! A connection to one fixed host of Apple or Google, over TLS and HTTP/2.
//!
//! The hosts are constants, and there is no setting for them. A redirect is an answer like any
//! other, and is not followed. Tests can put servers of their own behind the names, which is not
//! compiled into the real program.

use std::{io, sync::Arc, time::Duration};

use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, StatusCode,
    body::Bytes,
    client::conn::http2::{self, SendRequest},
    header::RETRY_AFTER,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use tokio::{
    net::TcpStream,
    sync::Mutex,
    time::{Instant, timeout},
};
use tokio_rustls::{TlsConnector, client::TlsStream};
use tracing::warn;

/// After this long without use, a firewall on the way may have forgotten the connection.
const TRUSTED_FOR: Duration = Duration::from_secs(3 * 60);

/// Real answers are far smaller.
const MAX_ANSWER: usize = 16 * 1024;

pub struct Network {
    tls: TlsConnector,
    #[cfg(test)]
    pub(super) instead: std::collections::HashMap<&'static str, std::net::SocketAddr>,
}

impl Network {
    pub fn internet() -> Self {
        Self::trusting(webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect())
    }

    pub(super) fn trusting(roots: RootCertStore) -> Self {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the provider has TLS 1.2 and 1.3")
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec()];
        Self {
            tls: TlsConnector::from(Arc::new(config)),
            #[cfg(test)]
            instead: std::collections::HashMap::new(),
        }
    }

    async fn connect(&self, host: &'static str) -> io::Result<TlsStream<TcpStream>> {
        let stream = self.reach(host).await?;
        stream.set_nodelay(true)?;
        let name = ServerName::try_from(host).map_err(io::Error::other)?;
        let stream = self.tls.connect(name, stream).await?;
        if stream.get_ref().1.alpn_protocol() != Some(b"h2") {
            return Err(io::Error::other("the server does not speak HTTP/2"));
        }
        Ok(stream)
    }

    #[cfg(not(test))]
    async fn reach(&self, host: &'static str) -> io::Result<TcpStream> {
        TcpStream::connect((host, 443)).await
    }

    /// Never the real one.
    #[cfg(test)]
    async fn reach(&self, host: &'static str) -> io::Result<TcpStream> {
        let addr = self
            .instead
            .get(host)
            .ok_or(io::ErrorKind::HostUnreachable)?;
        TcpStream::connect(addr).await
    }
}

#[derive(Debug)]
pub struct Answer {
    /// The number of the connection that it came through.
    pub connection: u64,
    pub status: StatusCode,
    /// As the other side wrote it.
    pub retry_after: Option<String>,
    pub body: Bytes,
}

/// There is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// The request did not go out.
    NotSent,
    /// It may have arrived.
    NoAnswer,
}

pub struct Connection {
    host: &'static str,
    network: Arc<Network>,
    current: Mutex<Current>,
}

#[derive(Default)]
struct Current {
    open: Option<Open>,
    /// How many there have been. It is never set back, so no two have the same number, and a
    /// request that fails late cannot be about the wrong one.
    opened: u64,
}

struct Open {
    sender: SendRequest<Full<Bytes>>,
    number: u64,
    used: Instant,
}

impl Connection {
    pub fn new(host: &'static str, network: Arc<Network>) -> Self {
        Self {
            host,
            network,
            current: Mutex::default(),
        }
    }

    pub fn host(&self) -> &'static str {
        self.host
    }

    /// Requests share one connection, which is opened when it is needed.
    pub async fn send(
        &self,
        request: Request<Full<Bytes>>,
        limit: Duration,
    ) -> Result<Answer, Lost> {
        let mut used = None;
        let mut sent = false;
        let exchange = async {
            let (mut sender, this) = self.sender().await.map_err(|error| {
                warn!(host = self.host, %error, "cannot connect");
                Lost::NotSent
            })?;
            used = Some(this);
            sender.ready().await.map_err(|_| Lost::NotSent)?;
            sent = true;
            let response = sender.send_request(request).await;
            let response = response.map_err(|_| Lost::NoAnswer)?;
            let (head, body) = response.into_parts();
            let body = Limited::new(body, MAX_ANSWER).collect().await;
            let retry_after = head.headers.get(RETRY_AFTER);
            Ok(Answer {
                connection: this,
                status: head.status,
                retry_after: retry_after
                    .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned()),
                // What the status says is known even if the rest is lost.
                body: body.map(|body| body.to_bytes()).unwrap_or_default(),
            })
        };
        let result = timeout(limit, exchange).await;
        let result = result.unwrap_or(Err(if sent { Lost::NoAnswer } else { Lost::NotSent }));
        // A request that did not even get its turn needs another connection as well.
        if let (Err(_), Some(number)) = (&result, used) {
            self.give_up(number).await;
        }
        result
    }

    /// The next request does not use this connection any more. Requests under way are not
    /// disturbed, and neither is a newer connection.
    pub async fn give_up(&self, number: u64) {
        let mut current = self.current.lock().await;
        if current
            .open
            .as_ref()
            .is_some_and(|open| open.number == number)
        {
            current.open = None;
        }
    }

    async fn sender(&self) -> io::Result<(SendRequest<Full<Bytes>>, u64)> {
        // Held while connecting, so that a call to ten phones opens one connection.
        let mut current = self.current.lock().await;
        if let Some(open) = &mut current.open
            && !open.sender.is_closed()
            && open.used.elapsed() < TRUSTED_FOR
        {
            open.used = Instant::now();
            return Ok((open.sender.clone(), open.number));
        }
        current.open = None;
        let stream = TokioIo::new(self.network.connect(self.host).await?);
        let (sender, connection) = http2::Builder::new(TokioExecutor::new())
            // Until the server says how many it allows. Apple begins with one, and refuses the rest.
            .initial_max_send_streams(1)
            .handshake(stream)
            .await
            .map_err(io::Error::other)?;
        // Ends when the other side hangs up, or when the last sender is gone.
        tokio::spawn(connection);
        current.opened += 1;
        let number = current.opened;
        current.open = Some(Open {
            sender: sender.clone(),
            number,
            used: Instant::now(),
        });
        Ok((sender, number))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::fake::{Fakes, GOOGLE},
        *,
    };

    /// A firewall on the way may have forgotten it, and the first push of the day would be lost.
    #[tokio::test]
    async fn a_connection_that_was_not_used_for_three_minutes_is_replaced() {
        let fakes = Fakes::start().await;
        let connection = Connection::new(GOOGLE, Arc::new(fakes.network()));
        let number = async || connection.sender().await.unwrap().1;
        let unused_for = async |time: Duration| {
            let mut current = connection.current.lock().await;
            current.open.as_mut().unwrap().used -= time;
        };
        assert_eq!(TRUSTED_FOR, Duration::from_secs(180));
        let first = number().await;
        // Each use counts, so a busy one stays.
        for _ in 0..3 {
            unused_for(TRUSTED_FOR - Duration::from_secs(20)).await;
            assert_eq!(number().await, first);
        }
        assert_eq!(fakes.host(GOOGLE).connections(), 1);
        unused_for(TRUSTED_FOR).await;
        assert_ne!(number().await, first);
        assert_eq!(fakes.host(GOOGLE).connections(), 2);
    }

    /// Ten phones share a connection. When it breaks, their failures come one by one, and the
    /// first of them may already have a new one by then.
    #[tokio::test]
    async fn a_late_failure_does_not_cost_the_next_connection() {
        let fakes = Fakes::start().await;
        let connection = Connection::new(GOOGLE, Arc::new(fakes.network()));
        let mut last = 0;
        for opened in 1..=3 {
            let (_, number) = connection.sender().await.unwrap();
            assert_ne!(number, last);
            // The other phones on the one before.
            connection.give_up(last).await;
            assert_eq!(connection.sender().await.unwrap().1, number);
            assert_eq!(fakes.host(GOOGLE).connections(), opened);
            connection.give_up(number).await;
            last = number;
        }
    }
}
