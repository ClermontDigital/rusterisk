//! Calls that come while the engine waits for its disk.

use std::{
    net::{SocketAddr, UdpSocket},
    time::Duration,
};

use tokio::{sync::oneshot, time};
use types::{Net, limits::SIP_BYTES_UDP};

/// What waits: calls, and that a caller has hung up again.
const KEPT: [&[u8]; 2] = [b"INVITE ", b"CANCEL "];
/// How many of each kind wait, and how many of one address. Behind it can be several phones.
const MOST: usize = 100;
const MOST_OF_ONE: usize = 8;
/// How often it reads, and how much each time. That is more than phones send, also when all of them
/// start together after a power cut.
const EVERY: Duration = Duration::from_millis(10);
const PACKETS_IN_A_ROW: usize = 64;

/// What somebody has sent, and from where.
pub type Early = (SocketAddr, Box<[u8]>);

/// Until the engine begins, it reads the port, or phones that want to sign in would fill it and a
/// call for help would have no room. Nobody gets an answer. What it throws away, phones say again.
pub async fn read(
    socket: UdpSocket,
    local: Vec<Net>,
    mut begins: oneshot::Receiver<()>,
) -> Vec<Early> {
    let mut calls = Vec::new();
    // One byte more than allowed, so that it shows which ones are too long.
    let mut bytes = vec![0; SIP_BYTES_UDP + 1];
    while time::timeout(EVERY, &mut begins).await.is_err() {
        for _ in 0..PACKETS_IN_A_ROW {
            let Ok((length, from)) = socket.recv_from(&mut bytes) else {
                break;
            };
            let is_local = local.iter().any(|net| net.contains(from.ip()));
            if is_local && length <= SIP_BYTES_UDP {
                let packet = bytes.get(..length).unwrap_or_default();
                keep(&mut calls, from, packet);
            }
        }
    }
    calls
}

/// `None`: it does not wait.
fn kind(message: &[u8]) -> Option<&'static [u8]> {
    KEPT.into_iter().find(|kind| message.starts_with(kind))
}

/// Phones may send blank lines in front.
fn without_blank_lines(mut packet: &[u8]) -> &[u8] {
    while let [b'\r' | b'\n', rest @ ..] = packet {
        packet = rest;
    }
    packet
}

/// A phone repeats a message as it was, so the same one is there once.
fn keep(calls: &mut Vec<Early>, from: SocketAddr, packet: &[u8]) {
    let message = without_blank_lines(packet);
    let Some(its_kind) = kind(message) else {
        return;
    };
    let same = || calls.iter().filter(|(_, old)| kind(old) == Some(its_kind));
    let of_one = same().filter(|(other, _)| other.ip() == from.ip());
    let has_room = same().count() < MOST && of_one.count() < MOST_OF_ONE;
    let new = (from, message.into());
    if has_room && !calls.contains(&new) {
        calls.push(new);
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;
    use crate::test_support::phone;

    #[tokio::test]
    async fn each_call_waits_once_and_nobody_hears_anything() {
        let (port, address) = phone();
        port.set_nonblocking(true).unwrap();
        let [(a, from_a), (b, from_b)] = [phone(), phone()];
        let too_long = [b"INVITE ".as_slice(), &[b'x'; SIP_BYTES_UDP]].concat();
        for (net, is_local) in [("127.0.0.0/8", true), ("192.168.0.0/16", false)] {
            let (begin, begins) = oneshot::channel();
            let local = vec![net.parse().unwrap()];
            let early = tokio::spawn(read(port.try_clone().unwrap(), local, begins));
            for _ in 0..4 {
                // More than it reads at once.
                for _ in 0..30 {
                    a.send_to(b"REGISTER sip:a", address).unwrap();
                }
                a.send_to(b"INVITE sip:000", address).unwrap();
                b.send_to(b"INVITE sip:000", address).unwrap();
                b.send_to(&too_long, address).unwrap();
                time::sleep(EVERY).await;
            }
            while port.peek_from(&mut [0; 20]).is_ok() {
                time::sleep(EVERY).await;
            }
            drop(begin);
            let calls = [from_a, from_b].map(|from| (from, b"INVITE sip:000".as_slice().into()));
            let expected = if is_local { calls.to_vec() } else { Vec::new() };
            assert_eq!(early.await.unwrap(), expected);
        }
        for phone in [a, b] {
            phone.set_nonblocking(true).unwrap();
            let error = phone.recv_from(&mut [0; 20]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        }
    }

    /// Once the engine begins, the network reads the port itself.
    #[tokio::test]
    async fn it_ends_at_once_when_the_engine_begins() {
        let (port, _) = phone();
        port.set_nonblocking(true).unwrap();
        let (begin, begins) = oneshot::channel();
        drop(begin);
        let early = read(port, vec!["127.0.0.0/8".parse().unwrap()], begins);
        let early = time::timeout(Duration::from_secs(1), early).await;
        assert_eq!(early.unwrap(), []);
    }

    #[test]
    fn a_call_waits_and_so_does_its_end() {
        let from = SocketAddr::from(([192, 168, 1, 5], 5060));
        let mut calls = Vec::new();
        let kept = ["INVITE sip:1", "CANCEL sip:1", "INVITE sip:2"];
        // Blank lines in front do not count, and make no other call of it.
        let again = ["\n\nINVITE sip:1", "\nCANCEL sip:3", "\r\nINVITE sip:4"];
        let others = ["", "\r\n", "\nBYE sip:1", " INVITE sip:5", "INVITE"];
        for packet in kept.iter().chain(&again).chain(&others).chain(&kept) {
            keep(&mut calls, from, packet.as_bytes());
        }
        let more = ["CANCEL sip:3", "INVITE sip:4"];
        let expected = kept.into_iter().chain(more);
        let expected: Vec<Early> = expected.map(|it| (from, it.as_bytes().into())).collect();
        assert_eq!(calls, expected);
    }

    #[test]
    fn nobody_takes_the_room_of_all_others() {
        // Neither do ends take the room of calls, nor calls the room of ends.
        for [many, other] in [["INVITE", "CANCEL"], ["CANCEL", "INVITE"]] {
            let message = |of: u8, n: u16| -> Early {
                let from = SocketAddr::from(([192, 168, 1, of], 5060 + n));
                (from, format!("{many} sip:{n}").into_bytes().into())
            };
            let mut kept = Vec::new();
            for of in 0..30 {
                for n in 0..20 {
                    let (from, packet) = message(of, n);
                    keep(&mut kept, from, &packet);
                }
            }
            let first = (0..30).flat_map(|of| (0..8).map(move |n| (of, n)));
            let mut first: Vec<_> = first.map(|(of, n)| message(of, n)).take(100).collect();
            assert_eq!(kept, first);
            let (from, _) = message(0, 0);
            let packet = format!("{other} sip:0").into_bytes();
            keep(&mut kept, from, &packet);
            first.push((from, packet.into()));
            assert_eq!(kept, first);
        }
    }
}
