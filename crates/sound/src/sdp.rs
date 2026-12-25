//! What a phone says about its sound, and what we say about ours: SDP (RFC 4566), and how an answer
//! follows from an offer (RFC 3264).
//!
//! We agree on one stream of sound. Everything else that a phone offers, such as video or fax, is
//! refused in the answer. Lines that we do not know are ignored, because phones send many of them.

use std::{fmt::Write, net::IpAddr, ops::RangeInclusive, str::SplitAsciiWhitespace};

use types::Unusable;

/// Milliseconds of sound in a packet when nobody asks for anything else (RFC 3551).
pub const USUAL_LENGTH: u8 = 20;
const LENGTHS: RangeInclusive<u8> = 10..=100;

/// Payload numbers have 7 bits.
const NUMBERS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Pcma,
    Pcmu,
    /// Not sound, but the keys that someone presses during a call (RFC 4733).
    Digits,
}

impl Codec {
    /// The best one first. Australia uses A-law.
    const ALL: [Self; 3] = [Self::Pcma, Self::Pcmu, Self::Digits];

    /// They count as one for the choice of a codec, because whoever has only one of them hears the
    /// other one in it, see `g711`.
    const G711: [Self; 2] = [Self::Pcma, Self::Pcmu];

    fn is_sound(self) -> bool {
        self != Self::Digits
    }

    /// Whether a phone that has this one can hear the other one.
    fn counts_as(self, other: Self) -> bool {
        self == other || [self, other].iter().all(|codec| Self::G711.contains(codec))
    }

    /// How far the timestamps go for this many bytes. Digits do not move them.
    pub fn ticks(self, bytes: usize) -> u32 {
        match self {
            Self::Pcma | Self::Pcmu => u32::try_from(bytes).unwrap_or(u32::MAX),
            Self::Digits => 0,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Pcma => "PCMA/8000",
            Self::Pcmu => "PCMU/8000",
            Self::Digits => "telephone-event/8000",
        }
    }

    /// `name` may end with the number of channels, which is always one.
    fn named(name: &str) -> Option<Self> {
        let name = name.strip_suffix("/1").unwrap_or(name);
        let mut all = Self::ALL.into_iter();
        all.find(|codec| codec.name().eq_ignore_ascii_case(name))
    }

    /// The payload number in our own offers.
    fn number(self) -> u8 {
        match self {
            Self::Pcma => 8,
            Self::Pcmu => 0,
            Self::Digits => 101,
        }
    }

    /// What a number means without a line that explains it (RFC 3551).
    fn usual(number: usize) -> Option<Self> {
        match number {
            0 => Some(Self::Pcmu),
            8 => Some(Self::Pcma),
            _ => None,
        }
    }
}

/// Codecs with the payload numbers that one side wants to receive them with. The best one first,
/// and each codec once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Formats(Vec<(u8, Codec)>);

impl Formats {
    pub fn number_of(&self, codec: Codec) -> Option<u8> {
        let mut formats = self.0.iter();
        formats.find_map(|(number, known)| (*known == codec).then_some(*number))
    }

    pub fn codec_of(&self, number: u8) -> Option<Codec> {
        let mut formats = self.0.iter();
        formats.find_map(|(known, codec)| (*known == number).then_some(*codec))
    }

    pub fn has(&self, codec: Codec) -> bool {
        self.number_of(codec).is_some()
    }

    fn codecs(&self) -> impl Iterator<Item = Codec> {
        self.0.iter().map(|(_, codec)| *codec)
    }

    /// Whether it has this codec, or one that counts as the same.
    fn hears(&self, codec: Codec) -> bool {
        self.codecs().any(|known| known.counts_as(codec))
    }

    /// Takes out what `other` does not have.
    pub fn limit_to(&mut self, other: &Self) {
        self.0.retain(|(_, codec)| other.has(*codec));
    }

    /// Whether `other` can hear all sound in these. Keys do not count: a phone that takes none has
    /// said so, and then they go to nobody.
    pub fn are_heard_by(&self, other: &Self) -> bool {
        self.sounds().all(|(_, codec)| other.hears(codec))
    }

    /// Whether `other` can hear all of them, also keys, in any order and with any numbers.
    pub fn is_in(&self, other: &Self) -> bool {
        self.codecs().all(|codec| other.hears(codec))
    }

    pub fn has_sound(&self) -> bool {
        self.sounds().next().is_some()
    }

    pub fn sounds(&self) -> impl Iterator<Item = (u8, Codec)> {
        self.0.iter().copied().filter(|(_, codec)| codec.is_sound())
    }

    /// Both kinds of G.711, first the one that `like` begins with, because nobody has to exchange
    /// that. Everything else only if `like` can do it as well.
    ///
    /// A phone keeps the keys that it has `agreed` on, also while `like` leaves them out. Some phones
    /// do that only as long as they hold the call.
    pub fn to_offer(like: Option<&Self>, agreed: Option<&Self>) -> Self {
        let keeps = |codec: Codec| !codec.is_sound() && agreed.is_some_and(|it| it.has(codec));
        let sounds = like.into_iter().flat_map(Self::sounds);
        let mut codecs: Vec<Codec> = sounds.map(|(_, codec)| codec).collect();
        for codec in Codec::ALL {
            let is_wanted = Codec::G711.contains(&codec) || like.is_none_or(|like| like.has(codec));
            if (is_wanted || keeps(codec)) && !codecs.contains(&codec) {
                codecs.push(codec);
            }
        }
        let numbered = codecs.into_iter().map(|codec| (codec.number(), codec));
        Self(numbered.collect())
    }

    /// Everything that both phones can do, because the other one may send any of it, and a phone
    /// need not listen for what its answer does not name (RFC 3264, 6.1 and 7). If they have no
    /// sound in common, each keeps its own kind of G.711. The numbers stay those of the offer.
    /// `None` if there is no codec for sound among them.
    ///
    /// Phones send the first one. `like` decides about the order, because that phone has probably
    /// begun with its own first one. `before` is what this phone has agreed on already. Its sound
    /// stays first if it can, and its keys stay as in `to_offer`.
    pub fn to_answer(offered: &Self, like: Option<&Self>, before: Option<&Self>) -> Option<Self> {
        let like = like.unwrap_or(offered);
        let sounds = before.into_iter().chain([like]).flat_map(Self::sounds);
        let shared = sounds.filter(|(_, codec)| like.has(*codec) && offered.has(*codec));
        let mut codecs: Vec<Codec> = shared.map(|(_, codec)| codec).collect();
        if codecs.is_empty() {
            let own = offered.sounds().filter(|(_, codec)| like.hears(*codec));
            codecs.extend(own.map(|(_, codec)| codec));
        }
        let keys = before.into_iter().flat_map(Self::codecs);
        let keys = keys.filter(|codec| !codec.is_sound());
        codecs.extend(like.codecs().chain(keys));
        let mut both = Self::default();
        for codec in codecs {
            if let Some(number) = offered.number_of(codec).filter(|_| !both.has(codec)) {
                both.0.push((number, codec));
            }
        }
        both.has_sound().then_some(both)
    }
}

/// What a phone does with its sound. On hold it does not hear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Direction {
    pub sends: bool,
    pub hears: bool,
}

impl Direction {
    pub const BOTH: Self = Self {
        sends: true,
        hears: true,
    };

    fn named(name: &str) -> Option<Self> {
        let (sends, hears) = match name {
            "sendrecv" => (true, true),
            "sendonly" => (true, false),
            "recvonly" => (false, true),
            "inactive" => (false, false),
            _ => return None,
        };
        Some(Self { sends, hears })
    }

    fn name(self) -> &'static str {
        match (self.sends, self.hears) {
            (true, true) => "sendrecv",
            (true, false) => "sendonly",
            (false, true) => "recvonly",
            (false, false) => "inactive",
        }
    }

    /// The same from the other side.
    fn mirrored(self) -> Self {
        Self {
            sends: self.hears,
            hears: self.sends,
        }
    }
}

/// What a phone said, as far as we use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theirs {
    pub formats: Formats,
    /// Anyone can write anything here.
    pub address: Option<IpAddr>,
    pub port: u16,
    /// For RTCP. `None` if there is no port after the last one.
    pub reports_port: Option<u16>,
    /// How many milliseconds of sound it wants in a packet.
    pub length: u8,
    pub direction: Direction,
    protocol: &'static str,
    /// An answer has a line for each stream of the offer, in the same order. These are the ones
    /// before and after ours, already refused.
    before: String,
    after: String,
}

/// What we say. The rest follows from the offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ours {
    pub formats: Formats,
    pub length: u8,
}

/// Who says it, and where we want the sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Origin {
    pub address: IpAddr,
    pub port: u16,
    pub session: u32,
    /// One more each time that we say something else.
    pub version: u32,
}

/// What can stand in front of all streams and at each one. The latter counts more.
#[derive(Debug, Clone, Copy, Default)]
struct Attributes {
    direction: Option<Direction>,
    /// The address behind `c=`. It is `Some(None)` for a name, because we do not look names up.
    address: Option<Option<IpAddr>>,
    length: Option<u8>,
    longest: Option<u8>,
    reports_port: Option<u16>,
}

impl Attributes {
    fn read(&mut self, line: &str) {
        let Some((letter, value)) = line.split_once('=') else {
            return;
        };
        match letter {
            // Such as `IN IP4 192.168.1.20`.
            "c" => {
                let address = value.split_ascii_whitespace().nth(2);
                let address = address.and_then(|address| address.split('/').next());
                self.address = Some(address.and_then(|address| address.parse().ok()));
            }
            "a" => {
                let (name, value) = value.split_once(':').unwrap_or((value, ""));
                let mut words = value.split_ascii_whitespace();
                let word = words.next().unwrap_or_default();
                let length = || word.parse().ok().filter(|length| LENGTHS.contains(length));
                match name {
                    "ptime" => self.length = length(),
                    "maxptime" => self.longest = length(),
                    "rtcp" => self.reports_port = word.parse().ok().filter(|port| *port != 0),
                    _ => self.direction = Direction::named(name).or(self.direction),
                }
            }
            _ => {}
        }
    }

    fn or(self, session: Self) -> Self {
        Self {
            direction: self.direction.or(session.direction),
            address: self.address.or(session.address),
            length: self.length.or(session.length),
            longest: self.longest.or(session.longest),
            reports_port: self.reports_port,
        }
    }
}

/// One stream while its lines are being read.
struct Stream<'a> {
    kind: &'a str,
    port: u16,
    protocol: &'a str,
    numbers: SplitAsciiWhitespace<'a>,
    /// What each payload number means here.
    codecs: [Option<Codec>; NUMBERS],
    attributes: Attributes,
}

impl<'a> Stream<'a> {
    /// Takes what comes after `m=`, such as `audio 5004 RTP/AVP 8 0 101`. The port can have a
    /// number of ports behind it.
    fn new(line: &'a str) -> Option<Self> {
        let mut words = line.split_ascii_whitespace();
        let (kind, port, protocol) = (words.next()?, words.next()?, words.next()?);
        let port = port.split('/').next()?.parse().ok()?;
        Some(Self {
            kind,
            port,
            protocol,
            numbers: words,
            codecs: std::array::from_fn(Codec::usual),
            attributes: Attributes::default(),
        })
    }

    fn read(&mut self, line: &str) {
        match line.strip_prefix("a=rtpmap:") {
            Some(meaning) => {
                self.explain(meaning);
            }
            None => self.attributes.read(line),
        }
    }

    /// Takes the meaning of a number, such as `8 PCMA/8000`.
    fn explain(&mut self, meaning: &str) -> Option<()> {
        let mut words = meaning.split_ascii_whitespace();
        let (number, name) = (words.next()?, words.next()?);
        let number: usize = number.parse().ok()?;
        *self.codecs.get_mut(number)? = Codec::named(name);
        Some(())
    }

    fn formats(&self) -> Formats {
        let mut formats = Formats::default();
        for number in self.numbers.clone().filter_map(|word| word.parse().ok()) {
            let codec = self.codecs.get(usize::from(number)).copied().flatten();
            if let Some(codec) = codec.filter(|codec| !formats.has(*codec)) {
                formats.0.push((number, codec));
            }
        }
        formats
    }

    /// `None` if it is not sound, or not such that we can take part.
    fn usable(&self, session: Attributes) -> Option<Theirs> {
        // We can do without what RTP/AVPF adds, but not with one that is encrypted.
        let mut protocols = ["RTP/AVP", "RTP/AVPF"].into_iter();
        let protocol = protocols.find(|known| known.eq_ignore_ascii_case(self.protocol))?;
        let formats = self.formats();
        if self.kind != "audio" || self.port == 0 || !formats.has_sound() {
            return None;
        }
        let attributes = self.attributes.or(session);
        let length = attributes.length.unwrap_or(USUAL_LENGTH);
        let mut direction = attributes.direction.unwrap_or(Direction::BOTH);
        let address = attributes.address.flatten();
        // The old way to put someone on hold is the address 0.0.0.0.
        direction.hears &= !address.is_some_and(|address| address.is_unspecified());
        Some(Theirs {
            formats,
            address: address.map(|address| address.to_canonical()),
            port: self.port,
            reports_port: attributes.reports_port.or(self.port.checked_add(1)),
            length: length.min(attributes.longest.unwrap_or(length)),
            direction,
            protocol,
            before: String::new(),
            after: String::new(),
        })
    }

    /// The line that refuses this stream.
    fn refused(&self) -> String {
        let number = self.numbers.clone().next().unwrap_or("0");
        format!("m={} 0 {} {number}\r\n", self.kind, self.protocol)
    }
}

/// Reads an offer or an answer.
pub fn read(text: &str) -> Result<Theirs, Unusable> {
    let lines = text.lines().map(str::trim_ascii_end);
    let mut lines = lines.filter(|line| !line.is_empty());
    if lines.next() != Some("v=0") {
        return Err(Unusable::Malformed);
    }
    let mut session = Attributes::default();
    let mut streams = Streams::default();
    let mut stream: Option<Stream> = None;
    for line in lines {
        if let Some(line) = line.strip_prefix("m=") {
            let new = Stream::new(line).ok_or(Unusable::Malformed)?;
            if let Some(finished) = stream.replace(new) {
                streams.add(&finished, session);
            }
        } else if let Some(stream) = &mut stream {
            stream.read(line);
        } else {
            session.read(line);
        }
    }
    streams.add(&stream.ok_or(Unusable::Malformed)?, session);
    streams.finish()
}

/// The first stream that we can use, and the lines that refuse the others.
#[derive(Default)]
struct Streams {
    ours: Option<Theirs>,
    before: String,
}

impl Streams {
    fn add(&mut self, stream: &Stream, session: Attributes) {
        match &mut self.ours {
            Some(ours) => ours.after.push_str(&stream.refused()),
            None => match stream.usable(session) {
                Some(theirs) => self.ours = Some(theirs),
                None => self.before.push_str(&stream.refused()),
            },
        }
    }

    fn finish(self) -> Result<Theirs, Unusable> {
        let mut ours = self.ours.ok_or(Unusable::NoCommonCodec)?;
        ours.before = self.before;
        Ok(ours)
    }
}

/// Writes an offer, or the answer to `offer`.
pub fn write(origin: &Origin, ours: &Ours, offer: Option<&Theirs>) -> String {
    let family = if origin.address.is_ipv4() { 4 } else { 6 };
    let Origin {
        address,
        port,
        session,
        version,
    } = origin;
    let (before, protocol, after, direction) = match offer {
        Some(offer) => (
            offer.before.as_str(),
            offer.protocol,
            offer.after.as_str(),
            offer.direction.mirrored(),
        ),
        None => ("", "RTP/AVP", "", Direction::BOTH),
    };
    let mut numbers = String::new();
    let mut meanings = String::new();
    for (number, codec) in &ours.formats.0 {
        // Writing to text cannot fail.
        let _ = write!(numbers, " {number}");
        let _ = write!(meanings, "a=rtpmap:{number} {}\r\n", codec.name());
        if *codec == Codec::Digits {
            // The ten digits, star, hash and A to D.
            let _ = write!(meanings, "a=fmtp:{number} 0-15\r\n");
        }
    }
    format!(
        "v=0\r\n\
         o=- {session} {version} IN IP{family} {address}\r\n\
         s=-\r\n\
         c=IN IP{family} {address}\r\n\
         t=0 0\r\n\
         {before}\
         m=audio {port} {protocol}{numbers}\r\n\
         {meanings}\
         a=ptime:{}\r\n\
         a={}\r\n\
         {after}",
        ours.length,
        direction.name(),
    )
}

#[cfg(test)]
mod tests;
