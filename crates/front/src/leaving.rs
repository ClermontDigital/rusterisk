//! Connections that have ended in the ordinary way.
//!
//! Such a client has been told that this is the end, and the kernel has everything that was for
//! it. What the client has not confirmed yet waits in the kernel, so the front keeps the
//! connection for a moment longer, outside the places, and then lets go of it. Only so many are
//! kept at a time. For one more, the address that has the most of them gives up its oldest.
//!
//! Whatever the front lets go of, here or anywhere else, the kernel keeps nothing of: if the
//! client has not ended the connection as well by then, it is reset. Every connection is told
//! so by the kernel when it comes, see `listen`, and nothing ever takes that back. So it holds
//! for a place that is taken away and for a fault of ours as well, where no code of ours runs
//! for the connection any more.

use std::{
    collections::VecDeque,
    net::{Ipv4Addr, TcpStream},
    sync::{Mutex, PoisonError},
    time::Instant,
};

use crate::limits;

/// One that is kept: the moment at which it ended, the address of its client, and the
/// connection.
type Kept = (Instant, Ipv4Addr, TcpStream);

/// Those that are kept, in the order in which they ended.
#[derive(Debug, Default)]
pub struct Leaving {
    kept: Mutex<VecDeque<Kept>>,
}

impl Leaving {
    /// Keeps one more. Those whose time is over go first. If it is one too many then, the
    /// address that has the most kept, this one counted, gives up its own oldest. So one goes
    /// before its time only when no address has more kept than its own.
    pub fn keep(&self, connection: TcpStream, from: Ipv4Addr, now: Instant) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        Self::let_go(&mut kept, now);
        kept.push_back((now, from, connection));
        while kept.len() > limits::LEAVERS {
            let Some(goes) = Self::gives_way(&kept) else {
                break;
            };
            kept.remove(goes);
        }
    }

    /// Lets go of those whose time is over.
    pub fn look(&self, now: Instant) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        Self::let_go(&mut kept, now);
    }

    fn let_go(kept: &mut VecDeque<Kept>, now: Instant) {
        let over = |since: Instant| now.saturating_duration_since(since) >= limits::LEAVING;
        while kept.front().is_some_and(|(since, ..)| over(*since)) {
            kept.pop_front();
        }
    }

    /// Which of them gives way: the oldest of the address that has the most. If several
    /// addresses have the most, it is the oldest of all of theirs. They stand in the order in
    /// which they ended, so the first that is found is the oldest.
    fn gives_way(kept: &VecDeque<Kept>) -> Option<usize> {
        let has = |address: Ipv4Addr| kept.iter().filter(|one| one.1 == address).count();
        let most = kept.iter().map(|one| has(one.1)).max()?;
        kept.iter().position(|one| has(one.1) == most)
    }
}

#[cfg(test)]
pub mod testing {
    use std::{
        io::{self, Read},
        net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
        sync::{Mutex, MutexGuard, PoisonError},
        time::Duration,
    };

    use rustix::net::sockopt;

    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    /// A test that fills the row holds many connections, and a system gives a program only so
    /// many files. So such tests run one after the other, each for as long as it has this.
    pub fn alone() -> MutexGuard<'static, ()> {
        ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
    }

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

    /// So many more from one address, all kept at this moment. Gives their clients, the oldest
    /// first.
    fn kept_from(leaving: &Leaving, from: u8, count: usize, now: Instant) -> Vec<TcpStream> {
        let clients = (0..count).map(|_| {
            let (ours, client) = connection();
            leaving.keep(ours, Ipv4Addr::new(192, 0, 2, from), now);
            client
        });
        clients.collect()
    }

    /// Only so many are kept. Here each address has one, so for one more the oldest of all is
    /// let go of: it is reset, and the others stay.
    #[test]
    fn only_so_many_are_kept_and_among_addresses_with_as_many_the_oldest_goes() {
        let _alone = alone();
        let leaving = Leaving::default();
        let now = Instant::now();
        let addresses = u8::try_from(limits::LEAVERS).unwrap();
        let mut clients: Vec<TcpStream> = (1..=addresses)
            .flat_map(|from| kept_from(&leaving, from, 1, now))
            .collect();
        assert!(clients.iter().all(is_open));
        let one_more = kept_from(&leaving, addresses + 1, 1, now);
        let oldest = clients.remove(0);
        assert!(is_reset(&end_of(&oldest)));
        assert!(clients.iter().chain(&one_more).all(is_open));
    }

    /// One goes before its time only when no address has more kept than its own. Here one
    /// address has a single one, the oldest of all, and another has all the others. When that
    /// other one brings more, it is its own oldest that goes each time.
    #[test]
    fn one_goes_before_its_time_only_when_no_address_has_more_kept_than_its_own() {
        let _alone = alone();
        let leaving = Leaving::default();
        let now = Instant::now();
        let single = kept_from(&leaving, 1, 1, now);
        let mut many = kept_from(&leaving, 2, limits::LEAVERS - 1, now);
        for _ in 0..3 {
            many.extend(kept_from(&leaving, 2, 1, now));
            let oldest = many.remove(0);
            assert!(is_reset(&end_of(&oldest)));
            assert!(single.iter().chain(&many).all(is_open));
        }
    }

    /// The address with the most gives up its own oldest also when the one more comes from
    /// another address, and although the oldest of all belongs to somebody else.
    #[test]
    fn the_address_with_the_most_gives_up_its_oldest_whoever_has_the_oldest_of_all() {
        let _alone = alone();
        let leaving = Leaving::default();
        let now = Instant::now();
        let oldest_of_all = kept_from(&leaving, 1, 1, now);
        let mut many = kept_from(&leaving, 2, limits::LEAVERS - 1, now);
        let one_more = kept_from(&leaving, 3, 1, now);
        let gone = many.remove(0);
        assert!(is_reset(&end_of(&gone)));
        let mut stay = oldest_of_all.iter().chain(&many).chain(&one_more);
        assert!(stay.all(is_open));
    }

    /// Those whose time is over go before anybody gives way. Here the time of the oldest is
    /// over when one more comes, so it goes, and the address with the most keeps all of its
    /// own.
    #[test]
    fn one_whose_time_is_over_goes_before_any_that_is_still_in_its_time() {
        let _alone = alone();
        let leaving = Leaving::default();
        let began = Instant::now();
        let first = kept_from(&leaving, 1, 1, began);
        let later = began + Duration::from_secs(1);
        let many = kept_from(&leaving, 2, limits::LEAVERS - 1, later);
        let one_more = kept_from(&leaving, 3, 1, began + limits::LEAVING);
        assert!(first.iter().all(|client| is_reset(&end_of(client))));
        assert!(many.iter().chain(&one_more).all(is_open));
    }

    /// Each is kept for so long, and then it is let go of. Its client has not ended it by
    /// then, so it is reset.
    #[test]
    fn what_has_ended_is_kept_for_a_moment_and_no_longer() {
        let leaving = Leaving::default();
        let began = Instant::now();
        let first = kept_from(&leaving, 1, 1, began).remove(0);
        let later = began + Duration::from_secs(1);
        let second = kept_from(&leaving, 1, 1, later).remove(0);

        leaving.look(began + limits::LEAVING - Duration::from_millis(1));
        assert!(is_open(&first) && is_open(&second));
        leaving.look(began + limits::LEAVING);
        assert!(is_reset(&end_of(&first)));
        assert!(is_open(&second));
        leaving.look(later + limits::LEAVING);
        assert!(is_reset(&end_of(&second)));
    }
}
