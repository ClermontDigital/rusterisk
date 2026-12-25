//! The ports for signalling: one for desk phones, and one for each phone line.
//!
//! Those for lines are open from the start, whatever the site says. So a new line works without a
//! restart, and when one is removed, no other has to move. What comes to a port without a line is
//! turned away by `Sip` before it is read.
//!
//! Each has buffers of its own. So a flood on one takes no room from the others, neither for what
//! comes nor for what waits to leave.

use std::{
    collections::VecDeque,
    future::poll_fn,
    io, iter,
    net::{self, SocketAddr},
    task::Poll,
};

use rustix::{
    io::Errno,
    net::{RecvFlags, SendFlags, recvfrom, sendto},
};
use tokio::{io::Interest, net::UdpSocket};

/// Their numbers are those in `sip::Path`: 0 is the one for desk phones.
#[derive(Debug)]
pub struct Sockets {
    pub phones: UdpSocket,
    /// In the order of `limits::TRUNK_PORTS`, from 1 on.
    pub lines: Vec<UdpSocket>,
}

impl Sockets {
    /// This has to be done in a runtime.
    pub fn new(phones: net::UdpSocket, lines: Vec<net::UdpSocket>) -> io::Result<Self> {
        let lines = lines.into_iter().map(UdpSocket::from_std);
        Ok(Self {
            phones: UdpSocket::from_std(phones)?,
            lines: lines.collect::<io::Result<_>>()?,
        })
    }

    /// Whether there is any port for lines.
    pub fn has_lines(&self) -> bool {
        !self.lines.is_empty()
    }

    pub fn get(&self, number: u16) -> Option<&UdpSocket> {
        match number.checked_sub(1) {
            None => Some(&self.phones),
            Some(line) => self.lines.get(usize::from(line)),
        }
    }

    /// Ends when there can be something to read. What is wrong with a socket shows when it is read.
    pub async fn readable(&self) {
        any_readable(iter::once(&self.phones).chain(&self.lines)).await;
    }

    /// The same only for the ports of lines. Without any, it never ends.
    pub async fn lines_readable(&self) {
        any_readable(self.lines.iter()).await;
    }

    /// In which order they are read.
    pub fn turns(&self) -> Turns {
        Turns {
            phones: true,
            ..self.turns_of_lines()
        }
    }

    /// The same without the port for phones.
    pub fn turns_of_lines(&self) -> Turns {
        Turns {
            phones: false,
            were_phones: false,
            lines: (1..).take(self.lines.len()).collect(),
        }
    }
}

async fn any_readable<'a>(sockets: impl Iterator<Item = &'a UdpSocket> + Clone) {
    poll_fn(|context| {
        let mut is_readable = false;
        // Each of them is asked, or nothing would wake this thread when something comes there.
        for socket in sockets.clone() {
            is_readable |= socket.poll_recv_ready(context).is_ready();
        }
        match is_readable {
            true => Poll::Ready(()),
            false => Poll::Pending,
        }
    })
    .await;
}

/// Phones have every second turn for as long as something waits for them, however much comes to the
/// ports for lines. Those can be reached from the internet.
#[derive(Debug)]
pub struct Turns {
    /// Whether something can still wait there.
    phones: bool,
    were_phones: bool,
    /// Those where something can still wait, the next one first.
    lines: VecDeque<u16>,
}

impl Turns {
    /// The number of the socket to read. `None`: nothing waits anywhere.
    pub fn next(&mut self) -> Option<u16> {
        self.were_phones = self.phones && (!self.were_phones || self.lines.is_empty());
        if self.were_phones {
            return Some(0);
        }
        let line = self.lines.pop_front()?;
        self.lines.push_back(line);
        Some(line)
    }

    /// Nothing waits there any more.
    pub fn is_empty(&mut self, number: u16) {
        match number {
            0 => self.phones = false,
            _ => self.lines.retain(|line| *line != number),
        }
    }
}

/// Asks the system itself. The runtime goes by what it last knew about the socket, and looks at it
/// again only when this thread waits, which it does not do in a flood.
///
/// If the system has no room, the packet is lost, as it can be on its way.
pub fn send(socket: &UdpSocket, remote: SocketAddr, packet: &[u8]) -> io::Result<()> {
    sendto(socket, packet, SendFlags::empty(), &remote)?;
    Ok(())
}

/// Not by the runtime either: it knows nothing of what has come since it last looked itself. When
/// the engine is asked to stop, nothing would be read any more. This needs a runtime with one
/// thread: with several, a packet could come between the two looks and stay unnoticed.
pub fn receive(socket: &UdpSocket, bytes: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
    match recvfrom(socket, bytes, RecvFlags::empty()) {
        Ok((length, _, Some(remote))) => Ok((length, remote.try_into()?)),
        Ok((_, _, None)) => Err(io::Error::other("nobody has sent it")),
        // The runtime hears of that, or `readable` would never wait again.
        Err(Errno::AGAIN) => {
            let is_empty = || Err(Errno::AGAIN.into());
            socket.try_io(Interest::READABLE, is_empty)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time;

    use super::*;
    use crate::test_support::{HERE, LONG, phone};

    fn open() -> net::UdpSocket {
        let socket = net::UdpSocket::bind((HERE, 0)).unwrap();
        socket.set_nonblocking(true).unwrap();
        socket
    }

    fn sockets(lines: usize) -> Sockets {
        let lines = std::iter::repeat_with(open).take(lines);
        Sockets::new(open(), lines.collect()).unwrap()
    }

    /// The numbers that are read, if so much waits at each of them.
    fn order(mut turns: Turns, mut waiting: [usize; 4]) -> Vec<u16> {
        let mut read = Vec::new();
        while let Some(number) = turns.next() {
            let left = &mut waiting[usize::from(number)];
            match left.checked_sub(1) {
                Some(rest) => {
                    *left = rest;
                    read.push(number);
                }
                None => turns.is_empty(number),
            }
        }
        read
    }

    #[tokio::test]
    async fn phones_have_every_second_turn_however_much_comes_to_the_lines() {
        let sockets = sockets(3);
        let with_a_flood = order(sockets.turns(), [4, 50, 1, 2]);
        assert_eq!(with_a_flood[..8], [0, 1, 0, 2, 0, 3, 0, 1]);
        // Once nothing waits for them, the lines have all of it.
        assert_eq!(with_a_flood.len(), 4 + 50 + 1 + 2);
        assert_eq!(order(sockets.turns(), [3, 0, 0, 0]), [0; 3]);
        assert_eq!(order(sockets.turns(), [0, 2, 0, 2]), [1, 3, 1, 3]);
        assert!(order(sockets.turns(), [0; 4]).is_empty());
        // At the end, only the lines are read.
        assert_eq!(order(sockets.turns_of_lines(), [5, 2, 0, 1]), [1, 3, 1]);
        let without_lines = self::sockets(0);
        assert!(!without_lines.has_lines());
        assert_eq!(order(without_lines.turns(), [3, 5, 5, 5]), [0; 3]);
        assert!(order(without_lines.turns_of_lines(), [3; 4]).is_empty());
    }

    #[tokio::test]
    async fn each_port_has_its_number() {
        let (phones, lines) = (open(), [open(), open()]);
        let [first, second] = lines.each_ref().map(|it| it.local_addr().unwrap());
        let expected = [phones.local_addr().unwrap(), first, second];
        let sockets = Sockets::new(phones, lines.into()).unwrap();
        for (number, expected) in (0..).zip(expected) {
            let socket = sockets.get(number).unwrap();
            assert_eq!(socket.local_addr().unwrap(), expected);
        }
        assert!(sockets.get(3).is_none() && sockets.get(u16::MAX).is_none());
    }

    #[tokio::test]
    async fn a_packet_at_any_port_wakes_the_thread_and_then_it_rests_again() {
        let sockets = sockets(2);
        let short = Duration::from_millis(20);
        let (other, from) = phone();
        for number in [0, 1, 2, 1] {
            let socket = sockets.get(number).unwrap();
            other.send_to(b"x", socket.local_addr().unwrap()).unwrap();
            time::timeout(LONG, sockets.readable()).await.unwrap();
            // Only what is for lines counts at the end.
            let of_lines = time::timeout(short, sockets.lines_readable()).await;
            assert_eq!(of_lines.is_ok(), number > 0);
            assert_eq!(receive(socket, &mut [0; 9]).unwrap(), (1, from));
            let error = receive(socket, &mut [0; 9]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
            let rests = time::timeout(short, sockets.readable()).await;
            assert!(rests.is_err(), "{number}");
        }
        let without_lines = self::sockets(0);
        let rests = time::timeout(short, without_lines.lines_readable()).await;
        assert!(rests.is_err());
    }
}
