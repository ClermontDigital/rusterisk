//! How the commands of this program ask the server that runs beside them. The kernel says that they
//! are the same user, so they need no password, and get nothing but what is made for them.

use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use preface::{Preface, Tls};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    time::timeout,
};

use crate::config::Config;

const ANSWERS_WITHIN: Duration = Duration::from_secs(3);
const LONGEST_ANSWER: u64 = 64 * 1024;

/// The status and the body of the answer.
pub async fn get(config: &Config, path: &str) -> io::Result<(u16, String)> {
    // It comes for nobody else.
    let mut request = preface::write(Preface {
        client: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0),
        tls: Tls::V1_3,
    });
    // The server does not look at the name, but a request without one is no HTTP.
    let host = config.name.as_ref().map(ToString::to_string);
    let host = host.as_deref().unwrap_or("localhost");
    request.push_str(&format!(
        "GET {path} HTTP/1.1\r\nConnection: close\r\nHost: {host}\r\n\r\n"
    ));
    let answer = async {
        let mut stream = UnixStream::connect(&config.web_socket).await?;
        stream.write_all(request.as_bytes()).await?;
        let mut answer = Vec::new();
        let mut stream = stream.take(LONGEST_ANSWER);
        stream.read_to_end(&mut answer).await?;
        Ok::<_, io::Error>(String::from_utf8_lossy(&answer).into_owned())
    };
    let answer = timeout(ANSWERS_WITHIN, answer).await??;
    let read = answer.strip_prefix("HTTP/1.1 ").and_then(|answer| {
        let (head, body) = answer.split_once("\r\n\r\n")?;
        Some((head.get(..3)?.parse().ok()?, body.to_owned()))
    });
    read.ok_or_else(|| io::Error::other("the server gave no whole answer"))
}
