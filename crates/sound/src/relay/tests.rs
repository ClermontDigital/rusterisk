use std::net::{IpAddr, SocketAddr};

use proptest::prelude::*;
use types::{Clip, Lane, Maker, OfferId, Repeatable, Side, Timestamp, Unusable, limits::SDP_BYTES};

use super::*;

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
        let settings = Settings {
            office: ip(OFFICE),
            local: vec!["192.168.0.0/16".parse().unwrap()],
            ports: ports.into_iter().collect(),
        };
        Self {
            sound: Sound::new(settings, Box::new(Repeatable::new(1))),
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
        assert_eq!(self.out.events, []);
        std::mem::take(&mut self.out.packets)
    }

    /// The same for one that somebody hears.
    fn heard(&mut self, port: u16, from: &str, packet: &[u8]) -> Heard {
        let out = self.packet(port, from, packet);
        let [(port, to, packet)] = out.as_slice() else {
            panic!("{out:?}");
        };
        Heard {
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
        self.open(A, A_IP);
        self.take_offer(A, &sdp(A_IP, 5004, offer));
        self.open(B, B_IP);
        let offer = self.make_offer(B, A);
        self.take_answer(B, &sdp(B_IP, 6000, answer));
        let answer = self.make_answer(A, B);
        self.join(A, B);
        (offer, answer)
    }

    fn is_empty(&self) -> bool {
        let sound = &self.sound;
        sound.legs.is_empty() && sound.reports.is_empty() && sound.ports.used.is_empty()
    }
}

#[derive(Debug, PartialEq, Eq)]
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

fn line<'a>(text: &'a str, start: &str) -> &'a str {
    let mut lines = text.lines();
    lines.find(|line| line.starts_with(start)).unwrap()
}

/// The session and which version of it this is.
fn version(sdp: &str) -> (String, u32) {
    let words: Vec<&str> = line(sdp, "o=").split(' ').collect();
    (words[1].to_owned(), words[2].parse().unwrap())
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
    // B prefers A-law, so A sends that. B may send both, and A has offered both.
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8");
    assert_eq!(bench.heard(10002, B_AT, &rtp(8, 1, 0, 1, b"1")).number, 8);
    assert_eq!(bench.heard(10002, B_AT, &rtp(0, 2, 0, 1, b"2")).number, 0);
}

#[test]
fn nobody_is_asked_for_what_the_other_cannot_do() {
    let mut bench = Bench::new([10000, 10002]);
    let (offer, answer) = bench.call("8 18", "0 8 101");
    assert_eq!(line(&offer, "m="), "m=audio 10002 RTP/AVP 8");
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8");
    // B said more than it was asked. A cannot do that.
    assert_eq!(bench.packet(10002, B_AT, &rtp(0, 1, 0, 1, b"1")), []);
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

#[test]
fn on_hold_and_back() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    let hold = sdp(A_IP, 5004, "8") + "a=sendonly\r\n";
    let back = sdp(A_IP, 5004, "8");
    let hears = |bench: &mut Bench| {
        bench.now += PACKET;
        bench.spoken += 1;
        let packet = rtp(8, bench.spoken, 0, 1, b"1");
        !bench.packet(10002, B_AT, &packet).is_empty()
    };
    // Many times, in rounds of the phone and in our own.
    for n in 1..=500 {
        let events = bench.order(take_offer(A, their(n), &hold));
        assert_eq!((events, hears(&mut bench)), (vec![], true));
        let events = bench.order(make(A, their(n), Some(B)));
        assert!(matches!(events[0], SoundEvent::Ours { .. }));
        assert_eq!(events[1..], [direction(A, true, false)]);
        assert!(!hears(&mut bench));

        bench.ours(A, our(n), Some(B));
        let events = bench.order(take_answer(A, our(n), &back));
        assert_eq!(events, [direction(A, true, true)]);
        bench.hear_each_other(5004, 6000);
    }
    // One that fails says nothing, and one that is taken back says how it is again.
    let failed = bench.order(take_offer(A, their(501), "a=inactive"));
    assert_eq!(failed, unusable(A, their(501), Unusable::Malformed));
    bench.order(take_offer(A, their(502), &hold));
    assert_eq!(bench.order(make(A, their(502), Some(B))).len(), 2);
    let (leg, id) = (A, their(502));
    let events = bench.order(SoundOrder::Withdraw { leg, id });
    assert_eq!(events, [direction(A, true, true)]);
    // The same again is nothing new.
    bench.order(take_offer(A, their(503), &back));
    assert_eq!(bench.order(make(A, their(503), Some(B))).len(), 1);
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
    // Another phone was faster. It prefers something else, but can do this too.
    assert_eq!(bench.make_answer(A, C), early);
    // And one that cannot. This is a new version.
    let other = bench.make_answer(A, d);
    assert_eq!(line(&other, "m="), "m=audio 10000 RTP/AVP 8");
    let (session, before) = version(&early);
    assert_eq!(version(&other), (session, before + 1));
}

#[test]
fn a_second_answer_counts() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("0 8", "0");
    let mut sequence = 0;
    let mut hears = |bench: &mut Bench, number| {
        sequence += 1;
        let out = bench.packet(10000, A_AT, &rtp(number, sequence, 0, 1, b"1"));
        out.first().map(|(_, to, _)| to.port())
    };
    bench.heard(10002, "192.168.1.30:7000", &rtp(0, 1, 0, 1, b"1"));
    // The same again changes nothing.
    bench.take_answer(B, &sdp(B_IP, 6000, "0"));
    assert_eq!(hears(&mut bench, 0), Some(7000));
    assert_eq!(hears(&mut bench, 8), None);
    // Another port: what we knew of the last one is worth nothing.
    bench.take_answer(B, &sdp(B_IP, 6002, "8"));
    assert_eq!(hears(&mut bench, 0), None);
    assert_eq!(hears(&mut bench, 8), Some(6002));
}

#[test]
fn a_new_round_counts_when_both_have_agreed() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8 0", "8 0");
    let numbers = |bench: &mut Bench, a: &str, b: &str| {
        let mut heard = Vec::new();
        for number in [8, 0] {
            for (port, from) in [(10000, a), (10002, b)] {
                bench.spoken += 1;
                let out = bench.packet(port, from, &rtp(number, bench.spoken, 0, 1, b"1"));
                heard.extend(out.iter().map(|(_, to, it)| (to.to_string(), it[1] & 0x7f)));
            }
        }
        heard
    };
    let to = |to: &str, number| (to.to_owned(), number);
    let before = [to(B_AT, 8), to(A_AT, 8), to(B_AT, 0), to(A_AT, 0)];
    assert_eq!(numbers(&mut bench, A_AT, B_AT), before);

    // A wants something else. Until it has our answer, all goes on as before.
    let offer = sdp(A_IP, 5006, "0");
    assert_eq!(bench.order(take_offer(A, their(1), &offer)), []);
    assert_eq!(numbers(&mut bench, A_AT, B_AT), before);
    let answer = bench.ours(A, their(1), Some(B));
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 0");
    let a_at = "192.168.1.20:5006";
    let after = [to(B_AT, 8), to(B_AT, 0), to(a_at, 0)];
    assert_eq!(numbers(&mut bench, a_at, B_AT), after);

    // The same from our side.
    let offer = bench.ours(B, our(1), Some(A));
    assert_eq!(line(&offer, "m="), "m=audio 10002 RTP/AVP 0");
    assert_eq!(numbers(&mut bench, a_at, B_AT), after);
    let answer = sdp(B_IP, 6002, "0");
    assert_eq!(bench.order(take_answer(B, our(1), &answer)), []);
    let b_at = "192.168.1.30:6002";
    assert_eq!(numbers(&mut bench, a_at, b_at), [to(b_at, 0), to(a_at, 0)]);
}

#[test]
fn a_round_that_fails_leaves_what_was_agreed() {
    let malformed = |leg, id| unusable(leg, id, Unusable::Malformed);
    let no_codec = |leg, id| unusable(leg, id, Unusable::NoCommonCodec);
    let withdraw = |leg, id| SoundOrder::Withdraw { leg, id };
    let good = sdp(A_IP, 7000, "8");
    for how in 0..10 {
        let mut bench = Bench::new([10000, 10002]);
        bench.call("8", "8 0");
        bench.hear_each_other(5004, 6000);
        // Twice, because the second time what was agreed has already come back once.
        for n in [1, 2] {
            let (theirs, ours) = (their(n), our(n));
            match how {
                0 => {
                    assert_eq!(bench.order(take_offer(A, theirs, &good)), []);
                    assert_eq!(bench.order(withdraw(A, theirs)), []);
                }
                // They took back their offer when our answer was already on its way.
                1 => {
                    assert_eq!(bench.order(take_offer(A, theirs, &good)), []);
                    bench.ours(A, theirs, Some(B));
                    assert_eq!(bench.order(withdraw(A, theirs)), []);
                }
                2 => {
                    bench.ours(A, ours, Some(B));
                    assert_eq!(bench.order(withdraw(A, ours)), []);
                }
                3 => {
                    let events = bench.order(take_offer(A, theirs, "hello"));
                    assert_eq!(events, malformed(A, theirs));
                }
                // B cannot do that.
                4 => {
                    let offer = sdp(A_IP, 7000, "0");
                    assert_eq!(bench.order(take_offer(A, theirs, &offer)), []);
                    let events = bench.order(make(A, theirs, Some(B)));
                    assert_eq!(events, no_codec(A, theirs));
                }
                5 => {
                    bench.ours(A, ours, Some(B));
                    let events = bench.order(take_answer(A, ours, "hello"));
                    assert_eq!(events, malformed(A, ours));
                }
                6 => {
                    bench.ours(A, ours, Some(B));
                    let events = bench.order(take_answer(A, ours, &sdp(A_IP, 7000, "18")));
                    assert_eq!(events, no_codec(A, ours));
                }
                // They wanted our offer.
                7 => {
                    bench.late_offer(A, theirs, B);
                    let events = bench.order(take_answer(A, theirs, "hello"));
                    assert_eq!(events, malformed(A, theirs));
                }
                8 => {
                    bench.late_offer(A, theirs, B);
                    assert_eq!(bench.order(withdraw(A, theirs)), []);
                }
                // There was never such a round.
                _ => assert_eq!(bench.order(withdraw(A, theirs)), []),
            }
            bench.hear_each_other(5004, 6000);
        }
        // The next round is as good as any.
        assert_eq!(bench.order(take_offer(A, their(3), &good)), [], "{how}");
        bench.ours(A, their(3), Some(B));
        bench.hear_each_other(7000, 6000);
    }
}

/// A phone can call without saying anything about its sound. Then it answers in its ACK.
#[test]
fn a_phone_that_wants_our_offer() {
    let mut bench = Bench::new([10000, 10002]);
    bench.open(A, A_IP);
    bench.open(B, B_IP);
    bench.ours(B, OURS, None);
    bench.take_answer(B, &sdp(B_IP, 6000, "8 101"));
    let first = bench.late_offer(A, THEIRS, B);
    assert_eq!(line(&first, "m="), "m=audio 10000 RTP/AVP 8 101");
    assert_eq!(line(&first, "a=send"), "a=sendrecv");
    bench.join(A, B);
    assert_eq!(bench.packet(10002, B_AT, &rtp(8, 1, 0, 1, b"1")), []);
    // The numbers are those of our offer. What it has besides does not count.
    let answer = sdp(A_IP, 5004, "8 0");
    assert_eq!(bench.order(take_answer(A, THEIRS, &answer)), []);
    bench.hear_each_other(5004, 6000);
    bench.spoken += 1;
    let packet = rtp(0, bench.spoken, 0, 1, b"1");
    assert_eq!(bench.packet(10002, B_AT, &packet), []);

    // The same again later. Until it has answered, all goes on as before.
    assert_eq!(bench.late_offer(A, their(1), B), first);
    bench.hear_each_other(5004, 6000);
    let hold = sdp(A_IP, 5006, "8") + "a=sendonly\r\n";
    let events = bench.order(take_answer(A, their(1), &hold));
    assert_eq!(events, [direction(A, true, false)]);
    bench.spoken += 1;
    let packet = rtp(8, bench.spoken, 0, 1, b"1");
    assert_eq!(bench.heard(10000, "192.168.1.20:5006", &packet).to, B_AT);
    // And back the usual way.
    let events = bench.order(take_offer(A, their(2), &sdp(A_IP, 5006, "8")));
    assert_eq!(events, []);
    let answer = bench.ours(A, their(2), Some(B));
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8");
    bench.hear_each_other(5006, 6000);
}

#[test]
fn the_first_order_of_a_round_decides_who_offers() {
    let text = sdp(A_IP, 5004, "8");
    let (leg, like) = (A, None);
    for id in [their(0), their(1)] {
        let make_offer = SoundOrder::MakeOffer { leg, id, like };
        let make_answer = SoundOrder::MakeAnswer { leg, id, like };
        let take_offer = take_offer(A, id, &text);
        let take_answer = take_answer(A, id, &text);
        for (right, wrong) in [
            (
                [&make_offer, &take_answer],
                [&make_offer, &take_offer, &make_answer],
            ),
            (
                [&take_offer, &make_answer],
                [&take_offer, &make_offer, &take_answer],
            ),
        ] {
            // In the middle of the round, and when it is over.
            for (done, wrong) in [1, 2].iter().flat_map(|done| wrong.map(|wrong| (*done, wrong))) {
                let mut bench = Bench::new([10000]);
                bench.open(A, A_IP);
                if id.n == 1 {
                    bench.take_offer(A, &text);
                    bench.ours(A, THEIRS, None);
                }
                for order in &right[..done] {
                    let events = bench.order((*order).clone());
                    assert!(!events.contains(&SoundEvent::Failed { leg }));
                }
                let events = bench.order(wrong.clone());
                assert_eq!(events, [SoundEvent::Failed { leg }], "{right:?} {wrong:?}");
            }
        }
    }
}

#[test]
fn a_first_round_that_fails_leaves_nothing() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    bench.order(SoundOrder::Withdraw { leg: B, id: OURS });
    let packet = rtp(8, 1, 0, 1, b"1");
    assert_eq!(bench.packet(10000, A_AT, &packet), []);
    assert_eq!(bench.packet(10002, B_AT, &packet), []);
    // It can begin again.
    bench.ours(B, our(1), Some(A));
    let answer = sdp(B_IP, 6002, "8");
    assert_eq!(bench.order(take_answer(B, our(1), &answer)), []);
    bench.hear_each_other(5004, 6002);
}

/// The phone may use new numbers as soon as it has our offer. Its answer can come after that.
#[test]
fn sound_can_be_faster_than_the_answer() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("0", "0");
    bench.order(take_offer(A, their(1), &sdp(A_IP, 5004, "0 8")));
    bench.ours(A, their(1), Some(B));
    // B has never been asked for the second one before.
    let offer = bench.ours(B, our(1), Some(A));
    assert_eq!(line(&offer, "m="), "m=audio 10002 RTP/AVP 0 8");
    assert_eq!(bench.heard(10002, B_AT, &rtp(8, 1, 0, 1, b"1")).number, 8);
}

#[test]
fn what_we_say_has_a_new_version_when_it_changes() {
    let mut bench = Bench::new([10000, 10002]);
    let (_, first) = bench.call("8 0", "8 0");
    let mut n = 0;
    let mut answer = |bench: &mut Bench, more: &str| {
        n += 1;
        let offer = sdp(A_IP, 5004, "8 0") + more;
        assert_eq!(bench.order(take_offer(A, their(n), &offer)), []);
        bench.ours(A, their(n), Some(B))
    };
    // Phones ask from time to time whether we are still here.
    assert_eq!(answer(&mut bench, ""), first);
    // On hold and back. The codecs stay the same.
    let hold = answer(&mut bench, "a=sendonly\r\n");
    assert_eq!(line(&hold, "a=recvonly"), "a=recvonly");
    let back = answer(&mut bench, "");
    let (session, one) = version(&first);
    assert_eq!(version(&hold), (session.clone(), one + 1));
    assert_eq!(version(&back), (session.clone(), one + 2));
    // Our own offer counts as well, also if nothing comes of it.
    let offer = bench.ours(A, our(0), Some(B));
    assert_eq!(version(&offer), (session.clone(), one + 3));
    bench.order(SoundOrder::Withdraw { leg: A, id: our(0) });
    assert_eq!(version(&answer(&mut bench, "")), (session, one + 4));
}

#[test]
fn the_codec_stays_in_later_rounds() {
    let mut bench = Bench::new([10000, 10002]);
    let (_, answer) = bench.call("0 8", "8 0");
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8");
    // By the order of the offer it would be the other one.
    bench.order(take_offer(A, their(1), &sdp(A_IP, 5004, "0 8")));
    let answer = bench.ours(A, their(1), None);
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8");
    // Also what the phone has chosen itself.
    bench.ours(A, our(0), None);
    bench.order(take_answer(A, our(0), &sdp(A_IP, 5004, "0")));
    bench.order(take_offer(A, their(2), &sdp(A_IP, 5004, "8 0")));
    let answer = bench.ours(A, their(2), None);
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 0");
}

#[test]
fn phones_that_do_not_fit() {
    let mut bench = Bench::new([10000, 10002, 10004]);
    let no_codec = Unusable::NoCommonCodec;
    bench.open(A, A_IP);
    let events = bench.order(take_offer(A, THEIRS, "hello"));
    assert_eq!(events, unusable(A, THEIRS, Unusable::Malformed));
    let events = bench.order(take_offer(A, their(1), &sdp(A_IP, 5004, "18")));
    assert_eq!(events, unusable(A, their(1), no_codec));
    let good = sdp(A_IP, 5004, "0");
    assert_eq!(bench.order(take_offer(A, their(2), &good)), []);

    bench.open(B, B_IP);
    bench.make_offer(B, A);
    let events = bench.order(take_answer(B, OURS, &sdp(B_IP, 6000, "8 101")));
    assert_eq!(events, unusable(B, OURS, no_codec));

    // Two that have both called us, and that have nothing in common.
    bench.open(C, C_IP);
    bench.take_offer(C, &sdp(C_IP, 6000, "8"));
    let events = bench.order(make(C, THEIRS, Some(A)));
    assert_eq!(events, unusable(C, THEIRS, no_codec));
    // Nobody has failed. All three are there until they are closed.
    assert_eq!(bench.sound.legs.len(), 3);
}

#[test]
fn an_answer_that_would_be_too_long() {
    let mut bench = Bench::new([10000]);
    bench.open(A, A_IP);
    let mut text = sdp(A_IP, 5004, "8");
    while text.len() + 8 <= SDP_BYTES {
        text += "m=a 1 b\n";
    }
    bench.take_offer(A, &text);
    let events = bench.order(make(A, THEIRS, None));
    assert_eq!(events, unusable(A, THEIRS, Unusable::Malformed));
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
    let take_offer = |id| take_offer(A, id, &sdp);
    let take_answer = |id| take_answer(A, id, &sdp);
    let (leg, like) = (A, None);
    let make_offer = |id| SoundOrder::MakeOffer { leg, id, like };
    let make_answer = |id| SoundOrder::MakeAnswer { leg, id, like };
    let withdraw = |id| SoundOrder::Withdraw { leg, id };
    let later = |id| OfferId { n: 1, ..id };
    let play = SoundOrder::Play {
        leg: A,
        clips: vec![Clip::Hold],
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
        // What comes in later stages.
        (vec![], play),
        (vec![], SoundOrder::Silence { leg: A }),
        (vec![], SoundOrder::Apart { leg: A }),
        (vec![], SoundOrder::Start { leg: A }),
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
        assert!(bench.sound.legs.is_empty() && bench.sound.reports.is_empty());
        assert_eq!(bench.sound.ports.free, []);
        if !matches!(order, SoundOrder::Open { .. }) {
            assert_eq!(bench.order(order), []);
        }
        assert_eq!(bench.close(A), []);
        assert_eq!(bench.sound.ports.free, [10000]);
    }
}

#[test]
fn only_desk_phones_work_yet() {
    let signed_in_from = ip(A_IP);
    let trunk = SoundKind::Trunk {
        networks: vec!["192.168.0.0/16".parse().unwrap()],
        emergency: true,
    };
    for (kind, wait) in [
        (SoundKind::App, false),
        (trunk, false),
        (SoundKind::Desk { signed_in_from }, true),
    ] {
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
    bench.order(SoundOrder::Silence { leg: A });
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
fn legs_that_only_one_side_knows() {
    let mut bench = Bench::new([10000, 10002, 10004]);
    let failed = |leg| SoundEvent::Failed { leg };
    let check = |legs: &[LegId]| SoundOrder::Check {
        lane: Lane::Ordinary,
        legs: legs.to_vec(),
    };
    let emergency = numbered(Lane::Emergency, 1);
    bench.call("8", "8");
    bench.open(emergency, C_IP);
    // We have lost one that the exchange still has.
    assert_eq!(bench.order(check(&[A, C, B])), [failed(C)]);
    // After five seconds it must know all of ours.
    bench.now += KNOWN_AFTER;
    assert_eq!(bench.order(check(&[])), []);
    bench.hear_each_other(5004, 6000);
    assert_eq!(bench.order(check(&[B, A])), []);
    bench.hear_each_other(5004, 6000);

    assert_eq!(bench.out.packets, []);
    assert_eq!(bench.order(check(&[A])), []);
    let goodbye = std::mem::take(&mut bench.out.packets);
    assert_eq!((goodbye[0].0, goodbye.len()), (10003, 1));
    assert_eq!(bench.sound.legs[&A].joined, None);
    assert_eq!(bench.sound.ports.free, [10002]);

    // One that has failed only has its port. The exchange may have missed that.
    bench.order(SoundOrder::Silence { leg: A });
    assert_eq!(bench.order(check(&[A])), [failed(A)]);
    assert_eq!(bench.order(check(&[])), []);
    assert_eq!(bench.sound.ports.free, [10002, 10000]);

    // Emergency calls have a list of their own.
    assert!(bench.sound.legs.contains_key(&emergency));
    let (lane, legs) = (Lane::Emergency, vec![]);
    assert_eq!(bench.order(SoundOrder::Check { lane, legs }), []);
    assert!(bench.is_empty());
}

/// Two phones that have both called us, and hear each other.
fn join_callers(bench: &mut Bench, callers: [(LegId, &str); 2]) {
    for (leg, address) in callers {
        bench.open(leg, address);
        bench.take_offer(leg, &sdp(address, 6000, "8"));
        bench.ours(leg, THEIRS, None);
    }
    bench.join(callers[0].0, callers[1].0);
}

#[test]
fn a_panic_ends_one_call() {
    let mut bench = Bench::new([10000, 10002, 10004, 10006]);
    let failed = |leg| SoundEvent::Failed { leg };
    bench.call("8", "8");
    let d = leg(Maker::Exchange, 3);
    join_callers(&mut bench, [(C, C_IP), (d, "192.168.1.50")]);
    bench.hear_each_other(5004, 6000);

    // What was there before the step stays, and nothing of the step itself.
    let packet: Packet = (10004, C_AT.parse().unwrap(), vec![1]);
    let ready = SoundEvent::Ready { leg: C };
    bench.out.packets.push(packet.clone());
    bench.out.events.push(ready.clone());
    let Bench { sound, out, .. } = &mut bench;
    let done = sound.step::<()>(A, Some(B), out, |a, b, out| {
        a.joined = Some(C);
        b.unwrap().report_at = Duration::MAX;
        out.packets.push((10000, A_AT.parse().unwrap(), vec![2]));
        out.events.push(SoundEvent::Ready { leg: A });
        panic!("on purpose");
    });
    assert_eq!(done, None);
    assert_eq!(std::mem::take(&mut bench.out.packets), [packet]);
    let events = std::mem::take(&mut bench.out.events);
    assert_eq!(events, [ready, failed(A), failed(B)]);

    // Nothing is left of them but their ports.
    assert_eq!((bench.sound.legs.len(), bench.sound.reports.len()), (2, 2));
    let sound = rtp(8, 9000, 0, 1, b"1");
    assert_eq!(bench.packet(10000, A_AT, &sound), []);
    assert_eq!(bench.packet(10002, B_AT, &sound), []);
    assert_eq!(bench.sound.ports.free, []);
    assert_eq!((bench.close(A), bench.close(B)), (vec![], vec![]));
    assert_eq!(bench.sound.ports.free, [10000, 10002]);
    // The other call does not notice.
    let to = bench.heard(10004, C_AT, &sound).to;
    assert_eq!(to, "192.168.1.50:6000");
    assert_eq!(bench.heard(10006, &to, &sound).to, C_AT);
}

#[test]
fn a_panic_about_one_phone_leaves_the_other_one_alone() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    bench.hear_each_other(5004, 6000);
    let Bench { sound, out, .. } = &mut bench;
    let done = sound.step::<()>(A, None, out, |_, _, _| panic!("on purpose"));
    assert_eq!(done, None);
    let events = std::mem::take(&mut bench.out.events);
    assert_eq!(events, [SoundEvent::Failed { leg: A }]);
    assert_eq!(bench.sound.legs[&B].joined, None);
    assert_eq!(bench.packet(10002, B_AT, &rtp(8, 9000, 0, 1, b"1")), []);
}

#[test]
fn a_fault_that_was_ordered() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    let (leg, clips, repeat) = (B, vec![], false);
    let fault = SoundOrder::Play { leg, clips, repeat };
    let failed = [B, A].map(|leg| SoundEvent::Failed { leg });
    assert_eq!(bench.order(fault.clone()), failed);
    assert_eq!(bench.order(fault), []);
}

#[test]
fn an_emergency_call_goes_on_after_a_panic() {
    let mut bench = Bench::new([10000, 10002]);
    let [caller, trunk] = [1, 2].map(|n| numbered(Lane::Emergency, n));
    join_callers(&mut bench, [(caller, A_IP), (trunk, B_IP)]);
    bench.hear_each_other(6000, 6000);
    let Bench { sound, out, .. } = &mut bench;
    let done = sound.step::<()>(caller, Some(trunk), out, |_, _, out| {
        out.events.push(SoundEvent::Ready { leg: caller });
        panic!("on purpose");
    });
    assert_eq!(done, None);
    assert_eq!(bench.out, Out::default());
    bench.hear_each_other(6000, 6000);

    // A round is over, as if the phone had said something that we cannot use.
    let offer = Sdp::new(sdp(A_IP, 7000, "8")).unwrap();
    let id = their(1);
    let Bench { sound, out, .. } = &mut bench;
    sound.round(caller, id, Some(trunk), out, |leg, _| {
        leg.take_offer(id, &offer).unwrap();
        leg.make_answer(id, None).unwrap();
        panic!("on purpose");
    });
    let events = std::mem::take(&mut bench.out.events);
    assert_eq!(events, unusable(caller, id, Unusable::Malformed));
    bench.hear_each_other(6000, 6000);
    bench.report();
    assert_eq!(bench.sound.reports.len(), 2);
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
    (0..20u8, leg.clone(), leg, id, formats, more).prop_map(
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
                18 => SoundOrder::Play {
                    leg,
                    clips: vec![],
                    repeat: false,
                },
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
            for (port, to, _) in std::mem::take(&mut bench.out.packets) {
                prop_assert_eq!(to.ip(), ip(A_IP));
                prop_assert!((10000..10006).contains(&port));
            }
            let sound = &bench.sound;
            prop_assert_eq!(sound.ports.free.len() + sound.ports.used.len(), 3);
            prop_assert_eq!(sound.reports.len(), sound.legs.len());
            for (id, leg) in &sound.legs {
                prop_assert_eq!(*id, leg.id);
                prop_assert!(sound.ports.legs().any(|used| used == *id));
                prop_assert!(sound.reports.contains(&(leg.report_at, *id)));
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

/// What happens next in the rounds of a leg.
#[derive(Debug, Clone, Copy)]
enum Turn {
    /// The phone offers something, or answers our offer. It names this port, and a router makes
    /// it look like the second one.
    Good(u16, u16),
    /// The same, but we have no codec in common.
    Bad,
    /// We offer something, or answer the phone.
    Ours,
    /// The same, but the phone has asked for our offer.
    Late,
    Withdraw,
}

/// What a leg should be like.
struct Model {
    leg: LegId,
    address: &'static str,
    /// The port that the phone sends from.
    agreed: u16,
    /// With the next one, if the phone has made the offer.
    open: Option<(OfferId, Option<u16>)>,
    rounds: u32,
}

impl Model {
    fn turn(&mut self, bench: &mut Bench, other: LegId, turn: Turn) {
        let text = match turn {
            Turn::Good(port, _) => sdp(self.address, port, "8"),
            _ => sdp(self.address, 7000, "18"),
        };
        let named = match turn {
            Turn::Good(_, port) => Some(port),
            _ => None,
        };
        let is_theirs = matches!(turn, Turn::Good(..) | Turn::Bad | Turn::Late);
        let id = self.open.map_or_else(
            || {
                self.rounds += 1;
                let by = if is_theirs { Side::Them } else { Side::Us };
                OfferId { by, n: self.rounds }
            },
            |(id, _)| id,
        );
        let (leg, like) = (self.leg, Some(other));
        let order = match (turn, self.open) {
            (Turn::Withdraw, _) => SoundOrder::Withdraw { leg, id },
            (Turn::Ours | Turn::Late, None) => SoundOrder::MakeOffer { leg, id, like },
            (_, None) => take_offer(leg, id, &text),
            // Only one of the two can be next in a round.
            (_, Some((_, Some(_)))) => SoundOrder::MakeAnswer { leg, id, like },
            (Turn::Ours | Turn::Late, Some(_)) => return,
            (_, Some(_)) => take_answer(leg, id, &text),
        };
        let events = bench.order(order.clone());
        match order {
            SoundOrder::Withdraw { .. } => {
                assert_eq!(events, []);
                self.open = None;
            }
            SoundOrder::MakeOffer { .. } => {
                assert!(matches!(events[..], [SoundEvent::Ours { .. }]));
                self.open = Some((id, None));
            }
            SoundOrder::MakeAnswer { .. } => {
                assert!(matches!(events[..], [SoundEvent::Ours { .. }]));
                self.agreed = self.open.take().unwrap().1.unwrap();
            }
            _ if named.is_none() => {
                assert_eq!(events, unusable(self.leg, id, Unusable::NoCommonCodec));
                self.open = None;
            }
            SoundOrder::TakeOffer { .. } => {
                assert_eq!(events, []);
                self.open = Some((id, named));
            }
            _ => {
                assert_eq!(events, []);
                self.agreed = named.unwrap();
                self.open = None;
            }
        }
    }
}

proptest! {
    /// Sound goes on in every moment, and always by what was agreed last.
    #[test]
    fn rounds_that_succeed_and_fail(turns in prop::collection::vec((any::<bool>(), prop_oneof![
        3 => (prop::sample::select(vec![7000, 7002, 7004]), prop::sample::select(vec![0, 1000]))
            .prop_map(|(port, more)| Turn::Good(port, port + more)),
        1 => Just(Turn::Bad),
        2 => Just(Turn::Ours),
        1 => Just(Turn::Late),
        1 => Just(Turn::Withdraw),
    ]), 1..60)) {
        let mut bench = Bench::new([10000, 10002]);
        bench.call("8", "8");
        let model = |leg, address, agreed| Model { leg, address, agreed, open: None, rounds: 0 };
        let (mut a, mut b) = (model(A, A_IP, 5004), model(B, B_IP, 6000));
        for (is_a, turn) in turns {
            if is_a {
                a.turn(&mut bench, B, turn);
            } else {
                b.turn(&mut bench, A, turn);
            }
            // Before the first packet of a round nobody can know about the router.
            bench.packet(10002, &format!("{B_IP}:{}", b.agreed), &rtp(8, 1, 0, 2, b""));
            bench.hear_each_other(a.agreed, b.agreed);
        }
    }
}
