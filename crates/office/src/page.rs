//! A made-up page in a browser: what it does differently from a desk phone.
//!
//! It comes through a connection, which loses nothing and keeps the order, so it says nothing
//! twice. It does not know where the office is. All of its sound is sealed and comes to one port:
//! first it asks whether there is a way (RFC 8445), then it begins the handshake that gives the keys
//! (RFC 5764), and only then anything can be heard.
//!
//! The handshake and the ciphers are those of `crates/sealed`, which the engine uses as well. So a
//! mistake in there can be on both sides, and only a real browser finds it. Everything else here
//! is written on its own, like the desk phone. The secrets of a handshake are new each time, so
//! with a page the same seed gives the same packets only as far as their number and their length
//! go.

use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use sealed::{
    Identity, Print, Words,
    browser::{Browser, Heard},
};
use types::Repeatable;

use crate::talk::{self, Wanted};

/// A call counts as ready here once more sealed packets than this have come from the office.
const HEARD_BEFORE_READY: usize = 10;

/// What a page calls the office. It never hears another name or an address for it.
pub const OFFICE: &str = "rusterisk.invalid";
/// What stands in `m=` for sound that is sealed (RFC 8827, 6.5).
pub const SEALED: &str = "UDP/TLS/RTP/SAVPF";
/// How often it asks for the way until there is an answer, and from then on (RFC 7675, 5.1).
const ASKS_EVERY: Duration = Duration::from_millis(500);
const ASKS_AGAIN_EVERY: Duration = Duration::from_secs(5);

/// One for the engine and one for all pages. Making one takes a moment, and a browser can use the
/// same one for all of its calls.
static IDENTITIES: LazyLock<[Arc<Identity>; 2]> = LazyLock::new(|| {
    let start = Instant::now();
    [(); 2].map(|()| Arc::new(Identity::new(start).expect("a certificate")))
});

/// Who the engine is in every handshake.
pub fn of_the_engine() -> Arc<Identity> {
    let [engine, _] = &*IDENTITIES;
    Arc::clone(engine)
}

/// What the office says about the seal of a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seal {
    pub words: Words,
    pub print: Print,
}

/// What a sealed packet was once it is open.
pub enum Opened {
    /// It was about the way or the keys, or for nobody.
    Nothing,
    Sound(Vec<u8>),
    Report(Vec<u8>),
}

pub struct Page {
    /// Which connection it has, as the engine counts them. `None`: none right now.
    pub connection: Option<u64>,
    /// With which code each connection was closed from the other end (RFC 6455, 7.4).
    pub closed: Vec<u16>,
    /// What it says through its connection.
    pub says: Vec<Vec<u8>>,
    /// Where it finds the sound of the office.
    pub engine: IpAddr,
    /// How many handshakes came to nothing. A storm can do that.
    pub failed: u32,
    /// What it calls itself in `Via` and `Contact`. Nobody can look that up (RFC 7118, 5).
    pub name: String,
    random: Repeatable,
    /// One for each call, by its place in `Phone::calls`.
    sealed: BTreeMap<usize, Sealed>,
}

/// The sealed sound of one call.
struct Sealed {
    browser: Browser,
    /// Where the office wants it, once it has said so.
    to: Option<SocketAddr>,
    /// The office has answered a question.
    has_way: bool,
    asks_at: Option<Duration>,
    has_failed: bool,
    /// How much that was sealed has come from the office, which has the keys as well then.
    heard: usize,
    /// The call has ended. What still comes is opened, and nothing more is begun.
    is_over: bool,
}

impl Page {
    pub fn new(seed: u64, engine: IpAddr) -> Self {
        Self {
            connection: None,
            closed: Vec::new(),
            says: Vec::new(),
            engine,
            failed: 0,
            name: format!("p{:08x}.invalid", seed & 0xffff_ffff),
            random: Repeatable::new(seed),
            sealed: BTreeMap::new(),
        }
    }

    /// A new call, whose sound comes to this address of the page.
    pub fn begin(&mut self, call: usize, at: SocketAddr) {
        let [_, pages] = &*IDENTITIES;
        let words = Words::new(&mut self.random);
        let sealed = Sealed {
            browser: Browser::new(pages, at, words),
            to: None,
            has_way: false,
            asks_at: None,
            has_failed: false,
            heard: 0,
            is_over: false,
        };
        self.sealed.insert(call, sealed);
    }

    /// What the page says about its sound. It names no address: it does not know its own, and
    /// whoever has the password of the call finds out where it is.
    pub fn describe(
        &self,
        call: usize,
        codecs: &[u8],
        length: u32,
        (version, is_answer): (u32, bool),
    ) -> String {
        let Some(sealed) = self.sealed.get(&call) else {
            return String::new();
        };
        let Words { name, password } = &sealed.browser.words;
        let print = sealed.browser.print();
        let list: String = codecs.iter().map(|codec| format!(" {codec}")).collect();
        let names = talk::names(codecs);
        // Whoever answers says that it begins the handshake (RFC 5763, 5).
        let setup = if is_answer { "active" } else { "actpass" };
        format!(
            "v=0\r\no=- 7 {version} IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE 0\r\n\
             m=audio 9 {SEALED}{list}\r\nc=IN IP4 0.0.0.0\r\na=ice-ufrag:{name}\r\n\
             a=ice-pwd:{password}\r\na=fingerprint:sha-256 {print}\r\na=setup:{setup}\r\n\
             a=mid:0\r\n{names}a=ptime:{length}\r\na=sendrecv\r\na=rtcp-mux\r\n"
        )
    }

    /// The office has said where it is, and with which words. From now on the page looks for the
    /// way there.
    pub fn knows(&mut self, now: Duration, call: usize, to: SocketAddr, seal: &Seal) {
        if let Some(sealed) = self.sealed.get_mut(&call) {
            sealed.browser.knows(seal.words.clone(), seal.print);
            // Another certificate means other keys.
            if !sealed.browser.is_ready() {
                sealed.heard = 0;
            }
            sealed.to = Some(to);
            if !sealed.is_over {
                sealed.asks_at.get_or_insert(now);
            }
        }
    }

    /// Whether both have the keys of this call, and the office is sure where the page is. A page
    /// has the keys first, and knows that the office has them when something sealed comes from
    /// there. The office seals nothing for an address that it has not checked, so that says both,
    /// and a few packets more say that the sound goes on.
    pub fn is_ready(&self, call: usize) -> bool {
        let sealed = self.sealed.get(&call);
        sealed.is_some_and(|sealed| sealed.browser.is_ready() && sealed.heard > HEARD_BEFORE_READY)
    }

    /// Whether a handshake of this call came to nothing. Then it is of no use any more.
    pub fn has_failed(&self, call: usize) -> bool {
        self.sealed.get(&call).is_some_and(|it| it.has_failed)
    }

    /// The call is over.
    pub fn ends(&mut self, call: usize) {
        if let Some(sealed) = self.sealed.get_mut(&call) {
            (sealed.asks_at, sealed.is_over) = (None, true);
        }
    }

    /// Its network has changed, so the office has to hear where it is now. From there the page
    /// has no way yet, and it asks as often as it did at first until it has one.
    pub fn asks_now(&mut self) {
        let asking = self.sealed.values_mut().filter(|it| it.asks_at.is_some());
        for sealed in asking {
            (sealed.asks_at, sealed.has_way) = (Some(Duration::ZERO), false);
        }
    }

    pub fn next_due(&self) -> Option<Duration> {
        let due = self.sealed.values().filter_map(Sealed::next_due);
        due.min()
    }

    /// What has to go to the office for this call now, and where.
    pub fn due(&mut self, now: Duration, call: usize) -> Vec<(SocketAddr, Vec<u8>)> {
        let Some(sealed) = self.sealed.get_mut(&call) else {
            return Vec::new();
        };
        let Some(to) = sealed.to else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if sealed.asks_at.is_some_and(|at| at <= now) {
            let wait = match sealed.has_way {
                true => ASKS_AGAIN_EVERY,
                false => ASKS_EVERY,
            };
            sealed.asks_at = Some(now + wait);
            out.push(sealed.browser.ask());
        }
        if sealed.is_under_way() && sealed.browser.next_due().is_some_and(|at| at <= now) {
            let done = sealed.browser.due(now, &mut out);
            self.failed += u32::from(sealed.fails(done.is_err()));
        }
        out.into_iter().map(|packet| (to, packet)).collect()
    }

    /// Something has come to the port of this call. What has to go back comes to `replies`.
    pub fn opens(
        &mut self,
        now: Duration,
        call: usize,
        packet: &[u8],
        replies: &mut Vec<Vec<u8>>,
    ) -> Result<Opened, String> {
        let sealed = self.sealed.get_mut(&call);
        let sealed = sealed.filter(|sealed| sealed.to.is_some());
        let Some(sealed) = sealed else {
            return Err("something sealed before the office has said its words".into());
        };
        if sealed.has_failed {
            return Ok(Opened::Nothing);
        }
        let heard = sealed.browser.receive(now, packet, replies);
        self.failed += u32::from(sealed.fails(heard.is_err()));
        Ok(match heard {
            Ok(Heard::Answer(_)) => {
                let is_first = !std::mem::replace(&mut sealed.has_way, true);
                if is_first && !sealed.is_over {
                    // Now it knows that the office is there, and begins.
                    let done = sealed.browser.due(now, replies);
                    self.failed += u32::from(sealed.fails(done.is_err()));
                }
                Opened::Nothing
            }
            Ok(Heard::Sound(sound)) => {
                sealed.heard = sealed.heard.saturating_add(1);
                Opened::Sound(sound)
            }
            Ok(Heard::Report(report)) => {
                sealed.heard = sealed.heard.saturating_add(1);
                Opened::Report(report)
            }
            Ok(Heard::Nothing | Heard::Question | Heard::Ready) | Err(_) => Opened::Nothing,
        })
    }

    /// Seals a packet of this call. `None` until there are keys.
    pub fn seal(&mut self, call: usize, packet: Vec<u8>, is_report: bool) -> Option<Vec<u8>> {
        let browser = &mut self.sealed.get_mut(&call)?.browser;
        match is_report {
            true => browser.seal_report(packet),
            false => browser.seal(packet),
        }
    }
}

impl Sealed {
    /// The handshake has begun, and is not over.
    fn is_under_way(&self) -> bool {
        self.has_way && !self.has_failed && !self.is_over
    }

    fn next_due(&self) -> Option<Duration> {
        let handshake = self.browser.next_due().filter(|_| self.is_under_way());
        self.asks_at.into_iter().chain(handshake).min()
    }

    /// Whether this is the moment at which it has failed.
    fn fails(&mut self, has_failed: bool) -> bool {
        has_failed && !std::mem::replace(&mut self.has_failed, true)
    }
}

/// Reads what the office says to a page about its sound, and is strict about it: all that a
/// browser needs has to be there.
pub fn read(sdp: &str) -> Result<Wanted, String> {
    let mut wanted = talk::read_as(sdp, SEALED)?;
    let lines: Vec<&str> = sdp.split("\r\n").collect();
    let all = |name: &'static str| lines.iter().filter_map(move |line| line.strip_prefix(name));
    let one = |name: &'static str| {
        let mut found = all(name);
        match (found.next(), found.next()) {
            (Some(value), None) => Ok(value),
            (None, _) => Err(format!("no {name}")),
            _ => Err(format!("{name} more than once")),
        }
    };
    // The office only answers questions about the way. If it did not say so, both would wait for
    // the other one (RFC 8445, 6.1.1).
    if !lines.contains(&"a=ice-lite") {
        return Err("it does not say that it only answers".into());
    }
    // Browsers want everything at one port (RFC 8834, 4.5).
    if !lines.contains(&"a=rtcp-mux") {
        return Err("reports would need a port of their own".into());
    }
    if one("a=mid:")? != "0" || !lines.contains(&"a=group:BUNDLE 0") {
        return Err("our sound has another name than we gave it".into());
    }
    // A page always begins the handshake.
    let setup = one("a=setup:")?;
    if !["passive", "actpass"].contains(&setup) {
        return Err(format!("a=setup:{setup}, but it is the page that begins"));
    }
    let words = Words::read(one("a=ice-ufrag:")?, one("a=ice-pwd:")?);
    let words = words.ok_or("a name or a password that RFC 8839 does not allow")?;
    let print = Print::read(one("a=fingerprint:sha-256 ")?).ok_or("no fingerprint")?;
    let mut places = Vec::new();
    for candidate in all("a=candidate:") {
        let parts: Vec<&str> = candidate.split(' ').collect();
        let [_, "1", "udp", priority, address, port, "typ", "host"] = parts.as_slice() else {
            return Err(format!("the candidate {candidate}"));
        };
        let (address, port) = (address.parse::<IpAddr>(), port.parse::<u16>());
        let (Ok(_), Ok(address), Ok(port)) = (priority.parse::<u32>(), address, port) else {
            return Err(format!("the candidate {candidate}"));
        };
        places.push(SocketAddr::new(address, port));
    }
    // What `c=` and `m=` say is one of them (RFC 8839, 4.3.1), and here it is the best one.
    if places.first() != Some(&wanted.to) {
        let to = wanted.to;
        return Err(format!(
            "the sound is to go to {to}, and it names {places:?}"
        ));
    }
    wanted.seal = Some(Seal { words, print });
    Ok(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::talk::{ALAW, KEYS, ULAW};

    const PRINT: &str = "12:34:56:78:9A:BC:DE:F0:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:01:02:03:04:05:06:07:08";

    /// As the office says it to a page.
    fn good() -> String {
        format!(
            "v=0\r\no=- 5 1 IN IP4 192.168.1.2\r\ns=-\r\nc=IN IP4 192.168.1.2\r\nt=0 0\r\n\
             a=ice-lite\r\na=group:BUNDLE 0\r\nm=audio 3478 UDP/TLS/RTP/SAVPF 8 0 101\r\n\
             a=rtpmap:8 PCMA/8000\r\na=rtpmap:0 PCMU/8000\r\n\
             a=rtpmap:101 telephone-event/8000\r\na=fmtp:101 0-15\r\na=ptime:20\r\na=sendrecv\r\n\
             a=mid:0\r\na=rtcp-mux\r\na=setup:passive\r\na=fingerprint:sha-256 {PRINT}\r\n\
             a=ice-ufrag:ourname1\r\na=ice-pwd:ourpasswordof24signs/123\r\n\
             a=candidate:1 1 udp 2130706431 192.168.1.2 3478 typ host\r\n\
             a=end-of-candidates\r\n"
        )
    }

    #[test]
    fn what_the_office_says_to_a_page() {
        let wanted = read(&good()).unwrap();
        assert_eq!(wanted.to, "192.168.1.2:3478".parse().unwrap());
        assert_eq!(wanted.codecs, [ALAW, ULAW, KEYS]);
        let seal = wanted.seal.unwrap();
        assert_eq!(seal.words.name, "ourname1");
        assert_eq!(seal.print, Print::read(PRINT).unwrap());
        // An offer leaves open who begins.
        let offer = good().replace("a=setup:passive", "a=setup:actpass");
        assert!(read(&offer).is_ok());
        // An app is told a second place.
        let other = "a=candidate:2 1 udp 2130706175 203.0.113.1 3478 typ host\r\n";
        let two = good().replace("a=end-of", &format!("{other}a=end-of"));
        assert!(read(&two).is_ok());
    }

    #[test]
    fn a_page_needs_all_of_it() {
        let good = good();
        for (from, to) in [
            ("a=ice-lite\r\n", ""),
            ("a=rtcp-mux\r\n", ""),
            ("a=mid:0", "a=mid:1"),
            ("a=mid:0\r\n", ""),
            ("a=group:BUNDLE 0\r\n", ""),
            ("a=setup:passive", "a=setup:active"),
            ("a=setup:passive\r\n", ""),
            ("a=ice-ufrag:ourname1\r\n", ""),
            ("a=ice-ufrag:ourname1", "a=ice-ufrag:our"),
            ("a=ice-pwd:our", "a=ice-pwd:our password"),
            ("a=ice-pwd:", "a=ice-pwd:x\r\na=ice-pwd:"),
            ("sha-256 12:", "sha-256 "),
            ("sha-256", "sha-1"),
            (
                "a=candidate:1 1 udp 2130706431 192.168.1.2 3478 typ host\r\n",
                "",
            ),
            ("192.168.1.2 3478 typ host", "192.168.1.3 3478 typ host"),
            ("192.168.1.2 3478 typ host", "192.168.1.2 3480 typ host"),
            ("1 udp", "2 udp"),
            ("1 udp", "1 tcp"),
            ("typ host", "typ srflx"),
            ("UDP/TLS/RTP/SAVPF", "RTP/AVP"),
            ("m=audio 3478", "m=audio 0"),
            ("a=sendrecv", "a=sendonly"),
        ] {
            let wrong = good.replacen(from, to, 1);
            assert_ne!(wrong, good, "{from}");
            assert!(read(&wrong).is_err(), "{from} became {to}");
        }
        // And a desk phone could do nothing with it.
        assert!(talk::read(&good).is_err());
    }

    /// The engine has to be able to read it, which its own tests show for what browsers say. Here:
    /// it is what this file says it is.
    #[test]
    fn what_a_page_says() {
        let mut page = Page::new(7, "192.168.1.2".parse().unwrap());
        page.begin(0, "192.168.1.150:20000".parse().unwrap());
        let offer = page.describe(0, &[ALAW, ULAW, KEYS], 20, (1, false));
        let answer = page.describe(0, &[ALAW, KEYS], 20, (2, true));
        assert!(offer.contains("m=audio 9 UDP/TLS/RTP/SAVPF 8 0 101\r\n"));
        assert!(offer.contains("a=setup:actpass\r\n") && answer.contains("a=setup:active\r\n"));
        assert!(answer.contains("m=audio 9 UDP/TLS/RTP/SAVPF 8 101\r\n"));
        // The same words in both, and other ones in the next call.
        let words = |sdp: &str| {
            let lines = sdp.split("\r\n").filter(|line| line.starts_with("a=ice-"));
            lines.map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(words(&offer).len(), 2);
        assert_eq!(words(&offer), words(&answer));
        page.begin(1, "192.168.1.150:20200".parse().unwrap());
        let next = page.describe(1, &[ALAW], 20, (1, false));
        assert_ne!(words(&offer), words(&next));
        assert_eq!(
            talk::read_as(&offer, SEALED).unwrap().codecs,
            [ALAW, ULAW, KEYS]
        );
        assert_eq!(page.describe(5, &[ALAW], 20, (1, false)), "");
    }
}
