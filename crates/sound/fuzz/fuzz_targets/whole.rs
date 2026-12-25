//! A whole `Sound` gets orders, packets and time, in any order, also those that do not fit.
//!
//! Beside it runs a short list of what has to be true: which legs there are, which port each of
//! them has, who is joined with whom, where a phone or a line can be by what it has said, and when
//! a line hears silence.

#![no_main]

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    net::{IpAddr, SocketAddr},
    sync::LazyLock,
    time::Duration,
};

use libfuzzer_sys::{
    arbitrary::{Result, Unstructured},
    fuzz_target,
};
use sound::{Out, Settings, Sound};
use types::{
    Clip, Lane, LegId, Maker, Net, Now, OfferId, Repeatable, Sdp, Side, SoundEvent, SoundKind,
    SoundOrder, Timestamp, Unusable,
    limits::{
        APP_SOUND_PORT, EMERGENCY_LEGS, EMERGENCY_QUIET_BEFORE_ASKING, LEGS, QUIET_BEFORE_ASKING,
        SOUND_PACKET_BYTES, SOUND_PACKETS_PER_SECOND, SOUND_PORTS,
    },
};

use crate::common::{Speaker, Stream};

#[allow(dead_code)]
mod common;

const OFFICE: &str = "192.168.1.10";
/// Another address of this machine.
const SECOND: &str = "203.0.113.2";
const PHONES: &[Peer] = &[
    Peer::Desk("192.168.1.20"),
    Peer::Desk("192.168.1.30"),
    Peer::Desk("fd00::50"),
];
/// Everybody who can be in a call.
const PEERS: &[Peer] = &[
    PHONES[0],
    PHONES[1],
    PHONES[2],
    Peer::Line("203.0.113.0/24"),
    // Somebody has written down more than is good.
    Peer::Line("0.0.0.0/0"),
];
/// Where packets come from, and what phones and lines say about themselves.
const PLACES: &[&str] = &[
    "192.168.1.20",
    "192.168.1.30",
    "192.168.1.40",
    "fd00::50",
    PROVIDER,
    "198.51.100.7",
    // None of these is another machine.
    OFFICE,
    SECOND,
    "0.0.0.0",
];
/// Where a line usually is.
const PROVIDER: &str = "203.0.113.5";
const PORTS: &[u16] = &[5004, 6000, 7000, 65_535];
static LOCAL: LazyLock<[Net; 2]> =
    LazyLock::new(|| ["192.168.0.0/16", "fd00::/8"].map(|net| net.parse().unwrap()));

const A: LegId = leg(Lane::Ordinary, 1);
const B: LegId = leg(Lane::Ordinary, 2);
const E: LegId = leg(Lane::Emergency, 1);
const F: LegId = leg(Lane::Emergency, 2);
/// More often those that are in the first call.
const SOME: &[LegId] = &[A, A, B, B, E, E, F, leg(Lane::Ordinary, 3)];

/// With none, it hears the other phone again.
const CLIPS: &[&[Clip]] = &[
    &[],
    &[Clip::Ringing],
    &[Clip::NoEmergency],
    &[Clip::Ringing, Clip::NoEmergency],
    &[Clip::Hold],
];

/// Set `TRACE` to see each step of an input that was found.
static TRACE: LazyLock<bool> = LazyLock::new(|| std::env::var_os("TRACE").is_some());

/// How long the exchange can take to know of a leg.
const NEW: Duration = Duration::from_secs(5);
/// Reports come every 5 seconds, half of that more or less.
const LONGEST_WAIT: Duration = Duration::from_millis(7_500);
/// After this long without any packet a line hears silence.
const GAP: Duration = Duration::from_secs(1);
/// Packets of our own that are late by no more than this come all at once.
const CATCH_UP: Duration = Duration::from_millis(100);
/// No packet is shorter.
const SHORTEST: Duration = Duration::from_millis(10);
/// So many samples a packet may be from its place in a message, and a few that are rounded away.
const AWAY: u64 = 8_000 + 8;
/// No message is as long as that, and the numbers in it begin again some time.
const NO_MESSAGE: Duration = Duration::from_secs(24 * 3_600);
/// Silence in both kinds of G.711.
const SILENCE: [u8; 2] = [0xd5, 0xfe];

fuzz_target!(|bytes: &[u8]| {
    let mut input = Unstructured::new(bytes);
    let Ok(mut world) = World::new(&mut input) else {
        return;
    };
    // An error says that the input has ended in the middle of a step.
    while !input.is_empty() && world.step(&mut input).is_ok() {}
    world.finish();
});

const fn leg(lane: Lane, n: u64) -> LegId {
    let maker = Maker::Exchange;
    LegId { maker, lane, n }
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

/// Who is at the other end of a leg.
#[derive(Debug, Clone, Copy)]
enum Peer {
    /// A phone that has signed in from here.
    Desk(&'static str),
    /// A line that has this network in its list.
    Line(&'static str),
}

impl Peer {
    /// Where its packets usually come from.
    fn address(self) -> IpAddr {
        match self {
            Self::Desk(address) => ip(address),
            Self::Line(_) => ip(PROVIDER),
        }
    }

    fn is_line(self) -> bool {
        matches!(self, Self::Line(_))
    }

    /// Whether we need no word of a line to know that it can be there.
    fn is_listed(self, address: IpAddr) -> bool {
        let Self::Line(network) = self else {
            return false;
        };
        let network: Net = network.parse().unwrap();
        network.contains(address) && !is_nobody(address)
    }
}

/// Whether no line can ever be there.
fn is_nobody(address: IpAddr) -> bool {
    [OFFICE, SECOND].map(ip).contains(&address)
        || address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
}

fn is_local(address: IpAddr) -> bool {
    LOCAL.iter().any(|net| net.contains(address))
}

/// A step of offer and answer.
#[derive(Debug, Clone, Copy)]
enum Verb {
    MakeOffer,
    TakeOffer,
    MakeAnswer,
    TakeAnswer,
    Withdraw,
}

/// What a phone has said about itself in one round.
struct Round {
    id: OfferId,
    /// Who has made the offer in it.
    offer_by: Side,
    addresses: BTreeSet<IpAddr>,
    numbers: BTreeSet<u8>,
}

impl Round {
    fn new(id: OfferId, offer_by: Side) -> Self {
        Self {
            id,
            offer_by,
            addresses: BTreeSet::new(),
            numbers: BTreeSet::new(),
        }
    }

    /// Remembers every address and every number, whatever they are for.
    fn learn(&mut self, description: &str) {
        for line in description.lines().map(str::trim_ascii_end) {
            // There can be white space right behind the `=`, which is no word.
            if let Some(value) = line.strip_prefix("c=") {
                let address = value.split_ascii_whitespace().nth(2);
                let address = address.and_then(|word| word.split('/').next());
                let address = address.and_then(|address| address.parse::<IpAddr>().ok());
                self.addresses.extend(address.map(|it| it.to_canonical()));
            } else if let Some(value) = line.strip_prefix("m=") {
                let numbers = value.split_ascii_whitespace().skip(3);
                let numbers = numbers.filter_map(|word| word.parse::<u8>().ok());
                self.numbers.extend(numbers);
            }
        }
    }
}

/// What a phone is to hear in place of the other one.
struct Playing {
    repeat: bool,
    /// It has begun, and the exchange was told.
    is_ready: bool,
}

/// Somebody leaves a message.
struct Taking {
    /// When the tone was over. Nothing before that belongs in the message.
    began: Option<Duration>,
}

/// What we know of a leg from outside.
struct Leg {
    is_emergency: bool,
    port: u16,
    opened: Duration,
    /// It has not failed. After that it has nothing but its port.
    lives: bool,
    peer: Peer,
    /// Every address that a line has named in a call for help, if we took it.
    places: BTreeSet<IpAddr>,
    /// Before that, a line hears no silence of ours.
    silent_until: Duration,
    joined: Option<LegId>,
    /// The last one that the phone has named for its sound.
    last_port: u16,
    sends: bool,
    hears: bool,
    playing: Option<Playing>,
    taking: Option<Taking>,
    /// It has heard something of our own since this was set back.
    has_heard: bool,
    /// As the exchange knows it.
    is_quiet: bool,
    /// When it was told that, and when a packet of this phone was heard, each time the last one.
    asked: Duration,
    sound: Duration,

    /// The newest round comes last. The one before it counts until the newest one is agreed, and
    /// again if that one fails. The third one only counts if one of those is taken back.
    rounds: Vec<Round>,
    /// The newest one if it is still open, and who offers in it.
    open: Option<(OfferId, Side)>,
    /// The numbers of the next rounds, ours and theirs.
    next: [u32; 2],
    /// The answer in the last round. It can come again.
    again: Option<(Verb, OfferId)>,
    /// The last round, if the phone has offered something in it that nobody can use.
    useless: Option<OfferId>,
    /// The last version of what we have said, and all of it.
    said: Option<(u32, String)>,

    speaker: Speaker,
    stream: Stream,
    /// How many packets of this phone were heard, and in which second.
    heard: (u64, usize),
}

impl Leg {
    /// A phone is where it has signed in from, or in a place on a local network that it has named
    /// in a round that can count.
    ///
    /// A line is where its list says. In a call for help it can also be where it has said, but not
    /// where phones are. It is still there after it has named a place that does not count.
    fn is_at(&self, address: IpAddr) -> bool {
        if self.peer.is_line() {
            let is_elsewhere = !is_local(address) && !is_nobody(address);
            let is_named = is_elsewhere && self.places.contains(&address);
            return self.peer.is_listed(address) || self.is_emergency && is_named;
        }
        let mut rounds = self.last_two().iter();
        let is_named = rounds.any(|round| round.addresses.contains(&address));
        address == self.peer.address() || is_local(address) && is_named
    }

    /// What goes to the phone goes there. A place that it has only named must have sent something.
    /// A line has to hear us at once.
    fn check_way(&self, came: &BTreeSet<(u16, IpAddr)>, to: SocketAddr) {
        let has_come = || came.contains(&(self.port, to.ip()));
        let is_proved = self.peer.is_line() || to.ip() == self.peer.address() || has_come();
        assert!(
            self.is_at(to.ip()) && is_proved,
            "this goes elsewhere: {to}"
        );
        assert_ne!(to.port(), 0, "this goes nowhere: {to}");
    }

    /// Those that can count.
    fn last_two(&self) -> &[Round] {
        &self.rounds[self.rounds.len().saturating_sub(2)..]
    }

    /// Whether this step can come now.
    fn fits(&self, verb: Verb, id: OfferId) -> bool {
        let newest = self.rounds.last().filter(|round| round.id == id);
        let offer_by = newest.map(|round| round.offer_by);
        let is_next = id.n >= self.next[usize::from(id.by == Side::Them)];
        let is_last_word = self.is_kept() && id.by == Side::Them;
        let can_begin = (self.open.is_none() || is_last_word) && is_next;
        match verb {
            Verb::MakeOffer => can_begin,
            Verb::TakeOffer => can_begin && id.by == Side::Them,
            Verb::MakeAnswer => offer_by == Some(Side::Them),
            Verb::TakeAnswer => offer_by == Some(Side::Us),
            Verb::Withdraw => true,
        }
    }

    /// In a call for help, what was agreed stays whatever is ordered.
    fn is_kept(&self) -> bool {
        self.is_emergency && self.lives && self.has_agreed()
    }

    /// A phone can take back an offer when our next round has begun, so it need not be the newest.
    fn end_round(&mut self, id: OfferId) {
        let mut newest_first = self.rounds.iter().rev();
        let Some(n @ 0..=1) = newest_first.position(|round| round.id == id) else {
            return;
        };
        let agreed = self.rounds.len() - usize::from(self.open.is_some());
        let is_open = n == 0 && self.open.is_some();
        if self.is_kept() && agreed == 1 && !is_open {
            return;
        }
        if n == 0 {
            (self.open, self.again) = (None, None);
        }
        self.rounds.remove(self.rounds.len() - 1 - n);
        // Nothing is left that a clip could be heard in, so it waits.
        if !self.has_agreed()
            && let Some(playing) = &mut self.playing
        {
            playing.is_ready = false;
        }
    }

    /// If somebody leaves one here, and the tone is over.
    fn message_began(&self) -> Option<Duration> {
        self.taking.as_ref()?.began
    }

    fn hears_a_clip(&self) -> bool {
        self.playing.as_ref().is_some_and(|it| it.is_ready)
    }

    /// Whether something of our own has to come for it if nothing else does.
    fn hears_silence(&self) -> bool {
        self.lives && self.hears && self.peer.is_line() && self.has_agreed()
    }

    /// Nobody talks to a line that hears it, and each packet is as long as the time to the next
    /// one.
    fn check_silence(&mut self, now: Duration, packet: &[u8]) {
        assert!(self.peer.is_line(), "nobody has asked for a clip");
        assert!(now >= self.silent_until, "it hears two at once");
        self.silent_until = self.silent_until.max(now.saturating_sub(CATCH_UP)) + SHORTEST;
        assert!(packet[12..].iter().all(|byte| SILENCE.contains(byte)));
    }

    /// Whether it can hear a packet with this header.
    fn check_hears(&self, packet: &[u8]) {
        let may_hear = self.hears || !self.has_agreed();
        assert!(self.lives && may_hear, "it does not hear");
        let mut rounds = self.last_two().iter();
        assert!(
            rounds.any(|round| round.numbers.contains(&(packet[1] & 0x7f))),
            "it cannot know what this is"
        );
    }

    /// Before that, sound goes by what the phone has offered, and nobody else knows of it yet.
    fn has_agreed(&self) -> bool {
        self.rounds.len() > usize::from(self.open.is_some())
    }

    /// Our offer or answer names the port that the leg has, and says when it is another one.
    fn check_description(&mut self, sdp: &Sdp) {
        let lines: Vec<&str> = sdp.as_str().split_terminator("\r\n").collect();
        assert!(lines.iter().all(|line| !line.contains(['\r', '\n'])));
        let streams = lines.iter().filter(|line| line.starts_with("m="));
        let ports = streams.filter_map(|line| line.split(' ').nth(1));
        let ports: Vec<&str> = ports.filter(|port| *port != "0").collect();
        assert_eq!(ports, [self.port.to_string()], "it has another port");
        let version: u32 = lines[1].split(' ').nth(2).unwrap().parse().unwrap();
        let new = (version, sdp.as_str().to_owned());
        if let Some(last) = &self.said {
            assert!(version > last.0 || new == *last, "it has the old version");
        }
        self.said = Some(new);
    }
}

struct World {
    sound: Sound,
    now: Duration,
    /// All that were opened and not closed yet.
    legs: BTreeMap<LegId, Leg>,
    ports: Vec<u16>,
    /// Those that nobody has, in the order in which they will be used.
    free: VecDeque<u16>,
    /// To which port something came from which address, since the port was opened.
    came: BTreeSet<(u16, IpAddr)>,
    /// How many legs beside the usual ones there have been.
    crowd: u64,
}

impl World {
    fn new(input: &mut Unstructured<'_>) -> Result<Self> {
        let is_large = input.int_in_range(0..=31u8)? == 31;
        let ports: Vec<u16> = match is_large {
            true => SOUND_PORTS.step_by(2).collect(),
            false => vec![10000, 10002, 10004, 10006],
        };
        let settings = Settings {
            office: ip(OFFICE),
            public: None,
            local: LOCAL.to_vec(),
            // Odd ones and those that come twice do not count.
            ports: ports
                .iter()
                .rev()
                .flat_map(|it| [*it, it + 1, *it])
                .collect(),
            app_port: APP_SOUND_PORT,
        };
        let random = Repeatable::new(input.arbitrary()?);
        let mut world = Self {
            sound: Sound::new(settings, Box::new(random)),
            now: Duration::from_secs(1),
            legs: BTreeMap::new(),
            free: ports.iter().copied().collect(),
            ports,
            came: BTreeSet::new(),
            crowd: 0,
        };
        world.sound.machine([ip(SECOND)]);
        world.call(A, *input.choose(&[B, E, F])?, input)?;
        Ok(world)
    }

    fn step(&mut self, input: &mut Unstructured<'_>) -> Result<()> {
        let leg = *input.choose(SOME)?;
        let other = *input.choose(SOME)?;
        match input.int_in_range(0..=31u8)? {
            0..=1 => self.wait(input)?,
            2 => self.check(input)?,
            3 => self.odd_order(leg, input)?,
            4 => self.crowd(input)?,
            5 => self.call(leg, other, input)?,
            6 => self.close(leg),
            7 => self.open(leg, *input.choose(PEERS)?),
            8..=9 => self.join(leg, other),
            10..=16 => self.round(leg, other, input)?,
            17..=18 => self.talk_for_long(leg, input)?,
            19..=20 => self.report(leg, input)?,
            21 => {
                let port = input.int_in_range(9_999..=10_009)?;
                let bytes = common::some_bytes(input, 60)?;
                self.receive(port, place(input)?, bytes);
            }
            22..=23 => self.play(leg, input)?,
            24 => self.take_message(leg),
            _ => self.talk(leg, input)?,
        }
        let next = self.sound.next_due();
        let lives = self.legs.values().any(|leg| leg.lives);
        assert_eq!(
            next.is_some(),
            lives,
            "each leg has a timer, and nobody else"
        );
        assert!(next.is_none_or(|next| next <= self.now + LONGEST_WAIT));
        Ok(())
    }

    fn act(&mut self, act: impl FnOnce(&mut Sound, Now, &mut Out)) -> Out {
        let now = Now {
            since_start: self.now,
            wall: Timestamp::UNIX_EPOCH,
        };
        let mut out = Out::default();
        act(&mut self.sound, now, &mut out);
        if *TRACE {
            let packets = out.packets.iter().map(|(port, to, _)| (port, to));
            let packets: Vec<_> = packets.collect();
            eprintln!("  gives {:?} {packets:?}", out.events);
        }
        out
    }

    // Time.

    fn wait(&mut self, input: &mut Unstructured<'_>) -> Result<()> {
        if input.int_in_range(0..=7u8)? == 7 {
            // So late that a timestamp can begin again.
            self.now += Duration::from_secs(600_000);
            self.due();
            return Ok(());
        }
        let mut millis = *input.choose(&[20, 1, 500, 1_000, 6_000, 60_000])?;
        if self.legs.values().any(Leg::hears_a_clip) {
            // It has up to a hundred packets in a second, and one is like the other.
            millis = millis.min(1_000);
        } else if self.legs.values().any(Leg::hears_silence) {
            // The same, but this one can take a second until it begins.
            millis = millis.min(2_000);
        }
        for leg in self.legs.values_mut() {
            leg.has_heard = false;
        }
        let end = self.now + Duration::from_millis(millis);
        while let Some(next) = self.sound.next_due().filter(|next| *next <= end) {
            self.now = self.now.max(next);
            self.due();
        }
        self.now = self.now.max(end);
        // No packet is as long as that.
        let mut legs = self.legs.values().filter(|leg| leg.lives && leg.hears);
        let is_silent = |leg: &Leg| leg.hears_a_clip() && !leg.has_heard;
        assert!(millis < 1_000 || !legs.any(is_silent), "no clip comes");
        let mut lines = self.legs.values().filter(|leg| leg.hears_silence());
        let is_forgotten = lines.any(|leg| !leg.has_heard);
        assert!(millis <= 1_000 || !is_forgotten, "a line hears nothing");
        Ok(())
    }

    fn due(&mut self) {
        let out = self.act(|sound, now, out| sound.due(now, out));
        self.check_our_own(&out);
        for event in &out.events {
            match event {
                SoundEvent::Played { leg } => {
                    let now = self.now;
                    let leg = self.living(*leg);
                    let played = leg.playing.take();
                    assert!(played.is_some_and(|it| it.is_ready && !it.repeat));
                    if let Some(taking) = &mut leg.taking {
                        taking.began.get_or_insert(now);
                    }
                }
                SoundEvent::Quiet { leg, since } => self.hears_nothing(*leg, *since),
                other => panic!("nobody has asked for {other:?}"),
            }
        }
        let next = self.sound.next_due();
        assert!(next.is_none_or(|next| next > self.now), "it would spin");
    }

    /// Each time it is as long as this kind of call can wait.
    fn hears_nothing(&mut self, leg: LegId, since: Duration) {
        let long = match leg.lane {
            Lane::Emergency => EMERGENCY_QUIET_BEFORE_ASKING,
            Lane::Ordinary => QUIET_BEFORE_ASKING,
        };
        let now = self.now;
        let leg = self.living(leg);
        assert!(since >= leg.sound, "it has sent something");
        assert!(now - since.max(leg.asked) >= long, "this is too soon");
        (leg.is_quiet, leg.asked) = (true, now);
    }

    // Orders.

    /// Gives one, and learns from what comes back.
    fn order(&mut self, order: SoundOrder) -> Vec<SoundEvent> {
        if *TRACE {
            eprintln!("{:?} {order:?}", self.now);
        }
        let out = self.act(|sound, now, out| sound.order(now, order, out));
        self.check_our_own(&out);
        for event in &out.events {
            match event {
                SoundEvent::Failed { leg } => self.fail(*leg),
                SoundEvent::Ours { leg, sdp, .. } => self.living(*leg).check_description(sdp),
                SoundEvent::NoNews { leg, .. } | SoundEvent::Unusable { leg, .. } => {
                    assert!(self.living(*leg).lives);
                }
                SoundEvent::Direction { leg, sends, hears } => {
                    let leg = self.living(*leg);
                    (leg.sends, leg.hears) = (*sends, *hears);
                }
                SoundEvent::Ready { leg } => {
                    let playing = self.living(*leg).playing.as_mut();
                    let playing = playing.expect("nobody has asked for a clip");
                    assert!(!playing.is_ready, "it was told already");
                    playing.is_ready = true;
                }
                SoundEvent::Agreed { leg, .. } => assert!(self.living(*leg).peer.is_line()),
                SoundEvent::Unlisted { leg, address } => {
                    let leg = self.living(*leg);
                    assert!(leg.is_emergency && leg.peer.is_line());
                    assert!(!leg.peer.is_listed(*address), "it is in the list");
                    assert!(!is_local(*address) && !is_nobody(*address));
                }
                other => panic!("nobody has asked for {other:?}"),
            }
        }
        out.events
    }

    fn open(&mut self, id: LegId, peer: Peer) {
        let most = match id.lane {
            Lane::Emergency => EMERGENCY_LEGS,
            Lane::Ordinary => LEGS,
        };
        let is_new = !self.legs.contains_key(&id);
        let count = |lane| self.legs.keys().filter(|leg| leg.lane == lane).count();
        // With as few ports as most inputs have, none are kept.
        let kept = match self.ports.len() > EMERGENCY_LEGS && id.lane == Lane::Ordinary {
            true => EMERGENCY_LEGS - count(Lane::Emergency),
            false => 0,
        };
        let has_room = count(id.lane) < most && self.free.len() > kept;
        let port = match is_new && has_room {
            true => self.free.pop_front(),
            false => None,
        };
        let is_emergency = id.lane == Lane::Emergency;
        let kind = match peer {
            Peer::Desk(address) => SoundKind::Desk {
                signed_in_from: ip(address),
            },
            Peer::Line(network) => SoundKind::Trunk {
                networks: vec![network.parse().unwrap()],
                emergency: is_emergency,
                inside: false,
            },
        };
        let order = SoundOrder::Open {
            leg: id,
            kind,
            wait: false,
        };
        let is_kept = self.is_kept(id);
        let events = self.order(order);
        let Some(port) = port else {
            let failed = (!is_kept).then_some(SoundEvent::Failed { leg: id });
            assert_eq!(events, Vec::from_iter(failed));
            return;
        };
        assert_eq!(events, [], "there is a port for {id:?}");
        let new = Leg {
            is_emergency,
            port,
            opened: self.now,
            lives: true,
            peer,
            places: BTreeSet::new(),
            silent_until: Duration::ZERO,
            joined: None,
            last_port: 5004,
            sends: true,
            hears: true,
            playing: None,
            taking: None,
            has_heard: false,
            is_quiet: true,
            asked: self.now,
            sound: self.now,
            rounds: Vec::new(),
            open: None,
            next: [0, 0],
            again: None,
            useless: None,
            said: None,
            speaker: Speaker::new(port.into()),
            stream: Stream::default(),
            heard: (0, 0),
        };
        self.legs.insert(id, new);
    }

    fn close(&mut self, leg: LegId) {
        assert_eq!(self.order(SoundOrder::Close { leg }), []);
        self.forget(leg);
    }

    /// It is closed, so its port is free again.
    fn forget(&mut self, id: LegId) {
        self.fail(id);
        if let Some(leg) = self.legs.remove(&id) {
            self.free.push_back(leg.port);
            self.came.retain(|(port, _)| *port != leg.port);
        }
    }

    fn fail(&mut self, id: LegId) {
        if let Some(leg) = self.legs.get_mut(&id) {
            leg.lives = false;
            self.part(id);
        }
    }

    fn part(&mut self, id: LegId) {
        let other = self.legs.get_mut(&id).and_then(|leg| leg.joined.take());
        if let Some(other) = other.and_then(|other| self.legs.get_mut(&other)) {
            other.joined = None;
        }
    }

    fn living(&mut self, id: LegId) -> &mut Leg {
        let leg = self.legs.get_mut(&id).filter(|leg| leg.lives);
        leg.unwrap_or_else(|| panic!("{id:?} is gone"))
    }

    fn is_kept(&self, id: LegId) -> bool {
        self.legs.get(&id).is_some_and(Leg::is_kept)
    }

    fn lives(&self, id: LegId) -> bool {
        self.legs.get(&id).is_some_and(|leg| leg.lives)
    }

    fn join(&mut self, a: LegId, b: LegId) {
        assert_eq!(self.order(SoundOrder::Join { a, b }), []);
        let is_new = self.legs.get(&a).is_some_and(|leg| leg.joined != Some(b));
        if a == b || !self.lives(a) || !self.lives(b) {
            return;
        }
        for leg in [a, b] {
            self.living(leg).playing = None;
        }
        if !is_new {
            return;
        }
        for (one, other) in [(a, b), (b, a)] {
            self.part(one);
            let leg = self.living(one);
            leg.stream.another_speaker();
            (leg.joined, leg.taking) = (Some(other), None);
        }
    }

    /// Names all legs of one lane but one. If it left out more, nobody could know in which order
    /// their ports come back.
    fn check(&mut self, input: &mut Unstructured<'_>) -> Result<()> {
        let lane = *input.choose(&[Lane::Ordinary, Lane::Emergency])?;
        let mut legs: Vec<LegId> = self.legs.keys().copied().collect();
        legs.retain(|leg| leg.lane == lane);
        let mut left_out = None;
        if !legs.is_empty() && input.arbitrary()? {
            left_out = Some(legs.remove(input.choose_index(legs.len())?));
        }
        if input.arbitrary()? {
            legs.push(leg(lane, 4));
        }
        self.check_with(lane, legs);
        if let Some(id) = left_out
            && self.now - self.legs[&id].opened > NEW
        {
            self.forget(id);
        }
        Ok(())
    }

    fn check_with(&mut self, lane: Lane, legs: Vec<LegId>) {
        let gone = legs.iter().copied().filter(|leg| !self.lives(*leg));
        let gone: Vec<SoundEvent> = gone.map(|leg| SoundEvent::Failed { leg }).collect();
        assert_eq!(self.order(SoundOrder::Check { lane, legs }), gone);
    }

    /// Many legs that nobody needs. They must not take the room of emergency calls. The next time
    /// all of them go.
    fn crowd(&mut self, input: &mut Unstructured<'_>) -> Result<()> {
        let mut old: Vec<LegId> = self.legs.keys().copied().collect();
        old.retain(|leg| leg.n > 1_000);
        if !old.is_empty() {
            for leg in old {
                self.close(leg);
            }
            return Ok(());
        }
        for _ in 0..(*input.choose(&[3, 200])?).min(self.ports.len()) {
            self.crowd += 1;
            self.open(leg(Lane::Ordinary, 1_000 + self.crowd), PHONES[0]);
        }
        Ok(())
    }

    /// Ends the leg, because all of this comes later. A call for help goes on.
    fn odd_order(&mut self, leg: LegId, input: &mut Unstructured<'_>) -> Result<()> {
        let play = SoundOrder::Play {
            leg,
            // The second one does not exist yet.
            clips: vec![Clip::Ringing, Clip::Closed],
            repeat: input.arbitrary()?,
        };
        let open = SoundOrder::Open {
            leg,
            kind: SoundKind::App { browser_at: None },
            wait: true,
        };
        let orders = [play, SoundOrder::Apart { leg }, open];
        let is_kept = self.is_kept(leg);
        // Nobody waits for this one, so it changes nothing.
        assert_eq!(self.order(SoundOrder::Start { leg }), []);
        self.order(input.choose(&orders)?.clone());
        assert_eq!(self.lives(leg), is_kept);
        Ok(())
    }

    /// A clip in place of the other phone, or the other phone again.
    fn play(&mut self, leg: LegId, input: &mut Unstructured<'_>) -> Result<()> {
        let clips = *input.choose(CLIPS)?;
        let repeat = input.arbitrary()?;
        let is_silence = clips.is_empty();
        let mut can_begin = false;
        if let Some(leg) = self.legs.get_mut(&leg).filter(|leg| leg.lives) {
            let is_ready = false;
            leg.playing = (!is_silence).then_some(Playing { repeat, is_ready });
            can_begin = !is_silence && leg.has_agreed();
        }
        let clips = clips.to_vec();
        let events = self.order(match is_silence {
            true => SoundOrder::Silence { leg },
            false => SoundOrder::Play { leg, clips, repeat },
        });
        let ready = can_begin.then_some(SoundEvent::Ready { leg });
        assert_eq!(events, Vec::from_iter(ready));
        Ok(())
    }

    /// Nobody leaves a message while they talk to somebody, or in a call for help.
    fn take_message(&mut self, leg: LegId) {
        let known = self.legs.get(&leg).filter(|leg| leg.lives);
        let is_alone = known.is_none_or(|leg| leg.joined.is_none());
        let can_begin = known.is_some_and(Leg::has_agreed);
        let is_right = is_alone && leg.lane == Lane::Ordinary;
        let is_kept = self.is_kept(leg);
        if let Some(leg) = self.legs.get_mut(&leg).filter(|leg| leg.lives && is_right) {
            leg.playing = Some(Playing {
                repeat: false,
                is_ready: false,
            });
            leg.taking = Some(Taking { began: None });
        }
        let events = self.order(SoundOrder::TakeMessage { leg });
        let expected = match is_right {
            true => can_begin.then_some(SoundEvent::Ready { leg }),
            false => (!is_kept).then_some(SoundEvent::Failed { leg }),
        };
        assert_eq!(events, Vec::from_iter(expected));
    }

    /// Two of them agree, if they say the right things.
    fn call(&mut self, a: LegId, b: LegId, input: &mut Unstructured<'_>) -> Result<()> {
        for leg in [a, b] {
            self.close(leg);
            self.open(leg, *input.choose(PEERS)?);
        }
        let [ours, theirs] = [Side::Us, Side::Them].map(|by| OfferId { by, n: 0 });
        self.negotiate(a, Verb::TakeOffer, theirs, None, input)?;
        self.negotiate(b, Verb::MakeOffer, ours, Some(a), input)?;
        self.negotiate(b, Verb::TakeAnswer, ours, None, input)?;
        self.negotiate(a, Verb::MakeAnswer, theirs, Some(b), input)?;
        self.join(a, b);
        Ok(())
    }

    /// The next step in the rounds of a leg. Most of the time it is one that fits.
    fn round(&mut self, id: LegId, other: LegId, input: &mut Unstructured<'_>) -> Result<()> {
        let Some(leg) = self.legs.get(&id) else {
            return Ok(());
        };
        let [ours, theirs] = [(Side::Us, leg.next[0]), (Side::Them, leg.next[1])];
        let [ours, theirs] = [ours, theirs].map(|(by, n)| OfferId { by, n });
        let (mut verb, mut round) = match leg.open {
            None => {
                let offer = (Verb::TakeOffer, theirs);
                // In the last one, the phone wants to hear our offer first.
                let offers = [offer, (Verb::MakeOffer, ours), (Verb::MakeOffer, theirs)];
                let late = leg.useless.map(|round| (Verb::MakeAnswer, round));
                let again = leg.again.or(late).unwrap_or(offer);
                *input.choose(&[offers[0], offers[1], offers[2], again])?
            }
            Some((round, by)) => {
                let answer = match by {
                    Side::Us => Verb::TakeAnswer,
                    Side::Them => Verb::MakeAnswer,
                };
                let before = leg.rounds.iter().rev().nth(1);
                let before = before.map_or(round, |before| before.id);
                let (withdraw, answer) = (Verb::Withdraw, (answer, round));
                *input.choose(&[
                    answer,
                    answer,
                    answer,
                    (withdraw, round),
                    (withdraw, before),
                ])?
            }
        };
        if input.int_in_range(0..=15u8)? == 15 {
            verb = *input.choose(&[
                Verb::MakeOffer,
                Verb::TakeOffer,
                Verb::MakeAnswer,
                Verb::TakeAnswer,
                Verb::Withdraw,
            ])?;
            round = OfferId {
                by: *input.choose(&[Side::Us, Side::Them])?,
                n: *input.choose(&[0, 1, 2, 1_000])?,
            };
        }
        let like = *input.choose(&[leg.joined, leg.joined, Some(other), None])?;
        self.negotiate(id, verb, round, like, input)
    }

    fn negotiate(
        &mut self,
        leg: LegId,
        verb: Verb,
        id: OfferId,
        like: Option<LegId>,
        input: &mut Unstructured<'_>,
    ) -> Result<()> {
        let offer_by = match verb {
            Verb::MakeOffer | Verb::TakeAnswer => Side::Us,
            _ => Side::Them,
        };
        let mut round = Round::new(id, offer_by);
        let order = match verb {
            Verb::MakeOffer => SoundOrder::MakeOffer { leg, id, like },
            Verb::MakeAnswer => SoundOrder::MakeAnswer { leg, id, like },
            Verb::Withdraw => SoundOrder::Withdraw { leg, id },
            Verb::TakeOffer => {
                let sdp = self.description(leg, &mut round, input)?;
                SoundOrder::TakeOffer { leg, id, sdp }
            }
            Verb::TakeAnswer => {
                let sdp = self.description(leg, &mut round, input)?;
                SoundOrder::TakeAnswer { leg, id, sdp }
            }
        };
        let is_question = matches!(verb, Verb::MakeOffer | Verb::MakeAnswer) && self.lives(leg);
        let (is_kept, lives) = (self.is_kept(leg), self.lives(leg));
        let known = self.legs.get(&leg);
        let fits = known.is_none_or(|leg| leg.fits(verb, id));
        let is_late = known.is_some_and(|leg| leg.useless == Some(id));
        let is_line = known.is_some_and(|leg| leg.peer.is_line());
        // The exchange has to hear whether it can use this.
        let needs_word = is_line && lives && matches!(verb, Verb::TakeAnswer);
        let mut events = self.order(order);
        if is_late && matches!(verb, Verb::MakeAnswer) {
            assert_eq!(events, [], "nobody needs an answer in {id:?}");
            return Ok(());
        }
        if lives && !fits {
            let why = Unusable::Malformed;
            let told = match is_kept {
                true => SoundEvent::Unusable { leg, id, why },
                false => SoundEvent::Failed { leg },
            };
            assert_eq!(events, [told], "{verb:?} {id:?} does not fit");
            return Ok(());
        }
        // These can come as well, and are looked at in `order`.
        events.retain(|event| match event {
            SoundEvent::Direction { leg: l, .. }
            | SoundEvent::Ready { leg: l }
            | SoundEvent::Unlisted { leg: l, .. } => *l != leg,
            _ => true,
        });
        let is_good = match events.as_slice() {
            [] => !is_question && !needs_word,
            [SoundEvent::Agreed { leg: l, id: i }] => needs_word && (*l, *i) == (leg, id),
            [SoundEvent::Ours { leg: l, id: i, .. }] => is_question && (*l, *i) == (leg, id),
            [SoundEvent::NoNews { leg: l, id: i }] => {
                let can_be = matches!(verb, Verb::MakeOffer) && id.by == Side::Us;
                can_be && like.is_some() && (*l, *i) == (leg, id)
            }
            [SoundEvent::Unusable { leg: l, id: i, .. }] => (*l, *i) == (leg, id),
            _ => false,
        };
        assert!(is_good, "{verb:?} {id:?} of {leg:?} gives {events:?}");
        let has_failed = matches!(
            events.as_slice(),
            [SoundEvent::NoNews { .. } | SoundEvent::Unusable { .. }]
        );
        let Some(leg) = self.legs.get_mut(&leg) else {
            return Ok(());
        };
        if !has_failed {
            leg.places.extend(&round.addresses);
        }
        match verb {
            Verb::MakeOffer | Verb::TakeOffer => {
                if let Some((open, _)) = leg.open {
                    leg.end_round(open);
                }
                leg.rounds.push(round);
                let old = leg.rounds.len().saturating_sub(3);
                leg.rounds.drain(..old);
                (leg.open, leg.again) = (Some((id, offer_by)), None);
                leg.useless = None;
                leg.next[usize::from(id.by == Side::Them)] = id.n.saturating_add(1);
            }
            // If it is open, the round ends below. What was agreed in it before stays.
            Verb::MakeAnswer | Verb::TakeAnswer if has_failed => {}
            Verb::MakeAnswer | Verb::TakeAnswer => {
                (leg.open, leg.again) = (None, Some((verb, id)));
                if let Some(last) = leg.rounds.last_mut()
                    && matches!(verb, Verb::TakeAnswer)
                {
                    *last = round;
                }
            }
            Verb::Withdraw => leg.end_round(id),
        }
        // Before anybody is there, a line can say what is of no use, and a good answer after that.
        let can_come_again = needs_word && id.by == Side::Us && !leg.has_agreed();
        if has_failed && leg.open.is_some() && !can_come_again {
            leg.end_round(id);
            leg.useless = matches!(verb, Verb::TakeOffer | Verb::MakeAnswer).then_some(id);
        }
        Ok(())
    }

    fn description(
        &mut self,
        id: LegId,
        round: &mut Round,
        input: &mut Unstructured<'_>,
    ) -> Result<Sdp> {
        // Only a few places are good for a line, and chance alone would find them too rarely.
        let is_line = self.legs.get(&id).is_some_and(|leg| leg.peer.is_line());
        let address = match is_line && input.arbitrary()? {
            true => PROVIDER,
            false => *input.choose(PLACES)?,
        };
        let port = *input.choose(PORTS)?;
        let text = common::description(input, address, port)?;
        if *TRACE {
            eprintln!("{text}");
        }
        round.learn(&text);
        if let Some(leg) = self.legs.get_mut(&id) {
            leg.last_port = port;
        }
        Ok(Sdp::new(text).expect("it is not that long"))
    }

    // Packets.

    fn talk(&mut self, id: LegId, input: &mut Unstructured<'_>) -> Result<()> {
        let Some(leg) = self.legs.get_mut(&id) else {
            return Ok(());
        };
        let packet = leg.speaker.any_packet(input)?;
        let (port, from) = (leg.port, near(leg, 0, input)?);
        self.now += Duration::from_millis(*input.choose(&[20, 0, 1])?);
        self.receive(port, from, &packet);
        Ok(())
    }

    fn talk_for_long(&mut self, id: LegId, input: &mut Unstructured<'_>) -> Result<()> {
        let Some(leg) = self.legs.get(&id) else {
            return Ok(());
        };
        let (port, from) = (leg.port, near(leg, 0, input)?);
        let pause = Duration::from_millis(*input.choose(&[20, 0])?);
        for _ in 0..*input.choose(&[10, 10, 60, 160])? {
            self.now += pause;
            let leg = self.legs.get_mut(&id).unwrap();
            let packet = leg.speaker.next_packet();
            self.receive(port, from, &packet);
        }
        Ok(())
    }

    fn report(&mut self, id: LegId, input: &mut Unstructured<'_>) -> Result<()> {
        let Some(leg) = self.legs.get(&id) else {
            return Ok(());
        };
        let (port, from) = (leg.port + 1, near(leg, 1, input)?);
        let report = common::report(input, leg.port.into())?;
        self.receive(port, from, &report);
        Ok(())
    }

    /// If somebody hears it, it was a phone that may speak, and it is heard by whom it talks to.
    fn receive(&mut self, port: u16, from: SocketAddr, said: &[u8]) {
        if *TRACE {
            eprintln!("{:?} {from} to {port}: {} bytes", self.now, said.len());
        }
        let mut packet = said.to_vec();
        let out = self.act(|sound, now, out| sound.received(now, port, from, &mut packet, out));
        let address = from.ip().to_canonical();
        self.came.insert((port & !1, address));
        for event in &out.events {
            let (SoundEvent::FirstSound { leg } | SoundEvent::Digit { leg, .. }) = event else {
                panic!("nobody has asked for {event:?}");
            };
            let leg = self.living(*leg);
            assert!(leg.port == port && leg.is_at(address), "it was another");
            if let SoundEvent::Digit { digit, .. } = event {
                assert!(b"0123456789*#ABCD".contains(digit), "there is no such key");
                assert!(leg.message_began().is_some(), "nobody waits for keys");
                assert!(!leg.is_quiet, "nobody was told that it talks");
            } else {
                assert!(leg.is_quiet, "it was told already");
                leg.is_quiet = false;
            }
        }
        for recorded in &out.recorded {
            let now = self.now;
            let leg = self.living(recorded.leg);
            assert!(leg.port == port && leg.is_at(address), "it was another");
            assert!(leg.sends || !leg.has_agreed(), "it says that it does not");
            assert!(recorded.sound.len() < said.len(), "nobody has said this");
            let began = leg.message_began().expect("nobody leaves a message");
            let passed = now - began;
            let away = u64::from(recorded.at).abs_diff(passed.as_millis() as u64 * 8);
            let is_near = away <= AWAY || passed > NO_MESSAGE;
            assert!(is_near, "this is {away} from where it belongs");
        }
        let count = out.recorded.len() + out.packets.len();
        assert!(count <= 1, "it goes to two places");
        let Some((our_port, to, heard)) = out.packets.first() else {
            return;
        };
        assert_eq!(out.packets.len(), 1, "one packet became several");
        assert!(said.len() <= SOUND_PACKET_BYTES, "this was too long");

        let mut legs = self.legs.values_mut();
        let speaker = legs.find(|leg| leg.lives && leg.port == port);
        let speaker = speaker.expect("nobody has this port");
        assert!(speaker.is_at(address), "a stranger talks: {from}");
        let may_talk = speaker.sends || !speaker.has_agreed();
        assert!(may_talk, "it says that it does not talk");
        assert!(!speaker.is_quiet, "nobody was told that it talks");
        speaker.sound = self.now;
        let second = self.now.as_secs();
        let before = if speaker.heard.0 == second {
            speaker.heard.1
        } else {
            0
        };
        speaker.heard = (second, before + 1);
        assert!(before < SOUND_PACKETS_PER_SECOND, "these are too many");

        let listener = speaker.joined.expect("it talks to nobody");
        let listener = self.legs.get_mut(&listener).expect("the other one is gone");
        listener.check_hears(heard);
        assert!(!listener.hears_a_clip(), "it hears two at once");
        assert_eq!(*our_port, listener.port, "it knows us by another port");
        listener.check_way(&self.came, *to);
        listener.stream.check(said, heard);
        listener.silent_until = self.now + GAP;
    }

    /// What nobody has said: reports, and clips and silence from the port before them.
    fn check_our_own(&mut self, out: &Out) {
        for (port, to, packet) in &out.packets {
            let mut legs = self.legs.values_mut();
            let leg = legs.find(|leg| leg.lives && leg.port == port & !1);
            let leg = leg.expect("nobody has this port");
            leg.check_way(&self.came, *to);
            if port % 2 == 1 {
                leg.stream.check_report(packet);
            } else {
                if !leg.hears_a_clip() {
                    leg.check_silence(self.now, packet);
                }
                assert!(leg.has_agreed(), "it cannot know what this is");
                leg.check_hears(packet);
                leg.stream.check_clip(packet);
                leg.has_heard = true;
            }
        }
    }

    /// When all legs are closed, nothing is left of them.
    fn finish(&mut self) {
        let ids: Vec<LegId> = self.legs.keys().copied().collect();
        if self.now.subsec_millis().is_multiple_of(2) {
            for id in &ids {
                self.close(*id);
            }
        } else {
            // The exchange has forgotten all of them.
            self.now += NEW + Duration::from_millis(1);
            for lane in [Lane::Ordinary, Lane::Emergency] {
                self.check_with(lane, Vec::new());
            }
            for id in &ids {
                self.forget(*id);
            }
        }
        assert_eq!(self.sound.next_due(), None, "a timer is left");
        self.check_with(Lane::Ordinary, ids);
        let packet = Speaker::new(1).next_packet();
        for port in self.ports.clone() {
            for port in [port, port + 1] {
                self.receive(port, SocketAddr::new(PHONES[0].address(), 5004), &packet);
            }
        }
        // Each port can be used again, and there is none beside them.
        for n in 0..=self.ports.len() {
            let lane = if n < LEGS {
                Lane::Ordinary
            } else {
                Lane::Emergency
            };
            self.open(leg(lane, 1_000_000 + n as u64), PHONES[0]);
        }
        assert!(self.free.is_empty());
    }
}

/// Where its packets should come from, or now and then another place.
fn near(leg: &Leg, further: u16, input: &mut Unstructured<'_>) -> Result<SocketAddr> {
    if input.int_in_range(0..=7u8)? >= 6 {
        return place(input);
    }
    let port = leg.last_port.saturating_add(further);
    Ok(SocketAddr::new(leg.peer.address(), port))
}

/// Anywhere at all.
fn place(input: &mut Unstructured<'_>) -> Result<SocketAddr> {
    let port = match input.int_in_range(0..=7u8)? {
        7 => 0,
        _ => *input.choose(PORTS)?,
    };
    let address = match (ip(input.choose(PLACES)?), input.arbitrary()?) {
        // As a socket for both kinds of addresses gives it.
        (IpAddr::V4(address), true) => address.to_ipv6_mapped().into(),
        (address, _) => address,
    };
    Ok(SocketAddr::new(address, port))
}
