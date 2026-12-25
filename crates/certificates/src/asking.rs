//! How a question gets to the authority. The library that knows what to ask leaves this to us.
//!
//! Each question has a connection of its own. There are about ten for an order, and then none for
//! weeks. An answer comes from outside, so its size and its time have a limit, and nothing of what
//! it says is in the words of [`NoAnswer`].

use std::{
    future::Future,
    io::{self, ErrorKind},
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use http_body_util::{BodyExt, LengthLimitError, Limited};
use hyper::{
    Request, Uri,
    body::Bytes,
    client::conn::http1,
    header::{HOST, HeaderMap, HeaderValue, RETRY_AFTER},
    http::uri::Scheme,
};
use hyper_util::rt::TokioIo;
use instant_acme::{BodyWrapper, BytesResponse, HttpClient};
use rustls::{
    ClientConfig, RootCertStore, crypto::aws_lc_rs::default_provider, pki_types::ServerName,
};
use thiserror::Error;
use tokio::{
    net::{TcpSocket, TcpStream, lookup_host},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::TlsConnector;

use crate::limits;

/// Why there is no answer.
#[derive(Debug, Error)]
pub enum NoAnswer {
    #[error("it named an address that is not one for https")]
    Address,
    #[error("its name cannot be looked up")]
    Name,
    #[error("it cannot be reached ({0})")]
    Connection(ErrorKind),
    #[error("its certificate is not accepted here. Is the clock of this machine right?")]
    Certificate,
    #[error("TLS with it failed ({0})")]
    Tls(ErrorKind),
    #[error("it broke off")]
    Http,
    #[error("its answer is larger than any that is needed")]
    TooLarge,
    #[error("it took too long")]
    TooSlow,
}

pub struct Client {
    tls: TlsConnector,
    /// For one question and its answer.
    patience: Duration,
}

impl Client {
    pub fn new(roots: RootCertStore, patience: Duration) -> Result<Self, rustls::Error> {
        let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let tls = TlsConnector::from(Arc::new(config));
        Ok(Self { tls, patience })
    }
}

type Answer = Result<BytesResponse, instant_acme::Error>;

impl HttpClient for Client {
    fn request(
        &self,
        question: Request<BodyWrapper<Bytes>>,
    ) -> Pin<Box<dyn Future<Output = Answer> + Send>> {
        let (tls, patience) = (self.tls.clone(), self.patience);
        Box::pin(async move {
            let answer = timeout(patience, ask(tls, question)).await;
            let answer = answer.unwrap_or(Err(NoAnswer::TooSlow));
            answer.map_err(|why| instant_acme::Error::Other(Box::new(why)))
        })
    }
}

async fn ask(
    tls: TlsConnector,
    question: Request<BodyWrapper<Bytes>>,
) -> Result<BytesResponse, NoAnswer> {
    // All addresses but the first come from the authority itself.
    let (mut head, body) = question.into_parts();
    let at = head.uri.authority().cloned().ok_or(NoAnswer::Address)?;
    if head.uri.scheme() != Some(&Scheme::HTTPS) || at.as_str().contains('@') {
        return Err(NoAnswer::Address);
    }
    let name = ServerName::try_from(at.host().to_owned()).map_err(|_| NoAnswer::Address)?;
    let host = HeaderValue::from_str(at.as_str()).map_err(|_| NoAnswer::Address)?;
    head.headers.insert(HOST, host);
    let path = head.uri.path_and_query().cloned();
    head.uri = path.map_or_else(Uri::default, Uri::from);

    let tcp = connect(at.host(), at.port_u16().unwrap_or(443)).await?;
    let tls = tls.connect(name, tcp).await.map_err(|why| no_tls(&why))?;
    let mut http = http1::Builder::new();
    http.max_buf_size(limits::HEAD);
    let begun = http.handshake(TokioIo::new(tls)).await;
    let (mut asks, connection) = begun.map_err(|_| NoAnswer::Http)?;
    // This moves the bytes, and it ends when the set goes, that is with this question.
    let mut moves = JoinSet::new();
    moves.spawn(connection);
    let answer = asks.send_request(Request::from_parts(head, body)).await;
    let (mut parts, body) = answer.map_err(|_| NoAnswer::Http)?.into_parts();
    let body = Limited::new(body, limits::ANSWER).collect().await;
    let body = body.map_err(|why| {
        if why.is::<LengthLimitError>() {
            NoAnswer::TooLarge
        } else {
            NoAnswer::Http
        }
    })?;
    keep_only_a_sane_wait(&mut parts.headers);
    Ok(BytesResponse {
        parts,
        body: Box::new(body.to_bytes()),
    })
}

/// Only IPv4, as for everything here.
async fn connect(host: &str, port: u16) -> Result<TcpStream, NoAnswer> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the list is about the engine. This program looks up the name of its authority"
    )]
    let found = lookup_host((host, port)).await;
    let found = found.map_err(|_| NoAnswer::Name)?;
    let mut why = NoAnswer::Name;
    for at in found.filter(SocketAddr::is_ipv4).take(limits::ADDRESSES) {
        let connected = async { TcpSocket::new_v4()?.connect(at).await };
        why = match timeout(limits::CONNECT, connected).await {
            Ok(Ok(tcp)) => return Ok(tcp),
            Ok(Err(error)) => NoAnswer::Connection(error.kind()),
            Err(_) => NoAnswer::Connection(ErrorKind::TimedOut),
        };
    }
    Err(why)
}

fn no_tls(error: &io::Error) -> NoAnswer {
    let inner = error.get_ref();
    match inner.and_then(|inner| inner.downcast_ref()) {
        Some(rustls::Error::InvalidCertificate(_)) => NoAnswer::Certificate,
        _ => NoAnswer::Tls(error.kind()),
    }
}

/// The library adds this number to the time that it is, and a number without a limit would be a
/// fault there. Without one it waits as it does by itself.
fn keep_only_a_sane_wait(headers: &mut HeaderMap) {
    let wait = headers.get(RETRY_AFTER);
    let wait = wait.and_then(|wait| wait.to_str().ok()?.trim().parse::<u64>().ok());
    if wait.is_none_or(|wait| wait > limits::WAIT) {
        headers.remove(RETRY_AFTER);
    }
}

#[cfg(test)]
mod tests {
    use std::{net::TcpListener, path::PathBuf, time::Instant};

    use rustls::pki_types::{CertificateDer, pem::PemObject};

    use super::*;
    use crate::stand_in::{Instead, StandIn};

    /// Far longer than any answer here takes.
    const LONG: Duration = Duration::from_secs(20);

    fn stand_in() -> StandIn {
        StandIn::new("pbx.example", PathBuf::new(), PathBuf::new())
    }

    fn known(stand_in: &StandIn) -> RootCertStore {
        let mut roots = RootCertStore::empty();
        let root = CertificateDer::from_pem_slice(stand_in.root.as_bytes()).unwrap();
        roots.add(root).unwrap();
        roots
    }

    /// Asks one thing, and gives what stands beside the answer, and the answer.
    async fn asked(
        roots: RootCertStore,
        address: &str,
        patience: Duration,
    ) -> Result<(HeaderMap, Bytes), String> {
        let client = Client::new(roots, patience).unwrap();
        let question = Request::builder().uri(address);
        let question = question.body(BodyWrapper::default()).unwrap();
        let answer = client.request(question).await;
        let mut answer = answer.map_err(|why| why.to_string())?;
        Ok((
            answer.parts.headers,
            answer.body.into_bytes().await.unwrap(),
        ))
    }

    #[tokio::test]
    async fn an_answer_that_is_too_large_is_not_read_to_its_end() {
        let stand_in = stand_in();
        let ask = || asked(known(&stand_in), &stand_in.directory, LONG);
        let says = |more: String, length| Instead::Says(200, more, "x".repeat(length));
        stand_in.instead("directory", says(String::new(), limits::ANSWER));
        assert_eq!(ask().await.unwrap().1.len(), limits::ANSWER);
        let too_large = NoAnswer::TooLarge.to_string();
        for instead in [says(String::new(), limits::ANSWER + 1), Instead::NoEnd] {
            stand_in.instead("directory", instead);
            assert_eq!(ask().await.unwrap_err(), too_large);
        }
        // Neither is what stands before it.
        let line = format!("X: {}\r\n", "x".repeat(limits::HEAD));
        stand_in.instead("directory", says(line, 1));
        assert_eq!(ask().await.unwrap_err(), NoAnswer::Http.to_string());
    }

    #[tokio::test]
    async fn nobody_waits_for_long() {
        let stand_in = stand_in();
        stand_in.instead("directory", Instead::Nothing);
        // This one takes connections and does not even speak TLS.
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let silent = format!("https://localhost:{}/", silent.local_addr().unwrap().port());
        for address in [&stand_in.directory, &silent] {
            let start = Instant::now();
            let patience = Duration::from_millis(300);
            let answer = asked(known(&stand_in), address, patience).await;
            assert_eq!(answer.unwrap_err(), NoAnswer::TooSlow.to_string());
            assert!(start.elapsed() < LONG, "{address}");
        }
    }

    /// The library reckons with this number, and one without a limit would be a fault there.
    #[tokio::test]
    async fn a_wait_without_measure_is_passed_over() {
        let stand_in = stand_in();
        for (wait, is_kept) in [
            ("0", true),
            ("3600", true),
            ("3601", false),
            ("18446744073709551615", false),
            ("-1", false),
            ("Fri, 31 Dec 9999 23:59:59 GMT", false),
            ("soon", false),
        ] {
            let line = format!("Retry-After: {wait}\r\n");
            stand_in.instead("directory", Instead::Says(200, line, String::new()));
            let answer = asked(known(&stand_in), &stand_in.directory, LONG).await;
            let kept = answer.unwrap().0;
            let kept = kept.get(RETRY_AFTER).map(|kept| kept.to_str().unwrap());
            assert_eq!(kept, is_kept.then_some(wait));
        }
    }

    #[tokio::test]
    async fn only_whoever_is_vouched_for_is_asked_and_only_over_https() {
        let stand_in = stand_in();
        let address = stand_in.directory.as_str();
        let unknown = asked(RootCertStore::empty(), address, LONG).await;
        assert_eq!(unknown.unwrap_err(), NoAnswer::Certificate.to_string());
        // It is the same machine, and the certificate is for the name.
        let number = address.replace("localhost", "127.0.0.1");
        let number = asked(known(&stand_in), &number, LONG).await;
        assert_eq!(number.unwrap_err(), NoAnswer::Certificate.to_string());
        for address in [
            address.replace("https", "http"),
            address.replace("localhost", "somebody@localhost"),
            address.replace("localhost", "[::1]"),
            "/directory".to_owned(),
        ] {
            let answer = asked(known(&stand_in), &address, LONG).await;
            assert_eq!(
                answer.unwrap_err(),
                NoAnswer::Address.to_string(),
                "{address}"
            );
        }
        assert!(stand_in.seen().doors.is_empty());
        assert!(asked(known(&stand_in), address, LONG).await.is_ok());
    }

    #[tokio::test]
    async fn whoever_is_not_there_is_said_to_be_so() {
        let stand_in = stand_in();
        let nobody = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = nobody.local_addr().unwrap().port();
        drop(nobody);
        let nobody = asked(
            known(&stand_in),
            &format!("https://localhost:{port}/"),
            LONG,
        )
        .await;
        assert_eq!(
            nobody.unwrap_err(),
            "it cannot be reached (connection refused)"
        );
    }
}
