//! Where sound may come from, and where it goes.

use super::*;

/// B behind a router that has changed its port.
const ROUTED: &str = "192.168.1.30:7000";

/// Two phones in a call, and what each of them hears of the other.
struct Pair {
    bench: Bench,
    /// The rounds of B so far.
    rounds: u32,
    sequence: u16,
}

impl Pair {
    fn new() -> Self {
        let mut bench = Bench::new([10000, 10002]);
        bench.call("8", "8");
        let rounds = 0;
        let sequence = 1000;
        Self {
            bench,
            rounds,
            sequence,
        }
    }

    /// The same with another address in the SDP of B.
    fn with(address: &str) -> Self {
        let mut pair = Self::new();
        pair.round(false, address, 6000);
        pair
    }

    /// Whether A hears a packet that comes to B's port from here.
    fn is_heard(&mut self, from: &str) -> bool {
        self.is_heard_after(PACKET, from)
    }

    fn is_heard_after(&mut self, pause: Duration, from: &str) -> bool {
        self.bench.now += pause;
        self.sequence += 1;
        let packet = rtp(8, self.sequence, 0, 1, b"1");
        let out = self.bench.packet(10002, from, &packet);
        assert!(out.iter().all(|(_, to, _)| to.to_string() == A_AT));
        !out.is_empty()
    }

    /// Where the sound of A goes.
    fn to(&mut self) -> String {
        self.sequence += 1;
        let packet = rtp(8, self.sequence, 0, 1, b"1");
        self.bench.heard(10000, A_AT, &packet).to
    }

    /// Another round with B, in which it names this place.
    fn round(&mut self, is_ours: bool, address: &str, port: u16) {
        self.rounds += 1;
        let text = sdp(address, port, "8");
        if is_ours {
            let id = our(self.rounds);
            self.bench.ours(B, id, None);
            assert_eq!(self.bench.order(take_answer(B, id, &text)), []);
        } else {
            let id = their(self.rounds);
            assert_eq!(self.bench.order(take_offer(B, id, &text)), []);
            self.bench.ours(B, id, Some(A));
        }
    }

    /// Where the next reports for B go.
    fn reports_to(&mut self) -> String {
        loop {
            let reports = self.bench.report().into_iter();
            let mut to_b = reports.filter(|(port, ..)| *port == 10003);
            if let Some((_, to, _)) = to_b.next() {
                return to.to_string();
            }
        }
    }
}

/// Where our next reports go, of both phones.
fn all_reports_to(pair: &mut Pair) -> Vec<String> {
    let reports = (0..6).flat_map(|_| pair.bench.report());
    let all: BTreeSet<String> = reports.map(|(_, to, _)| to.to_string()).collect();
    all.into_iter().collect()
}

/// A report of a phone that has heard nothing.
pub fn any_report() -> Vec<u8> {
    let mut report = vec![0x80, 200, 0, 6];
    report.resize(28, 0);
    report
}

#[test]
fn every_round_finds_the_phone_again() {
    for is_ours in [false, true] {
        let mut pair = Pair::new();
        assert!(pair.is_heard(ROUTED));
        pair.bench.packet(10003, "192.168.1.30:7001", &any_report());
        assert_eq!(pair.to(), ROUTED);
        assert_eq!(pair.reports_to(), "192.168.1.30:7001");
        // It names the same port. The router may have forgotten the old one.
        pair.round(is_ours, B_IP, 6000);
        assert_eq!(pair.to(), B_AT);
        assert_eq!(pair.reports_to(), "192.168.1.30:6001");
        assert!(pair.is_heard("192.168.1.30:7004"));
        pair.bench.packet(10003, "192.168.1.30:7005", &any_report());
        assert_eq!(pair.to(), "192.168.1.30:7004");
        assert_eq!(pair.reports_to(), "192.168.1.30:7005");
        assert!(!pair.is_heard(ROUTED));
    }
}

#[test]
fn a_port_that_the_phone_has_left_says_nothing_about_the_new_one() {
    for (is_ours, old, new) in [
        (false, B_AT, "192.168.1.30:6002"),
        (true, B_AT, "192.168.1.30:6002"),
        // Behind a router.
        (false, ROUTED, "192.168.1.30:7002"),
        (false, ROUTED, "192.168.1.30:6002"),
    ] {
        for has_spoken in [true, false] {
            let mut pair = Pair::new();
            if has_spoken {
                assert!(pair.is_heard(old));
            } else if old == ROUTED {
                // Nobody can know.
                continue;
            }
            pair.round(is_ours, B_IP, 6002);
            // It does not have our answer yet, or the packet was slow.
            assert!(pair.is_heard(old), "{old}");
            assert_eq!(pair.to(), "192.168.1.30:6002");
            assert!(pair.is_heard(new));
            assert_eq!(pair.to(), new);
            assert!(!pair.is_heard(old));
        }
    }
    // The phone names the port that the old one looked like, so now it is the right one.
    let mut pair = Pair::new();
    assert!(pair.is_heard(ROUTED));
    pair.round(false, B_IP, 7000);
    assert!(pair.is_heard(ROUTED));
    assert!(!pair.is_heard("192.168.1.30:7002"));
    assert_eq!(pair.to(), ROUTED);
}

/// Such as one from the last call at this port, or a forged one.
#[test]
fn a_stray_packet_does_not_lock_the_phone_out() {
    let mut pair = Pair::new();
    assert!(pair.is_heard(ROUTED));
    // Only the port that it has named is better than the first one.
    assert!(!pair.is_heard("192.168.1.30:7002"));
    assert_eq!(pair.to(), ROUTED);
    assert!(pair.is_heard(B_AT));
    assert_eq!(pair.to(), B_AT);
    assert!(!pair.is_heard(ROUTED));

    // The port is enough. Some phones write an address that is not theirs.
    let mut pair = Pair::with("192.168.1.31");
    assert!(pair.is_heard(ROUTED));
    assert!(pair.is_heard(B_AT));
    assert_eq!(pair.to(), B_AT);
}

/// Behind a router, the port that a phone has named can be the one of somebody else.
#[test]
fn nobody_takes_the_sound_away_later() {
    for (packets, is_late) in [(49, false), (50, true), (300, true)] {
        let mut pair = Pair::new();
        for _ in 0..packets {
            assert!(pair.is_heard(ROUTED));
        }
        assert_eq!(pair.is_heard(B_AT), !is_late, "{packets}");
        assert_eq!(pair.to(), if is_late { ROUTED } else { B_AT });
    }
}

/// Whoever sends a second of sound all at once is not surer than the first packet.
#[test]
fn many_packets_at_once_do_not_take_the_place_of_the_phone() {
    for (pause, packets, is_sure) in [
        (Duration::ZERO, 50, false),
        (Duration::ZERO, 140, false),
        (Duration::from_millis(19), 50, false),
        (Duration::from_millis(20), 50, true),
        // Such as one packet now and then that keeps the way open.
        (Duration::from_secs(1), 49, false),
    ] {
        let mut pair = Pair::new();
        for _ in 0..packets {
            assert!(pair.is_heard_after(pause, ROUTED));
        }
        let is_phone_heard = pair.is_heard_after(pause, B_AT);
        assert_eq!(is_phone_heard, !is_sure, "{packets} with {pause:?}");
        assert_eq!(pair.to(), if is_sure { ROUTED } else { B_AT });
    }
}

#[test]
fn a_phone_whose_sound_has_an_address_of_its_own() {
    let own = "192.168.1.31";
    let own_at = "192.168.1.31:6000";
    let mut pair = Pair::with(own);
    // Nothing goes there until something has come from there.
    assert_eq!(pair.to(), B_AT);
    assert_eq!(pair.reports_to(), "192.168.1.30:6001");
    assert!(!pair.is_heard("192.168.1.32:6000"));
    assert!(pair.is_heard(own_at));
    assert_eq!(pair.to(), own_at);
    assert_eq!(pair.reports_to(), "192.168.1.31:6001");
    pair.bench.packet(10003, "192.168.1.31:7001", &any_report());
    assert_eq!(pair.reports_to(), "192.168.1.31:7001");
    assert!(!pair.is_heard(B_AT));

    // Any port, as with the other address.
    let mut pair = Pair::with("::ffff:192.168.1.31");
    assert!(pair.is_heard("192.168.1.31:7000"));
    assert_eq!(pair.to(), "192.168.1.31:7000");

    // The exact place fits better than the port alone, and not the other way round.
    let mut pair = Pair::with(own);
    assert!(pair.is_heard(B_AT));
    assert!(pair.is_heard(own_at));
    assert!(!pair.is_heard(B_AT));
    assert_eq!(pair.to(), own_at);
}

/// Behind the last port there is none for reports. That says nothing about a place that the phone
/// has named before, and nothing may go there as long as nothing has come from there.
#[test]
fn a_phone_that_names_no_port_for_reports_gets_none() {
    let own = "192.168.1.31";
    for is_ours in [false, true] {
        for has_reported in [false, true] {
            let mut pair = Pair::with(own);
            if has_reported {
                // Without any sound there is nothing to report.
                assert_eq!(pair.to(), B_AT);
                pair.bench.packet(10003, "192.168.1.31:6001", &any_report());
                assert_eq!(pair.reports_to(), "192.168.1.31:6001");
            }
            pair.round(is_ours, own, 65535);
            assert_eq!(pair.to(), "192.168.1.30:65535");
            assert_eq!(all_reports_to(&mut pair), ["192.168.1.20:5005"]);
            // It has a place for them all the same, and shows it.
            pair.bench.packet(10003, "192.168.1.31:7001", &any_report());
            assert_eq!(pair.reports_to(), "192.168.1.31:7001");
        }
    }
}

#[test]
fn an_address_in_the_sdp_that_does_not_count() {
    // Not on a local network, a name, and none at all.
    for address in ["8.8.8.8", "phone.example.com", "0.0.0.0"] {
        let mut pair = Pair::with(address);
        assert!(!pair.is_heard("8.8.8.8:6000"));
        assert!(!pair.is_heard("0.0.0.0:6000"));
        assert!(pair.is_heard(B_AT));
    }
    // One from an earlier round.
    let mut pair = Pair::with("192.168.1.31");
    assert!(pair.is_heard("192.168.1.31:6000"));
    pair.round(false, B_IP, 6000);
    assert!(!pair.is_heard("192.168.1.31:6000"));
    assert_eq!(pair.to(), B_AT);
    // One from a round that has not succeeded.
    let offer = sdp("192.168.1.31", 6000, "8");
    assert_eq!(pair.bench.order(take_offer(B, their(9), &offer)), []);
    assert!(!pair.is_heard("192.168.1.31:6000"));
}

/// Many phones write an address that is not the one that we see, and may change that at any time.
#[test]
fn another_address_alone_is_no_other_port() {
    let mut pair = Pair::with("192.168.1.31");
    assert!(pair.is_heard(ROUTED));
    pair.round(false, "192.168.1.32", 6000);
    assert!(pair.is_heard(ROUTED));
    assert_eq!(pair.to(), ROUTED);
}
