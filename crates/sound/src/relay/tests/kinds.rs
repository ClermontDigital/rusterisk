//! The two kinds of G.711 count as one when two phones agree on a codec.

use super::*;

fn codec(number: u8) -> Codec {
    if number == 8 {
        Codec::Pcma
    } else {
        Codec::Pcmu
    }
}

/// What a phone with the kind `to` hears of all bytes in the kind `from`. Two phones of the same kind
/// hear each other as they are, because not every byte comes back from the other kind.
fn exchanged(from: u8, to: u8) -> Vec<u8> {
    let mut sound: Vec<u8> = (0..=u8::MAX).collect();
    if from != to {
        let converter = Converter::new(codec(from), codec(to)).unwrap();
        converter.convert(&mut sound);
    }
    sound
}

impl Bench {
    /// A and B hear each other, and each of them only its own kind.
    fn hear_their_own_kinds(&mut self, a: u8, b: u8) {
        for (port, from, to, says, hears) in [(10000, A_AT, B_AT, a, b), (10002, B_AT, A_AT, b, a)]
        {
            self.spoken += 1;
            let packet = rtp(says, self.spoken, 0, 1, &exchanged(says, says));
            let heard = self.heard(port, from, &packet);
            assert_eq!((heard.to.as_str(), heard.number), (to, hears));
            assert_eq!(heard.sound, exchanged(says, hears));
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum How {
    ACallsB,
    AWantsOurOffer,
    /// So nobody could ask one of them for what the other one has.
    BothHaveCalled,
}

impl How {
    const ALL: [Self; 3] = [Self::ACallsB, Self::AWantsOurOffer, Self::BothHaveCalled];

    /// Both agree with us, and each of them says that it has only this kind.
    fn agree(self, bench: &mut Bench, [one, other]: [LegId; 2], [a, b]: [u8; 2]) {
        let own = |port, number| format!("m=audio {port} RTP/AVP {number} 101");
        let both = |port, number| format!("m=audio {port} RTP/AVP {number} {} 101", 8 - number);
        let of_a = sdp(A_IP, 5004, &format!("{a} 101"));
        let of_b = sdp(B_IP, 6000, &format!("{b} 101"));
        bench.open(one, A_IP);
        bench.open(other, B_IP);
        match self {
            Self::ACallsB => {
                bench.take_offer(one, &of_a);
                let offer = bench.make_offer(other, one);
                assert_eq!(line(&offer, "m="), both(10002, a));
                bench.take_answer(other, &of_b);
                let answer = bench.make_answer(one, other);
                assert_eq!(line(&answer, "m="), own(10000, a));
            }
            Self::AWantsOurOffer => {
                bench.ours(other, OURS, None);
                bench.take_answer(other, &of_b);
                let offer = bench.late_offer(one, THEIRS, other);
                assert_eq!(line(&offer, "m="), both(10000, b));
                assert_eq!(bench.order(take_answer(one, THEIRS, &of_a)), []);
            }
            Self::BothHaveCalled => {
                bench.take_offer(one, &of_a);
                bench.take_offer(other, &of_b);
                let answer = bench.make_answer(one, other);
                assert_eq!(line(&answer, "m="), own(10000, a));
                let answer = bench.make_answer(other, one);
                assert_eq!(line(&answer, "m="), own(10002, b));
            }
        }
        bench.join(one, other);
    }
}

#[test]
fn each_phone_keeps_its_own_kind() {
    for lane in [Lane::Ordinary, Lane::Emergency] {
        for how in How::ALL {
            for [a, b] in [[8, 0], [0, 8], [8, 8], [0, 0]] {
                let mut bench = Bench::new([10000, 10002]);
                let legs = [A, B].map(|leg| LegId { lane, ..leg });
                how.agree(&mut bench, legs, [a, b]);
                bench.hear_their_own_kinds(a, b);
                // Keys have no kind.
                for (port, from) in [(10000, A_AT), (10002, B_AT)] {
                    bench.spoken += 1;
                    let key = [5, 0x0a, 0, 160];
                    let heard = bench.heard(port, from, &rtp(101, bench.spoken, 0, 1, &key));
                    assert_eq!((heard.number, heard.sound), (101, key.to_vec()), "{how:?}");
                }
            }
        }
    }
}

/// During a call as well. The other phone is not asked, because nothing changes for it.
#[test]
fn whoever_changes_to_the_other_kind_does_that_alone() {
    let [a, b] = [(A, A_IP, 5004), (B, B_IP, 6000)];
    for ((one, address, port), other) in [(a, B), (b, A)] {
        let mut bench = Bench::new([10000, 10002]);
        bench.call("8", "8");
        for (n, number) in [(1, 0), (2, 8), (3, 0)] {
            let offer = sdp(address, port, &number.to_string());
            assert_eq!(bench.order(take_offer(one, their(n), &offer)), []);
            let (leg, id) = (other, our(n));
            let events = bench.order(make(leg, id, Some(one)));
            assert_eq!(events, [SoundEvent::NoNews { leg, id }]);
            let answer = bench.ours(one, their(n), Some(other));
            assert!(line(&answer, "m=").ends_with(&format!(" RTP/AVP {number}")));
            let [a, b] = if one == A { [number, 8] } else { [8, number] };
            bench.hear_their_own_kinds(a, b);
        }
        // It takes that back, and all is as it was before.
        let (leg, id) = (one, their(3));
        assert_eq!(bench.order(SoundOrder::Withdraw { leg, id }), []);
        bench.hear_their_own_kinds(8, 8);
    }
}
