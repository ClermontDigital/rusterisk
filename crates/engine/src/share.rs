//! Who can use how much of the room for packets that wait to leave.
//!
//! Linux looks for an address on a local network for about three seconds before it gives up. All that
//! is for this address waits meanwhile, and counts against the send buffer of its socket. All phones
//! share that one. So half of it is kept free for those that we know: phones that are signed in, and
//! the other ends of open calls. All others get what they ask for as long as less than half is in
//! use. If it is more, they ask again.
//!
//! It goes by the address and not by what is in a packet, because a call for help can begin without
//! a signature.

use std::{collections::HashMap, net::IpAddr, time::Duration};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use socket2::SockRef;
use tokio::net::UdpSocket;
use tracing::{info, warn};
use types::limits::{EMERGENCY_LEGS, LEGS, PHONES_SIGNED_IN};

/// What the system is asked for. Linux takes twice as much, because it counts what it needs itself
/// as well, and at most twice `net.core.wmem_max`. If it was much more, half of it would be enough
/// for more addresses than Linux looks for at once, which are about 1,000.
const SEND_BUFFER: usize = 1024 * 1024;
/// So many packets for one address are in the half that is kept free, within this time. That is a
/// little longer than Linux looks for an address. Whoever takes the password of a phone and then the
/// phone away cannot fill it alone.
const PACKETS: usize = 10;
const WITHIN: Duration = Duration::from_secs(4);
/// What fits into one packet of an Ethernet. A longer message leaves in several, and Linux counts
/// each of them.
const PACKET_BYTES: usize = 1500 - 20 - 8;
/// So many addresses can be known at once.
const ADDRESSES: usize = PHONES_SIGNED_IN + LEGS + EMERGENCY_LEGS;
/// How each question of ours to a phone begins that may not be there any more, and no other packet.
const QUESTION: &[u8] = b"OPTIONS ";

/// When the last packets for each known address have left, the oldest first.
#[derive(Debug, Default)]
pub struct Shares {
    left: HashMap<IpAddr, [Option<Duration>; PACKETS]>,
    /// When those that are too old were last taken out.
    cleaned: Duration,
}

impl Shares {
    /// Whether this packet can have the half that is kept free, for an address that is known. Then
    /// it counts as one that has left.
    pub fn takes(&mut self, now: Duration, address: IpAddr, packet: &[u8]) -> bool {
        if packet.starts_with(QUESTION) {
            return false;
        }
        let is_old = |at: Option<Duration>| at.is_none_or(|at| now >= at.saturating_add(WITHIN));
        if now >= self.cleaned.saturating_add(WITHIN) {
            let is_recent = |at: &Option<Duration>| !is_old(*at);
            self.left
                .retain(|_, times| times.last().is_some_and(is_recent));
            self.cleaned = now;
        }
        let address = address.to_canonical();
        if self.left.len() >= ADDRESSES && !self.left.contains_key(&address) {
            return false;
        }
        let count = packet.len().div_ceil(PACKET_BYTES).max(1);
        let times = self.left.entry(address).or_default();
        // If this one is old, those before it are as well.
        let has_room = times.get(count - 1).is_some_and(|at| is_old(*at));
        if has_room {
            times.rotate_left(count);
            for at in times.iter_mut().rev().take(count) {
                *at = Some(now);
            }
        }
        has_room
    }
}

/// Asks for a send buffer that is large enough. Calls work with any, so nothing ends if the system
/// refuses.
pub fn make_room(socket: &std::net::UdpSocket) {
    let socket = SockRef::from(socket);
    let set = socket.set_send_buffer_size(SEND_BUFFER);
    match set.and_then(|()| socket.send_buffer_size()) {
        Ok(bytes) => info!(bytes, "this is the room for what waits to leave for phones"),
        Err(error) => warn!(%error, "the room for what waits to leave for phones stays small"),
    }
}

/// Whether less than half of the send buffer is in use. That is when Linux calls a UDP socket
/// writable (`sock_writeable` in its source). A Mac has no such half: there, it nearly always is.
pub fn half_is_free(socket: &UdpSocket) -> bool {
    let mut asked = [PollFd::new(socket, PollFlags::OUT)];
    // This does not wait. It can only fail if there is no room and a signal comes.
    let answer = poll(&mut asked, Some(&Timespec::default()));
    let [socket] = asked;
    answer.is_ok() && socket.revents().contains(PollFlags::OUT)
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Ipv6Addr};

    use types::limits::{SIP_BYTES_UDP, STRANGER_LEGS_WITHOUT_LIST};

    use super::*;

    const THERE: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20));
    const SECOND: Duration = Duration::from_secs(1);
    const MOMENT: Duration = Duration::from_millis(1);

    /// How many short packets for this address can have it, one after the other.
    fn count(shares: &mut Shares, now: Duration, address: IpAddr) -> usize {
        (0..100)
            .take_while(|_| shares.takes(now, address, b"SIP/2.0 401"))
            .count()
    }

    #[test]
    fn an_address_has_ten_packets_in_any_four_seconds() {
        let mut shares = Shares::default();
        let start = 7 * SECOND;
        for n in 0..3 {
            assert!(shares.takes(start + n * SECOND, THERE, b"SIP/2.0 100"));
        }
        assert_eq!(count(&mut shares, start + 3 * SECOND, THERE), PACKETS - 3);
        assert_eq!(count(&mut shares, start + WITHIN - MOMENT, THERE), 0);
        // As many as have left four seconds ago, and those that found no place do not count.
        for (after, expected) in [(4, 1), (5, 1), (6, 1), (7, 7)] {
            let now = start + after * SECOND;
            assert_eq!(count(&mut shares, now, THERE), expected, "{after}");
        }
        // Somebody else has their own.
        let other = [192, 168, 1, 21].into();
        assert_eq!(count(&mut shares, start + 7 * SECOND, other), PACKETS);
    }

    #[test]
    fn both_forms_of_an_address_are_one() {
        let mut shares = Shares::default();
        assert_eq!(count(&mut shares, SECOND, THERE), PACKETS);
        let IpAddr::V4(there) = THERE else {
            unreachable!();
        };
        let mapped: Ipv6Addr = there.to_ipv6_mapped();
        assert_eq!(count(&mut shares, SECOND, mapped.into()), 0);
    }

    #[test]
    fn a_long_message_counts_as_the_packets_that_it_leaves_in() {
        for (length, packets) in [
            (0, 1),
            (PACKET_BYTES, 1),
            (PACKET_BYTES + 1, 2),
            (SIP_BYTES_UDP, 6),
            (PACKETS * PACKET_BYTES, PACKETS),
        ] {
            let mut shares = Shares::default();
            assert!(shares.takes(SECOND, THERE, &vec![b'x'; length]), "{length}");
            assert_eq!(count(&mut shares, SECOND, THERE), PACKETS - packets);
        }
        // One that does not fit takes nothing.
        let mut shares = Shares::default();
        let too_long = vec![b'x'; PACKETS * PACKET_BYTES + 1];
        assert!(!shares.takes(SECOND, THERE, &too_long));
        assert!(shares.takes(SECOND, THERE, &[b'x'; 5 * PACKET_BYTES]));
        assert!(!shares.takes(SECOND, THERE, &[b'x'; 6 * PACKET_BYTES]));
        assert_eq!(count(&mut shares, SECOND, THERE), 5);
    }

    #[test]
    fn our_questions_never_have_it() {
        let mut shares = Shares::default();
        let question = b"OPTIONS sip:phone@192.168.1.20 SIP/2.0\r\n";
        assert!(!shares.takes(SECOND, THERE, question));
        assert_eq!(count(&mut shares, SECOND, THERE), PACKETS);
    }

    #[test]
    fn addresses_are_kept_for_four_seconds_and_not_too_many() {
        let mut shares = Shares::default();
        let address = |n: usize| IpAddr::from(Ipv4Addr::from_bits(0x0a00_0000 + n as u32));
        let mut now = 10 * SECOND;
        for n in 0..ADDRESSES {
            assert!(shares.takes(now, address(n), b"x"));
        }
        now += SECOND;
        assert!(!shares.takes(now, address(ADDRESSES), b"x"));
        assert!(shares.takes(now, address(0), b"x"));
        assert_eq!(shares.left.len(), ADDRESSES);
        // By now all others are old.
        now += WITHIN - SECOND;
        assert!(shares.takes(now, address(ADDRESSES), b"x"));
        assert_eq!(shares.left.len(), 2);
    }

    /// As many strangers as can call for help at once, each from an address that nobody has. Linux
    /// counts up to 2,304 bytes for a packet of 1,500. All others can have used their half already.
    #[test]
    fn strangers_who_call_for_help_leave_room_for_others() {
        let all = STRANGER_LEGS_WITHOUT_LIST * PACKETS * 2304;
        assert!(all * 2 <= SEND_BUFFER, "{all}");
    }

    #[tokio::test]
    async fn an_empty_send_buffer_has_room() {
        let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.set_nonblocking(true).unwrap();
        make_room(&socket);
        let bytes = SockRef::from(&socket).send_buffer_size().unwrap();
        // Linux can give less, but always more than this.
        assert!(bytes >= 200_000, "{bytes}");
        assert!(half_is_free(&UdpSocket::from_std(socket).unwrap()));
    }
}
