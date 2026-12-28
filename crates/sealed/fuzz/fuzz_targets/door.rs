//! What arrives on the port for the sound of a call in a browser, before the handshake and after
//! it.
//!
//! Bytes alone are never signed, so they can only show that a stranger changes nothing and that
//! nothing panics. So the input is read as steps of four bytes. A browser that knows the call
//! asks, answers, shakes hands and sends sound, time passes, and in between come the bytes as they
//! are, or what the browser has sent with one byte changed, or from an address where it is not.
//!
//! The certificates are made at each start, so one input does not give the same packets twice.
//! Nothing that is held here depends on them.

#![no_main]

use std::{
    collections::BTreeSet,
    net::SocketAddr,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use libfuzzer_sys::fuzz_target;
use sealed::{
    Door, Got, Identity, Print, Words,
    browser::{Browser, Heard},
    is_answer, named,
    srtp::{Keys, Opener},
    stun,
};
use types::{Random, Repeatable, limits::APP_ADDRESSES_PER_LEG};

/// Making one takes a moment, and they do not change.
static IDENTITIES: LazyLock<[Arc<Identity>; 2]> =
    LazyLock::new(|| [(); 2].map(|()| Arc::new(Identity::new(Instant::now()).unwrap())));

/// More than a door keeps, so that some have to go.
const PLACES: u8 = 24;
/// A handshake is over after fewer turns than this.
const TURNS: usize = 16;

fuzz_target!(|bytes: &[u8]| {
    alone(bytes);
    let mut world = World::new();
    let mut rest = bytes;
    while let Some((step, more)) = rest.split_first_chunk::<4>() {
        let [what, _, at, with] = *step;
        // Only bytes that come as they are have a length.
        let length = match what % 8 {
            0 => usize::from(at & 7) << 8 | usize::from(with),
            _ => 0,
        };
        let (data, more) = more.split_at(length.min(more.len()));
        world.step(*step, data);
        world.holds();
        rest = more;
    }
});

/// The bytes as they are, with nothing around them.
fn alone(bytes: &[u8]) {
    // Whoever has no key has said nothing.
    let keys = Keys {
        key: [1; 16],
        salt: [2; 14],
    };
    let mut opener = Opener::new(&keys);
    assert_eq!(opener.sound(&mut bytes.to_vec()), None);
    assert_eq!(opener.report(&mut bytes.to_vec()), None);
    let _ = stun::seen_at(bytes);
    if named(bytes).is_some() || is_answer(bytes) {
        assert!(stun::is_stun(bytes));
    }
    let Ok(text) = str::from_utf8(bytes) else {
        return;
    };
    if let Some(print) = Print::read(text) {
        assert!(text.eq_ignore_ascii_case(&print.to_string()));
        assert_eq!(Print::read(&print.to_string()), Some(print));
    }
    let Some((name, password)) = text.split_once(':') else {
        return;
    };
    if let Some(words) = Words::read(name, password) {
        assert_eq!(
            (words.name.as_str(), words.password.as_str()),
            (name, password)
        );
        assert!(name.len() >= 4 && password.len() >= 22 && text.len() <= 513);
    }
}

/// The first one for half of all steps, because little happens when everything comes from
/// somewhere else.
fn address(place: u8) -> SocketAddr {
    let last = if place < 128 { 0 } else { place % PLACES };
    SocketAddr::from(([203, 0, 113, last], 40_000))
}

/// Where the browser is not when it is at this one.
fn elsewhere(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip(), address.port() + 1)
}

/// One byte of it is another one, unless `with` is nothing.
fn changed(mut packet: Vec<u8>, at: u8, with: u8) -> Vec<u8> {
    let at = match packet.len() {
        0 => return packet,
        length @ ..=256 => usize::from(at) % length,
        length => usize::from(at) * length / 256,
    };
    if let Some(byte) = packet.get_mut(at) {
        *byte ^= with;
    }
    packet
}

fn sound(number: u16, source: u8) -> Vec<u8> {
    let mut packet = vec![0x80, 8];
    packet.extend(number.to_be_bytes());
    packet.extend([0, 0, 0, 1, 0, 0, 0, source]);
    packet.extend([0xd5; 20]);
    packet
}

fn report(source: u8) -> Vec<u8> {
    vec![0x80, 201, 0, 1, 0, 0, 0, source]
}

/// How what the browser says to a packet of ours gets back to us.
#[derive(Clone, Copy, Default)]
struct Way {
    /// From an address where the question did not go.
    is_astray: bool,
    is_lost: bool,
    /// With one byte changed: where, and what with.
    change: Option<(u8, u8)>,
}

/// One door of ours and one browser, and between them whatever the input says.
struct World {
    now: Duration,
    random: Repeatable,
    door: Door,
    browser: Browser,
    way: Way,
    /// From where the browser has asked, with a question as it made it.
    asked_from: BTreeSet<SocketAddr>,
    /// From where it has answered a question of ours that went there.
    answered_from: BTreeSet<SocketAddr>,
    /// Whether anything of its handshake has come from one of those.
    has_shaken: bool,
    /// Its last question, and where that came from first.
    last: Option<(Vec<u8>, SocketAddr)>,
    /// Of the next packet of sound: theirs and ours.
    numbers: (u16, u16),
}

impl World {
    /// Both have the SDP of the other.
    fn new() -> Self {
        let mut random = Repeatable::new(1);
        let [ours, theirs] = &*IDENTITIES;
        let words = Words::new(&mut random);
        let mut browser = Browser::new(theirs, address(0), Words::new(&mut random));
        browser.knows(words.clone(), ours.print());
        let mut door = Door::new(ours, words);
        door.knows(browser.words.clone(), browser.print());
        Self {
            now: Duration::from_secs(100),
            random,
            door,
            browser,
            way: Way::default(),
            asked_from: BTreeSet::new(),
            answered_from: BTreeSet::new(),
            has_shaken: false,
            last: None,
            numbers: (1, 1),
        }
    }

    fn step(&mut self, [what, place, at, with]: [u8; 4], data: &[u8]) {
        let from = address(place);
        let change = Some((at, with)).filter(|_| with != 0);
        // Of this step itself, if it is a packet of the browser.
        let own = change.filter(|_| what & 8 != 0);
        self.way = Way {
            is_astray: what & 16 != 0,
            is_lost: what & 32 != 0,
            change: change.filter(|_| what & 64 != 0),
        };
        match what % 8 {
            0 => self.stranger(from, data),
            1 => {
                let question = self.browser.ask();
                match own {
                    Some((at, with)) => self.stranger(from, &changed(question, at, with)),
                    None => {
                        self.last = Some((question.clone(), from));
                        self.asks(from, &question, true);
                    }
                }
            }
            2 => match self.last.clone() {
                // Whoever has seen a question and sends it from somewhere else is a stranger.
                Some((question, first)) if first != from => self.stranger(from, &question),
                Some((question, _)) => self.asks(from, &question, false),
                None => {}
            },
            3 | 4 => self.sends(from, what % 8 == 4, own),
            5 => {
                // Most of them are short, so that a handshake can end in time.
                let wait = match with {
                    250.. => Duration::from_secs(at.into()),
                    _ => Duration::from_millis(u64::from(at) * 4),
                };
                self.waits(from, wait);
            }
            6 => self.restarts(),
            _ => self.says(with & 1 == 1),
        }
    }

    fn fresh(&mut self) -> stun::Id {
        let mut fresh = stun::Id::default();
        self.random.fill(&mut fresh);
        fresh
    }

    /// Where we know somebody, and where our sound goes.
    fn state(&self) -> (Vec<SocketAddr>, Option<SocketAddr>, bool) {
        let places = self.door.addresses().collect();
        (places, self.door.to(self.now), self.door.is_ready())
    }

    /// Bytes that nobody who knows the call has made, or not like this. Nothing counts of them.
    fn stranger(&mut self, from: SocketAddr, packet: &[u8]) {
        let before = self.state();
        let mut out = Vec::new();
        if named(packet).is_some() {
            let fresh = self.fresh();
            let asked = self.door.asked(self.now, from, packet, fresh, &mut out);
            assert_eq!(asked, None);
        } else if is_answer(packet) {
            assert!(!self.door.answered(self.now, from, packet));
        } else {
            let mut packet = packet.to_vec();
            let got = self.door.received(self.now, from, &mut packet, &mut out);
            // The handshake may end over it. That it has failed says the next step.
            assert_eq!(got.unwrap_or(Got::Nothing), Got::Nothing);
        }
        assert_eq!(self.state(), before);
        // Only an address that has answered us can hear what a handshake says to it.
        let is_known = self.answered_from.contains(&from);
        assert!(out.iter().all(|(to, _)| *to == from && is_known));
        self.goes(out);
    }

    /// A question as the browser has made it. A new one gets its answer.
    fn asks(&mut self, from: SocketAddr, question: &[u8], is_new: bool) {
        let fresh = self.fresh();
        let mut out = Vec::new();
        self.asked_from.insert(from);
        let asked = self.door.asked(self.now, from, question, fresh, &mut out);
        assert!(asked.is_some() || !is_new);
        // Our answer and one question of ours, and no more. Both go where it came from.
        assert_eq!(asked.is_none(), out.is_empty());
        assert!(out.len() <= 2 && out.iter().all(|(to, _)| *to == from));
        assert_ne!(asked.and_then(|asked| asked.gone), Some(from));
        self.goes(out);
    }

    /// What we send reaches the browser, and what it says to that comes back as the step wants.
    fn goes(&mut self, mut out: Vec<(SocketAddr, Vec<u8>)>) {
        for _ in 0..TURNS {
            let mut next = Vec::new();
            for (to, packet) in out {
                // Nothing of ours goes where nobody has asked who knows the call.
                assert!(self.asked_from.contains(&to));
                let mut replies = Vec::new();
                let _ = self.browser.receive(self.now, &packet, &mut replies);
                for reply in replies {
                    self.back(to, reply, &mut next);
                }
            }
            if next.is_empty() {
                return;
            }
            out = next;
        }
        panic!("the two do not stop answering each other");
    }

    /// Something that the browser says to what came to it at `at`.
    fn back(&mut self, at: SocketAddr, reply: Vec<u8>, out: &mut Vec<(SocketAddr, Vec<u8>)>) {
        let Way {
            is_astray,
            is_lost,
            change,
        } = self.way;
        if is_lost {
            return;
        }
        let from = if is_astray { elsewhere(at) } else { at };
        let is_whole = change.is_none();
        let reply = match change {
            Some((at, with)) => changed(reply, at, with),
            None => reply,
        };
        if matches!(reply.first(), Some(20..=63)) {
            self.shakes(from, reply, out);
        } else if is_whole && is_answer(&reply) {
            let is_good = self.door.answered(self.now, from, &reply);
            // Our question went to one address, so its answer counts from there alone.
            assert!(!is_good || !is_astray);
            if !is_astray {
                self.answered_from.insert(from);
            }
        } else {
            self.stranger(from, &reply);
        }
    }

    /// A packet of the browser's handshake. One byte of it can be another one: the handshake
    /// itself has to tell.
    fn shakes(
        &mut self,
        from: SocketAddr,
        mut packet: Vec<u8>,
        out: &mut Vec<(SocketAddr, Vec<u8>)>,
    ) {
        let is_known = self.answered_from.contains(&from);
        self.has_shaken |= is_known;
        let mut replies = Vec::new();
        let got = self
            .door
            .received(self.now, from, &mut packet, &mut replies);
        let got = got.unwrap_or(Got::Nothing);
        assert!(matches!(got, Got::Nothing | Got::Ready));
        // From where nobody has answered us it is nothing.
        assert!(is_known || (got == Got::Nothing && replies.is_empty()));
        assert!(replies.iter().all(|(to, _)| *to == from));
        out.extend(replies);
    }

    /// Sound or a report of the browser, once it has keys.
    fn sends(&mut self, from: SocketAddr, is_report: bool, change: Option<(u8, u8)>) {
        let plain = match is_report {
            true => report(2),
            false => sound(self.numbers.0, 2),
        };
        let sealed = match is_report {
            true => self.browser.seal_report(plain.clone()),
            false => self.browser.seal(plain.clone()),
        };
        self.numbers.0 = self.numbers.0.wrapping_add(1);
        let Some(sealed) = sealed else {
            return;
        };
        if let Some((at, with)) = change {
            return self.stranger(from, &changed(sealed, at, with));
        }
        // Whoever has the key has asked from somewhere, and that is where it counts from.
        let is_open = self.door.is_ready() && self.door.addresses().any(|known| known == from);
        let mut out = Vec::new();
        let mut packet = sealed.clone();
        let got = self.door.received(self.now, from, &mut packet, &mut out);
        let length = match got {
            Ok(Got::Sound(length)) if !is_report => Some(length),
            Ok(Got::Report(length)) if is_report => Some(length),
            Ok(Got::Nothing) => None,
            other => panic!("sealed sound was {other:?}"),
        };
        assert_eq!(length.is_some(), is_open);
        if let Some(length) = length {
            assert_eq!(packet.get(..length), Some(plain.as_slice()));
        }
        // The same one once more is nothing, wherever it comes from.
        for from in [from, elsewhere(from)] {
            let mut packet = sealed.clone();
            let got = self.door.received(self.now, from, &mut packet, &mut out);
            assert_eq!(got, Ok(Got::Nothing));
        }
        assert!(out.is_empty());
    }

    /// Time passes, and both repeat what is due. What the browser has to say comes from `from`.
    fn waits(&mut self, from: SocketAddr, wait: Duration) {
        self.now += wait;
        let mut out = Vec::new();
        let got = self.door.due(self.now, &mut out).unwrap_or(Got::Nothing);
        assert!(matches!(got, Got::Nothing | Got::Ready));
        self.goes(out);
        let mut said = Vec::new();
        let _ = self.browser.due(self.now, &mut said);
        let mut out = Vec::new();
        for packet in said {
            self.shakes(from, packet, &mut out);
        }
        self.goes(out);
    }

    /// Both look for the way anew, with new words, as after a change of network.
    fn restarts(&mut self) {
        let ours = Words::new(&mut self.random);
        let theirs = Words::new(&mut self.random);
        self.door.restart(ours.clone());
        self.browser.words = theirs.clone();
        self.browser.knows(ours, self.door.print());
        self.door.knows(theirs, self.browser.print());
    }

    /// Sound or a report of ours.
    fn says(&mut self, is_report: bool) {
        let plain = match is_report {
            true => report(3),
            false => sound(self.numbers.1, 3),
        };
        let sealed = match is_report {
            true => self.door.seal_report(self.now, plain.clone()),
            false => self.door.seal(self.now, plain.clone()),
        };
        self.numbers.1 = self.numbers.1.wrapping_add(1);
        let Some((to, sealed)) = sealed else {
            return;
        };
        // It goes only where somebody has answered us.
        assert!(self.answered_from.contains(&to));
        if !self.browser.is_ready() {
            return;
        }
        let heard = self.browser.receive(self.now, &sealed, &mut Vec::new());
        let expected = match is_report {
            true => Heard::Report(plain),
            false => Heard::Sound(plain),
        };
        assert_eq!(heard, Ok(expected));
    }

    /// What is true after every step, whatever it was.
    fn holds(&self) {
        let places: Vec<SocketAddr> = self.door.addresses().collect();
        assert!(places.len() <= APP_ADDRESSES_PER_LEG);
        assert!(places.iter().all(|place| self.asked_from.contains(place)));
        let to = self.door.to(self.now);
        if let Some(to) = to {
            assert!(self.answered_from.contains(&to) && places.contains(&to));
        }
        assert!(to.is_some() || !self.door.is_heard(self.now));
        for place in &places {
            let has_proven = self.door.has_proven(self.now, *place);
            assert!(!has_proven || self.answered_from.contains(place));
        }
        // No keys without a handshake from an address that has answered.
        assert!(self.has_shaken || !self.door.is_ready());
        assert!(self.door.names().count() <= 2);
    }
}
