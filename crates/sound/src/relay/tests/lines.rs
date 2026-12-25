//! The sound of a call to a line.

use super::*;

/// Our address outside.
const PUBLIC: &str = "198.51.100.10";
/// Of the provider.
const NETWORK: &str = "203.0.113.0/24";
const LINE_IP: &str = "203.0.113.5";
const LINE_AT: &str = "203.0.113.5:9000";
/// Not in it.
const ELSEWHERE_IP: &str = "192.0.2.7";
const ELSEWHERE_AT: &str = "192.0.2.7:9000";

/// A phone that calls a line.
struct Outside {
    bench: Bench,
    sequence: u16,
}

impl Outside {
    /// Up to our offer to the line, which comes back as well. The phone has not heard an answer
    /// yet.
    fn begun(is_emergency: bool, inside: bool, public: Option<&str>) -> (Self, String) {
        let mut bench = Bench::new([10000, 10002]);
        bench.sound.public(public.map(ip));
        bench.open(A, A_IP);
        bench.take_offer(A, &sdp(A_IP, 5004, "8 101"));
        let kind = SoundKind::Trunk {
            networks: vec![NETWORK.parse().unwrap()],
            emergency: is_emergency,
            inside,
        };
        let leg = B;
        let wait = false;
        assert_eq!(bench.order(SoundOrder::Open { leg, kind, wait }), []);
        let offer = bench.make_offer(B, A);
        bench.join(A, B);
        let sequence = 1000;
        (Self { bench, sequence }, offer)
    }

    /// The line answers, and wants its sound at port 9000 of this address.
    fn new(is_emergency: bool, address: &str) -> Self {
        let (mut call, _) = Self::begun(is_emergency, false, Some(PUBLIC));
        call.bench.take_answer(B, &sdp(address, 9000, "8 101"));
        call.bench.make_answer(A, B);
        call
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
        call.bench.take_answer(B, &sdp(LINE_IP, 9000, "8"));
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

/// The list of an ordinary line has to be right. Until sound comes from there, nobody knows where
/// it should go.
#[test]
fn an_address_outside_of_its_networks_gets_no_sound() {
    let mut call = Outside::new(false, ELSEWHERE_IP);
    assert_eq!(call.to(), None);
    assert!(!call.is_heard(ELSEWHERE_AT));
    assert!(call.is_heard(LINE_AT));
    assert_eq!(call.to().unwrap(), LINE_AT);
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

/// Whoever answers a call must not be able to aim our sound at somebody else in the office, or at
/// this machine.
#[test]
fn some_addresses_get_no_sound_whoever_names_them() {
    for address in [
        OFFICE,
        PUBLIC,
        B_IP,
        "10.1.2.3",
        "172.16.1.2",
        "127.0.0.1",
        "169.254.169.254",
        "100.64.0.1",
        "224.0.0.1",
        "255.255.255.255",
        "::1",
        "fe80::1",
        "fd00::1",
        "::ffff:10.1.2.3",
    ] {
        let mut call = Outside::new(true, address);
        assert_eq!(call.to(), None, "{address}");
        let there = SocketAddr::new(ip(address), 9000).to_string();
        assert!(!call.is_heard(&there), "{address}");
        // No report goes there either.
        call.bench.now += Duration::from_secs(10);
        let now = call.bench.now();
        call.bench.sound.due(now, &mut call.bench.out);
        let reports = std::mem::take(&mut call.bench.out.packets);
        assert!(reports.iter().all(|(port, ..)| *port == 10001), "{address}");
        // The call is not lost.
        assert!(call.is_heard(LINE_AT), "{address}");
        assert_eq!(call.to().as_deref(), Some(LINE_AT), "{address}");
    }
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
        let answer = sdp("203.0.113.6", 9002, "8");
        call.bench.take_answer(B, &answer);
        assert_eq!(call.to().unwrap(), "203.0.113.6:9002");
        assert!(call.is_heard("203.0.113.6:9002"));
        assert!(!call.is_heard(LINE_AT));
    }
}
