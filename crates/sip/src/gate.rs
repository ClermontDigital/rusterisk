//! Decides which packets are read at all. Of those that it turns away, it only remembers who sends
//! the most.
//!
//! It also knows where a phone may call for help without a sign-in.

use std::{
    cmp::Reverse,
    collections::BTreeMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

use link::Trunk;
use types::{LegId, Net, TrunkId, limits};

use crate::{Path, lines};

#[derive(Debug)]
pub struct Gate {
    local: Vec<Net>,
    /// The networks of those trunks that do not name an office.
    trunks: Vec<Net>,
    doors: Vec<Door>,
    /// Those that the calls for help on lines have begun with. A line can go from the site while
    /// such a call is up.
    kept: BTreeMap<LegId, Door>,
    /// How many packets each sender has sent to where it may not send any.
    strangers: BTreeMap<IpAddr, u32>,
}

/// The socket of a line. Only its provider gets in there.
#[derive(Debug)]
struct Door {
    line: TrunkId,
    socket: u16,
    networks: Vec<Net>,
}

impl Door {
    fn new(line: &Trunk) -> Option<Self> {
        Some(Self {
            line: line.id,
            socket: lines::socket(line.our_port)?,
            networks: line.networks.clone(),
        })
    }

    fn lets_in(&self, socket: u16, address: IpAddr) -> bool {
        let is_there = |net: &Net| net.contains(address);
        self.socket == socket && self.networks.iter().any(is_there)
    }
}

/// Why a packet was turned away. The sender gets no reply, except for a call for help that is too
/// long or has too many headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// Not a message: phones send a few bytes now and then to keep their way through a router open.
    Nothing,
    Stranger,
    TooLong,
    TooManyHeaders,
}

impl Gate {
    /// More than are ever told, so that those who send the most are among them.
    const MOST_STRANGERS: usize = 10 * limits::DROPPED_SENDERS_TOLD;

    pub fn new(local: Vec<Net>) -> Self {
        Self {
            local,
            trunks: Vec::new(),
            doors: Vec::new(),
            kept: BTreeMap::new(),
            strangers: BTreeMap::new(),
        }
    }

    /// All lines of the site.
    pub fn set_lines(&mut self, lines: &[Trunk]) {
        let networks = lines.iter().map(|line| &*line.networks);
        let own = networks.filter(|networks| !names_an_office(networks, &self.local));
        self.trunks = own.flatten().copied().collect();
        self.doors = lines.iter().filter_map(Door::new).collect();
    }

    /// A call for help begins on this line. For as long as its leg is there, it is let in as now,
    /// whatever becomes of the line.
    pub fn keep(&mut self, leg: LegId, line: &Trunk) {
        self.kept.extend(Door::new(line).map(|door| (leg, door)));
    }

    /// Closes what was kept for legs that are not there any more.
    pub fn forget(&mut self, is_there: impl Fn(LegId) -> bool) {
        self.kept.retain(|leg, _| is_there(*leg));
    }

    /// Whether the other end of this leg on this line can be there.
    pub fn is_line(&self, line: TrunkId, leg: LegId, path: Path) -> bool {
        let Path::Udp { socket, remote } = path else {
            return false;
        };
        let doors = self.doors.iter().filter(|door| door.line == line);
        let mut doors = doors.chain(self.kept.get(&leg));
        doors.any(|door| door.lets_in(socket, remote.ip()))
    }

    /// Whether no line of the site lets anybody in from there, so that only a call that is still up
    /// can.
    pub fn is_only_for_calls(&self, path: Path) -> bool {
        let Path::Udp { socket, remote } = path else {
            return false;
        };
        let is_open = |door: &Door| door.lets_in(socket, remote.ip());
        path.is_of_a_line() && !self.doors.iter().any(is_open)
    }

    /// Whether a desk phone can be there.
    pub fn is_local(&self, address: IpAddr) -> bool {
        self.local.iter().any(|net| net.contains(address))
    }

    /// Whether a phone that has not signed in can be there. The address of a trunk is not one of a
    /// phone. This is only for calls for help: whoever has a password signs in from there as from
    /// everywhere else.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "nobody can call without a sign-in yet")
    )]
    pub fn may_be_a_phone(&self, address: IpAddr) -> bool {
        self.is_local(address) && !self.trunks.iter().any(|net| net.contains(address))
    }

    /// Gives the message without what stands in front of it.
    pub fn check<'a>(&mut self, path: Path, bytes: &'a [u8]) -> Result<&'a [u8], Dropped> {
        // Apps have no way in yet.
        let Path::Udp { socket, remote } = path else {
            return Err(Dropped::Stranger);
        };
        let address = remote.ip();
        let may_send = match path.is_of_a_line() {
            true => {
                let mut doors = self.doors.iter().chain(self.kept.values());
                doors.any(|door| door.lets_in(socket, address))
            }
            false => self.is_local(address),
        };
        if !may_send {
            self.count(address.to_canonical());
        }
        if !may_send || remote.port() == 0 {
            return Err(Dropped::Stranger);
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

    /// If there is no room for another sender, all of them lose one instead. So whoever sends more
    /// than its share stays, however many others there are.
    fn count(&mut self, sender: IpAddr) {
        if let Some(count) = self.strangers.get_mut(&sender) {
            *count = count.saturating_add(1);
        } else if self.strangers.len() < Self::MOST_STRANGERS {
            self.strangers.insert(sender, 1);
        } else {
            self.strangers.retain(|_, count| {
                *count = count.saturating_sub(1);
                *count > 0
            });
        }
    }

    /// The one that has sent the most comes first.
    pub fn dropped(&self) -> Vec<(IpAddr, u32)> {
        let mut all: Vec<_> = self.strangers.iter().map(|(ip, n)| (*ip, *n)).collect();
        all.sort_by_key(|(_, count)| Reverse(*count));
        all.truncate(limits::DROPPED_SENDERS_TOLD);
        all
    }
}

/// Whether the networks of a trunk have so many addresses here that they are most likely those of
/// an office. Then none of them counts as the trunk's, or no phone there could call for help
/// without a sign-in. A network counts whole if any part of it is local.
pub fn names_an_office(networks: &[Net], local: &[Net]) -> bool {
    let is_here = |net: &&Net| local.iter().any(|local| local.overlaps(net));
    let sizes = networks.iter().filter(is_here).map(size);
    sizes.fold(0, usize::saturating_add) > limits::LOCAL_ADDRESSES_PER_TRUNK
}

/// How many addresses are in it.
fn size(net: &Net) -> usize {
    let bits = match net.address.to_canonical() {
        IpAddr::V4(_) => Ipv4Addr::BITS,
        IpAddr::V6(_) => Ipv6Addr::BITS,
    };
    // One that is too long has none.
    let free = bits.checked_sub(net.bits.into());
    free.map_or(0, |free| 1_usize.checked_shl(free).unwrap_or(usize::MAX))
}

#[cfg(test)]
mod tests {
    use types::{Lane, Maker};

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
        let app = Path::App { connection: 1 };
        assert_eq!(check(app), Err(Dropped::Stranger));
    }

    #[test]
    fn each_line_has_a_door_of_its_own() {
        let mut gate = gate();
        let at = |socket: u16, remote: &str| {
            let remote = remote.parse().unwrap();
            Path::Udp { socket, remote }
        };
        let (first, second) = ("203.0.113.9:5060", "192.168.1.12:5060");
        gate.set_lines(&[
            line(1, 5062, &["203.0.113.0/28", "198.51.100.1"]),
            line(2, 5064, &["192.168.1.12"]),
        ]);
        // By socket, and what each of them lets in from there.
        for (socket, gets_in) in [
            (0, [false, false, true]),
            (1, [true, true, false]),
            (2, [false; 3]),
            (3, [false, false, true]),
            (4, [false; 3]),
            (u16::MAX, [false; 3]),
        ] {
            let from = [first, "[::ffff:198.51.100.1]:9", second];
            let got = from.map(|from| gate.check(at(socket, from), b"BYE").is_ok());
            assert_eq!(got, gets_in, "{socket}");
        }
        let nobody = gate.check(at(1, "203.0.113.9:0"), b"BYE");
        assert_eq!(nobody, Err(Dropped::Stranger));
        // Whoever gets in is not counted, and everybody else is.
        let mut told = gate.dropped();
        told.sort();
        let each = [("192.168.1.12", 4), ("198.51.100.1", 5), ("203.0.113.9", 5)];
        let each = each.map(|(who, count)| (who.parse().unwrap(), count));
        assert_eq!(told, each);

        for (id, path, is_there) in [
            (1, at(1, first), true),
            (1, at(1, "203.0.113.1:1"), true),
            (1, at(3, first), false),
            (1, at(0, first), false),
            (2, at(1, first), false),
            (2, at(3, second), true),
            (3, at(3, second), false),
            (1, Path::App { connection: 1 }, false),
        ] {
            assert_eq!(
                gate.is_line(TrunkId(id), leg(1), path),
                is_there,
                "{id} {path:?}"
            );
        }

        // Another one has the port of the first, and the second is gone.
        gate.set_lines(&[line(3, 5062, &["192.168.1.12"])]);
        assert!(gate.check(at(1, second), b"BYE").is_ok());
        assert!(gate.is_line(TrunkId(3), leg(1), at(1, second)));
        for path in [at(1, first), at(3, second)] {
            assert_eq!(gate.check(path, b"BYE"), Err(Dropped::Stranger));
        }
        for path in [at(1, first), at(1, second)] {
            assert!(!gate.is_line(TrunkId(1), leg(1), path));
        }
    }

    #[test]
    fn it_says_who_was_turned_away_most() {
        let mut gate = gate();
        assert_eq!(gate.dropped(), []);
        let mut send = |sender: IpAddr, times: u32| {
            for _ in 0..times {
                let remote = (sender, 5060).into();
                let path = Path::Udp { socket: 0, remote };
                assert_eq!(gate.check(path, b"OPTIONS"), Err(Dropped::Stranger));
            }
            gate.dropped()
        };
        let sender = |n: u32| IpAddr::from((0xCB00_7100 + n).to_be_bytes());
        send(sender(1), 2);
        // The same address, as a socket for both kinds of addresses says it.
        let mapped = "::ffff:203.0.113.2".parse().unwrap();
        assert_eq!(send(mapped, 3), [(sender(2), 3), (sender(1), 2)]);
        // Two who go on stay in front of a thousand others, and none of those stays for ever.
        for n in 100..1100 {
            send(sender(1), 1);
            send(sender(2), 1);
            let told = send(sender(n), 1);
            assert!(told.len() <= limits::DROPPED_SENDERS_TOLD);
            let first = [told[0], told[1]].map(|(who, _)| who);
            assert_eq!(first, [sender(2), sender(1)], "{n}");
            assert!(told[0].1 <= n - 100 + 4, "it says at least how many");
            assert!(told[1].1 >= (n - 100) * 9 / 10, "{told:?}");
        }
        // Someone who begins later is told as well.
        assert_eq!(send(sender(5000), 3000)[0].0, sender(5000));
        assert!(gate.strangers.len() <= Gate::MOST_STRANGERS);
        // Who is in the office was not turned away, whatever it says.
        assert_eq!(
            gate.check(from("192.168.1.5:5060"), b""),
            Err(Dropped::Nothing)
        );
        assert!(gate.strangers.keys().all(|who| !gate.is_local(*who)));
    }

    fn nets(texts: &[&str]) -> Vec<Net> {
        texts.iter().map(|text| text.parse().unwrap()).collect()
    }

    fn line(id: u32, our_port: u16, networks: &[&str]) -> Trunk {
        Trunk {
            id: TrunkId(id),
            our_port,
            networks: nets(networks),
            ..link::sample::small().trunks.remove(0)
        }
    }

    fn leg(n: u64) -> LegId {
        let (maker, lane) = (Maker::Exchange, Lane::Emergency);
        LegId { maker, lane, n }
    }

    #[test]
    fn a_call_for_help_keeps_the_door_of_its_line() {
        let mut gate = gate();
        let at = |socket: u16, remote: &str| {
            let remote = remote.parse().unwrap();
            Path::Udp { socket, remote }
        };
        let line = || line(1, 5062, &["203.0.113.0/28"]);
        let (provider, other) = (at(1, "203.0.113.9:5060"), at(1, "198.51.100.1:5060"));
        gate.set_lines(&[line()]);
        gate.keep(leg(1), &line());
        assert!(!gate.is_only_for_calls(provider));
        gate.set_lines(&[]);
        assert!(gate.check(provider, b"BYE").is_ok());
        assert!(gate.is_only_for_calls(provider));
        // For this call only, from there only, and on this port only.
        for (line, leg, path, is_there) in [
            (1, leg(1), provider, true),
            (1, leg(2), provider, false),
            (1, leg(1), other, false),
            (1, leg(1), at(2, "203.0.113.9:5060"), false),
        ] {
            assert_eq!(gate.is_line(TrunkId(line), leg, path), is_there);
        }
        assert_eq!(gate.check(other, b"BYE"), Err(Dropped::Stranger));
        gate.forget(|it| it == leg(1));
        assert!(gate.check(provider, b"BYE").is_ok());
        gate.forget(|_| false);
        assert_eq!(gate.check(provider, b"BYE"), Err(Dropped::Stranger));
        // Phones are not on the port of a line.
        assert!(!gate.is_only_for_calls(at(0, "192.168.1.5:5060")));
    }

    /// Whether a phone without a sign-in can be at each of these.
    fn phones(gate: &Gate, at: &[&str]) -> Vec<bool> {
        let may_be = |at: &&str| gate.may_be_a_phone(at.parse().unwrap());
        at.iter().map(may_be).collect()
    }

    #[test]
    fn a_trunk_on_a_local_network_is_not_a_phone() {
        let mut gate = gate();
        let at = ["192.168.1.5", "::ffff:192.168.1.5", "192.168.1.6"];
        assert_eq!(phones(&gate, &at), [true, true, true]);
        let trunk = || line(1, 5062, &["203.0.113.0/24", "192.168.1.5"]);
        gate.set_lines(&[trunk()]);
        assert_eq!(phones(&gate, &at), [false, false, true]);
        // What comes from there is read all the same.
        assert!(gate.is_local("192.168.1.5".parse().unwrap()));
        assert!(gate.check(from("192.168.1.5:5060"), b"REGISTER").is_ok());
        // Nobody outside becomes a phone by any of this.
        assert_eq!(phones(&gate, &["203.0.113.5", "10.0.0.1"]), [false, false]);
        // A trunk that names the whole network takes nothing from the phones there, and changes
        // nothing for another trunk.
        let office = || line(2, 5063, &["192.168.1.0/24"]);
        gate.set_lines(&[trunk(), office()]);
        assert_eq!(phones(&gate, &at), [false, false, true]);
        gate.set_lines(&[office()]);
        assert_eq!(phones(&gate, &at), [true, true, true]);
    }

    #[test]
    fn a_trunk_that_names_too_many_addresses_names_an_office() {
        let single = |count: usize| -> Vec<Net> {
            let each = (1..=count).map(|n| format!("192.168.1.{n}").parse().unwrap());
            each.collect()
        };
        let most = limits::LOCAL_ADDRESSES_PER_TRUNK;
        for (networks, is_office) in [
            (single(most), false),
            (single(most + 1), true),
            (nets(&["192.168.1.0/30"]), false),
            (nets(&["192.168.1.0/29"]), true),
            (nets(&["192.168.1.0/30", "192.168.2.1"]), true),
            (nets(&["0.0.0.0/0"]), true),
            // What is not here does not count.
            (
                nets(&["203.0.113.0/24", "10.0.0.0/8", "192.168.1.5"]),
                false,
            ),
            (nets(&["2001:db8::/32", "192.168.1.5"]), false),
            (nets(&["fd00::1", "fd00::2"]), false),
            (nets(&["fd00::/64"]), true),
            (nets(&["::/0"]), true),
            // It contains nothing.
            (nets(&["::ffff:192.168.1.0/120"]), false),
        ] {
            let local = nets(&["192.168.0.0/16", "fd00::/8"]);
            assert_eq!(
                names_an_office(&networks, &local),
                is_office,
                "{networks:?}"
            );
        }
        // The local network is smaller than the one of the trunk.
        let office = nets(&["192.168.1.0/24"]);
        assert!(names_an_office(&office, &nets(&["192.168.1.0/28"])));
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
