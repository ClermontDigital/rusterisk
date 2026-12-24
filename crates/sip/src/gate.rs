//! Decides which packets are read at all. It keeps nothing of those that it turns away.

use std::net::IpAddr;

use types::{Net, limits};

use crate::Path;

#[derive(Debug)]
pub struct Gate {
    local: Vec<Net>,
}

/// Why a packet was turned away. The sender gets no reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// Not a message: phones send a few bytes now and then to keep their way through a router open.
    Nothing,
    Stranger,
    TooLong,
    TooManyHeaders,
}

impl Gate {
    pub fn new(local: Vec<Net>) -> Self {
        Self { local }
    }

    /// Whether a desk phone can be there.
    pub fn is_local(&self, address: IpAddr) -> bool {
        self.local.iter().any(|net| net.contains(address))
    }

    /// Gives the message without what stands in front of it.
    pub fn check<'a>(&self, path: Path, bytes: &'a [u8]) -> Result<&'a [u8], Dropped> {
        match path {
            Path::Udp { socket: 0, remote } if remote.port() != 0 => {
                if !self.is_local(remote.ip()) {
                    return Err(Dropped::Stranger);
                }
            }
            // Trunks and apps have no way in yet.
            _ => return Err(Dropped::Stranger),
        }
        if bytes.len() > limits::SIP_BYTES_UDP {
            return Err(Dropped::TooLong);
        }
        let is_break = |byte: &u8| matches!(byte, b'\r' | b'\n');
        let start = bytes.iter().position(|byte| !is_break(byte));
        let message = start.and_then(|start| bytes.get(start..));
        // Every message begins with a letter, or with a sign that a method may have.
        let message = message.filter(|message| message.first().is_some_and(u8::is_ascii_graphic));
        let message = message.ok_or(Dropped::Nothing)?;
        let end = message.windows(4).position(|part| part == b"\r\n\r\n");
        let head = message.get(..end.unwrap_or(message.len()));
        let lines = head.unwrap_or_default().split(|byte| *byte == b'\n');
        // The first line is not a header, and one that begins with a space belongs to another.
        let is_header = |line: &&[u8]| !matches!(line.first(), Some(b' ' | b'\t'));
        if lines.skip(1).filter(is_header).count() > limits::SIP_HEADERS {
            return Err(Dropped::TooManyHeaders);
        }
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> Gate {
        Gate::new(vec!["192.168.0.0/16".parse().unwrap()])
    }

    fn from(remote: &str) -> Path {
        let remote = remote.parse().unwrap();
        Path::Udp { socket: 0, remote }
    }

    #[test]
    fn only_local_networks_get_in() {
        let check = |path| gate().check(path, b"OPTIONS");
        assert_eq!(check(from("192.168.1.5:5060")), Ok(&b"OPTIONS"[..]));
        for remote in [
            "203.0.113.5:5060",
            "10.0.0.1:5060",
            "[::1]:5060",
            "192.168.1.5:0",
        ] {
            assert_eq!(check(from(remote)), Err(Dropped::Stranger), "{remote}");
        }
        let remote = "192.168.1.5:5060".parse().unwrap();
        for path in [Path::Udp { socket: 1, remote }, Path::App { connection: 1 }] {
            assert_eq!(check(path), Err(Dropped::Stranger));
        }
    }

    #[test]
    fn packets_have_a_largest_size() {
        let path = from("192.168.1.5:5060");
        let longest = [b'a'; limits::SIP_BYTES_UDP];
        assert_eq!(gate().check(path, &longest), Ok(&longest[..]));
        let longer = [b'a'; limits::SIP_BYTES_UDP + 1];
        assert_eq!(gate().check(path, &longer), Err(Dropped::TooLong));
    }

    #[test]
    fn messages_have_a_largest_number_of_headers() {
        let path = from("192.168.1.5:5060");
        let message = |headers: usize| {
            let headers = "a: b\r\n c\r\n".repeat(headers);
            format!("OPTIONS sip:a SIP/2.0\r\n{headers}\r\n1\n2\n3").into_bytes()
        };
        let most = message(limits::SIP_HEADERS);
        assert_eq!(gate().check(path, &most), Ok(&most[..]));
        let more = message(limits::SIP_HEADERS + 1);
        assert_eq!(gate().check(path, &more), Err(Dropped::TooManyHeaders));
    }

    #[test]
    fn what_is_not_a_message() {
        let path = from("192.168.1.5:5060");
        for nothing in [&b""[..], b"\r\n\r\n", b"\0", b"\0\x01\0\x08", b"\r\n \r\n"] {
            assert_eq!(gate().check(path, nothing), Err(Dropped::Nothing));
        }
        assert_eq!(gate().check(path, b"\r\n\r\nBYE"), Ok(&b"BYE"[..]));
    }
}
