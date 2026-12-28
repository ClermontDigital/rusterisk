use std::net::{IpAddr, SocketAddr};

use proptest::prelude::*;
use types::{Clip, Lane, Maker, OfferId, Repeatable, Side, Timestamp, Unusable, limits::SDP_BYTES};

use super::*;
use crate::{g711::Converter, sdp::Codec};

mod apps;
mod clips;
mod emergency;
mod faults;
mod kinds;
mod lines;
mod log;
mod messages;
mod quiet;
mod rounds;
mod ways;

const OFFICE: &str = "192.168.1.10";
const THEIRS: OfferId = their(0);
const OURS: OfferId = our(0);

const A_IP: &str = "192.168.1.20";
const B_IP: &str = "192.168.1.30";
const C_IP: &str = "192.168.1.40";
/// How much sound is in a packet.
const PACKET: Duration = Duration::from_millis(20);

/// Where their sound comes from.
const A_AT: &str = "192.168.1.20:5004";
const B_AT: &str = "192.168.1.30:6000";
const C_AT: &str = "192.168.1.40:6000";

const A: LegId = leg(Maker::Signalling, 1);
const B: LegId = leg(Maker::Exchange, 1);
const C: LegId = leg(Maker::Exchange, 2);

/// A round that the phone began.
const fn their(n: u32) -> OfferId {
    let by = Side::Them;
    OfferId { by, n }
}

/// A round that we began.
const fn our(n: u32) -> OfferId {
    let by = Side::Us;
    OfferId { by, n }
}

const fn leg(maker: Maker, n: u64) -> LegId {
    let lane = Lane::Ordinary;
    LegId { maker, lane, n }
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

/// `Sound` with a clock and what came out of it.
struct Bench {
    sound: Sound,
    now: Duration,
    out: Out,
    /// The last number that `hear_each_other` used.
    spoken: u16,
}

impl Bench {
    fn new(ports: impl IntoIterator<Item = u16>) -> Self {
        Self::with_chance(ports, 1)
    }

    /// With other random numbers for each `chance`.
    fn with_chance(ports: impl IntoIterator<Item = u16>, chance: u64) -> Self {
        Self::with_random(ports, Box::new(Repeatable::new(chance)))
    }

    fn with_random(ports: impl IntoIterator<Item = u16>, random: Box<dyn Random>) -> Self {
        let settings = Settings {
            office: ip(OFFICE),
            public: None,
            local: vec!["192.168.0.0/16".parse().unwrap()],
            ports: ports.into_iter().collect(),
            app_port: APP_SOUND_PORT,
        };
        Self {
            sound: Sound::new(settings, random),
            now: Duration::from_secs(1),
            out: Out::default(),
            spoken: 1000,
        }
    }

    fn now(&self) -> Now {
        Now {
            since_start: self.now,
            wall: Timestamp::UNIX_EPOCH,
        }
    }

    fn order(&mut self, order: SoundOrder) -> Vec<SoundEvent> {
        let now = self.now();
        self.sound.order(now, order, &mut self.out);
        std::mem::take(&mut self.out.events)
    }

    fn open(&mut self, leg: LegId, address: &str) {
        assert_eq!(self.order(open(leg, address)), []);
    }

    // What belongs to the first round of a leg.

    fn take_offer(&mut self, leg: LegId, sdp: &str) {
        assert_eq!(self.order(take_offer(leg, THEIRS, sdp)), []);
    }

    fn take_answer(&mut self, leg: LegId, sdp: &str) {
        assert_eq!(self.order(take_answer(leg, OURS, sdp)), []);
    }

    fn make_offer(&mut self, leg: LegId, like: LegId) -> String {
        self.ours(leg, OURS, Some(like))
    }

    fn make_answer(&mut self, leg: LegId, like: LegId) -> String {
        self.ours(leg, THEIRS, Some(like))
    }

    /// Our offer or our answer, whichever this round needs.
    fn ours(&mut self, leg: LegId, id: OfferId, like: Option<LegId>) -> String {
        self.said(leg, id, make(leg, id, like))
    }

    /// Our offer in a round that the phone has begun without one.
    fn late_offer(&mut self, leg: LegId, id: OfferId, like: LegId) -> String {
        let like = Some(like);
        self.said(leg, id, SoundOrder::MakeOffer { leg, id, like })
    }

    fn said(&mut self, leg: LegId, id: OfferId, order: SoundOrder) -> String {
        let mut events = self.order(order);
        // Tests about what the phone does look at that themselves.
        events.retain(|event| !matches!(event, SoundEvent::Direction { .. }));
        match events.as_slice() {
            [SoundEvent::Ours { leg: l, id: i, sdp }] if (*l, *i) == (leg, id) => {
                sdp.as_str().to_owned()
            }
            other => panic!("{other:?}"),
        }
    }

    /// Whether A and B hear each other, and at which ports.
    fn hear_each_other(&mut self, a: u16, b: u16) {
        self.now += PACKET;
        let (a, b) = (format!("{A_IP}:{a}"), format!("{B_IP}:{b}"));
        self.spoken += 1;
        let packet = rtp(8, self.spoken, 0, 1, b"1");
        assert_eq!(self.heard(10000, &a, &packet).to, b);
        assert_eq!(self.heard(10002, &b, &packet).to, a);
    }

    fn join(&mut self, a: LegId, b: LegId) {
        assert_eq!(self.order(SoundOrder::Join { a, b }), []);
    }

    fn close(&mut self, leg: LegId) -> Vec<Packet> {
        assert_eq!(self.order(SoundOrder::Close { leg }), []);
        std::mem::take(&mut self.out.packets)
    }

    /// Hands over a packet and gives what comes out.
    fn packet(&mut self, port: u16, from: &str, packet: &[u8]) -> Vec<Packet> {
        let (now, from) = (self.now(), from.parse().unwrap());
        let mut packet = packet.to_vec();
        self.sound
            .received(now, port, from, &mut packet, &mut self.out);
        // Tests about the first one look at that themselves.
        let events = &mut self.out.events;
        events.retain(|event| !matches!(event, SoundEvent::FirstSound { .. }));
        assert_eq!(*events, []);
        std::mem::take(&mut self.out.packets)
    }

    /// The same for one that somebody hears.
    fn heard(&mut self, port: u16, from: &str, packet: &[u8]) -> Heard {
        match self.packet(port, from, packet).as_slice() {
            [packet] => Heard::read(packet),
            other => panic!("{other:?}"),
        }
    }

    /// Lets time pass, and gives what we have sent of our own, without reports.
    fn listen(&mut self, time: Duration) -> Vec<Heard> {
        let end = self.now + time;
        let mut heard = Vec::new();
        while let Some(due) = self.sound.next_due().filter(|due| *due < end) {
            self.now = self.now.max(due);
            let now = self.now();
            self.sound.due(now, &mut self.out);
            let packets = std::mem::take(&mut self.out.packets);
            let sound = packets.iter().filter(|(port, ..)| port % 2 == 0);
            heard.extend(sound.map(Heard::read));
        }
        self.now = end;
        heard
    }

    /// Waits for the next report and gives it.
    fn report(&mut self) -> Vec<Packet> {
        self.now = self.sound.next_due().unwrap();
        let now = self.now();
        self.sound.due(now, &mut self.out);
        assert!(self.sound.next_due().unwrap() > self.now);
        std::mem::take(&mut self.out.packets)
    }

    /// A calls B, and both talk. Gives the offer to B and the answer to A.
    fn call(&mut self, offer: &str, answer: &str) -> (String, String) {
        self.call_between([A, B], offer, answer)
    }

    /// The same with legs of other names.
    fn call_between(&mut self, [a, b]: [LegId; 2], offer: &str, answer: &str) -> (String, String) {
        self.open(a, A_IP);
        self.take_offer(a, &sdp(A_IP, 5004, offer));
        self.open(b, B_IP);
        let offer = self.make_offer(b, a);
        self.take_answer(b, &sdp(B_IP, 6000, answer));
        let answer = self.make_answer(a, b);
        self.join(a, b);
        (offer, answer)
    }

    fn is_empty(&self) -> bool {
        let sound = &self.sound;
        sound.legs.is_empty() && sound.timers.is_empty() && sound.ports.used.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Heard {
    port: u16,
    to: String,
    marker: bool,
    number: u8,
    sequence: u16,
    timestamp: u32,
    source: Vec<u8>,
    sound: Vec<u8>,
}

impl Heard {
    fn read((port, to, packet): &Packet) -> Self {
        Self {
            port: *port,
            to: to.to_string(),
            marker: packet[1] & 0x80 != 0,
            number: packet[1] & 0x7f,
            sequence: u16::from_be_bytes([packet[2], packet[3]]),
            timestamp: u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]),
            source: packet[8..12].to_vec(),
            sound: packet[12..].to_vec(),
        }
    }
}

fn open(leg: LegId, address: &str) -> SoundOrder {
    let signed_in_from = ip(address);
    SoundOrder::Open {
        leg,
        kind: SoundKind::Desk { signed_in_from },
        wait: false,
    }
}

fn take_offer(leg: LegId, id: OfferId, sdp: &str) -> SoundOrder {
    let sdp = Sdp::new(sdp).unwrap();
    SoundOrder::TakeOffer { leg, id, sdp }
}

fn take_answer(leg: LegId, id: OfferId, sdp: &str) -> SoundOrder {
    let sdp = Sdp::new(sdp).unwrap();
    SoundOrder::TakeAnswer { leg, id, sdp }
}

/// Wants our offer or our answer, whichever this round needs.
fn make(leg: LegId, id: OfferId, like: Option<LegId>) -> SoundOrder {
    match id.by {
        Side::Us => SoundOrder::MakeOffer { leg, id, like },
        Side::Them => SoundOrder::MakeAnswer { leg, id, like },
    }
}

fn direction(leg: LegId, sends: bool, hears: bool) -> SoundEvent {
    SoundEvent::Direction { leg, sends, hears }
}

fn unusable(leg: LegId, id: OfferId, why: Unusable) -> [SoundEvent; 1] {
    [SoundEvent::Unusable { leg, id, why }]
}

/// More lines can follow. They belong to the stream of sound.
fn sdp(address: &str, port: u16, formats: &str) -> String {
    format!(
        "v=0\r\no=- 1 1 IN IP4 {address}\r\ns=call\r\nc=IN IP4 {address}\r\nt=0 0\r\n\
         m=audio {port} RTP/AVP {formats}\r\na=rtpmap:101 telephone-event/8000\r\n"
    )
}

fn rtp(number: u8, sequence: u16, timestamp: u32, source: u32, sound: &[u8]) -> Vec<u8> {
    let mut packet = vec![0x80, number];
    packet.extend(sequence.to_be_bytes());
    packet.extend(timestamp.to_be_bytes());
    packet.extend(source.to_be_bytes());
    packet.extend(sound);
    packet
}

/// The same byte again and again, where a test has to know what is drawn.
struct Same(u8);

impl Random for Same {
    fn fill(&mut self, bytes: &mut [u8]) {
        bytes.fill(self.0);
    }
}

fn line<'a>(text: &'a str, start: &str) -> &'a str {
    let mut lines = text.lines();
    lines.find(|line| line.starts_with(start)).unwrap()
}

/// The session and which version of it this is.
fn version(sdp: &str) -> (String, u32) {
    let words: Vec<&str> = line(sdp, "o=").split(' ').collect();
    (words[1].to_owned(), words[2].parse().unwrap())
}

/// Whoever misses the first packets of a leg has to know how often the number has gone round, and
/// takes it that it has not. That is right as long as the first one is in the lower half.
#[test]
fn the_first_number_of_a_leg_is_in_the_lower_half() {
    // The largest and the smallest that can be drawn give the two ends of that half.
    for (byte, first) in [(0xff, 0x7fff), (0, 0)] {
        let mut bench = Bench::with_random([10000, 10002], Box::new(Same(byte)));
        bench.call("0 8 101", "8 101");
        let to_b = bench.heard(10000, A_AT, &rtp(8, 7, 70, 77, b"from a"));
        assert_eq!(to_b.sequence, first, "{byte}");
    }
    let mut first_numbers = std::collections::HashSet::new();
    for chance in 0..200 {
        let mut bench = Bench::with_chance([10000, 10002], chance);
        bench.call("0 8 101", "8 101");
        let to_b = bench.heard(10000, A_AT, &rtp(8, 7, 70, 77, b"from a"));
        let to_a = bench.heard(10002, B_AT, &rtp(8, 40_000, 70, 77, b"from b"));
        for first in [to_b, to_a] {
            assert!(first.sequence < 0x8000, "{chance}: {}", first.sequence);
            first_numbers.insert(first.sequence);
        }
    }
    // And they are not all alike.
    assert!(first_numbers.len() > 300, "{}", first_numbers.len());
}

#[test]
fn two_phones_hear_each_other() {
    let mut bench = Bench::new([10000, 10002]);
    let (offer, answer) = bench.call("0 8 101", "8 101");
    assert_eq!(line(&offer, "m="), "m=audio 10002 RTP/AVP 0 8 101");
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8 101");
    assert_eq!(line(&answer, "c="), "c=IN IP4 192.168.1.10");

    let first = bench.heard(10000, A_AT, &rtp(8, 7, 70, 77, b"from a"));
    assert_eq!((first.port, first.to.as_str()), (10002, B_AT));
    assert_eq!(
        (first.number, first.sound.as_slice()),
        (8, b"from a".as_slice())
    );
    let second = bench.heard(10000, A_AT, &rtp(8, 8, 76, 77, b"more"));
    assert_eq!(second.sequence, first.sequence.wrapping_add(1));
    assert_eq!(second.source, first.source);
    assert_ne!(first.source, [0, 0, 0, 77]);

    let back = bench.heard(10002, B_AT, &rtp(8, 7, 70, 77, b"from b"));
    assert_eq!((back.port, back.to.as_str()), (10000, A_AT));
    assert_eq!(back.sound, b"from b");
    assert_ne!(back.source, first.source);

    bench.close(A);
    assert_eq!(bench.packet(10002, B_AT, &rtp(8, 8, 76, 77, b"alone")), []);
    bench.close(B);
    assert!(bench.is_empty());
}

#[test]
fn sound_before_both_have_agreed_goes_nowhere() {
    let mut bench = Bench::new([10000, 10002]);
    let packet = rtp(0, 1, 1, 1, b"sound");
    assert_eq!(bench.packet(10000, A_AT, &packet), []);
    bench.open(A, A_IP);
    assert_eq!(bench.packet(10000, A_AT, &packet), []);
    bench.open(B, B_IP);
    bench.join(A, B);
    bench.take_offer(A, &sdp(A_IP, 5004, "0"));
    assert_eq!(bench.packet(10000, A_AT, &packet), []);
    bench.make_offer(B, A);
    // B hears A as soon as it has said where, and A hears B before it has an answer.
    bench.take_answer(B, &sdp(B_IP, 6000, "0"));
    assert_eq!(bench.heard(10000, A_AT, &rtp(0, 2, 6, 1, b"a")).to, B_AT);
    assert_eq!(bench.heard(10002, B_AT, &rtp(0, 1, 1, 1, b"b")).to, A_AT);
}

#[test]
fn each_phone_has_its_own_numbers() {
    let mut bench = Bench::new([10000, 10002]);
    let digits = "a=rtpmap:96 telephone-event/8000\r\n";
    bench.open(A, A_IP);
    bench.take_offer(A, &(sdp(A_IP, 5004, "0 8 96") + digits));
    bench.open(B, B_IP);
    bench.make_offer(B, A);
    let own = "a=rtpmap:97 telephone-event/8000\r\na=rtpmap:98 PCMA/8000\r\n";
    bench.take_answer(B, &(sdp(B_IP, 6000, "98 97") + own));
    let answer = bench.make_answer(A, B);
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8 96");
    bench.join(A, B);

    let mut sequence = 0;
    let mut number = |port, from, number| {
        sequence += 1;
        let packet = rtp(number, sequence, 0, 1, b"1234");
        bench.heard(port, from, &packet).number
    };
    assert_eq!(number(10000, A_AT, 8), 98);
    assert_eq!(number(10000, A_AT, 96), 97);
    // B should send with the numbers of our offer. Some phones use their own.
    assert_eq!(number(10002, B_AT, 8), 8);
    assert_eq!(number(10002, B_AT, 98), 8);
    assert_eq!(number(10002, B_AT, 101), 96);
    assert_eq!(number(10002, B_AT, 97), 96);
    // What nobody has agreed on is not passed on, such as noise for silence.
    assert_eq!(bench.packet(10000, A_AT, &rtp(13, 9, 0, 1, b"1")), []);
}

#[test]
fn an_answer_with_several_codecs() {
    let mut bench = Bench::new([10000, 10002]);
    let (_, answer) = bench.call("0 8", "8 0");
    // B prefers A-law, so A sends that. But B may send both, and A has to know.
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8 0");
    assert_eq!(bench.heard(10002, B_AT, &rtp(8, 1, 0, 1, b"1")).number, 8);
    assert_eq!(bench.heard(10002, B_AT, &rtp(0, 2, 0, 1, b"2")).number, 0);

    // B says that it does only one, and sends the other one all the same. A has offered that, but
    // after our answer it need not listen for it any more, so it gets the one that was agreed.
    let mut bench = Bench::new([10000, 10002]);
    let (_, answer) = bench.call("0 8", "8");
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8");
    assert_eq!(bench.heard(10002, B_AT, &rtp(8, 1, 0, 1, b"1")).number, 8);
    let other = bench.heard(10002, B_AT, &rtp(0, 2, 0, 1, &[0xff]));
    assert_eq!((other.number, other.sound), (8, vec![0xd5]));
}

/// Two that have both called us, so that nobody could ask one of them for what the other one has.
#[test]
fn a_phone_with_a_law_and_one_with_u_law_hear_each_other() {
    let mut bench = Bench::new([10000, 10002]);
    let own = "a=rtpmap:96 telephone-event/8000\r\n";
    for (leg, address, port, formats) in [(A, A_IP, 5004, "8 101"), (B, B_IP, 6000, "0 96")] {
        bench.open(leg, address);
        bench.take_offer(leg, &(sdp(address, port, formats) + own));
        bench.ours(leg, THEIRS, None);
    }
    bench.join(A, B);
    let every: Vec<u8> = (0..=u8::MAX).collect();
    let step = every.len() as u32;
    let (a, b) = ((Codec::Pcma, 8, 101), (Codec::Pcmu, 0, 96));
    for (port, from, to, says, hears) in [(10000, A_AT, B_AT, a, b), (10002, B_AT, A_AT, b, a)] {
        let first = bench.heard(port, from, &rtp(says.1, 1, 0, 1, &every));
        assert_eq!((first.to.as_str(), first.number), (to, hears.1));
        // Each byte has another one, and nothing else about the packet is different.
        let mut expected = every.clone();
        let converter = Converter::new(says.0, hears.0).unwrap();
        converter.convert(&mut expected);
        assert_eq!(first.sound, expected);
        assert_ne!(first.sound, every);
        let second = bench.heard(port, from, &rtp(says.1, 2, step, 1, &every));
        assert_eq!(clips::in_a_row(&[first, second]).len(), 2 * every.len());
        // The keys have their own numbers and stay as they are.
        let key = [5, 0x0a, 0, 160];
        let heard = bench.heard(port, from, &rtp(says.2, 3, 2 * step, 1, &key));
        assert_eq!((heard.number, heard.sound), (hears.2, key.to_vec()));
    }
}

/// B has not agreed on keys, so it hears nothing of one.
#[test]
fn a_key_is_never_heard_as_sound() {
    let mut bench = Bench::new([10000, 10002]);
    for (leg, address, port, formats) in [(A, A_IP, 5004, "8 101"), (B, B_IP, 6000, "0")] {
        bench.open(leg, address);
        bench.take_offer(leg, &sdp(address, port, formats));
        bench.ours(leg, THEIRS, None);
    }
    bench.join(A, B);
    let key = rtp(101, 1, 0, 1, &[5, 0x0a, 0, 160]);
    assert_eq!(bench.packet(10000, A_AT, &key), []);
    assert_eq!(bench.heard(10000, A_AT, &rtp(8, 2, 0, 1, b"1")).number, 0);
}

#[test]
fn nobody_is_asked_for_what_the_other_cannot_do() {
    let mut bench = Bench::new([10000, 10002]);
    let (offer, answer) = bench.call("8 18", "0 8 101");
    assert_eq!(line(&offer, "m="), "m=audio 10002 RTP/AVP 8 0");
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8");
    // B said more than it was asked. A cannot do that.
    let key = rtp(101, 1, 0, 1, &[5, 0x0a, 0, 160]);
    assert_eq!(bench.packet(10002, B_AT, &key), []);
}

#[test]
fn packets_are_as_long_as_the_other_phone_wants() {
    let mut bench = Bench::new([10000, 10002]);
    bench.open(A, A_IP);
    bench.take_offer(A, &(sdp(A_IP, 5004, "8") + "a=ptime:30\r\n"));
    bench.open(B, B_IP);
    assert_eq!(line(&bench.make_offer(B, A), "a=ptime"), "a=ptime:30");
    bench.take_answer(B, &(sdp(B_IP, 6000, "8") + "a=ptime:10\r\n"));
    assert_eq!(line(&bench.make_answer(A, B), "a=ptime"), "a=ptime:10");
}

#[test]
fn sound_goes_to_where_it_comes_from() {
    let mut bench = Bench::new([10000, 10002]);
    // Of an SDP with an address on the internet, only the port matters.
    bench.open(A, A_IP);
    bench.take_offer(A, &sdp("8.8.8.8", 5004, "8"));
    bench.open(B, B_IP);
    bench.make_offer(B, A);
    bench.take_answer(B, &sdp("9.9.9.9", 6000, "8"));
    bench.join(A, B);
    let mut sequence = 0;
    let mut to = |bench: &mut Bench| {
        sequence += 1;
        bench.heard(10000, A_AT, &rtp(8, sequence, 0, 1, b"1")).to
    };
    assert_eq!(to(&mut bench), B_AT);
    // From somewhere else: nobody hears it, and nothing goes there.
    for from in ["9.9.9.9:6000", "192.168.1.31:6000", "192.168.1.30:0"] {
        let packet = rtp(8, 1, 0, 1, b"1");
        assert_eq!(bench.packet(10002, from, &packet), [], "{from}");
        assert_eq!(to(&mut bench), B_AT);
    }
    // Something that is no sound does not count either.
    bench.packet(10002, "192.168.1.30:7000", b"hello, is this RTP?");
    assert_eq!(to(&mut bench), B_AT);
    // A router has given it another port. The first one that sound comes from counts.
    let first = "192.168.1.30:7000";
    bench.heard(10002, first, &rtp(8, 1, 0, 1, b"1"));
    assert_eq!(to(&mut bench), first);
    // Someone else behind the same address can neither take the sound away nor talk into the call.
    for from in ["192.168.1.30:7002", "[::ffff:192.168.1.30]:7004"] {
        assert_eq!(bench.packet(10002, from, &rtp(8, 2, 0, 1, b"1")), []);
        assert_eq!(to(&mut bench), first, "{from}");
    }
    // The same address written as IPv6, as a socket for both kinds gives it.
    let from = "[::ffff:192.168.1.30]:7000";
    bench.heard(10002, from, &rtp(8, 2, 0, 1, b"1"));
    assert_eq!(to(&mut bench), first);
}

/// A phone rings for up to half a minute. A packet that strays to its leg in that time must not
/// decide where the sound of the whole call goes.
#[test]
fn packets_from_before_the_answer_do_not_count() {
    let mut bench = Bench::new([10000, 10002]);
    bench.open(A, A_IP);
    bench.take_offer(A, &sdp(A_IP, 5004, "8"));
    bench.open(B, B_IP);
    bench.make_offer(B, A);
    let mut report = vec![0x80, 200, 0, 6];
    report.resize(28, 0);
    for (port, address) in [(10000, A_IP), (10002, B_IP)] {
        let from = [7000, 7001].map(|port| format!("{address}:{port}"));
        let sound = rtp(8, 1, 0, 1, b"1");
        assert_eq!(bench.packet(port, &from[0], &sound), []);
        assert_eq!(bench.packet(port + 1, &from[1], &report), []);
    }
    bench.take_answer(B, &sdp(B_IP, 6000, "8"));
    bench.make_answer(A, B);
    bench.join(A, B);
    let sound = rtp(8, 2, 0, 1, b"2");
    assert_eq!(bench.heard(10000, A_AT, &sound).to, B_AT);
    assert_eq!(bench.heard(10002, B_AT, &sound).to, A_AT);
    let reports = (0..8).flat_map(|_| bench.report());
    let ports: BTreeSet<u16> = reports.map(|(_, to, _)| to.port()).collect();
    assert_eq!(ports, BTreeSet::from([5005, 6001]));
}

/// They have no sound, or a number that nobody knows.
#[test]
fn packets_that_only_keep_the_way_open_show_where_the_phone_is() {
    for packet in [rtp(8, 1, 0, 1, b""), rtp(20, 1, 0, 1, b"1")] {
        let mut bench = Bench::new([10000, 10002]);
        bench.call("8", "8");
        let from = "192.168.1.30:7006";
        assert_eq!(bench.packet(10002, from, &packet), []);
        assert_eq!(bench.heard(10000, A_AT, &rtp(8, 1, 0, 1, b"1")).to, from);
        let other = "192.168.1.30:7008";
        assert_eq!(bench.packet(10002, other, &rtp(8, 2, 0, 1, b"1")), []);
    }
}

#[test]
fn a_phone_that_signed_in_with_ipv4_written_as_ipv6() {
    let mut bench = Bench::new([10000, 10002]);
    bench.open(A, &format!("::ffff:{A_IP}"));
    bench.take_offer(A, &sdp(A_IP, 5004, "8"));
    bench.open(B, B_IP);
    bench.make_offer(B, A);
    bench.take_answer(B, &sdp(B_IP, 6000, "8"));
    bench.join(A, B);
    let packet = rtp(8, 1, 0, 1, b"1");
    assert_eq!(bench.heard(10000, A_AT, &packet).to, B_AT);
    assert_eq!(bench.heard(10002, B_AT, &packet).to, A_AT);
}

#[test]
fn packets_have_a_largest_size() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    let sound = vec![0; 1500 - 12];
    let heard = bench.heard(10000, A_AT, &rtp(8, 1, 0, 1, &sound));
    assert_eq!(heard.sound, sound);
    let sound = vec![0; 1501 - 12];
    assert_eq!(bench.packet(10000, A_AT, &rtp(8, 2, 0, 1, &sound)), []);
}

#[test]
fn packets_in_a_second() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    bench.hear_each_other(5004, 6000);
    let mut sequence = 2000;
    let mut heard = |bench: &mut Bench, packets| {
        let packets = 0..packets;
        let heard = packets.filter(|_| {
            sequence += 1;
            let packet = rtp(8, sequence, 0, 1, b"1");
            !bench.packet(10000, A_AT, &packet).is_empty()
        });
        heard.count()
    };
    for second in [7, 8, 20] {
        bench.now = Duration::from_secs(second);
        // What comes from anywhere else does not count.
        for n in 0..200 {
            let packet = rtp(8, n, 0, 9, b"1");
            assert_eq!(bench.packet(10000, C_AT, &packet), []);
            assert_eq!(bench.packet(10000, "192.168.1.20:7000", &packet).len(), 0);
        }
        assert_eq!(heard(&mut bench, 100), 100);
        bench.now += Duration::from_millis(999);
        assert_eq!(heard(&mut bench, 100), 50);
        // The other one is still heard.
        bench.heard(10002, B_AT, &rtp(8, 2000 + second as u16, 0, 1, b"1"));
    }
}

#[test]
fn a_phone_that_does_not_hear_or_does_not_send() {
    for (direction, sends, hears) in [
        ("a=sendrecv", true, true),
        ("a=sendonly", true, false),
        ("a=recvonly", false, true),
        ("a=inactive", false, false),
        ("c=IN IP4 0.0.0.0", true, false),
    ] {
        let mut bench = Bench::new([10000, 10002]);
        bench.open(A, A_IP);
        bench.take_offer(A, &(sdp(A_IP, 5004, "8") + direction + "\r\n"));
        bench.open(B, B_IP);
        // B is not asked to do the same.
        assert_eq!(line(&bench.make_offer(B, A), "a=send"), "a=sendrecv");
        bench.take_answer(B, &sdp(B_IP, 6000, "8"));
        // Nobody has to hear of what is usual.
        let events = bench.order(make(A, THEIRS, Some(B)));
        let expected = (!sends || !hears).then(|| self::direction(A, sends, hears));
        assert!(matches!(events[0], SoundEvent::Ours { .. }));
        assert_eq!(events[1..], Vec::from_iter(expected));
        bench.join(A, B);
        let packet = rtp(8, 1, 0, 1, b"1");
        let from_a = bench.packet(10000, A_AT, &packet).len();
        let from_b = bench.packet(10002, B_AT, &packet).len();
        assert_eq!(
            (from_a, from_b),
            (sends.into(), hears.into()),
            "{direction}"
        );
    }
}

/// RFC 4733: one key gives many packets with the timestamp of its beginning. How long it has been
/// pressed is in them, and the last one comes three times, because a lost end would be a long tone.
#[test]
fn digits_pass_as_they_are() {
    let mut bench = Bench::new([10000, 10002]);
    let meaning = |number| format!("a=rtpmap:{number} telephone-event/8000\r\n");
    bench.open(A, A_IP);
    bench.take_offer(A, &(sdp(A_IP, 5004, "8 96") + &meaning(96)));
    bench.open(B, B_IP);
    bench.make_offer(B, A);
    bench.take_answer(B, &(sdp(B_IP, 6000, "8 97") + &meaning(97)));
    bench.make_answer(A, B);
    bench.join(A, B);

    let before = bench.heard(10000, A_AT, &rtp(8, 100, 1600, 1, &[0xd5; 160]));
    let mut pass = |marker: u8, number: u8, sequence, timestamp, sound: &[u8]| {
        bench.now += PACKET;
        let packet = rtp(number | marker, sequence, timestamp, 1, sound);
        let heard = bench.heard(10000, A_AT, &packet);
        assert_eq!(heard.sound, sound);
        assert_eq!(heard.marker, marker != 0);
        assert_eq!(heard.source, before.source);
        let sequence = heard.sequence.wrapping_sub(before.sequence);
        let timestamp = heard.timestamp.wrapping_sub(before.timestamp);
        (heard.number, sequence, timestamp)
    };
    // The key 5: its number, then whether this is the end and how loud, then how long.
    let key = |end: u8, long: u8| [5, end | 10, long, 0];
    assert_eq!(pass(0x80, 96, 101, 1760, &key(0, 1)), (97, 1, 160));
    assert_eq!(pass(0, 96, 102, 1760, &key(0, 2)), (97, 2, 160));
    // One is lost, and stays a gap.
    assert_eq!(pass(0, 96, 104, 1760, &key(0, 4)), (97, 4, 160));
    for sequence in [105, 106, 107] {
        let end = pass(0, 96, sequence, 1760, &key(0x80, 5));
        assert_eq!(end, (97, sequence - 100, 160));
    }
    // The sound goes on behind it.
    assert_eq!(pass(0, 8, 108, 3040, &[0xd5; 160]), (8, 8, 1440));
}

#[test]
fn an_answer_that_is_asked_for_twice() {
    let mut bench = Bench::new([10000, 10002, 10004, 10006]);
    let (d, d_ip) = (leg(Maker::Exchange, 3), "192.168.1.50");
    bench.open(A, A_IP);
    bench.take_offer(A, &sdp(A_IP, 5004, "0 8"));
    for (leg, address, answer) in [(B, B_IP, "0"), (C, C_IP, "8 0"), (d, d_ip, "8")] {
        bench.open(leg, address);
        bench.make_offer(leg, A);
        bench.take_answer(leg, &sdp(address, 6000, answer));
    }
    // Sound before the call is answered, and then the call.
    let early = bench.make_answer(A, B);
    assert_eq!(line(&early, "m="), "m=audio 10000 RTP/AVP 0");
    assert_eq!(bench.make_answer(A, B), early);
    // Another phone was faster. It prefers something else, but can do this too, so this stays the
    // first one.
    let second = bench.make_answer(A, C);
    assert_eq!(line(&second, "m="), "m=audio 10000 RTP/AVP 0 8");
    assert_eq!(bench.make_answer(A, C), second);
    // And one that cannot. Each of them is a new version.
    let third = bench.make_answer(A, d);
    assert_eq!(line(&third, "m="), "m=audio 10000 RTP/AVP 8");
    let (session, before) = version(&early);
    assert_eq!(version(&second), (session.clone(), before + 1));
    assert_eq!(version(&third), (session, before + 2));
}

#[test]
fn a_second_answer_counts() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("0 8", "0");
    let mut sequence = 0;
    let mut hears = |bench: &mut Bench, number| {
        sequence += 1;
        let heard = bench.heard(10000, A_AT, &rtp(number, sequence, 0, 1, b"1"));
        (heard.to, heard.number)
    };
    let at = |port, number| (format!("{B_IP}:{port}"), number);
    bench.heard(10002, "192.168.1.30:7000", &rtp(0, 1, 0, 1, b"1"));
    // The same again changes nothing.
    bench.take_answer(B, &sdp(B_IP, 6000, "0"));
    assert_eq!(hears(&mut bench, 0), at(7000, 0));
    assert_eq!(hears(&mut bench, 8), at(7000, 0));
    // Another port: what we knew of the last one is worth nothing.
    bench.take_answer(B, &sdp(B_IP, 6002, "8"));
    assert_eq!(hears(&mut bench, 0), at(6002, 8));
    assert_eq!(hears(&mut bench, 8), at(6002, 8));
}

/// They have neither kind of G.711, whether they call, are called or want our offer.
#[test]
fn phones_that_do_not_fit() {
    let no_codec = |leg, id| unusable(leg, id, Unusable::NoCommonCodec);
    for lane in [Lane::Ordinary, Lane::Emergency] {
        for good in ["8", "0", "8 0 101"] {
            let [a, b, c] = [A, B, C].map(|leg| LegId { lane, ..leg });
            let mut bench = Bench::new([10000, 10002, 10004]);
            bench.open(a, A_IP);
            let events = bench.order(take_offer(a, THEIRS, "hello"));
            assert_eq!(events, unusable(a, THEIRS, Unusable::Malformed));
            let events = bench.order(take_offer(a, their(1), &sdp(A_IP, 5004, "18 101")));
            assert_eq!(events, no_codec(a, their(1)));
            let good = sdp(A_IP, 5004, good);
            assert_eq!(bench.order(take_offer(a, their(2), &good)), []);

            bench.open(b, B_IP);
            bench.make_offer(b, a);
            let events = bench.order(take_answer(b, OURS, &sdp(B_IP, 6000, "18 101")));
            assert_eq!(events, no_codec(b, OURS));
            // The next round can begin at once.
            bench.ours(b, our(1), Some(a));

            bench.open(c, C_IP);
            bench.late_offer(c, THEIRS, a);
            let events = bench.order(take_answer(c, THEIRS, &sdp(C_IP, 6000, "18 101")));
            assert_eq!(events, no_codec(c, THEIRS));
            // Nobody has failed. All three are there until they are closed.
            assert_eq!(bench.sound.legs.len(), 3);
        }
    }
}

/// An offer that is full of other streams. Our answer has to refuse each of them.
fn too_long_to_answer() -> String {
    let mut text = sdp(A_IP, 5004, "8");
    while text.len() + 8 <= SDP_BYTES {
        text += "m=a 1 b\n";
    }
    text
}

/// The same, but only an answer that names keys is too long.
fn too_long_with_keys(port: u16) -> String {
    let mut text = sdp(A_IP, port, "8 101");
    let has_answer = |text: &str| {
        let mut bench = Bench::new([10000]);
        bench.open(A, A_IP);
        bench.take_offer(A, text);
        let events = bench.order(make(A, THEIRS, None));
        matches!(events[..], [SoundEvent::Ours { .. }])
    };
    while has_answer(&text) {
        text += "m=a 1 b\n";
    }
    text
}

#[test]
fn an_answer_that_would_be_too_long() {
    let mut bench = Bench::new([10000]);
    bench.open(A, A_IP);
    bench.take_offer(A, &too_long_to_answer());
    let events = bench.order(make(A, THEIRS, None));
    assert_eq!(events, unusable(A, THEIRS, Unusable::Malformed));
    bench.close(A);
    assert!(bench.is_empty());
}

fn numbered(lane: Lane, n: u64) -> LegId {
    let maker = Maker::Exchange;
    LegId { maker, lane, n }
}

#[test]
fn ports_come_back_and_rest() {
    // Odd ones, doubled ones and 0 are not for us.
    let mut bench = Bench::new([10004, 10000, 0, 10001, 10002, 10000]);
    let legs: Vec<LegId> = (0..9).map(|n| numbered(Lane::Ordinary, n)).collect();
    let port = |bench: &mut Bench, leg| {
        bench.open(leg, A_IP);
        let mut used = bench.sound.ports.used.iter();
        *used.find(|(_, (user, _))| *user == leg).unwrap().0
    };
    assert_eq!(port(&mut bench, legs[0]), 10000);
    assert_eq!(port(&mut bench, legs[1]), 10002);
    bench.close(legs[0]);
    // The one that nobody has had comes first, and then the one that has rested longest.
    assert_eq!(port(&mut bench, legs[2]), 10004);
    bench.close(legs[1]);
    assert_eq!(port(&mut bench, legs[3]), 10000);
    assert_eq!(port(&mut bench, legs[4]), 10002);
    let leg = legs[5];
    let events = bench.order(open(leg, A_IP));
    assert_eq!(events, [SoundEvent::Failed { leg }]);
    // It has no port that could come back.
    bench.close(leg);
    assert_eq!(bench.sound.ports.free, []);
    // Twice does not give it back twice.
    bench.close(legs[3]);
    bench.close(legs[3]);
    assert_eq!(bench.sound.ports.free, [10000]);
}

#[test]
fn legs_for_emergencies_are_kept_free() {
    let mut bench = Bench::new(types::limits::SOUND_PORTS);
    for (lane, most) in [(Lane::Ordinary, 200), (Lane::Emergency, 60)] {
        for n in 0..most {
            bench.open(numbered(lane, n), A_IP);
        }
        let leg = numbered(lane, most);
        let events = bench.order(open(leg, A_IP));
        assert_eq!(events, [SoundEvent::Failed { leg }]);
        bench.close(leg);
    }
    bench.close(numbered(Lane::Ordinary, 0));
    bench.open(numbered(Lane::Ordinary, 201), A_IP);
}

#[test]
fn orders_that_cannot_be_done_end_the_leg() {
    let sdp = sdp(A_IP, 5004, "8");
    let bad_offer = |id| take_offer(A, id, "hello");
    let bad_answer = |id| take_answer(A, id, "hello");
    let take_offer = |id| take_offer(A, id, &sdp);
    let take_answer = |id| take_answer(A, id, &sdp);
    let (leg, like) = (A, None);
    let make_offer = |id| SoundOrder::MakeOffer { leg, id, like };
    let make_answer = |id| SoundOrder::MakeAnswer { leg, id, like };
    let withdraw = |id| SoundOrder::Withdraw { leg, id };
    let later = |id| OfferId { n: 1, ..id };
    let play = |clips: &[Clip]| SoundOrder::Play {
        leg: A,
        clips: clips.to_vec(),
        repeat: false,
    };
    for (before, order) in [
        (vec![], make_answer(THEIRS)),
        (vec![], take_answer(OURS)),
        // Without an offer of ours, we do not begin.
        (vec![], take_offer(OURS)),
        (vec![take_offer(THEIRS)], take_answer(THEIRS)),
        (vec![make_offer(OURS)], make_answer(OURS)),
        // Answers to our own offer or answer.
        (vec![make_offer(OURS), take_answer(OURS)], make_answer(OURS)),
        (
            vec![take_offer(THEIRS), make_answer(THEIRS)],
            take_answer(THEIRS),
        ),
        // A round while another one is open.
        (vec![take_offer(THEIRS)], take_offer(THEIRS)),
        (vec![take_offer(THEIRS)], take_offer(later(THEIRS))),
        (vec![take_offer(THEIRS)], make_answer(later(THEIRS))),
        (vec![take_offer(THEIRS)], make_offer(OURS)),
        (vec![make_offer(OURS)], make_offer(later(OURS))),
        (vec![make_offer(OURS)], take_answer(later(OURS))),
        (vec![make_offer(OURS)], take_offer(THEIRS)),
        // One that is over.
        (vec![make_offer(OURS), take_answer(OURS)], make_offer(OURS)),
        (
            vec![take_offer(THEIRS), make_answer(THEIRS)],
            take_offer(THEIRS),
        ),
        (
            vec![take_offer(THEIRS), withdraw(THEIRS)],
            make_answer(THEIRS),
        ),
        (vec![make_offer(OURS), withdraw(OURS)], take_answer(OURS)),
        (vec![make_offer(OURS), withdraw(OURS)], make_offer(OURS)),
        (vec![take_offer(later(THEIRS))], make_answer(THEIRS)),
        (
            vec![take_offer(later(THEIRS)), make_answer(later(THEIRS))],
            take_offer(THEIRS),
        ),
        // One that nobody can use. Only our answer to an offer of the phone can be on its way.
        (vec![bad_offer(THEIRS)], take_offer(THEIRS)),
        (vec![bad_offer(THEIRS)], make_offer(THEIRS)),
        (vec![bad_offer(THEIRS)], take_answer(THEIRS)),
        (vec![make_offer(OURS), bad_answer(OURS)], make_answer(OURS)),
        (
            vec![make_offer(THEIRS), bad_answer(THEIRS)],
            make_answer(THEIRS),
        ),
        // What comes in later stages.
        (vec![], play(&[Clip::Closed])),
        (vec![], play(&[Clip::Ringing, Clip::Closed])),
        (vec![], SoundOrder::Apart { leg: A }),
        // The same one again.
        (vec![], open(A, A_IP)),
    ] {
        let mut bench = Bench::new([10000]);
        bench.open(A, A_IP);
        for before in before {
            assert!(!matches!(
                bench.order(before)[..],
                [SoundEvent::Failed { .. }]
            ));
        }
        let failed = [SoundEvent::Failed { leg: A }];
        assert_eq!(bench.order(order.clone()), failed, "{order:?}");
        // It is gone, but keeps its port until it is closed.
        assert!(bench.sound.legs.is_empty() && bench.sound.timers.is_empty());
        assert_eq!(bench.sound.ports.free, []);
        if !matches!(order, SoundOrder::Open { .. }) {
            assert_eq!(bench.order(order), []);
        }
        assert_eq!(bench.close(A), []);
        assert_eq!(bench.sound.ports.free, [10000]);
    }
}

/// Whoever begins it has to give it a certificate.
#[test]
fn an_office_without_apps() {
    let addresses = [None, Some(ip(A_IP))];
    let kinds = addresses.map(|browser_at| SoundKind::App { browser_at });
    for (kind, wait) in kinds.into_iter().zip([false, true]) {
        let mut bench = Bench::new([10000]);
        let events = bench.order(SoundOrder::Open { leg: A, kind, wait });
        assert_eq!(events, [SoundEvent::Failed { leg: A }]);
        bench.close(A);
        assert!(bench.is_empty());
    }
}

#[test]
fn a_failed_leg_leaves_the_other_one_alone() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    bench.order(SoundOrder::Apart { leg: A });
    let packet = rtp(8, 1, 0, 1, b"1");
    assert_eq!(bench.packet(10000, A_AT, &packet), []);
    assert_eq!(bench.packet(10002, B_AT, &packet), []);
    assert_eq!(bench.sound.legs[&B].joined, None);
    // No sound was passed on, so nobody needs a goodbye.
    assert_eq!(bench.close(A), []);
    assert_eq!(bench.close(B), []);
    assert!(bench.is_empty());
}

#[test]
fn orders_for_nobody() {
    let mut bench = Bench::new([10000]);
    let (leg, id, like) = (A, THEIRS, Some(B));
    let sdp = Sdp::new("").unwrap();
    for order in [
        SoundOrder::MakeOffer { leg, id, like },
        SoundOrder::TakeOffer { leg, id, sdp },
        SoundOrder::Withdraw { leg, id },
        SoundOrder::Join { a: A, b: B },
        SoundOrder::Close { leg },
        SoundOrder::Start { leg },
    ] {
        assert_eq!(bench.order(order), []);
    }
    // The other phone has gone. The exchange will notice.
    bench.open(A, A_IP);
    let offer = bench.make_offer(A, B);
    assert_eq!(line(&offer, "m="), "m=audio 10000 RTP/AVP 8 0 101");
    for other in [B, A] {
        bench.join(A, other);
        assert_eq!(bench.sound.legs[&A].joined, None);
    }
}

#[test]
fn a_phone_that_is_connected_to_another_hears_one_stream() {
    let mut bench = Bench::new([10000, 10002, 10004]);
    bench.call("8", "8");
    bench.open(C, C_IP);
    bench.make_offer(C, A);
    bench.take_answer(C, &sdp(C_IP, 6000, "8"));

    let before = bench.heard(10002, B_AT, &rtp(8, 100, 0, 1, b"b"));
    // The same two again changes nothing.
    bench.join(B, A);
    let same = bench.heard(10002, B_AT, &rtp(8, 102, 2, 1, b"b"));
    assert_eq!(same.sequence, before.sequence.wrapping_add(2));

    bench.join(C, A);
    assert_eq!(bench.packet(10002, B_AT, &rtp(8, 103, 3, 1, b"b")), []);
    let after = bench.heard(10004, C_AT, &rtp(8, 9, 0, 1, b"c"));
    assert_eq!((after.to.as_str(), after.source), (A_AT, before.source));
    assert_eq!(after.sequence, same.sequence.wrapping_add(1));
    assert_eq!(bench.heard(10000, A_AT, &rtp(8, 9, 0, 1, b"a")).to, C_AT);
}

/// The kinds of the reports in a packet.
fn kinds(mut packet: &[u8]) -> Vec<u8> {
    let mut kinds = Vec::new();
    while let [_, kind, high, low, ..] = packet {
        kinds.push(*kind);
        let words = usize::from(u16::from_be_bytes([*high, *low]));
        packet = &packet[4 + 4 * words..];
    }
    kinds
}

#[test]
fn reports() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    // Nobody has said anything.
    assert_eq!((bench.report(), bench.report()), (vec![], vec![]));
    let packet = rtp(8, 9, 0, 0x0a0b_0c0d, &[0; 160]);
    bench.heard(10000, A_AT, &packet);

    // Each phone gets its own, from the port after the one for sound.
    let round = |bench: &mut Bench| {
        let mut both = [None, None];
        while both.contains(&None) {
            for (port, to, packet) in bench.report() {
                both[usize::from(port / 2 % 2)] = Some((port, to.to_string(), packet));
            }
        }
        both.map(Option::unwrap)
    };
    let [(port_a, to_a, a), (port_b, to_b, b)] = round(&mut bench);
    assert_eq!((port_a, to_a.as_str()), (10001, "192.168.1.20:5005"));
    assert_eq!((port_b, to_b.as_str()), (10003, "192.168.1.30:6001"));
    // A hears that its packet came, and B that one was sent.
    assert_eq!((kinds(&a), kinds(&b)), (vec![201, 202], vec![200, 202]));
    assert_eq!(a[8..12], [0x0a, 0x0b, 0x0c, 0x0d]);
    assert_eq!(b[20..28], [0, 0, 0, 1, 0, 0, 0, 160]);

    // They go to where the phone sends its own from, but not to anybody else.
    let mut theirs = vec![0x80, 200, 0, 6, 0x0a, 0x0b, 0x0c, 0x0d, 0, 0, 7, 7, 7, 7];
    theirs.resize(28, 0);
    assert_eq!(bench.packet(10001, "192.168.1.20:7001", &theirs), []);
    assert_eq!(bench.packet(10001, "192.168.1.20:7003", &[9; 28]), []);
    assert_eq!(bench.packet(10001, "192.168.1.99:7005", &theirs), []);
    // Nor to someone else behind the same address, whose clock does not count either.
    let mut others = theirs.clone();
    others[10..14].fill(5);
    assert_eq!(bench.packet(10001, "192.168.1.20:7007", &others), []);
    let [(_, to_a, a), _] = round(&mut bench);
    assert_eq!(to_a, "192.168.1.20:7001");
    // The clock of the phone comes back.
    assert_eq!(a[24..28], [7, 7, 7, 7]);

    // The last ones say goodbye.
    let out = bench.close(B);
    assert_eq!((out[0].0, kinds(&out[0].2)), (10003, vec![200, 202, 203]));
    let out = bench.close(A);
    assert_eq!((out[0].0, kinds(&out[0].2)), (10001, vec![201, 202, 203]));
    assert_eq!(bench.sound.next_due(), None);
}

#[test]
fn a_leg_is_small() {
    // Two rounds with the lines of refused streams, which are hardly longer than the offer, and
    // what we said last.
    let most = size_of::<Leg>() + 5 * SDP_BYTES;
    assert!(most < types::limits::LEG_BYTES / 5, "{most}");
}

#[derive(Debug, Clone)]
enum Step {
    Order(SoundOrder),
    Packet(u16, u8, Vec<u8>),
    Wait(u16),
}

fn any_order() -> impl Strategy<Value = SoundOrder> {
    let leg = prop::sample::select(vec![A, B, C]);
    let id = prop::sample::select(vec![THEIRS, OURS, their(1), our(1), their(2), our(2)]);
    let formats = prop::sample::select(vec!["8", "0 8 101", "0", "101 8 0", "18"]);
    let more = vec!["", "a=sendonly\r\n", "m=video 1 RTP/AVP 9\r\n", "m="];
    let more = prop::sample::select(more);
    (0..24u8, leg.clone(), leg, id, formats, more).prop_map(
        |(kind, leg, other, id, formats, more)| {
            let like = Some(other).filter(|_| kind % 2 == 0);
            let sdp = Sdp::new(self::sdp(A_IP, 5004, formats) + more).unwrap();
            match kind {
                0..3 => open(leg, A_IP),
                3..5 => SoundOrder::MakeOffer { leg, id, like },
                5..7 => SoundOrder::MakeAnswer { leg, id, like },
                7..10 => SoundOrder::TakeOffer { leg, id, sdp },
                10..12 => SoundOrder::TakeAnswer { leg, id, sdp },
                12..15 => SoundOrder::Join { a: leg, b: other },
                15..17 => SoundOrder::Withdraw { leg, id },
                17 => SoundOrder::Check {
                    lane: Lane::Ordinary,
                    legs: vec![leg, other],
                },
                18..21 => SoundOrder::Play {
                    leg,
                    // Without a clip it is a fault.
                    clips: vec![Clip::Ringing; usize::from(kind) - 18],
                    repeat: kind == 20,
                },
                21 => SoundOrder::Silence { leg },
                22 => SoundOrder::TakeMessage { leg },
                _ => SoundOrder::Close { leg },
            }
        },
    )
}

fn any_step() -> impl Strategy<Value = Step> {
    let sequence = prop_oneof![0..60u16, 9000..9060u16];
    let number = prop::sample::select(vec![0, 8, 8, 8, 13, 101, 200]);
    let good = (number, sequence, 0..2u32).prop_map(|(number, sequence, source)| {
        rtp(number, sequence, sequence.into(), source, b"sound")
    });
    let bad = prop::collection::vec(any::<u8>(), 0..40);
    let port = prop_oneof![3 => prop::sample::select(vec![10000, 10002]), 1 => 10000..10008u16];
    let from = prop::sample::select(vec![0, 1, 1, 1, 2]);
    let packet = (port, from, prop_oneof![4 => good, 1 => bad]);
    prop_oneof![
        1 => any_order().prop_map(Step::Order),
        4 => packet.prop_map(|(port, from, packet)| Step::Packet(port, from, packet)),
        1 => any::<u16>().prop_map(Step::Wait),
    ]
}

proptest! {
    /// Whatever comes, nothing breaks, nothing goes to a stranger, and nothing is left behind.
    #[test]
    fn anything_in_any_order(
        is_call in any::<bool>(),
        steps in prop::collection::vec(any_step(), 0..150),
    ) {
        let mut bench = Bench::new([10000, 10002, 10004]);
        if is_call {
            for leg in [A, B] {
                bench.open(leg, A_IP);
            }
            bench.take_offer(A, &sdp(A_IP, 5004, "0 8 101"));
            bench.make_offer(B, A);
            bench.take_answer(B, &sdp(A_IP, 5004, "8 0"));
            bench.join(A, B);
        }
        for step in steps {
            let now = bench.now();
            match step {
                Step::Order(order) => bench.sound.order(now, order, &mut bench.out),
                Step::Packet(port, from, mut packet) => {
                    // Only the one in the middle is a phone that has signed in.
                    let from = SocketAddr::new(ip(&format!("192.168.1.{}", 19 + from)), 5004);
                    bench.sound.received(now, port, from, &mut packet, &mut bench.out);
                }
                Step::Wait(milliseconds) => {
                    bench.now += Duration::from_millis(milliseconds.into());
                    let now = bench.now();
                    bench.sound.due(now, &mut bench.out);
                }
            }
            bench.out.events.clear();
            for recorded in bench.out.recorded.drain(..) {
                prop_assert!(bench.sound.legs[&recorded.leg].joined.is_none());
            }
            for (port, to, _) in std::mem::take(&mut bench.out.packets) {
                prop_assert_eq!(to.ip(), ip(A_IP));
                prop_assert!((10000..10006).contains(&port));
            }
            let sound = &bench.sound;
            prop_assert_eq!(sound.ports.free.len() + sound.ports.used.len(), 3);
            prop_assert_eq!(sound.timers.len(), sound.legs.len());
            for (id, leg) in &sound.legs {
                prop_assert_eq!(*id, leg.id);
                prop_assert!(sound.ports.legs().any(|used| used == *id));
                prop_assert!(sound.timers.contains(&(leg.next_task().0, *id)));
                // Both know of each other.
                if let Some(other) = leg.joined {
                    prop_assert_eq!(sound.legs[&other].joined, Some(*id));
                }
            }
        }
        for leg in [A, B, C] {
            bench.close(leg);
        }
        prop_assert!(bench.is_empty());
    }
}
