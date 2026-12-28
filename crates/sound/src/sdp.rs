//! What a phone says about its sound, and what we say about ours: SDP (RFC 4566), and how an answer
//! follows from an offer (RFC 3264).
//!
//! We agree on one stream of sound. Everything else that a phone offers, such as video or fax, is
//! refused in the answer. Lines that we do not know are ignored, because phones send many of them.
//!
//! Apps and browsers say more, because they encrypt their sound and look for the way to us by
//! themselves (RFC 8839 and RFC 8842).

use std::{fmt::Write, net::IpAddr, ops::RangeInclusive, str::SplitAsciiWhitespace};

use sealed::{Print, Words};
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

    /// Whether `other` can hear all sound in these, in any order and with any numbers. Keys do not
    /// count here.
    pub fn are_heard_by(&self, other: &Self) -> bool {
        self.sounds().all(|(_, codec)| other.hears(codec))
    }

    pub fn without_keys(mut self) -> Self {
        self.0.retain(|(_, codec)| codec.is_sound());
        self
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
    /// With `has_keys` it names keys, also if `like` leaves them out.
    pub fn to_offer(like: Option<&Self>, has_keys: bool) -> Self {
        let sounds = like.into_iter().flat_map(Self::sounds);
        let mut codecs: Vec<Codec> = sounds.map(|(_, codec)| codec).collect();
        for codec in Codec::ALL {
            let is_wanted = Codec::G711.contains(&codec) || like.is_none_or(|like| like.has(codec));
            if (is_wanted || has_keys && !codec.is_sound()) && !codecs.contains(&codec) {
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
    /// stays first if it can, and its keys stay, also if `like` leaves them out. If they should
    /// not, `before` has none.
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
    /// Of an app or a browser.
    pub sealed: Option<Sealed>,
    /// An answer has a line for each stream of the offer, in the same order. These are the ones
    /// before and after ours, already refused.
    before: String,
    after: String,
}

/// What an app or a browser says beside that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sealed {
    pub words: Words,
    /// Of its certificate.
    pub print: Print,
    /// The name of its stream. The answer has the same one.
    name: Option<String>,
    /// It wants all streams on one way, although there is only one.
    is_bundled: bool,
}

/// What we say to one beside that.
#[derive(Debug, Clone, Copy)]
pub struct Seal<'a> {
    pub words: &'a Words,
    pub print: Print,
    /// Another address of ours.
    pub also: Option<IpAddr>,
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
struct Attributes<'a> {
    direction: Option<Direction>,
    /// The address behind `c=`. It is `Some(None)` for a name, because we do not look names up.
    address: Option<Option<IpAddr>>,
    length: Option<u8>,
    longest: Option<u8>,
    reports_port: Option<u16>,
    /// Only apps and browsers say the rest.
    user: Option<&'a str>,
    password: Option<&'a str>,
    print: Option<Print>,
    /// Who begins the handshake.
    setup: Option<&'a str>,
    name: Option<&'a str>,
    /// The streams that go one way together, by their names.
    group: Option<&'a str>,
    /// Its reports come to where its sound does.
    has_mux: bool,
}

impl<'a> Attributes<'a> {
    fn read(&mut self, line: &'a str) {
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
                    "ice-ufrag" => self.user = Some(word),
                    "ice-pwd" => self.password = Some(word),
                    // There can be one for each way to count it.
                    "fingerprint" if word.eq_ignore_ascii_case("sha-256") => {
                        self.print = words.next().and_then(Print::read);
                    }
                    "setup" => self.setup = Some(word),
                    "mid" => self.name = Some(word),
                    "group" if word == "BUNDLE" => self.group = Some(value),
                    "rtcp-mux" => self.has_mux = true,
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
            user: self.user.or(session.user),
            password: self.password.or(session.password),
            print: self.print.or(session.print),
            setup: self.setup.or(session.setup),
            name: self.name,
            group: session.group,
            has_mux: self.has_mux,
        }
    }

    /// `None` if something is missing without which we cannot talk to an app.
    fn sealed(&self) -> Option<Sealed> {
        // We never begin the handshake, and only whoever wants us to says one of the others.
        let begins = matches!(self.setup, None | Some("actpass" | "active"));
        let is_named = |group: &str| {
            let mut names = group.split_ascii_whitespace().skip(1);
            names.any(|name| Some(name) == self.name)
        };
        (begins && self.has_mux).then_some(())?;
        Some(Sealed {
            words: Words::read(self.user?, self.password?)?,
            print: self.print?,
            name: self.name.map(str::to_owned),
            is_bundled: self.group.is_some_and(is_named),
        })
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
    attributes: Attributes<'a>,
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

    fn read(&mut self, line: &'a str) {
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

    /// `None` if it is not sound, or not such that we can take part. We can do without what the F at
    /// the end adds.
    fn usable(&self, session: Attributes<'a>, by: By) -> Option<Theirs> {
        let mut protocols = by.protocols().into_iter();
        let protocol = protocols.find(|known| known.eq_ignore_ascii_case(self.protocol))?;
        let formats = self.formats();
        if self.kind != "audio" || self.port == 0 || !formats.has_sound() {
            return None;
        }
        let attributes = self.attributes.or(session);
        let length = attributes.length.unwrap_or(USUAL_LENGTH);
        let mut direction = attributes.direction.unwrap_or(Direction::BOTH);
        let address = attributes.address.flatten();
        let sealed = match by {
            By::App => Some(attributes.sealed()?),
            By::Phone => None,
        };
        // The old way to put someone on hold is the address 0.0.0.0. A browser says that as well,
        // because it does not know yet where it is.
        let is_nowhere = address.is_some_and(|address| address.is_unspecified());
        direction.hears &= !is_nowhere || by == By::App;
        Some(Theirs {
            formats,
            address: address.map(|address| address.to_canonical()),
            port: self.port,
            reports_port: attributes.reports_port.or(self.port.checked_add(1)),
            length: length.min(attributes.longest.unwrap_or(length)),
            direction,
            protocol,
            sealed,
            before: String::new(),
            after: String::new(),
        })
    }

    /// The line that refuses this stream. For an app it keeps the name of the stream, because a
    /// browser looks for every name of its offer in the answer.
    fn refused(&self, by: By) -> String {
        let number = self.numbers.clone().next().unwrap_or("0");
        let mut line = format!("m={} 0 {} {number}\r\n", self.kind, self.protocol);
        if let Some(name) = self.attributes.name.filter(|_| by == By::App) {
            // Writing to text cannot fail.
            let _ = write!(line, "a=mid:{name}\r\n");
        }
        line
    }
}

/// Whose words these are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// A desk phone or a line.
    Phone,
    /// An app or a browser. It has to encrypt.
    App,
}

impl By {
    fn protocols(self) -> [&'static str; 2] {
        match self {
            Self::Phone => ["RTP/AVP", "RTP/AVPF"],
            Self::App => ["UDP/TLS/RTP/SAVPF", "UDP/TLS/RTP/SAVP"],
        }
    }

    /// In our own offers.
    fn protocol(self) -> &'static str {
        let [first, _] = self.protocols();
        first
    }
}

/// Reads an offer or an answer.
pub fn read(text: &str, by: By) -> Result<Theirs, Unusable> {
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
                streams.add(&finished, session, by);
            }
        } else if let Some(stream) = &mut stream {
            stream.read(line);
        } else {
            session.read(line);
        }
    }
    streams.add(&stream.ok_or(Unusable::Malformed)?, session, by);
    streams.finish()
}

/// The first stream that we can use, and the lines that refuse the others.
#[derive(Default)]
struct Streams {
    ours: Option<Theirs>,
    before: String,
}

impl Streams {
    fn add<'a>(&mut self, stream: &Stream<'a>, session: Attributes<'a>, by: By) {
        match &mut self.ours {
            Some(ours) => ours.after.push_str(&stream.refused(by)),
            None => match stream.usable(session, by) {
                Some(theirs) => self.ours = Some(theirs),
                None => self.before.push_str(&stream.refused(by)),
            },
        }
    }

    fn finish(self) -> Result<Theirs, Unusable> {
        let mut ours = self.ours.ok_or(Unusable::NoCommonCodec)?;
        ours.before = self.before;
        Ok(ours)
    }
}

/// Writes an offer, or the answer to `offer`. With a `seal` it is one for an app.
pub fn write(
    origin: &Origin,
    ours: &Ours,
    offer: Option<&Theirs>,
    seal: Option<Seal<'_>>,
) -> String {
    write_after(origin, ours, (offer, offer.is_some()), seal)
}

/// Writes an offer of ours to somebody who has said something before, of which `last` is the
/// newest. A later offer has every stream of the earlier ones in its place (RFC 3264, 8), so those
/// that were refused are refused here again, and ours keeps its name and its protocol.
pub fn write_again(origin: &Origin, ours: &Ours, last: &Theirs, seal: Option<Seal<'_>>) -> String {
    write_after(origin, ours, (Some(last), false), seal)
}

fn write_after(
    origin: &Origin,
    ours: &Ours,
    (theirs, is_answer): (Option<&Theirs>, bool),
    seal: Option<Seal<'_>>,
) -> String {
    let family = if origin.address.is_ipv4() { 4 } else { 6 };
    let Origin {
        address,
        port,
        session,
        version,
    } = origin;
    let (before, protocol, after) = match theirs {
        Some(theirs) => (
            theirs.before.as_str(),
            theirs.protocol,
            theirs.after.as_str(),
        ),
        None => {
            let by = if seal.is_some() { By::App } else { By::Phone };
            ("", by.protocol(), "")
        }
    };
    let offer = theirs.filter(|_| is_answer);
    let direction = offer.map_or(Direction::BOTH, |offer| offer.direction.mirrored());
    let (group, sealing) = seal.map_or_else(Default::default, |seal| {
        let theirs = theirs.and_then(|theirs| theirs.sealed.as_ref());
        seal.write(origin, is_answer, theirs)
    });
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
         {group}\
         {before}\
         m=audio {port} {protocol}{numbers}\r\n\
         {meanings}\
         a=ptime:{}\r\n\
         a={}\r\n\
         {sealing}\
         {after}",
        ours.length,
        direction.name(),
    )
}

impl Seal<'_> {
    /// What stands in front of all streams, and what belongs to ours.
    fn write(&self, origin: &Origin, is_answer: bool, theirs: Option<&Sealed>) -> (String, String) {
        // An answer has the name of the offer or none. An offer of ours has the name that the
        // stream had before, and it always asks for one way.
        let name = theirs.and_then(|theirs| theirs.name.as_deref());
        let name = name.or(Some("0").filter(|_| !is_answer));
        let is_bundled = !is_answer || theirs.is_some_and(|theirs| theirs.is_bundled);
        // Our side is the short one: it answers, and does not look for ways.
        let mut group = String::from("a=ice-lite\r\n");
        let mut text = String::new();
        // Writing to text cannot fail.
        if let Some(name) = name {
            if is_bundled {
                let _ = write!(group, "a=group:BUNDLE {name}\r\n");
            }
            let _ = write!(text, "a=mid:{name}\r\n");
        }
        // An offer has to leave it open, and browsers begin then.
        let setup = if is_answer { "passive" } else { "actpass" };
        let _ = write!(
            text,
            "a=rtcp-mux\r\n\
             a=setup:{setup}\r\n\
             a=fingerprint:sha-256 {}\r\n\
             a=ice-ufrag:{}\r\n\
             a=ice-pwd:{}\r\n",
            self.print, self.words.name, self.words.password,
        );
        let addresses = [Some(origin.address), self.also];
        // The first one is the better one (RFC 8445, 5.1.2.1).
        for (at, address) in (1_u32..).zip(addresses.into_iter().flatten()) {
            let priority = 126 << 24 | (0x1_0000 - at) << 8 | 255;
            let port = origin.port;
            let _ = write!(
                text,
                "a=candidate:{at} 1 udp {priority} {address} {port} typ host\r\n"
            );
        }
        text.push_str("a=end-of-candidates\r\n");
        (group, text)
    }
}

#[cfg(test)]
mod tests;
