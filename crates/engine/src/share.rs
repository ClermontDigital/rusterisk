//! Who can use how much of the room for packets that wait to leave.
//!
//! Linux looks for an address on a local network for about three seconds before it gives up. All
//! that is for this address waits meanwhile, and counts against the send buffer of its socket. All
//! phones share that one. So half of it is kept free for those that we know: phones that are signed
//! in, and the other ends of open calls. All others get what they ask for as long as less than half
//! is in use. If it is more, they ask again.
//!
//! Our own questions whether a phone is still there go to phones that may be gone. So each has that
//! half once, and its repeats go with the others. They have a count of their own: at one address
//! there can be an adapter with many phones, and while all of them are asked, one can call for
//! help.
//!
//! It goes by the address and not by what is in a packet, because a call for help can begin without
//! a signature.

use std::{collections::HashMap, hash::BuildHasher, net::IpAddr, time::Duration};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use socket2::SockRef;
use tokio::net::UdpSocket;
use tracing::{info, warn};
use types::limits::{EMERGENCY_LEGS, LEGS, PHONES_SIGNED_IN};

/// What the system is asked for. Linux takes twice as much, because it counts what it needs itself
/// as well, and at most twice `net.core.wmem_max`. If it was much more, half of it would be enough
/// for more addresses than Linux looks for at once, which are about 1,000.
const SEND_BUFFER: usize = 1024 * 1024;
/// So many packets for one address are in the half that is kept free, within this time, and as many
/// questions of ours. That is a little longer than Linux looks for an address. So nobody can fill
/// it from one address, also not with the password of a phone.
const PACKETS: usize = 10;
const WITHIN: Duration = Duration::from_secs(4);
/// What fits into one packet of an Ethernet. A longer message leaves in several, and Linux counts
/// each of them.
const PACKET_BYTES: usize = 1500 - 20 - 8;
/// So many addresses can be known at once.
const ADDRESSES: usize = PHONES_SIGNED_IN + LEGS + EMERGENCY_LEGS;
/// How each question of ours begins, and no other packet.
const QUESTION: &[u8] = b"OPTIONS ";
/// Longer than any question is repeated.
const ASKED: Duration = Duration::from_secs(40);
/// So many of them are noted, which is more than there can be: in that time, a phone has two, and a
/// call for help without a sound ten at most.
const QUESTIONS: usize = 4 * ADDRESSES;

pub const LITTLE_ROOM: &str = "Linux gives the engine little room for what waits to leave for \
     phones, so a flood of messages could keep answers from them. Set net.core.wmem_max to 1048576 \
     on this machine.";

/// When the last ones have left, the oldest first.
type Times = [Option<Duration>; PACKETS];

/// What has left for one address.
#[derive(Debug, Default)]
struct Left {
    questions: Times,
    others: Times,
}

#[derive(Debug, Default)]
pub struct Shares {
    /// For each known address.
    left: HashMap<IpAddr, Left>,
    /// When each question has left. One that is repeated is the same again, byte for byte.
    asked: HashMap<u64, Duration>,
    /// When those that are too old were last taken out.
    cleaned: Duration,
}

impl Shares {
    /// Whether this packet can have the half that is kept free, for an address that is known. Then
    /// it counts as one that has left.
    pub fn takes(&mut self, now: Duration, address: IpAddr, packet: &[u8]) -> bool {
        let is_old = |at: Option<Duration>| at.is_none_or(|at| now >= at.saturating_add(WITHIN));
        if now >= self.cleaned.saturating_add(WITHIN) {
            let is_recent = |times: &Times| times.last().is_some_and(|at| !is_old(*at));
            self.left
                .retain(|_, left| is_recent(&left.questions) || is_recent(&left.others));
            self.asked.retain(|_, at| now < at.saturating_add(ASKED));
            self.cleaned = now;
        }
        let is_question = packet.starts_with(QUESTION);
        let question = is_question.then(|| self.asked.hasher().hash_one(packet));
        let is_noted = |question: u64| self.asked.contains_key(&question);
        if question.is_some_and(|it| is_noted(it) || self.asked.len() >= QUESTIONS) {
            return false;
        }
        let address = address.to_canonical();
        if self.left.len() >= ADDRESSES && !self.left.contains_key(&address) {
            return false;
        }
        let count = packet.len().div_ceil(PACKET_BYTES).max(1);
        let left = self.left.entry(address).or_default();
        let times = match question {
            Some(_) => &mut left.questions,
            None => &mut left.others,
        };
        // If this one is old, those before it are as well.
        let has_room = times.get(count - 1).is_some_and(|at| is_old(*at));
        if has_room {
            times.rotate_left(count);
            for at in times.iter_mut().rev().take(count) {
                *at = Some(now);
            }
            self.asked.extend(question.map(|it| (it, now)));
        }
        has_room
    }
}

/// The same for each port of a line. The system gives them what it gives the one for phones, so there
/// is nothing more to say.
pub fn make_room_for_lines(sockets: &[std::net::UdpSocket]) {
    for socket in sockets {
        let _ = SockRef::from(socket).set_send_buffer_size(SEND_BUFFER);
    }
}

/// Asks for a send buffer that is large enough. Calls work with any, so nothing ends if the system
/// gives less. Then the status has to say so.
pub fn make_room(socket: &std::net::UdpSocket) -> Option<&'static str> {
    let socket = SockRef::from(socket);
    let set = socket.set_send_buffer_size(SEND_BUFFER);
    let has_enough = match set.and_then(|()| socket.send_buffer_size()) {
        Ok(bytes) => {
            info!(bytes, "this is the room for what waits to leave for phones");
            bytes >= SEND_BUFFER
        }
        Err(error) => {
            warn!(%error, "the room for what waits to leave for phones stays small");
            false
        }
    };
    (!has_enough).then_some(LITTLE_ROOM)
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
    use std::{
        iter, mem,
        net::{Ipv4Addr, Ipv6Addr},
        sync::Arc,
    };

    use sip::{Out, Path};
    use types::{
        Now, Registration, Timestamp,
        limits::{SIP_BYTES_UDP, STRANGER_LEGS, STRANGER_LEGS_WITHOUT_LIST},
    };

    use super::*;
    use crate::{
        link::WARNING_CHARACTERS,
        test_support::{desk_phone_was_here, new_sip, site},
    };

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

    fn question(n: usize) -> Vec<u8> {
        format!("OPTIONS sip:phone@192.168.1.20 SIP/2.0\r\nCSeq: {n} OPTIONS\r\n").into()
    }

    #[test]
    fn each_question_of_ours_has_it_once() {
        let mut shares = Shares::default();
        assert!(shares.takes(SECOND, THERE, &question(1)));
        assert!(!shares.takes(SECOND, THERE, &question(1)));
        // One in a call and one outside of it leave together, and several phones can be there.
        for n in 2..=PACKETS {
            assert!(shares.takes(SECOND, THERE, &question(n)), "{n}");
        }
        // One that finds no place there has not had it.
        let last = question(PACKETS + 1);
        assert!(!shares.takes(SECOND, THERE, &last));
        assert!(shares.takes(SECOND + WITHIN, THERE, &last));
        // The first one is repeated for as long as this.
        let last = SECOND + Duration::from_secs(32);
        assert!(!shares.takes(last, THERE, &question(1)));
        assert_eq!(shares.asked.len(), PACKETS + 1);
        assert!(shares.takes(last + ASKED, THERE, b"x"));
        assert!(shares.asked.is_empty());
    }

    /// Eight phones at one address, and one of them calls for help.
    #[test]
    fn our_questions_take_nothing_from_the_rest() {
        let mut shares = Shares::default();
        for n in 0..8 {
            assert!(shares.takes(WITHIN - SECOND, THERE, &question(n)), "{n}");
        }
        // By now those that are too old have been taken out.
        assert_eq!(count(&mut shares, WITHIN, THERE), PACKETS);
        let more = (8..100).take_while(|n| shares.takes(WITHIN, THERE, &question(*n)));
        assert_eq!(more.count(), PACKETS - 8);
    }

    #[test]
    fn not_too_many_questions_are_noted() {
        let mut shares = Shares::default();
        let mut now = SECOND;
        for n in 0..QUESTIONS {
            if n % ADDRESSES == 0 {
                now += WITHIN;
            }
            assert!(shares.takes(now, address(n % ADDRESSES), &question(n)));
        }
        assert!(!shares.takes(now, address(0), &question(QUESTIONS)));
        assert!(shares.takes(now, address(0), b"x"));
        assert_eq!(shares.asked.len(), QUESTIONS);
    }

    /// What a phone says to a question.
    fn reply(question: &[u8]) -> Vec<u8> {
        let lines = std::str::from_utf8(question).unwrap().split("\r\n");
        let names = ["Via:", "From:", "To:", "Call-ID:", "CSeq:"];
        let copied = lines.filter(|line| names.iter().any(|name| line.starts_with(name)));
        let lines = iter::once("SIP/2.0 200 OK").chain(copied);
        let lines = lines.chain(["Content-Length: 0", "", ""]);
        lines.collect::<Vec<_>>().join("\r\n").into()
    }

    /// The last two of these three minutes are a flood, and only what is for known phones leaves.
    #[test]
    fn during_a_flood_a_phone_still_replies_to_our_questions() {
        // What goes to a line is not for a phone, and leaves by another port.
        let mut site = site();
        site.trunks.clear();
        let mut sip = new_sip(Arc::new(site));
        let (mut shares, mut out) = (Shares::default(), Out::default());
        let at = |since_start| Now {
            since_start,
            wall: Timestamp::UNIX_EPOCH,
        };
        let phone = Registration {
            seconds_left: 600,
            ..desk_phone_was_here()
        };
        sip.restore(at(Duration::ZERO), vec![phone], &mut out);
        let mut replies = 0;
        for tenth in 0..1800 {
            let now = at(tenth * SECOND / 10);
            sip.due(now, &mut out);
            for (path, packet) in mem::take(&mut out.packets) {
                let Path::Udp { remote, .. } = path else {
                    unreachable!();
                };
                let address = remote.ip();
                assert!(sip.knows(address) && packet.starts_with(QUESTION));
                if tenth < 600 || shares.takes(now.since_start, address, &packet) {
                    sip.received(now, path, &reply(&packet), &mut out);
                    replies += 1;
                }
            }
            let phones = sip.phones(now);
            assert_eq!(phones.len(), 1);
            if tenth >= 600 {
                assert_eq!(phones[0].replies, Some(true), "{tenth}");
            }
        }
        // Every 30 seconds.
        assert!((5..=7).contains(&replies), "{replies}");
    }

    fn address(n: usize) -> IpAddr {
        Ipv4Addr::from_bits(0x0a00_0000 + n as u32).into()
    }

    #[test]
    fn addresses_are_kept_for_four_seconds_and_not_too_many() {
        let mut shares = Shares::default();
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

    /// As many strangers as can call for help at once, each from an address that nobody has. All
    /// others can have used their half already. This counts legs that are open at the same time,
    /// and not those that follow each other. Each of them is asked once at most in this time.
    #[test]
    fn strangers_who_call_for_help_leave_room_for_others() {
        /// Linux counts at most this for a packet of 1,500 bytes.
        const LARGEST: usize = 2304;
        /// What it gives as long as nobody has changed `net.core.wmem_max`.
        const USUAL: usize = 2 * 212_992;
        let fit =
            |strangers: usize, buffer: usize| strangers * (PACKETS + 1) * LARGEST <= buffer / 2;
        assert!(fit(STRANGER_LEGS, USUAL));
        // Without a list of phones there can be more of them, and the usual buffer is too small.
        assert!(!fit(STRANGER_LEGS_WITHOUT_LIST, USUAL));
        // Linux gives twice what it is asked for.
        assert!(fit(STRANGER_LEGS_WITHOUT_LIST, 2 * SEND_BUFFER));
        assert!(LITTLE_ROOM.contains(&format!(" {SEND_BUFFER} ")));
        assert!(LITTLE_ROOM.chars().count() <= WARNING_CHARACTERS);
    }

    #[tokio::test]
    async fn an_empty_send_buffer_has_room() {
        let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.set_nonblocking(true).unwrap();
        let warning = make_room(&socket);
        let bytes = SockRef::from(&socket).send_buffer_size().unwrap();
        // Linux can give less, but always more than this.
        assert!(bytes >= 200_000, "{bytes}");
        assert_eq!(warning.is_some(), bytes < SEND_BUFFER);
        assert!(half_is_free(&UdpSocket::from_std(socket).unwrap()));
    }
}
