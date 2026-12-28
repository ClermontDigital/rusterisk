//! One question to a name server, and what its answer says. It knows the two kinds of record that a
//! phone line needs: `A` (RFC 1035) and `SRV` (RFC 2782).
//!
//! Whoever asks has the socket, the time and the random numbers. Here are only bytes. They come from
//! outside, so whatever is in them, reading ends soon and gives at most [`MOST`] results.
//!
//! The question says that there is room for [`LONGEST`] bytes (EDNS, RFC 6891), because the
//! answer of a provider with several machines does not fit into the 512 of a plain one. For a
//! name server that does not know this, there is the plain question.

use std::{
    cmp::Reverse,
    error::Error,
    fmt::{self, Display, Formatter},
    net::Ipv4Addr,
    ops::Range,
};

/// So many bytes has an answer at most. Whoever takes it from a socket needs room for one more, or a
/// longer one looks as if it was whole. What is longer than this can be cut into pieces on its way.
pub const LONGEST: usize = 1232;
/// The same for a question that does not say how much room there is (RFC 1035).
const LONGEST_PLAIN: usize = 512;
/// A record at the end of a question that says only how much room there is: for no name, of the
/// kind 41, and with the room where other records have their class.
const ROOM: [u8; 11] = {
    let [high, low] = (LONGEST as u16).to_be_bytes();
    [0, 0, 41, high, low, 0, 0, 0, 0, 0, 0]
};
/// The code with which a name server says that it cannot read a question.
const UNREADABLE: u8 = 1;
/// So many results of one answer count.
pub const MOST: usize = 8;

/// With the length of each part, and the 0 at the end.
const LONGEST_NAME: usize = 255;
const LONGEST_PART: usize = 63;
/// How often a name can say that another one stands for it.
const MOST_ALIASES: usize = 8;

const HEADER: usize = 12;
/// What a packet has in front of the time and the data of a `CNAME`: the kind, and that it is about
/// the internet.
const ALIAS: [u8; 4] = [0, 5, 0, 1];

/// A name with a dot in it that somebody on the internet can have. No other one is ever asked for.
///
/// It is kept as a packet has it, in small letters: each part behind its length, and a 0 at the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeName(Vec<u8>);

impl WholeName {
    /// With or without a dot at the end.
    pub fn parse(text: &str) -> Option<Self> {
        let mut name = Vec::new();
        for part in text.strip_suffix('.').unwrap_or(text).split('.') {
            name.push(u8::try_from(part.len()).ok()?);
            name.extend(part.to_ascii_lowercase().bytes());
        }
        name.push(0);
        Self::new(name)
    }

    /// Nobody has a name in `.invalid` (RFC 6761), and one that ends in a number is an address with a
    /// mistake in it.
    fn new(name: Vec<u8>) -> Option<Self> {
        let parts = parts(&name);
        let [before @ .., last, []] = parts.as_slice() else {
            return None;
        };
        let is_good = |part: &&[u8]| {
            let is_of_a_name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
            (1..=LONGEST_PART).contains(&part.len()) && part.iter().all(is_of_a_name)
        };
        let is_whole = name.len() <= LONGEST_NAME
            && !before.is_empty()
            && before.iter().chain([last]).all(is_good)
            && *last != b"invalid"
            && !last.iter().all(u8::is_ascii_digit);
        is_whole.then_some(Self(name))
    }

    /// The name that says who takes calls over UDP for this one. `None`: it would be too long, so
    /// nobody can have it.
    pub fn for_calls(&self) -> Option<Self> {
        Self::new([b"\x04_sip\x04_udp".as_slice(), self.0.as_slice()].concat())
    }
}

impl Display for WholeName {
    /// Without a dot at the end.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let parts = parts(&self.0);
        let parts = parts.iter().filter(|part| !part.is_empty());
        let parts: Vec<_> = parts.map(|part| String::from_utf8_lossy(part)).collect();
        f.write_str(&parts.join("."))
    }
}

/// The last one is empty, if the name has its end.
fn parts(name: &[u8]) -> Vec<&[u8]> {
    let (mut parts, mut rest) = (Vec::new(), name);
    while let Some((length, behind)) = rest.split_first()
        && let Some((part, behind)) = behind.split_at_checked(usize::from(*length))
    {
        parts.push(part);
        rest = behind;
    }
    parts
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `A`: the IPv4 addresses of a name.
    Address,
    /// `SRV`: who does something for a name, and on which port.
    Service,
}

impl Kind {
    /// See `ALIAS`.
    fn code(self) -> [u8; 4] {
        match self {
            Self::Address => [0, 1, 0, 1],
            Self::Service => [0, 33, 0, 1],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub target: WholeName,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Addresses(Vec<Ipv4Addr>),
    /// In the order in which they are to be tried. It can be empty: then the name says that nobody
    /// does this for it, and that is not the same as `Nothing`.
    Services(Vec<Service>),
    /// There is no such name, or it says nothing of this kind.
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// It belongs to another question, or nobody can read it. The answer can still come.
    NotThis,
    /// The whole of it is too long for one packet.
    CutOff,
    /// The name server says so itself, with this code (RFC 1035, 4.1.1).
    Refused(u8),
}

impl Display for NoAnswer {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotThis => f.write_str("what came is no answer to the question"),
            Self::CutOff => f.write_str("the answer was cut off"),
            Self::Refused(code) => write!(f, "the name server cannot answer, with code {code}"),
        }
    }
}

impl Error for NoAnswer {}

#[derive(Debug, Clone)]
pub struct Question {
    kind: Kind,
    name: WholeName,
    bytes: Vec<u8>,
    /// Whether it says how much room there is.
    has_room: bool,
}

impl Question {
    /// `number` has to be one that nobody can guess, and another one each time.
    pub fn new(kind: Kind, name: &WholeName, number: [u8; 2]) -> Self {
        // One question, and the name server has to find out what it does not know itself. One
        // record more, behind everything else.
        let head = [1, 0, 0, 1, 0, 0, 0, 0, 0, 1];
        let asked = [name.0.as_slice(), &kind.code()].concat();
        Self {
            kind,
            name: name.clone(),
            bytes: [number.as_slice(), &head, &asked, &ROOM].concat(),
            has_room: true,
        }
    }

    /// The same question for a name server that has said that it cannot read this one, if that
    /// can be because it is from before there was a word for room. `None`: it is plain already,
    /// or the code says something else.
    pub fn plain(&self, why: &NoAnswer, number: [u8; 2]) -> Option<Self> {
        let is_too_new = *why == NoAnswer::Refused(UNREADABLE);
        self.without_room(number).filter(|_| is_too_new)
    }

    /// The same question without the word for room, for a name server that has said nothing to
    /// this one: it, or something in front of it, may drop what it cannot read. `None`: it is
    /// plain already.
    pub fn without_room(&self, number: [u8; 2]) -> Option<Self> {
        self.has_room.then(|| {
            let head = [1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
            Self {
                kind: self.kind,
                name: self.name.clone(),
                bytes: [number.as_slice(), &head, self.asked()].concat(),
                has_room: false,
            }
        })
    }

    /// What is sent.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The name and the kind, as they stand in what is sent and in every answer to it.
    pub fn asked(&self) -> &[u8] {
        let room = if self.has_room { ROOM.len() } else { 0 };
        let end = self.bytes.len().saturating_sub(room);
        self.bytes.get(HEADER..end).unwrap_or_default()
    }

    /// `packet`: what came back, and nothing else.
    pub fn read(&self, packet: &[u8]) -> Result<Answer, NoAnswer> {
        let asked = self.asked();
        let longest = if self.has_room {
            LONGEST
        } else {
            LONGEST_PLAIN
        };
        let behind = HEADER.saturating_add(asked.len());
        let Some(head) = packet.first_chunk::<HEADER>() else {
            return Err(NoAnswer::NotThis);
        };
        let [n1, n2, flags, code, q1, q2, a1, a2, ..] = *head;
        let is_this = self.bytes.starts_with(&[n1, n2])
            // An answer, and one to an ordinary question.
            && flags & 0b1111_1000 == 0b1000_0000
            && [q1, q2] == [0, 1]
            // Letters are the only bytes in it that have a small form and a large one.
            && packet.get(HEADER..behind).is_some_and(|it| it.eq_ignore_ascii_case(asked));
        // One that cannot read a question does not always repeat it. The head alone, with our
        // number and that code, says the same, and all that follows from it is a plain question.
        let is_unread = self.has_room
            && self.bytes.starts_with(&[n1, n2])
            && flags & 0b1111_1000 == 0b1000_0000
            && code & 0b1111 == UNREADABLE
            && [q1, q2] == [0, 0]
            && packet.len() == HEADER;
        if is_unread {
            return Err(NoAnswer::Refused(UNREADABLE));
        }
        if !is_this {
            return Err(NoAnswer::NotThis);
        }
        if flags & 0b10 != 0 || packet.len() > longest {
            return Err(NoAnswer::CutOff);
        }
        match code & 0b1111 {
            0 => {
                let count = u16::from_be_bytes([a1, a2]);
                let found = self.found(packet, behind, count);
                found.ok_or(NoAnswer::NotThis)
            }
            3 => Ok(Answer::Nothing),
            code => Err(NoAnswer::Refused(code)),
        }
    }

    /// `None`: nobody can read it, or it is about others. Behind these records there can be more,
    /// which nobody has asked for.
    fn found(&self, packet: &[u8], mut at: usize, count: u16) -> Option<Answer> {
        let mut records = Vec::new();
        // Each of them takes some bytes of the packet, so it ends soon, whatever the count says.
        for _ in 0..count {
            let record = Record::read(packet, at)?;
            at = record.data.end;
            records.push(record);
        }
        let wanted = self.kind.code();
        let mut owner = self.name.0.clone();
        for _ in 0..=MOST_ALIASES {
            let own = || records.iter().filter(|record| record.owner == owner);
            let found: Vec<_> = own().filter(|record| record.code == wanted).collect();
            if !found.is_empty() {
                return self.results(packet, &found);
            }
            let alias = own().find(|record| record.code == ALIAS);
            let Some(alias) = alias else {
                let is_about_others = records.iter().any(|record| record.code == wanted);
                return (!is_about_others).then_some(Answer::Nothing);
            };
            owner = alias.name(packet, 0)?;
        }
        None
    }

    fn results(&self, packet: &[u8], found: &[&Record]) -> Option<Answer> {
        match self.kind {
            Kind::Address => {
                let address = |record: &&Record| {
                    let data = packet.get(record.data.clone())?;
                    Some(Ipv4Addr::from(<[u8; 4]>::try_from(data).ok()?))
                };
                let addresses = found.iter().take(MOST).map(address);
                let addresses: Option<Vec<_>> = addresses.collect();
                addresses.map(Answer::Addresses)
            }
            Kind::Service => {
                let mut services = Vec::new();
                for record in found {
                    let head = packet.get(record.data.clone())?.first_chunk::<6>()?;
                    let [p1, p2, w1, w2, o1, o2] = *head;
                    let target = WholeName::new(record.name(packet, head.len())?);
                    let [priority, weight, port] =
                        [[p1, p2], [w1, w2], [o1, o2]].map(u16::from_be_bytes);
                    // The target `.` says that there is no such service.
                    if let Some(target) = target.filter(|_| port != 0) {
                        // The heavier one first, and not by chance as in RFC 2782: one office is no
                        // load that has to be shared.
                        services.push((priority, Reverse(weight), Service { target, port }));
                    }
                }
                services.sort_by_key(|(priority, weight, _)| (*priority, *weight));
                let services = services.into_iter().take(MOST);
                let services = services.map(|(_, _, service)| service).collect();
                Some(Answer::Services(services))
            }
        }
    }
}

struct Record {
    /// Whom it is about, in the form of `WholeName`. It can be a name that is none.
    owner: Vec<u8>,
    /// See `ALIAS`.
    code: [u8; 4],
    /// Where in the packet its data is.
    data: Range<usize>,
}

impl Record {
    fn read(packet: &[u8], at: usize) -> Option<Self> {
        let (owner, at) = name(packet, at)?;
        let head = packet.get(at..)?.first_chunk::<10>()?;
        let [k1, k2, c1, c2, _, _, _, _, l1, l2] = *head;
        let start = at.checked_add(head.len())?;
        let end = start.checked_add(u16::from_be_bytes([l1, l2]).into())?;
        (end <= packet.len()).then_some(Self {
            owner,
            code: [k1, k2, c1, c2],
            data: start..end,
        })
    }

    /// The name that begins behind so many bytes of the data and ends with it.
    fn name(&self, packet: &[u8], behind: usize) -> Option<Vec<u8>> {
        let (name, end) = name(packet, self.data.start.checked_add(behind)?)?;
        (end == self.data.end).then_some(name)
    }
}

/// The name that begins there, in small letters and in one piece, and where it ends.
///
/// Its rest can stand further in front, where another name has the same one. Each time that it goes
/// on somewhere else, that is further in front than ever before, so it comes to an end.
fn name(packet: &[u8], start: usize) -> Option<(Vec<u8>, usize)> {
    let mut name = Vec::new();
    let (mut at, mut first, mut end) = (start, start, None);
    loop {
        let length = *packet.get(at)?;
        let next = at.checked_add(1)?;
        match length {
            0 => {
                name.push(0);
                return Some((name, end.unwrap_or(next)));
            }
            1..=63 => {
                let behind = next.checked_add(length.into())?;
                // No length is a letter, so it stays as it is.
                name.extend(packet.get(at..behind)?.to_ascii_lowercase());
                if name.len() >= LONGEST_NAME {
                    return None;
                }
                at = behind;
            }
            192.. => {
                let place = u16::from_be_bytes([length & 0b11_1111, *packet.get(next)?]);
                end = end.or(next.checked_add(1));
                at = usize::from(place);
                if at >= first {
                    return None;
                }
                first = at;
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: [u8; 2] = [0x81, 0x80];
    const ADDRESS: [u8; 4] = [0, 1, 0, 1];
    const SERVICE: [u8; 4] = [0, 33, 0, 1];
    /// The name in the question.
    const ASKED: &[u8] = &[0xc0, 12];
    const FIRST: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 10);
    const OTHER: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 66);

    fn whole(name: &str) -> WholeName {
        WholeName::parse(name).unwrap()
    }

    fn question(kind: Kind) -> Question {
        Question::new(kind, &whole("sip.example.com"), [0x12, 0x34])
    }

    /// Any name in the form of a packet, also one that is not whole.
    fn wire(name: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        for part in name.split('.').filter(|part| !part.is_empty()) {
            bytes.push(part.len().try_into().unwrap());
            bytes.extend(part.bytes());
        }
        bytes.push(0);
        bytes
    }

    fn record(owner: &[u8], code: [u8; 4], data: &[u8]) -> Vec<u8> {
        let length = u16::try_from(data.len()).unwrap().to_be_bytes();
        [owner, &code, &[0, 0, 0, 60], &length, data].concat()
    }

    fn address(owner: &[u8], address: Ipv4Addr) -> Vec<u8> {
        record(owner, ADDRESS, &address.octets())
    }

    fn alias(owner: &[u8], name: &str) -> Vec<u8> {
        record(owner, ALIAS, &wire(name))
    }

    fn service([priority, weight, port]: [u16; 3], target: &str) -> Vec<u8> {
        let numbers = [priority, weight, port].map(u16::to_be_bytes).concat();
        record(ASKED, SERVICE, &[numbers, wire(target)].concat())
    }

    fn answer(question: &Question, flags: [u8; 2], records: &[Vec<u8>]) -> Vec<u8> {
        let mut packet = [&question.bytes()[..HEADER], question.asked()].concat();
        packet[2..4].copy_from_slice(&flags);
        packet[7] = records.len().try_into().unwrap();
        // The room that the name server has is not looked at, so the answer says nothing of it.
        packet[11] = 0;
        packet.extend(records.concat());
        packet
    }

    fn read(kind: Kind, records: &[Vec<u8>]) -> Result<Answer, NoAnswer> {
        let question = question(kind);
        question.read(&answer(&question, GOOD, records))
    }

    fn addresses(addresses: &[Ipv4Addr]) -> Result<Answer, NoAnswer> {
        Ok(Answer::Addresses(addresses.to_vec()))
    }

    /// What `read` gives for services, written shorter.
    fn services(records: &[Vec<u8>]) -> Vec<String> {
        let Ok(Answer::Services(services)) = read(Kind::Service, records) else {
            panic!("no services");
        };
        let short = |it: &Service| format!("{}:{}", it.target, it.port);
        services.iter().map(short).collect()
    }

    #[test]
    fn a_question_has_the_whole_name_and_nothing_else() {
        // One question, and one record behind it that says how much room there is.
        let head = b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x01";
        let name = b"\x03sip\x07example\x03com\x00";
        let bytes = [head.as_slice(), name, &ADDRESS, &ROOM].concat();
        assert_eq!(question(Kind::Address).bytes(), bytes);
        let name = whole("Example.COM.").for_calls().unwrap();
        assert_eq!(name.to_string(), "_sip._udp.example.com");
        let bytes = [
            head.as_slice(),
            b"\x04_sip\x04_udp\x07example\x03com\x00",
            &SERVICE,
            &ROOM,
        ]
        .concat();
        let question = Question::new(Kind::Service, &name, [0x12, 0x34]);
        assert_eq!(question.bytes(), bytes);
    }

    #[test]
    fn only_a_name_that_somebody_can_have_is_whole() {
        for (text, shown) in [
            ("example.com", "example.com"),
            ("SIP.Example.com.", "sip.example.com"),
            ("sip-1.example.com", "sip-1.example.com"),
            ("1.example.com", "1.example.com"),
            ("invalid.example.com", "invalid.example.com"),
            ("example.1a", "example.1a"),
        ] {
            assert_eq!(whole(text).to_string(), shown);
        }
        for text in [
            "",
            ".",
            "..",
            "sip",
            "sip.",
            "localhost",
            ".example.com",
            "sip..example.com",
            "example.com..",
            "203.0.113.10",
            "sip.example.7",
            "sip.exa mple.com",
            "sip.example.com:5060",
            "sip.ex\u{e4}mple.com",
            // Nobody has one of these, however it is written.
            "x.invalid",
            "x.invalid.",
            "x.INVALID",
            "x.Invalid.",
            "sip.example.invalid",
        ] {
            assert_eq!(WholeName::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_name_has_a_longest_length() {
        let part = "a".repeat(LONGEST_PART);
        assert!(WholeName::parse(&format!("{part}.com")).is_some());
        for too_long in [64, 191, 192, 255, 256] {
            let part = "a".repeat(too_long);
            assert_eq!(WholeName::parse(&format!("{part}.com")), None);
        }
        let of = |last: usize| format!("{part}.{part}.{part}.{}", "a".repeat(last));
        let longest = whole(&of(61));
        assert_eq!(longest.0.len(), LONGEST_NAME);
        assert_eq!(WholeName::parse(&of(62)), None);
        // With what stands in front of it, it has 10 bytes more.
        assert_eq!(whole(&of(52)).for_calls(), None);
        assert!(whole(&of(51)).for_calls().is_some());
    }

    /// A provider with several machines in several places has more to say than 512 bytes.
    #[test]
    fn the_question_says_how_much_room_there_is() {
        let question = question(Kind::Address);
        let bytes = question.bytes();
        // One record more than the question, at the end: room for 1232 bytes.
        assert_eq!(bytes[4..HEADER], [0, 1, 0, 0, 0, 0, 0, 1]);
        assert_eq!(
            bytes[bytes.len() - 11..],
            [0, 0, 41, 4, 208, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(question.asked().len(), bytes.len() - HEADER - 11);
        // The name server says in the same way how much room it has, behind its records.
        let mut packet = answer(&question, GOOD, &[address(ASKED, FIRST)]);
        packet[11] = 1;
        packet.extend([0, 0, 41, 16, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(question.read(&packet), addresses(&[FIRST]));
        let many: Vec<_> = (0..30)
            .map(|n| address(ASKED, [192, 0, 2, n].into()))
            .collect();
        let packet = answer(&question, GOOD, &many);
        assert!((513..=LONGEST).contains(&packet.len()), "{}", packet.len());
        let Ok(Answer::Addresses(found)) = question.read(&packet) else {
            panic!("no addresses");
        };
        assert_eq!(found.len(), MOST);
    }

    /// A name server that cannot read that is asked as before there was such a word.
    #[test]
    fn a_plain_question_is_for_a_name_server_that_knows_no_other() {
        let question = question(Kind::Service);
        let number = [0x56, 0x78];
        assert!(question.plain(&NoAnswer::Refused(2), number).is_none());
        assert!(question.plain(&NoAnswer::CutOff, number).is_none());
        let plain = question.plain(&NoAnswer::Refused(1), number).unwrap();
        let bytes = plain.bytes();
        assert_eq!(bytes[..HEADER], [0x56, 0x78, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(bytes[HEADER..], *question.asked());
        assert_eq!(plain.asked(), question.asked());
        // It is plain already.
        assert!(plain.plain(&NoAnswer::Refused(1), number).is_none());
        // Its answer has the room of old.
        let mut packet = answer(&plain, GOOD, &[]);
        packet.resize(512, 0);
        assert_eq!(plain.read(&packet), Ok(Answer::Nothing));
        packet.push(0);
        assert_eq!(plain.read(&packet), Err(NoAnswer::CutOff));
        // And an answer to the one is none to the other.
        let other = answer(&question, GOOD, &[]);
        assert_eq!(plain.read(&other), Err(NoAnswer::NotThis));
    }

    /// Not every name server that cannot read a question repeats it.
    #[test]
    fn a_refusal_without_the_question_is_one_for_a_question_with_room() {
        let question = question(Kind::Address);
        let unread = [0x12, 0x34, 0x80, 0x01, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(question.read(&unread), Err(NoAnswer::Refused(1)));
        // Another number, another code, and one that is no answer.
        for (at, byte) in [(1, 0x35), (3, 0x02), (2, 0x00)] {
            let mut other = unread;
            other[at] = byte;
            assert_eq!(question.read(&other), Err(NoAnswer::NotThis), "{at}");
        }
        // Something behind the head.
        let longer = [unread.as_slice(), &[0]].concat();
        assert_eq!(question.read(&longer), Err(NoAnswer::NotThis));
        // Whoever has asked plainly has nothing plainer to ask.
        let plain = question.without_room([0x12, 0x34]).unwrap();
        assert_eq!(plain.read(&unread), Err(NoAnswer::NotThis));
    }

    #[test]
    fn addresses_are_read_in_their_order() {
        let both = [address(ASKED, OTHER), address(ASKED, FIRST)];
        assert_eq!(read(Kind::Address, &both), addresses(&[OTHER, FIRST]));
        // Its name written out, and in other letters.
        let written = [address(&wire("SIP.example.COM"), FIRST)];
        assert_eq!(read(Kind::Address, &written), addresses(&[FIRST]));
        let question = question(Kind::Address);
        let mut packet = answer(&question, GOOD, &both);
        packet[HEADER..HEADER + 12].make_ascii_uppercase();
        assert_eq!(question.read(&packet), addresses(&[OTHER, FIRST]));
    }

    #[test]
    fn only_an_answer_to_exactly_this_question_counts() {
        let question = question(Kind::Address);
        let good = answer(&question, GOOD, &[address(ASKED, FIRST)]);
        assert_eq!(question.read(&good), addresses(&[FIRST]));
        // Where the question ends in an answer: behind the name, the kind and the class.
        let asked = HEADER + question.asked().len();
        for (what, at, byte) in [
            ("the first half of the number", 0, 0x13),
            ("the second half of the number", 1, 0x35),
            ("a question and no answer", 2, 0x01),
            ("another kind of question", 2, 0x89),
            ("no question", 5, 0),
            ("two questions", 5, 2),
            ("many questions", 4, 1),
            ("the name", HEADER + 1, b't'),
            ("the kind", asked - 3, 28),
            ("the class", asked - 1, 3),
        ] {
            let mut packet = good.clone();
            assert_ne!(packet[at], byte, "{what}");
            packet[at] = byte;
            assert_eq!(question.read(&packet), Err(NoAnswer::NotThis), "{what}");
        }
    }

    #[test]
    fn a_part_of_an_answer_is_none() {
        let question = question(Kind::Address);
        let packet = answer(&question, [0x83, 0x80], &[address(ASKED, FIRST)]);
        assert_eq!(question.read(&packet), Err(NoAnswer::CutOff));
        let mut packet = answer(&question, GOOD, &[address(ASKED, FIRST)]);
        packet.resize(LONGEST, 0);
        assert_eq!(question.read(&packet), addresses(&[FIRST]));
        packet.push(0);
        assert_eq!(question.read(&packet), Err(NoAnswer::CutOff));
        // Not even that, if it belongs to another question.
        packet[0] = 0;
        assert_eq!(question.read(&packet), Err(NoAnswer::NotThis));
    }

    #[test]
    fn nothing_is_not_the_same_as_a_server_that_fails() {
        for kind in [Kind::Address, Kind::Service] {
            let question = question(kind);
            let read = |code| question.read(&answer(&question, [0x81, 0x80 | code], &[]));
            assert_eq!(read(0), Ok(Answer::Nothing));
            assert_eq!(read(3), Ok(Answer::Nothing));
            for code in [1, 2, 4, 5, 15] {
                assert_eq!(read(code), Err(NoAnswer::Refused(code)));
            }
        }
    }

    #[test]
    fn a_name_can_stand_for_another_one() {
        let first = alias(ASKED, "a.example.net");
        let second = alias(&wire("a.example.net"), "b.example.net");
        let last = address(&wire("b.example.net"), FIRST);
        // In any order.
        for records in [
            [first.clone(), second.clone(), last.clone()],
            [last, second.clone(), first.clone()],
        ] {
            assert_eq!(read(Kind::Address, &records), addresses(&[FIRST]));
        }
        // There can be nothing at its end.
        assert_eq!(read(Kind::Address, &[first, second]), Ok(Answer::Nothing));
    }

    #[test]
    fn names_that_stand_for_each_other_come_to_an_end() {
        let own = [alias(ASKED, "sip.example.com")];
        assert_eq!(read(Kind::Address, &own), Err(NoAnswer::NotThis));
        let ring = [
            alias(ASKED, "a.example.net"),
            alias(&wire("a.example.net"), "sip.example.com"),
        ];
        assert_eq!(read(Kind::Address, &ring), Err(NoAnswer::NotThis));
        for (aliases, expected) in [(8, addresses(&[FIRST])), (9, Err(NoAnswer::NotThis))] {
            let mut records = vec![alias(ASKED, "n1.example")];
            for n in 1..aliases {
                let owner = wire(&format!("n{n}.example"));
                records.push(alias(&owner, &format!("n{}.example", n + 1)));
            }
            records.push(address(&wire(&format!("n{aliases}.example")), FIRST));
            assert_eq!(read(Kind::Address, &records), expected, "{aliases}");
        }
    }

    #[test]
    fn what_nobody_asked_for_does_not_count() {
        let others = address(&wire("www.example.com"), OTHER);
        let own = address(ASKED, FIRST);
        let both = [others.clone(), own.clone()];
        assert_eq!(read(Kind::Address, &both), addresses(&[FIRST]));
        // This one is not empty, but it says nothing about the name.
        let only_others = read(Kind::Address, std::slice::from_ref(&others));
        assert_eq!(only_others, Err(NoAnswer::NotThis));
        // Another kind, and what is not about the internet.
        let text = record(ASKED, [0, 16, 0, 1], b"\x04text");
        let chaos = record(ASKED, [0, 1, 0, 3], &OTHER.octets());
        for other in [text, chaos] {
            let records = [other.clone(), own.clone()];
            assert_eq!(read(Kind::Address, &records), addresses(&[FIRST]));
            assert_eq!(read(Kind::Address, &[other]), Ok(Answer::Nothing));
        }
        // Behind the answer, where a name server puts what it thinks is of use.
        let question = question(Kind::Address);
        for part in [9, 11] {
            let mut packet = answer(&question, GOOD, std::slice::from_ref(&own));
            packet.extend(address(ASKED, OTHER));
            packet[part] = 1;
            assert_eq!(question.read(&packet), addresses(&[FIRST]));
            let mut packet = answer(&question, GOOD, &[]);
            packet.extend(address(ASKED, OTHER));
            packet[part] = 1;
            assert_eq!(question.read(&packet), Ok(Answer::Nothing));
        }
    }

    #[test]
    fn services_are_in_the_order_in_which_they_are_tried() {
        let found = services(&[
            service([20, 9, 5060], "d.example.com"),
            service([10, 1, 5062], "b.example.com"),
            service([10, 300, 5061], "A.example.com"),
            service([10, 1, 5063], "c.example.com"),
        ]);
        let expected = [
            "a.example.com:5061",
            "b.example.com:5062",
            "c.example.com:5063",
            "d.example.com:5060",
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn a_service_that_nobody_can_ask_does_not_count() {
        for (target, port) in [
            (".", 5060),
            ("sip.example.com", 0),
            ("x.invalid", 5060),
            ("x.INVALID", 5060),
            ("localhost", 5060),
            ("203.0.113.10", 5060),
        ] {
            let useless = service([1, 1, port], target);
            // Not `Nothing`, which would lead to the address of the name itself.
            assert!(services(std::slice::from_ref(&useless)).is_empty());
            let good = service([2, 1, 5060], "b.example.com");
            assert_eq!(services(&[useless, good]), ["b.example.com:5060"]);
        }
        // A dot within a part is none between two.
        let mut data = vec![0, 1, 0, 1, 0x13, 0xc4];
        data.extend(b"\x0bexample.com\x03net\x00");
        assert!(services(&[record(ASKED, SERVICE, &data)]).is_empty());
    }

    #[test]
    fn at_most_eight_count() {
        let all: Vec<_> = (0..20).map(|n| Ipv4Addr::new(203, 0, 113, n)).collect();
        let records: Vec<_> = all.iter().map(|it| address(ASKED, *it)).collect();
        assert_eq!(read(Kind::Address, &records), addresses(&all[..MOST]));
        // The best ones, wherever they are.
        let records: Vec<_> = (1..=12)
            .map(|n| service([13 - n, 0, n], "a.example"))
            .collect();
        let best: Vec<_> = (5..=12).rev().map(|n| format!("a.example:{n}")).collect();
        assert_eq!(services(&records), best);
    }

    #[test]
    fn a_name_goes_on_only_further_in_front() {
        let question = question(Kind::Address);
        let here = u8::try_from(HEADER + question.asked().len()).unwrap();
        // To itself, and to the name behind the record.
        for place in [here, here + 16] {
            let mut packet = answer(&question, GOOD, &[address(&[0xc0, place], FIRST)]);
            packet.extend(wire("sip.example.com"));
            assert_eq!(question.read(&packet), Err(NoAnswer::NotThis), "{place}");
        }
        // From one to the other and back.
        let mut packet = answer(&question, GOOD, &[address(&[0xc0, here + 16], FIRST)]);
        packet.extend([0xc0, here]);
        assert_eq!(question.read(&packet), Err(NoAnswer::NotThis));
        // A part of a name in front, then the rest of another one, and that is the name asked for.
        let owner = [b"\x03sip".as_slice(), &[0xc0, 16]].concat();
        let records = [address(&owner, FIRST)];
        assert_eq!(read(Kind::Address, &records), addresses(&[FIRST]));
        // The other two ways to begin a part have no meaning.
        for length in [0x40, 0x80, 0xbf] {
            let records = [address(&[length, 12], FIRST)];
            assert_eq!(read(Kind::Address, &records), Err(NoAnswer::NotThis));
        }
    }

    #[test]
    fn a_name_in_a_packet_has_a_longest_length_too() {
        let question = question(Kind::Address);
        let part = "a".repeat(LONGEST_PART);
        let first = address(&wire(&format!("{part}.{part}.{part}")), OTHER);
        let place = u8::try_from(HEADER + question.asked().len()).unwrap();
        for (length, expected) in [(61, addresses(&[FIRST])), (62, Err(NoAnswer::NotThis))] {
            let owner = [&[length][..], &vec![b'a'; length.into()], &[0xc0, place]].concat();
            let own = address(ASKED, FIRST);
            let records = [first.clone(), address(&owner, OTHER), own];
            assert_eq!(read(Kind::Address, &records), expected, "{length}");
        }
    }

    #[test]
    fn a_broken_answer_is_none() {
        let own = address(ASKED, FIRST);
        for data in [&[203, 0, 113][..], &[203, 0, 113, 10, 0], &[]] {
            let records = [own.clone(), record(ASKED, ADDRESS, data)];
            assert_eq!(read(Kind::Address, &records), Err(NoAnswer::NotThis));
        }
        // One byte too many behind the name, and one too few.
        let name = wire("a.example.net");
        for data in [[&name[..], &[0]].concat(), name[..name.len() - 1].to_vec()] {
            let records = [record(ASKED, ALIAS, &data), own.clone()];
            // Nobody looks into it when there is an address.
            assert_eq!(read(Kind::Address, &records), addresses(&[FIRST]));
            let records = [record(ASKED, ALIAS, &data)];
            assert_eq!(read(Kind::Address, &records), Err(NoAnswer::NotThis));
        }
        for data in [&b"\0\x01\0\x01\x13"[..], b"\0\x01\0\x01\x13\xc4"] {
            let records = [record(ASKED, SERVICE, data)];
            assert_eq!(read(Kind::Service, &records), Err(NoAnswer::NotThis));
        }
    }

    /// The fuzzer tries more than this, but not on every machine.
    #[test]
    fn whatever_is_changed_or_missing_reading_ends() {
        let by_address = [
            alias(ASKED, "a.example.net"),
            address(&wire("a.example.net"), FIRST),
        ];
        let by_service = [
            service([1, 1, 5060], "a.example.net"),
            service([1, 2, 5060], "b.example.net"),
        ];
        for (kind, records) in [(Kind::Address, by_address), (Kind::Service, by_service)] {
            let question = question(kind);
            let good = answer(&question, GOOD, &records);
            for end in 0..good.len() {
                assert_eq!(question.read(&good[..end]), Err(NoAnswer::NotThis), "{end}");
            }
            for at in 0..good.len() {
                for byte in [0, 1, 11, 12, 63, 64, 0x80, 0xc0, 0xc1, 0xff] {
                    let mut packet = good.clone();
                    packet[at] = byte;
                    match question.read(&packet) {
                        Ok(Answer::Addresses(found)) => assert!(found.len() <= MOST),
                        Ok(Answer::Services(found)) => assert!(found.len() <= MOST),
                        Ok(Answer::Nothing) | Err(_) => {}
                    }
                }
            }
        }
    }
}
