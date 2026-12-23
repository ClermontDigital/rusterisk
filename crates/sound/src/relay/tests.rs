use std::net::{IpAddr, SocketAddr};

use types::{Lane, Maker, OfferId, Repeatable, Side, Timestamp};

use super::*;

const OFFICE: &str = "192.168.1.10";
const THEIRS: OfferId = OfferId {
    by: Side::Them,
    n: 0,
};
const OURS: OfferId = OfferId { by: Side::Us, n: 0 };

const A: LegId = leg(Maker::Signalling, 1);
const B: LegId = leg(Maker::Exchange, 1);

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
        let kind = SoundKind::Desk {
            signed_in_from: ip(address),
        };
        let wait = false;
        assert_eq!(self.order(SoundOrder::Open { leg, kind, wait }), []);
    }

    fn take_offer(&mut self, leg: LegId, sdp: &str) {
        let (id, sdp) = (THEIRS, Sdp::new(sdp).unwrap());
        assert_eq!(self.order(SoundOrder::TakeOffer { leg, id, sdp }), []);
    }

    fn take_answer(&mut self, leg: LegId, sdp: &str) {
        let (id, sdp) = (OURS, Sdp::new(sdp).unwrap());
        assert_eq!(self.order(SoundOrder::TakeAnswer { leg, id, sdp }), []);
    }

    fn make_offer(&mut self, leg: LegId, like: LegId) -> String {
        let (id, like) = (OURS, Some(like));
        self.ours(leg, id, SoundOrder::MakeOffer { leg, id, like })
    }

    fn make_answer(&mut self, leg: LegId, like: LegId) -> String {
        let (id, like) = (THEIRS, Some(like));
        self.ours(leg, id, SoundOrder::MakeAnswer { leg, id, like })
    }

    fn ours(&mut self, leg: LegId, id: OfferId, order: SoundOrder) -> String {
        match self.order(order).as_slice() {
            [SoundEvent::Ours { leg: l, id: i, sdp }] if (*l, *i) == (leg, id) => {
                sdp.as_str().to_owned()
            }
            other => panic!("{other:?}"),
        }
    }

    /// Hands over a packet and gives what comes out.
    fn packet(&mut self, port: u16, from: &str, packet: &[u8]) -> Vec<(u16, SocketAddr, Vec<u8>)> {
        let (now, from) = (self.now(), from.parse().unwrap());
        let mut packet = packet.to_vec();
        self.sound
            .received(now, port, from, &mut packet, &mut self.out);
        assert_eq!(self.out.events, []);
        std::mem::take(&mut self.out.packets)
    }
}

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

#[test]
fn two_phones_hear_each_other() {
    let mut bench = Bench::new([10000, 10002]);
    bench.open(A, "192.168.1.20");
    bench.take_offer(A, &sdp("192.168.1.20", 5004, "0 8 101"));
    bench.open(B, "192.168.1.30");
    let offer = bench.make_offer(B, A);
    assert!(
        offer.contains("m=audio 10002 RTP/AVP 0 8 101\r\n"),
        "{offer}"
    );
    bench.take_answer(B, &sdp("192.168.1.30", 6000, "8 101"));
    let answer = bench.make_answer(A, B);
    assert!(
        answer.contains("m=audio 10000 RTP/AVP 8 101\r\n"),
        "{answer}"
    );
    assert_eq!(bench.order(SoundOrder::Join { a: A, b: B }), []);

    let out = bench.packet(10000, "192.168.1.20:5004", &rtp(8, 7, 70, 77, b"from a"));
    let [(10002, to, packet)] = out.as_slice() else {
        panic!("{out:?}");
    };
    assert_eq!(to.to_string(), "192.168.1.30:6000");
    assert!(packet.ends_with(b"from a"));
    assert_ne!(packet[8..12], 77u32.to_be_bytes());

    let out = bench.packet(10002, "192.168.1.30:6000", &rtp(8, 9, 90, 99, b"from b"));
    let [(10000, to, packet)] = out.as_slice() else {
        panic!("{out:?}");
    };
    assert_eq!(to.to_string(), "192.168.1.20:5004");
    assert!(packet.ends_with(b"from b"));

    bench.order(SoundOrder::Close { leg: A });
    bench.order(SoundOrder::Close { leg: B });
    assert!(bench.sound.legs.is_empty() && bench.sound.ports.used.is_empty());
}
