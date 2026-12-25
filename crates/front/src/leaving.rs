//! Connections that have ended in the ordinary way.
//!
//! Such a client has been told that this is the end, and the kernel has everything that was for
//! it. What the client has not confirmed yet waits in the kernel, so the front keeps the
//! connection for a moment longer, outside the places, and then lets go of it.
//!
//! Whatever the front lets go of, here or anywhere else, the kernel keeps nothing of: if the
//! client has not ended the connection as well by then, it is reset. Every connection is told
//! so by the kernel when it comes, see `listen`, and nothing ever takes that back. So it holds
//! for a place that is taken away and for a fault of ours as well, where no code of ours runs
//! for the connection any more.

use std::{
    collections::VecDeque,
    net::TcpStream,
    sync::{Mutex, PoisonError},
    time::Instant,
};

use crate::limits;

/// Those that are kept, the oldest first, each with the moment at which it ended.
#[derive(Debug, Default)]
pub struct Leaving {
    kept: Mutex<VecDeque<(Instant, TcpStream)>>,
}

impl Leaving {
    /// Keeps one more. If that is one too many, the oldest goes.
    pub fn keep(&self, connection: TcpStream, now: Instant) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.push_back((now, connection));
        while kept.len() > limits::LEAVERS {
            kept.pop_front();
        }
    }

    /// Lets go of those whose time is over.
    pub fn look(&self, now: Instant) {
        let over = |since: Instant| now.saturating_duration_since(since) >= limits::LEAVING;
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        while kept.front().is_some_and(|(since, _)| over(*since)) {
            kept.pop_front();
        }
    }
}

#[cfg(test)]
pub mod testing {
    use std::{
        io::{self, Read},
        net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
        time::Duration,
    };

    use rustix::net::sockopt;

    /// Far longer than anything here takes. Reached only when a test fails.
    const LONG: Duration = Duration::from_secs(10);

    /// A client of a listener on this machine. How long it waits for the end of its connection
    /// is said here, while the connection is whole: not every system takes a setting for one
    /// that has been reset.
    pub fn client_of(listener: SocketAddr) -> TcpStream {
        let client = TcpStream::connect(listener).unwrap();
        client.set_read_timeout(Some(LONG)).unwrap();
        client
    }

    /// A connection as the front has it, and its client. The front's end is told what `listen`
    /// tells every connection of a front.
    pub fn connection() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = client_of(listener.local_addr().unwrap());
        let (ours, _) = listener.accept().unwrap();
        sockopt::set_socket_linger(&ours, Some(Duration::ZERO)).unwrap();
        (ours, client)
    }

    /// Whether the front has let go of the connection of this client, without waiting.
    pub fn is_open(client: &TcpStream) -> bool {
        client.set_nonblocking(true).unwrap();
        let mut from = client;
        let read = from.read(&mut [0; 16]);
        client.set_nonblocking(false).unwrap();
        matches!(read, Err(error) if error.kind() == io::ErrorKind::WouldBlock)
    }

    /// Waits until the front has let go of the connection of this client, and says how the
    /// client learns of it. The client is one of `client_of`, so it does not wait for ever.
    pub fn end_of(client: &TcpStream) -> io::Result<usize> {
        let mut from = client;
        from.read(&mut [0; 16])
    }
}

#[cfg(test)]
mod tests {
    use std::{io, time::Duration};

    use super::{testing::*, *};

    fn is_reset(end: &io::Result<usize>) -> bool {
        matches!(end, Err(error) if error.kind() == io::ErrorKind::ConnectionReset)
    }

    /// Only so many are kept. One more, and the oldest is let go of: it is reset, and the
    /// others stay.
    #[test]
    fn of_those_that_have_ended_only_so_many_are_kept_and_the_oldest_goes_first() {
        let leaving = Leaving::default();
        let now = Instant::now();
        let mut clients = Vec::new();
        for _ in 0..limits::LEAVERS {
            let (ours, client) = connection();
            leaving.keep(ours, now);
            clients.push(client);
        }
        assert!(clients.iter().all(is_open));
        let (ours, one_more) = connection();
        leaving.keep(ours, now);
        let oldest = clients.remove(0);
        assert!(is_reset(&end_of(&oldest)));
        assert!(clients.iter().all(is_open) && is_open(&one_more));
    }

    /// Each is kept for so long, and then it is let go of. Its client has not ended it by
    /// then, so it is reset.
    #[test]
    fn what_has_ended_is_kept_for_a_moment_and_no_longer() {
        let leaving = Leaving::default();
        let began = Instant::now();
        let (ours, first) = connection();
        leaving.keep(ours, began);
        let later = began + Duration::from_secs(1);
        let (ours, second) = connection();
        leaving.keep(ours, later);

        leaving.look(began + limits::LEAVING - Duration::from_millis(1));
        assert!(is_open(&first) && is_open(&second));
        leaving.look(began + limits::LEAVING);
        assert!(is_reset(&end_of(&first)));
        assert!(is_open(&second));
        leaving.look(later + limits::LEAVING);
        assert!(is_reset(&end_of(&second)));
    }
}
