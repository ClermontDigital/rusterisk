//! The sound of a call to a line.

use types::limits::{QUIET_BEFORE_ASKING, SILENCE_BEFORE_SENTENCE};

use super::{clips::in_a_row, log::log_of, ways::any_report, *};
use crate::clip::{bytes, recording, silence};

const SECOND: Duration = Duration::from_secs(1);
/// After this long without any packet, a line hears silence.
const GAP: Duration = SECOND;

/// Our address outside.
const PUBLIC: &str = "198.51.100.10";
/// One more that this machine has. Nobody has set it.
const IN_VPN: &str = "10.50.0.2";
/// Of the provider.
const NETWORK: &str = "203.0.113.0/24";
const LINE_IP: &str = "203.0.113.5";
const LINE_AT: &str = "203.0.113.5:9000";
/// Not in it.
const ELSEWHERE_IP: &str = "192.0.2.7";
const ELSEWHERE_AT: &str = "192.0.2.7:9000";
/// Where we never send anything only because a line says so: the office, and other networks that
/// are not on the internet. It is different if the line has them in its list.
const INSIDE: [&str; 9] = [
    B_IP,
    // An office can have phones with addresses on the internet.
    "198.51.100.70",
    "10.1.2.3",
    "::ffff:10.1.2.3",
    "172.16.1.2",
    "100.64.0.1",
    "192.0.0.1",
    "198.18.0.1",
    "fd00::1",
];
/// This machine, and what is no other machine that we could mean. No list helps here.
const NOBODY: [&str; 10] = [
    OFFICE,
    PUBLIC,
    "127.0.0.1",
    "169.254.169.254",
    "224.0.0.1",
    "255.255.255.255",
    "::1",
    "fe80::1",
    "2001::1",
    "2002:cb00:7105::1",
];

fn never() -> impl Iterator<Item = &'static str> {
    INSIDE.into_iter().chain(NOBODY)
}

/// Why this address is of no use where it does not count.
fn why(address: &str) -> Unusable {
    match address == ELSEWHERE_IP || INSIDE.contains(&address) {
        true => Unusable::Unlisted(ip(address).to_canonical()),
        false => Unusable::Malformed,
    }
}

/// A phone that calls a line.
struct Outside {
    bench: Bench,
    sequence: u16,
    /// The addresses that count although they are not in the list of the line, as the exchange has
    /// heard it.
    unlisted: Vec<IpAddr>,
}

impl Outside {
    /// Up to our offer to the line, which comes back as well. The phone has not heard an answer
    /// yet.
    fn begun(is_emergency: bool, inside: bool, public: Option<&str>) -> (Self, String) {
        Self::begun_in(NETWORK, is_emergency, inside, public)
    }

    /// The same with a line whose list has this network.
    fn begun_in(
        network: &str,
        is_emergency: bool,
        inside: bool,
        public: Option<&str>,
    ) -> (Self, String) {
        let mut bench = Bench::new([10000, 10002]);
        bench.sound.public(public.map(ip));
        bench.sound.machine([ip(IN_VPN)]);
        let local = ["192.168.0.0/16", "198.51.100.64/26"];
        bench.sound.local = local.map(|net| net.parse::<Net>().unwrap()).into();
        bench.open(A, A_IP);
        bench.take_offer(A, &sdp(A_IP, 5004, "8 101"));
        let kind = SoundKind::Trunk {
            networks: vec![network.parse().unwrap()],
            emergency: is_emergency,
            inside,
        };
        let leg = B;
        let wait = false;
        assert_eq!(bench.order(SoundOrder::Open { leg, kind, wait }), []);
        let offer = bench.make_offer(B, A);
        bench.join(A, B);
        let sequence = 1000;
        let call = Self {
            bench,
            sequence,
            unlisted: Vec::new(),
        };
        (call, offer)
    }

    /// What the line answers can be used, and the exchange hears so.
    fn answers(&mut self, sdp: &str) {
        let (leg, id) = (B, OURS);
        let events = self.bench.order(take_answer(leg, id, sdp));
        assert_eq!(events[0], SoundEvent::Agreed { leg, id });
        self.hears_of(&events[1..]);
    }

    fn hears_of(&mut self, unlisted: &[SoundEvent]) {
        self.unlisted
            .extend(unlisted.iter().map(|event| match event {
                SoundEvent::Unlisted { leg: B, address } => *address,
                other => panic!("{other:?}"),
            }));
    }

    /// What it answers cannot.
    fn answers_in_vain(&mut self, sdp: &str, why: Unusable) {
        let events = self.bench.order(take_answer(B, OURS, sdp));
        assert_eq!(events, unusable(B, OURS, why), "{sdp}");
    }

    /// The line changes something in the middle of the call, in its offer with this number.
    fn changes(&mut self, n: u32, sdp: &str) {
        assert_eq!(self.bench.order(take_offer(B, their(n), sdp)), []);
        let mut events = self.bench.order(make(B, their(n), Some(A)));
        events.retain(|event| !matches!(event, SoundEvent::Direction { .. }));
        assert!(matches!(events[0], SoundEvent::Ours { leg: B, .. }));
        self.hears_of(&events[1..]);
    }

    /// Where something for the line goes by itself in this time, also reports.
    fn by_itself(&mut self, time: Duration) -> Vec<String> {
        self.bench.now += time;
        let now = self.bench.now();
        self.bench.sound.due(now, &mut self.bench.out);
        // Meanwhile it also says who is quiet.
        self.bench.out.events.clear();
        let mut packets = std::mem::take(&mut self.bench.out.packets);
        packets.retain(|(port, ..)| [10002, 10003].contains(port));
        packets.iter().map(|(_, to, _)| to.to_string()).collect()
    }

    /// The line answers, and wants its sound at port 9000 of this address.
    fn new(is_emergency: bool, address: &str) -> Self {
        let (mut call, _) = Self::begun(is_emergency, false, Some(PUBLIC));
        call.answers(&sdp(address, 9000, "8 101"));
        call.bench.make_answer(A, B);
        call
    }

    /// What the line hears when the phone says something.
    fn says(&mut self) -> Heard {
        self.sequence += 1;
        let timestamp = u32::from(self.sequence) * 160;
        let packet = rtp(8, self.sequence, timestamp, 1, &[1; 160]);
        self.bench.heard(10000, A_AT, &packet)
    }

    /// Where a packet goes that comes from here to the port of the line or of the phone.
    fn passed_on(&mut self, port: u16, from: &str) -> Option<String> {
        self.bench.now += PACKET;
        self.sequence += 1;
        let packet = rtp(8, self.sequence, 0, 1, b"1");
        let out = self.bench.packet(port, from, &packet);
        assert!(out.len() <= 1, "{out:?}");
        out.first().map(|(_, to, _)| to.to_string())
    }

    /// Whether the phone hears what comes from here.
    fn is_heard(&mut self, from: &str) -> bool {
        let to = self.passed_on(10002, from);
        assert!(to.as_deref().is_none_or(|to| to == A_AT));
        to.is_some()
    }

    /// Where the line hears the phone.
    fn to(&mut self) -> Option<String> {
        self.passed_on(10000, A_AT)
    }

    /// The next report for the line.
    fn report(&mut self) -> Packet {
        loop {
            let mut packets = self.bench.report().into_iter();
            if let Some(report) = packets.find(|(port, ..)| *port == 10003) {
                break report;
            }
        }
    }
}

/// Somebody calls on a line, and our answer is on its way. The phone says something, a clip is
/// ordered, time goes by and the leg is closed: nothing goes out to where the line wants its sound.
/// Once it has our answer, it hears everything from there on.
#[test]
fn whoever_calls_on_a_line_hears_nothing_before_it_has_our_answer() {
    let begun = |wait| {
        let mut bench = Bench::new([10000, 10002]);
        bench.sound.public(Some(ip(PUBLIC)));
        let kind = SoundKind::Trunk {
            networks: vec![NETWORK.parse().unwrap()],
            emergency: false,
            inside: false,
        };
        let leg = A;
        assert_eq!(bench.order(SoundOrder::Open { leg, kind, wait }), []);
        bench.take_offer(A, &sdp(LINE_IP, 9000, "8 101"));
        bench.open(B, B_IP);
        bench.make_offer(B, A);
        bench.take_answer(B, &sdp(B_IP, 6000, "8 101"));
        bench.make_answer(A, B);
        bench.join(A, B);
        bench
    };
    // What goes to the line, sound and reports, in this time.
    let goes = |bench: &mut Bench, time: Duration| {
        let until = bench.now + time;
        let mut packets = Vec::new();
        while let Some(at) = bench.sound.next_due().filter(|at| *at <= until) {
            bench.now = at;
            let now = bench.now();
            bench.sound.due(now, &mut bench.out);
            packets.append(&mut bench.out.packets);
        }
        bench.now = until;
        bench.out.events.clear();
        packets.retain(|(port, ..)| [10000, 10001].contains(port));
        packets.len()
    };
    let says = |bench: &mut Bench, n: u16| {
        let packet = rtp(8, n, u32::from(n) * 160, 1, &[1; 160]);
        let heard = bench.packet(10002, B_AT, &packet);
        heard
            .iter()
            .map(|(_, to, _)| to.to_string())
            .collect::<Vec<_>>()
    };
    let clip = || SoundOrder::Play {
        leg: A,
        clips: vec![Clip::Ringing],
        repeat: true,
    };

    // So that the rest of this proves something.
    let mut bench = begun(false);
    assert_eq!(says(&mut bench, 1), [LINE_AT]);
    assert!(goes(&mut bench, 30 * SECOND) > 100);

    let mut bench = begun(true);
    // It is heard, or its first words would be lost.
    let packet = rtp(8, 1, 160, 1, b"1");
    assert_eq!(bench.packet(10000, LINE_AT, &packet).len(), 1);
    for n in 1..=50 {
        assert_eq!(says(&mut bench, n), [""; 0]);
    }
    assert_eq!(goes(&mut bench, 30 * SECOND), 0);
    // The clip waits, and nobody is told that it has begun.
    assert_eq!(bench.order(clip()), []);
    assert_eq!(goes(&mut bench, 30 * SECOND), 0);
    let start = SoundOrder::Start { leg: A };
    let ready = SoundEvent::Ready { leg: A };
    assert_eq!(bench.order(start.clone()), [ready]);
    assert!(goes(&mut bench, SECOND) >= 50);
    assert_eq!(bench.order(SoundOrder::Silence { leg: A }), []);
    assert_eq!(says(&mut bench, 51), [LINE_AT]);
    // It can come again, and changes nothing.
    assert_eq!(bench.order(start), []);
    assert_eq!(says(&mut bench, 52), [LINE_AT]);
    assert!(goes(&mut bench, 30 * SECOND) > 100);

    // Not even a goodbye goes out to somebody who has proved nothing.
    let mut bench = begun(true);
    says(&mut bench, 1);
    assert_eq!(bench.close(A), []);
}

#[test]
fn a_line_is_told_the_address_where_it_reaches_us() {
    for (inside, public, expected) in [
        (false, Some(PUBLIC), PUBLIC),
        (true, Some(PUBLIC), OFFICE),
        (false, None, OFFICE),
    ] {
        let (mut call, offer) = Outside::begun(false, inside, public);
        let connection = format!("c=IN IP4 {expected}");
        assert_eq!(line(&offer, "c="), connection);
        assert!(line(&offer, "o=").ends_with(expected), "{offer}");
        call.answers(&sdp(LINE_IP, 9000, "8"));
        // A phone always knows the address in the office.
        let answer = call.bench.make_answer(A, B);
        assert_eq!(line(&answer, "c="), format!("c=IN IP4 {OFFICE}"));
        // It keeps what it was told.
        call.bench.sound.public(None);
        let offer = call.bench.ours(B, our(1), None);
        assert_eq!(line(&offer, "c="), connection);
    }
}

#[test]
fn a_line_is_heard_from_its_networks_and_nowhere_else() {
    for is_emergency in [false, true] {
        let mut call = Outside::new(is_emergency, LINE_IP);
        // At once, without waiting for its first packet.
        assert_eq!(call.to().unwrap(), LINE_AT);
        for from in [ELSEWHERE_AT, B_AT, A_AT, "198.51.100.10:9000"] {
            assert!(!call.is_heard(from), "{from}");
        }
        assert!(call.is_heard(LINE_AT));
        // A third one in the middle of the call, and another one of the same provider.
        assert!(!call.is_heard(ELSEWHERE_AT));
        assert!(!call.is_heard("203.0.113.6:9000"));
        assert_eq!(call.to().unwrap(), LINE_AT);
    }
}

/// Another one can be there first: a late stream of an older call of this provider, or a forged
/// one.
#[test]
fn the_place_that_a_line_has_named_takes_over_at_any_time() {
    let [stray, its_reports, nobody] = [7000, 7001, 7002].map(|port| format!("{LINE_IP}:{port}"));
    let ringing = sdp(LINE_IP, 9000, "8");
    for is_emergency in [false, true] {
        let (mut call, _) = Outside::begun(is_emergency, false, Some(PUBLIC));
        call.answers(&ringing);
        // Two seconds of it.
        for _ in 0..100 {
            assert!(call.is_heard(&stray));
            call.bench.packet(10003, &its_reports, &any_report());
        }
        assert_eq!(call.to().unwrap(), stray);
        assert_eq!(call.report().1.to_string(), its_reports);
        // Now somebody answers, and the line says the same as when it rang.
        call.answers(&ringing);
        call.bench.make_answer(A, B);
        assert!(!call.is_heard(&nobody));
        assert!(call.is_heard(LINE_AT));
        assert_eq!(call.to().unwrap(), LINE_AT);
        assert!(!call.is_heard(&stray));
        let reports = format!("{LINE_IP}:9001");
        call.bench.packet(10003, &reports, &any_report());
        call.bench.packet(10003, &its_reports, &any_report());
        assert_eq!(call.report().1.to_string(), reports);
    }
}

/// The list of an ordinary line has to be right.
#[test]
fn an_address_outside_of_its_networks_gets_no_sound() {
    let (mut call, _) = Outside::begun(false, false, Some(PUBLIC));
    call.answers_in_vain(&sdp(ELSEWHERE_IP, 9000, "8"), why(ELSEWHERE_IP));
    assert!(!call.is_heard(ELSEWHERE_AT));
    call.answers(&sdp(LINE_IP, 9000, "8"));
    call.bench.make_answer(A, B);

    // It cannot move there later either. Both hear each other as before.
    let others = never().chain([ELSEWHERE_IP, "sound.example"]);
    for (n, address) in (0..).zip(others) {
        let offer = take_offer(B, their(n), &sdp(address, 9000, "8"));
        let events = call.bench.order(offer);
        assert_eq!(events, unusable(B, their(n), why(address)));
        // The exchange can have asked for our answer before it heard so.
        let asks = make(B, their(n), Some(A));
        assert_eq!(call.bench.order(asks), [], "{address}");
        assert_eq!(call.to().unwrap(), LINE_AT, "{address}");
        assert!(call.is_heard(LINE_AT), "{address}");
        assert!(!call.is_heard(ELSEWHERE_AT), "{address}");
    }
    // This is only a hold.
    for (n, address, expected) in [(90, "0.0.0.0", None), (91, LINE_IP, Some(LINE_AT))] {
        call.changes(n, &sdp(address, 9000, "8"));
        assert_eq!(call.to().as_deref(), expected);
    }
}

#[test]
fn in_a_call_for_help_the_address_that_a_line_names_counts_as_well() {
    let mut call = Outside::new(true, ELSEWHERE_IP);
    assert_eq!(call.to().unwrap(), ELSEWHERE_AT);
    assert!(!call.is_heard("192.0.2.8:9000"));
    assert!(call.is_heard(ELSEWHERE_AT));
    assert!(!call.is_heard(LINE_AT));

    // It names one and sends from another one.
    let mut call = Outside::new(true, ELSEWHERE_IP);
    assert!(call.is_heard("203.0.113.6:7000"));
    assert_eq!(call.to().unwrap(), "203.0.113.6:7000");
}

/// Such as an adapter in the office, or a provider with a connection of its own to us.
#[test]
fn a_line_can_be_in_a_private_network_that_is_in_its_list() {
    for is_emergency in [false, true] {
        for (network, address) in [
            ("192.168.1.0/24", "192.168.1.12"),
            ("192.168.1.12/32", "192.168.1.12"),
            ("10.0.0.0/8", "10.1.2.3"),
            ("100.64.0.0/10", "100.64.0.1"),
            ("fd00::/8", "fd00::9"),
        ] {
            let (mut call, _) = Outside::begun_in(network, is_emergency, true, Some(PUBLIC));
            let there = SocketAddr::new(ip(address), 9000).to_string();
            assert!(call.is_heard(&there), "{address}");
            call.answers(&sdp(address, 9000, "8"));
            call.bench.make_answer(A, B);
            assert_eq!(call.to().as_ref(), Some(&there), "{address}");
            assert!(call.is_heard(&there), "{address}");
        }
    }
}

/// Somebody can have written down a whole office, or every address that there is.
#[test]
fn no_list_brings_the_sound_of_a_line_to_this_machine_or_to_nobody() {
    let everything = "0.0.0.0/0";
    for is_emergency in [false, true] {
        for (network, address) in [
            ("192.168.1.0/24", OFFICE),
            ("198.51.100.0/24", PUBLIC),
            (everything, "0.1.2.3"),
            (everything, "127.0.0.1"),
            (everything, "169.254.169.254"),
            (everything, "224.0.0.1"),
            (everything, "255.255.255.255"),
            ("::/0", "::1"),
            ("::/0", "fe80::1"),
            ("::/0", "ff02::1"),
        ] {
            let (mut call, _) = Outside::begun_in(network, is_emergency, true, Some(PUBLIC));
            let there = SocketAddr::new(ip(address), 9000).to_string();
            assert!(!call.is_heard(&there), "{address}");
            call.answers_in_vain(&sdp(address, 9000, "8"), Unusable::Malformed);
            assert_eq!(call.to(), None, "{address}");
            assert!(!call.is_heard(&there), "{address}");
        }
    }
}

/// One of them can be in the network of the provider, and it can come during a call.
#[test]
fn no_line_is_at_any_address_of_this_machine() {
    let there = |address: &str| format!("{address}:9000");
    let malformed = Unusable::Malformed;
    for is_emergency in [false, true] {
        let begun = |network| Outside::begun_in(network, is_emergency, false, Some(PUBLIC)).0;
        let mut call = begun("10.50.0.0/24");
        call.answers_in_vain(&sdp(IN_VPN, 9000, "8"), malformed);
        let new = "10.50.0.3";
        call.bench.sound.machine([IN_VPN, new].map(ip));
        for ours in [IN_VPN, new] {
            call.answers_in_vain(&sdp(ours, 9000, "8"), malformed);
            assert!(!call.is_heard(&there(ours)), "{ours}");
        }
        let theirs = "10.50.0.7";
        call.answers(&sdp(theirs, 9000, "8"));
        call.bench.make_answer(A, B);
        assert_eq!(call.to(), Some(there(theirs)));
        assert!(call.is_heard(&there(theirs)));

        // The two that are set count in any case, also when the public one is another one now.
        for (set, public) in [(OFFICE, PUBLIC), (PUBLIC, PUBLIC), (LINE_IP, LINE_IP)] {
            let mut call = begun("0.0.0.0/0");
            call.bench.sound.public(Some(ip(public)));
            for ours in [set, IN_VPN] {
                call.answers_in_vain(&sdp(ours, 9000, "8"), malformed);
            }
            call.bench.sound.machine([]);
            call.answers_in_vain(&sdp(set, 9000, "8"), malformed);
            call.answers(&sdp(IN_VPN, 9000, "8"));
        }
    }
}

/// Whoever answers a call must not be able to aim our sound at somebody else in the office, or at
/// this machine. And a line that hears nobody is no help, so the call goes on to the next one.
#[test]
fn an_answer_that_names_no_place_for_sound_is_of_no_use() {
    for is_emergency in [false, true] {
        for address in never().chain(["0.0.0.0", "sound.example"]) {
            let (mut call, _) = Outside::begun(is_emergency, false, Some(PUBLIC));
            call.answers_in_vain(&sdp(address, 9000, "8"), why(address));
            assert_eq!(call.to(), None, "{address}");
            if let Ok(address) = address.parse() {
                let there = SocketAddr::new(address, 9000).to_string();
                assert!(!call.is_heard(&there), "{address}");
            }
            assert_eq!(call.by_itself(SECOND * 20), [""; 0], "{address}");
        }
        let (mut call, _) = Outside::begun(is_emergency, false, Some(PUBLIC));
        let nowhere = sdp(LINE_IP, 9000, "8").replace("c=IN IP4 203.0.113.5\r\n", "");
        call.answers_in_vain(&nowhere, Unusable::Malformed);
        call.answers_in_vain(&sdp(LINE_IP, 0, "8"), Unusable::NoCommonCodec);
        assert_eq!(call.to(), None);
    }
}

/// Whoever has answered a call for help and is heard already must not lose it because of that.
#[test]
fn in_a_call_for_help_a_line_that_is_heard_already_can_name_any_address() {
    for is_emergency in [false, true] {
        for address in ["10.1.2.3", "sound.example"] {
            let (mut call, _) = Outside::begun(is_emergency, false, Some(PUBLIC));
            assert!(call.is_heard(LINE_AT));
            let answer = sdp(address, 9002, "8");
            if !is_emergency {
                call.answers_in_vain(&answer, why(address));
                assert_eq!(call.to(), None);
                continue;
            }
            // Nobody can hear the caller at this one.
            call.answers_in_vain(&sdp("0.0.0.0", 9000, "8"), Unusable::Malformed);
            call.answers(&answer);
            call.bench.make_answer(A, B);
            assert_eq!(call.to().as_deref(), Some(LINE_AT), "{address}");
            assert!(call.is_heard(LINE_AT), "{address}");
            assert!(!call.is_heard("10.1.2.3:9002"), "{address}");

            // The same if until now only its own word has said that it is there.
            let (mut call, _) = Outside::begun(true, false, Some(PUBLIC));
            call.answers(&sdp(ELSEWHERE_IP, 9000, "8"));
            assert!(call.is_heard(ELSEWHERE_AT));
            call.answers(&answer);
            call.bench.make_answer(A, B);
            assert!(call.is_heard(ELSEWHERE_AT), "{address}");
            assert_eq!(call.to().as_deref(), Some(ELSEWHERE_AT), "{address}");
        }
    }
}

/// It could also name one of these later. Then its sound stays where it is.
#[test]
fn a_line_that_moves_to_such_an_address_gets_no_sound_there() {
    let mut call = Outside::new(true, LINE_IP);
    for (n, address) in (0..).zip(never()) {
        call.changes(n, &sdp(address, 9000, "8"));
        assert_eq!(call.to().as_deref(), Some(LINE_AT), "{address}");
        let there = SocketAddr::new(ip(address), 9000).to_string();
        assert!(!call.is_heard(&there), "{address}");
        let mut by_itself = call.by_itself(SECOND * 20);
        by_itself.sort();
        by_itself.dedup();
        assert_eq!(by_itself, [LINE_AT, "203.0.113.5:9001"], "{address}");
        assert!(call.is_heard(LINE_AT), "{address}");
        assert_eq!(call.to().as_deref(), Some(LINE_AT), "{address}");
    }
}

/// Our sound still goes there, and whoever calls for help hears the line as before. It can also
/// hold the call like that, and play something meanwhile.
#[test]
fn a_line_is_heard_where_it_was_until_it_names_a_place_that_counts() {
    for address in ["10.1.2.3", "0.0.0.0", "sound.example"] {
        for has_spoken in [false, true] {
            let mut call = Outside::new(true, ELSEWHERE_IP);
            if has_spoken {
                assert!(call.is_heard(ELSEWHERE_AT));
            }
            // It can also say so twice.
            for n in 0..2 {
                call.changes(n, &sdp(address, 9000, "8"));
                assert!(call.is_heard(ELSEWHERE_AT), "{address}");
                assert!(!call.is_heard("10.1.2.3:9000"), "{address}");
                assert!(!call.is_heard("192.0.2.8:9000"), "{address}");
            }
            call.changes(2, &sdp(LINE_IP, 9000, "8"));
            assert!(!call.is_heard(ELSEWHERE_AT), "{address}");
            assert!(call.is_heard(LINE_AT), "{address}");
            assert_eq!(call.to().as_deref(), Some(LINE_AT), "{address}");
        }
    }
    // Sound from another place that counts says where it is now.
    let mut call = Outside::new(true, ELSEWHERE_IP);
    call.changes(0, &sdp("10.1.2.3", 9000, "8"));
    assert_eq!(call.to().as_deref(), Some(ELSEWHERE_AT));
    assert!(call.is_heard(LINE_AT));
    assert_eq!(call.to().as_deref(), Some(LINE_AT));
    assert!(!call.is_heard(ELSEWHERE_AT));
}

/// This is how somebody finds out that the networks of a line are not complete, also if the call
/// has worked.
#[test]
fn the_log_names_an_address_that_is_not_in_the_networks_of_a_line() {
    let is_named = |lines: Vec<String>, address: &str, is_used: bool| {
        let [line] = lines.as_slice() else {
            panic!("{lines:?}");
        };
        let expected = format!(" address={address} is_used={is_used} ");
        assert!(line.contains(&expected), "{line}");
    };
    let lines = log_of(|| {
        let (mut call, _) = Outside::begun(false, false, Some(PUBLIC));
        call.answers_in_vain(&sdp(ELSEWHERE_IP, 9000, "8"), why(ELSEWHERE_IP));
    });
    is_named(lines, ELSEWHERE_IP, false);
    let lines = log_of(|| {
        Outside::new(true, ELSEWHERE_IP);
    });
    is_named(lines, ELSEWHERE_IP, true);
    let lines = log_of(|| Outside::new(true, LINE_IP).changes(0, &sdp("10.1.2.3", 9000, "8")));
    is_named(lines, "10.1.2.3", false);
    // A phone needs no list, and with 0.0.0.0 a line only holds the call.
    let lines = log_of(|| {
        let mut call = Outside::new(false, LINE_IP);
        call.changes(0, &sdp("0.0.0.0", 9000, "8"));
        let phone = sdp("192.0.2.77", 5004, "8");
        assert_eq!(call.bench.order(take_offer(A, their(1), &phone)), []);
        call.bench.ours(A, their(1), Some(B));
    });
    assert_eq!(lines, [""; 0]);
}

/// The exchange can tell somebody as well. In every other call it hears of the address because the
/// line is of no use with it.
#[test]
fn the_exchange_hears_of_an_address_that_only_a_call_for_help_can_use() {
    let mut call = Outside::new(true, ELSEWHERE_IP);
    assert_eq!(call.unlisted, [ip(ELSEWHERE_IP)]);
    // The line answers again, with the same.
    call.answers(&sdp(ELSEWHERE_IP, 9000, "8 101"));
    assert_eq!(call.unlisted.len(), 1);
    // Later it moves. Of these, the last one counts, and nothing is wrong with the first one.
    let places = [LINE_IP, "10.1.2.3", "0.0.0.0", "192.0.2.8"];
    for (n, address) in (0..).zip(places) {
        call.changes(n, &sdp(address, 9000, "8"));
    }
    assert_eq!(call.unlisted, [ELSEWHERE_IP, "192.0.2.8"].map(ip));
}

/// A line can say so again and again, and that must not push out what else is in the log.
#[test]
fn such_addresses_do_not_fill_the_log() {
    let lines = log_of(|| {
        let mut call = Outside::new(false, LINE_IP);
        for n in 0..1000 {
            let offer = take_offer(B, their(n), &sdp(ELSEWHERE_IP, 9000, "8"));
            call.bench.order(offer);
            // So all of them take a bit more than 10 s.
            call.bench.now += Duration::from_millis(11);
        }
    });
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains(" unsaid=0 "), "{lines:?}");
    assert!(lines[1].contains(" unsaid=909 "), "{lines:?}");
}

/// Such as a recording of the provider, or the tone while it rings.
#[test]
fn a_line_is_heard_before_it_has_answered() {
    for is_emergency in [false, true] {
        let (mut call, _) = Outside::begun(is_emergency, false, Some(PUBLIC));
        assert!(call.is_heard(LINE_AT));
        assert!(!call.is_heard(ELSEWHERE_AT));
        assert_eq!(call.to(), None);
        // It can answer from another machine.
        call.answers(&sdp("203.0.113.6", 9002, "8"));
        assert_eq!(call.to().unwrap(), "203.0.113.6:9002");
        assert!(call.is_heard("203.0.113.6:9002"));
        assert!(!call.is_heard(LINE_AT));
    }
}

/// A line can answer twice: before somebody is there, and then. What was agreed first holds if the
/// second answer is of no use.
#[test]
fn each_answer_of_a_line_can_be_used_or_not() {
    let useless = sdp("203.0.113.7", 9004, "18");
    for is_emergency in [false, true] {
        let (mut call, _) = Outside::begun(is_emergency, false, Some(PUBLIC));
        call.answers(&sdp(LINE_IP, 9000, "8"));
        call.answers(&sdp("203.0.113.6", 9002, "8"));
        for (answer, why) in [
            (useless.as_str(), Unusable::NoCommonCodec),
            ("hello", Unusable::Malformed),
        ] {
            call.answers_in_vain(answer, why);
            assert_eq!(call.to().unwrap(), "203.0.113.6:9002");
        }
        // It can still say it better.
        call.answers(&sdp(LINE_IP, 9000, "8"));
        assert_eq!(call.to().unwrap(), LINE_AT);
    }
}

/// Whoever has answered must not lose the call because of what the line said before that.
#[test]
fn our_offer_to_a_line_stays_open_until_an_answer_can_be_used() {
    let (codec, malformed) = (Unusable::NoCommonCodec, Unusable::Malformed);
    let useless = [
        (sdp(LINE_IP, 9000, "18"), codec),
        (sdp(LINE_IP, 0, "8"), codec),
        (sdp("10.1.2.3", 9000, "8"), why("10.1.2.3")),
        ("hello".to_owned(), malformed),
    ];
    for is_emergency in [false, true] {
        for (first, why) in &useless {
            let (mut call, _) = Outside::begun(is_emergency, false, Some(PUBLIC));
            for (again, why_again) in [(first, why), (&useless[0].0, &codec)] {
                call.answers_in_vain(again, *why_again);
                // Nobody is connected with that, but a tone of the line can be heard.
                assert_eq!(call.to(), None);
                assert_eq!(call.bench.listen(SECOND), []);
                assert!(call.is_heard(LINE_AT));
            }
            call.answers(&sdp("203.0.113.6", 9002, "8"));
            assert_eq!(call.to().unwrap(), "203.0.113.6:9002");
        }
        // Later nothing waits for a better answer. What was agreed holds, and the next round can
        // begin at once.
        let mut call = Outside::new(is_emergency, LINE_IP);
        for n in 1..4 {
            let (leg, id) = (B, our(n));
            call.bench.ours(leg, id, None);
            let (useless, why) = &useless[n as usize];
            let events = call.bench.order(take_answer(leg, id, useless));
            assert_eq!(events, unusable(leg, id, *why));
            assert_eq!(call.to().unwrap(), LINE_AT);
        }
    }
    // The exchange can also take the offer back.
    let (mut call, _) = Outside::begun(true, false, Some(PUBLIC));
    call.answers_in_vain(&useless[0].0, codec);
    let (leg, id) = (B, OURS);
    assert_eq!(call.bench.order(SoundOrder::Withdraw { leg, id }), []);
    call.bench.ours(leg, our(1), Some(A));
}

/// A line that calls without an offer gets ours with our answer, and says once what it makes of
/// it. If that is of no use, the round is over, unlike our first offer to a line that we call. So
/// the next round can begin.
#[test]
fn an_offer_that_a_line_asked_for_does_not_stay_open() {
    let mut bench = Bench::new([10000, 10002]);
    bench.sound.public(Some(ip(PUBLIC)));
    let kind = SoundKind::Trunk {
        networks: vec![NETWORK.parse().unwrap()],
        emergency: false,
        inside: false,
    };
    let (leg, wait) = (A, true);
    assert_eq!(bench.order(SoundOrder::Open { leg, kind, wait }), []);
    bench.open(B, B_IP);
    bench.make_offer(B, A);
    bench.take_answer(B, &sdp(B_IP, 6000, "8 101"));
    bench.late_offer(A, their(0), B);
    let events = bench.order(take_answer(A, their(0), "hello"));
    assert_eq!(events, unusable(A, their(0), Unusable::Malformed));

    let id = our(0);
    bench.ours(A, id, Some(B));
    let events = bench.order(take_answer(A, id, &sdp(LINE_IP, 9000, "8")));
    assert_eq!(events[0], SoundEvent::Agreed { leg: A, id });
}

/// Later both sides can change something as well.
#[test]
fn an_answer_of_a_line_is_agreed_in_each_round_and_one_of_a_phone_in_none() {
    let mut call = Outside::new(false, LINE_IP);
    let (leg, id) = (B, our(1));
    call.bench.ours(leg, id, None);
    let line = sdp(LINE_IP, 9002, "8");
    let events = call.bench.order(take_answer(leg, id, &line));
    assert_eq!(events, [SoundEvent::Agreed { leg, id }]);
    // Now it asks, and the answer is ours.
    assert_eq!(call.bench.order(take_offer(leg, their(0), &line)), []);
    call.bench.ours(leg, their(0), Some(A));

    call.bench.ours(A, our(0), None);
    let phone = sdp(A_IP, 5004, "8");
    assert_eq!(call.bench.order(take_answer(A, our(0), &phone)), []);
}

/// Then the phone sends its tones as sound, and the line hears them like that. It is asked for this
/// once, and not as long as the line only holds the call.
#[test]
fn a_phone_gives_up_its_keys_when_the_line_goes_on_without_them() {
    let mut call = Outside::new(true, LINE_IP);
    let hold = "a=sendonly\r\n";
    for (n, more, is_asked) in [(0, hold, false), (1, "", true), (2, "", false)] {
        let offer = sdp(LINE_IP, 9000, "8") + more;
        assert_eq!(call.bench.order(take_offer(B, their(n), &offer)), []);
        let (leg, id) = (A, our(n));
        if is_asked {
            let offer = call.bench.ours(leg, id, Some(B));
            assert_eq!(line(&offer, "m="), "m=audio 10000 RTP/AVP 8 0");
            let answer = take_answer(leg, id, &sdp(A_IP, 5004, "8 101"));
            assert_eq!(call.bench.order(answer), []);
        } else {
            let events = call.bench.order(make(leg, id, Some(B)));
            assert_eq!(events, [SoundEvent::NoNews { leg, id }]);
        }
        call.bench.ours(B, their(n), Some(A));
    }
}

/// The other way round nobody needs that, and a provider that gets a new offer can hang up.
#[test]
fn a_line_is_not_asked_when_the_phone_goes_on_without_keys() {
    for is_emergency in [false, true] {
        let mut call = Outside::new(is_emergency, LINE_IP);
        for (n, more) in [(1, "a=sendonly\r\n"), (2, "")] {
            let offer = sdp(A_IP, 5004, "8") + more;
            assert_eq!(call.bench.order(take_offer(A, their(n), &offer)), []);
            let (leg, id) = (B, our(n));
            let events = call.bench.order(make(leg, id, Some(A)));
            assert_eq!(events, [SoundEvent::NoNews { leg, id }], "{more}");
            call.bench.ours(A, their(n), Some(B));
        }
        assert_eq!(call.to().unwrap(), LINE_AT);
    }
}

/// Of what is sent to the line. The first one comes after a pause of this length.
fn after_a_pause(heard: &[Heard], last: &Heard, pause: Duration) {
    let first = &heard[0];
    let passed = first.timestamp.wrapping_sub(last.timestamp);
    assert_eq!(passed as usize, bytes(pause));
    assert_eq!(first.sequence, last.sequence.wrapping_add(1));
    assert_eq!(first.source, last.source);
    assert!(first.marker);
    in_a_row(heard);
}

/// So a firewall in front of us lets in what comes from the line, also if the phone is muted.
#[test]
fn a_line_hears_silence_until_the_phone_says_something() {
    for (formats, more, number, silent, length) in [
        ("8 101", "", 8, 0xd5, 160),
        ("0", "a=ptime:30\r\n", 0, 0xfe, 240),
    ] {
        for is_emergency in [false, true] {
            let (mut call, _) = Outside::begun(is_emergency, false, Some(PUBLIC));
            assert_eq!(call.bench.listen(SECOND), []);
            call.answers(&(sdp(LINE_IP, 9000, formats) + more));
            // At once, and before the phone has our answer.
            assert_eq!(call.bench.sound.next_due(), Some(call.bench.now));
            let mut heard = call.bench.listen(SECOND * 2);
            call.bench.make_answer(A, B);
            heard.extend(call.bench.listen(SECOND));
            let first = &heard[0];
            assert!(first.marker);
            assert_eq!((first.port, first.to.as_str()), (10002, LINE_AT));
            assert_eq!((first.number, first.sound.len()), (number, length));
            let sound = in_a_row(&heard);
            assert!(sound.len() >= bytes(SECOND * 3));
            assert!(sound.iter().all(|byte| *byte == silent));

            let last = heard.last().unwrap();
            let real = call.says();
            let passed = real.timestamp.wrapping_sub(last.timestamp);
            assert_eq!(passed as usize, length);
            assert_eq!(real.sequence, last.sequence.wrapping_add(1));
            assert_eq!((real.source, real.marker), (last.source.clone(), true));
            assert_eq!(call.bench.listen(GAP), []);
        }
    }
}

/// Whoever presses a key is there.
#[test]
fn a_key_stops_the_silence_as_well() {
    for is_emergency in [false, true] {
        let mut call = Outside::new(is_emergency, LINE_IP);
        assert!(!call.bench.listen(SECOND).is_empty());
        let key = rtp(101, 1000, 0, 1, &[5, 0x0a, 0, 160]);
        assert_eq!(call.bench.heard(10000, A_AT, &key).number, 101);
        assert_eq!(call.bench.listen(GAP), []);
        assert!(!call.bench.listen(GAP).is_empty());
    }
}

#[test]
fn a_line_gets_reports_before_the_phone_has_said_anything() {
    let mut call = Outside::new(false, LINE_IP);
    let (_, to, report) = call.report();
    assert_eq!(to.to_string(), "203.0.113.5:9001");
    // It says how much we have sent.
    assert_eq!(report[1], 200);
}

/// It is not where it was, and behind the last port there is none for reports.
#[test]
fn a_line_that_names_no_port_for_reports_gets_none() {
    let mut call = Outside::new(false, LINE_IP);
    call.says();
    assert_eq!(call.report().1.to_string(), "203.0.113.5:9001");
    call.changes(0, &sdp("203.0.113.6", 65535, "8"));
    let to: BTreeSet<String> = (0..30).flat_map(|_| call.by_itself(SECOND)).collect();
    assert_eq!(Vec::from_iter(to), ["203.0.113.6:65535"]);
}

/// On Wi-Fi some come like that. The line hears them as they were said, and not behind silence that
/// we have put there meanwhile.
#[test]
fn packets_that_come_late_and_all_at_once_go_out_as_they_are() {
    let mut call = Outside::new(true, LINE_IP);
    call.bench.listen(SECOND);
    let mut heard = vec![call.says()];
    for _ in 0..10 {
        assert_eq!(call.bench.listen(Duration::from_millis(300)), []);
        heard.extend((0..15).map(|_| call.says()));
    }
    assert_eq!(in_a_row(&heard).len(), bytes(SECOND * 3 + PACKET));
}

/// Whoever answers a call to 000 must not think that nobody is there any more, and some providers
/// end a call in which nothing comes for five minutes.
#[test]
fn a_line_never_hears_nothing_for_long() {
    for is_emergency in [false, true] {
        let mut call = Outside::new(is_emergency, LINE_IP);
        let mut last = call.says();
        // It says nothing for a while, such as with silence left out.
        for time in [SECOND, SECOND * 2, GAP + PACKET] {
            assert_eq!(call.bench.listen(GAP), []);
            let heard = call.bench.listen(time);
            assert_eq!(heard.len() as u128, time.as_millis() / PACKET.as_millis());
            after_a_pause(&heard, &last, GAP);
            last = call.says();
            let before = heard.last().unwrap();
            assert_eq!(last.sequence, before.sequence.wrapping_add(1));
            assert_eq!(last.timestamp, before.timestamp.wrapping_add(160));
        }
        // The phone holds the call.
        let hold = sdp(A_IP, 5004, "8") + "a=inactive\r\n";
        let events = call.bench.order(take_offer(A, their(1), &hold));
        assert_eq!(events, []);
        call.bench.ours(A, their(1), Some(B));
        assert_eq!(call.bench.listen(GAP), []);
        after_a_pause(&call.bench.listen(QUIET_BEFORE_ASKING * 10), &last, GAP);
        // That is no sign of life of the phone.
        let mut events = call.bench.out.events.iter();
        assert!(events.any(|event| matches!(event, SoundEvent::Quiet { leg, .. } if *leg == A)));
    }
}

#[test]
fn a_line_that_holds_the_call_hears_nothing() {
    for is_emergency in [false, true] {
        let mut call = Outside::new(is_emergency, LINE_IP);
        for (n, more, hears) in [(0, "a=sendonly\r\n", false), (1, "", true)] {
            call.changes(n, &(sdp(LINE_IP, 9000, "8") + more));
            let heard = call.bench.listen(SECOND * 2);
            assert_eq!(!heard.is_empty(), hears, "{more}");
        }
        // The old way to say it, in its answer to us.
        for (n, address, hears) in [(1, "0.0.0.0", false), (2, LINE_IP, true)] {
            let (leg, id) = (B, our(n));
            call.bench.ours(leg, id, None);
            let answer = take_answer(leg, id, &sdp(address, 9000, "8"));
            let agreed = SoundEvent::Agreed { leg, id };
            let expected = [agreed, direction(leg, true, hears)];
            assert_eq!(call.bench.order(answer), expected);
            assert_eq!(!call.bench.listen(SECOND * 2).is_empty(), hears);
        }
    }
}

#[test]
fn a_clip_comes_before_silence() {
    let mut call = Outside::new(true, LINE_IP);
    let leg = B;
    call.bench.listen(SECOND);
    let ringing = SoundOrder::Play {
        leg,
        clips: vec![Clip::Ringing],
        repeat: true,
    };
    assert_eq!(call.bench.order(ringing), [SoundEvent::Ready { leg }]);
    let heard = in_a_row(&call.bench.listen(SECOND));
    let (ringing, _) = recording(Clip::Ringing).unwrap();
    let (before, heard) = heard.split_at(bytes(SILENCE_BEFORE_SENTENCE));
    assert_eq!(before, silence(SILENCE_BEFORE_SENTENCE));
    assert!(ringing.starts_with(heard));

    assert_eq!(call.bench.order(SoundOrder::Silence { leg }), []);
    let heard = in_a_row(&call.bench.listen(GAP + SECOND));
    assert!(heard.len() >= bytes(SECOND));
    assert!(heard.iter().all(|byte| *byte == 0xd5));
}
