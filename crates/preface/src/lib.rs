//! The line in front of a connection that the front passes on. After it comes what the client
//! sends, and nothing else.
//!
//! ```text
//! 1 192.0.2.1 50000 1.3
//! ```
//!
//! The version of this form, the address and the port of the client, the version of TLS, and a line
//! feed. Whoever reads it has to know from the kernel that it comes from the front. An address in
//! it is good for limits, for records and to show it. It is never a local one, chooses no office,
//! and proves nobody.
//!
//! The line for an app or a page says more, see [`app`]. [`problem`] is the other thing that a
//! front says: the file about its certificate.

pub mod app;
pub mod problem;

use std::{
    error::Error,
    fmt::{self, Display, Formatter},
    net::{Ipv4Addr, SocketAddrV4},
};

/// With the line feed. The first version needs 28, and a later one may say more.
pub const LONGEST: usize = 64;

const VERSION: &str = "1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preface {
    pub client: SocketAddrV4,
    pub tls: Tls,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tls {
    V1_2,
    V1_3,
}

/// There is no such line. The connection is of no use then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoPreface;

impl Display for NoPreface {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a connection does not begin with a line of version {VERSION}"
        )
    }
}

impl Error for NoPreface {}

pub fn write(preface: Preface) -> String {
    begin(preface) + "\n"
}

/// The words that every line begins with.
fn begin(preface: Preface) -> String {
    let Preface { client, tls } = preface;
    let tls = match tls {
        Tls::V1_2 => "1.2",
        Tls::V1_3 => "1.3",
    };
    format!("{VERSION} {} {} {tls}", client.ip(), client.port())
}

/// Reads what has come so far. Also gives how many bytes the line has, because what the client sends
/// can have come with it. `Ok(None)`: the end of the line is still missing.
pub fn read(bytes: &[u8]) -> Result<Option<(Preface, usize)>, NoPreface> {
    let mut lines = bytes.splitn(2, |byte| *byte == b'\n');
    let line = lines.next().unwrap_or_default();
    if line.len() >= LONGEST {
        return Err(NoPreface);
    }
    if lines.next().is_none() {
        return Ok(None);
    }
    let preface = parse(line).ok_or(NoPreface)?;
    Ok(Some((preface, line.len() + 1)))
}

fn parse(line: &[u8]) -> Option<Preface> {
    let line = str::from_utf8(line).ok()?;
    let preface = parse_client(&mut line.split(' ').skip(1))?;
    // So there is one form only, also of a port: +80 and 080 are none.
    (write(preface).strip_suffix('\n') == Some(line)).then_some(preface)
}

fn parse_client<'a>(words: &mut impl Iterator<Item = &'a str>) -> Option<Preface> {
    let address: Ipv4Addr = words.next()?.parse().ok()?;
    let port = words.next()?.parse().ok()?;
    let tls = match words.next()? {
        "1.2" => Tls::V1_2,
        "1.3" => Tls::V1_3,
        _ => return None,
    };
    let client = SocketAddrV4::new(address, port);
    Some(Preface { client, tls })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preface(client: &str, tls: Tls) -> Preface {
        let client = client.parse().unwrap();
        Preface { client, tls }
    }

    #[test]
    fn what_is_written_can_be_read() {
        for (client, tls, text) in [
            ("192.0.2.1:50000", Tls::V1_3, "1 192.0.2.1 50000 1.3\n"),
            ("0.0.0.0:0", Tls::V1_2, "1 0.0.0.0 0 1.2\n"),
            (
                "255.255.255.255:65535",
                Tls::V1_2,
                "1 255.255.255.255 65535 1.2\n",
            ),
        ] {
            let preface = preface(client, tls);
            assert_eq!(write(preface), text);
            assert_eq!(read(text.as_bytes()), Ok(Some((preface, text.len()))));
            // With what the client sends, whatever that is.
            for rest in ["\n", "GET / HTTP/1.1\r\n\r\n", "1 192.0.2.9 1 1.3\n"] {
                let all = [text, rest].concat();
                assert_eq!(read(all.as_bytes()), Ok(Some((preface, text.len()))));
            }
            for end in 0..text.len() {
                assert_eq!(read(&text.as_bytes()[..end]), Ok(None), "{end}");
            }
            assert!(text.len() <= 28);
        }
    }

    #[test]
    fn nothing_else_is_read() {
        for line in [
            "",
            "\n",
            "1",
            "2 192.0.2.1 50000 1.3",
            "01 192.0.2.1 50000 1.3",
            "192.0.2.1 50000 1.3",
            " 1 192.0.2.1 50000 1.3",
            "1  192.0.2.1 50000 1.3",
            "1\t192.0.2.1 50000 1.3",
            "1 192.0.2.1 50000 1.3 ",
            "1 192.0.2.1 50000 1.3\r",
            "1 192.0.2.1 50000 1.3 1.3",
            "1 192.0.2.1 50000",
            "1 192.0.2.1 50000 1.1",
            "1 192.0.2.1 50000 1.30",
            "1 192.0.2.1:50000 1.3",
            "1 192.0.2.1 65536 1.3",
            "1 192.0.2.1 +80 1.3",
            "1 192.0.2.1 080 1.3",
            "1 192.0.2.1 -1 1.3",
            "1 192.0.2 50000 1.3",
            "1 192.0.2.256 50000 1.3",
            "1 192.0.2.01 50000 1.3",
            "1 ::1 50000 1.3",
            "1 ::ffff:192.0.2.1 50000 1.3",
            "1 localhost 50000 1.3",
            "GET / HTTP/1.1\r",
        ] {
            let text = format!("{line}\n");
            assert_eq!(read(text.as_bytes()), Err(NoPreface), "{line}");
        }
        assert_eq!(read(b"1 192.0.2.1 50000 1.3\xff\n"), Err(NoPreface));
    }

    /// Whoever reads needs no more room than that.
    #[test]
    fn a_line_that_does_not_end_is_none() {
        assert_eq!(read(&[b'1'; LONGEST - 1]), Ok(None));
        assert_eq!(read(&[b'1'; LONGEST]), Err(NoPreface));
        let late = [&[b'1'; LONGEST][..], b"\n"].concat();
        assert_eq!(read(&late), Err(NoPreface));
    }
}
