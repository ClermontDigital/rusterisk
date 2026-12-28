//! Offers and answers after the first ones, and what is left when they fail.

use super::*;

fn no_news(leg: LegId, id: OfferId) -> [SoundEvent; 1] {
    [SoundEvent::NoNews { leg, id }]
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
    let after = [to(B_AT, 8), to(a_at, 0), to(B_AT, 0), to(a_at, 0)];
    assert_eq!(numbers(&mut bench, a_at, B_AT), after);

    // The same from our side.
    let offer = bench.ours(B, our(1), None);
    assert_eq!(line(&offer, "m="), "m=audio 10002 RTP/AVP 8 0 101");
    assert_eq!(numbers(&mut bench, a_at, B_AT), after);
    let answer = sdp(B_IP, 6002, "0");
    assert_eq!(bench.order(take_answer(B, our(1), &answer)), []);
    let b_at = "192.168.1.30:6002";
    let end = [to(b_at, 0), to(a_at, 0), to(b_at, 0), to(a_at, 0)];
    assert_eq!(numbers(&mut bench, a_at, b_at), end);
}

/// RFC 3264, section 8: an offer has every stream that an earlier one had, in its place.
#[test]
fn an_offer_of_ours_keeps_the_streams_that_were_refused() {
    let with_more = |formats: &str, [film, pages]: [u16; 2]| {
        let sound = sdp(A_IP, 5004, formats);
        let (start, sound) = sound.split_at(sound.find("m=").unwrap());
        format!(
            "{start}m=video {film} RTP/AVP 99\r\na=rtpmap:99 H264/90000\r\n\
             {sound}m=image {pages} udptl t38\r\n"
        )
    };
    let streams = |text: &str| -> Vec<String> {
        let lines = text.lines().filter(|line| line.starts_with("m="));
        lines.map(str::to_owned).collect()
    };
    let mut bench = Bench::new([10000, 10002]);
    bench.open(A, A_IP);
    bench.take_offer(A, &with_more("8 0", [5010, 5030]));
    bench.open(B, B_IP);
    bench.make_offer(B, A);
    bench.take_answer(B, &sdp(B_IP, 6000, "8"));
    let answer = bench.make_answer(A, B);
    let refused = ["m=video 0 RTP/AVP 99", "m=image 0 udptl t38"];
    let expected = [refused[0], "m=audio 10000 RTP/AVP 8", refused[1]];
    assert_eq!(streams(&answer), expected);
    bench.join(A, B);
    bench.hear_each_other(5004, 6000);

    // Later we ask A for something. A answers in the same places, and all goes on.
    let expected = [refused[0], "m=audio 10000 RTP/AVP 8 0 101", refused[1]];
    let offer = bench.ours(A, our(1), None);
    assert_eq!(streams(&offer), expected);
    let answer = with_more("8", [0, 0]);
    assert_eq!(bench.order(take_answer(A, our(1), &answer)), []);
    bench.hear_each_other(5004, 6000);
    // The same after an answer of theirs.
    let offer = bench.ours(A, our(2), None);
    assert_eq!(streams(&offer), expected);

    // B never had another stream.
    let offer = bench.ours(B, our(1), None);
    assert_eq!(streams(&offer), ["m=audio 10002 RTP/AVP 8 0 101"]);
}

#[test]
fn a_round_that_fails_leaves_what_was_agreed() {
    let malformed = |leg, id| unusable(leg, id, Unusable::Malformed);
    let no_codec = |leg, id| unusable(leg, id, Unusable::NoCommonCodec);
    let withdraw = |leg, id| SoundOrder::Withdraw { leg, id };
    let good = sdp(A_IP, 7000, "8");
    for how in 0..11 {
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
                    bench.ours(A, ours, None);
                    assert_eq!(bench.order(withdraw(A, ours)), []);
                }
                3 => {
                    let events = bench.order(take_offer(A, theirs, "hello"));
                    assert_eq!(events, malformed(A, theirs));
                }
                // Our answer to that would be too long.
                4 => {
                    let offer = too_long_to_answer().replace(" 5004 ", " 7000 ");
                    assert_eq!(bench.order(take_offer(A, theirs, &offer)), []);
                    let events = bench.order(make(A, theirs, Some(B)));
                    assert_eq!(events, malformed(A, theirs));
                }
                5 => {
                    bench.ours(A, ours, None);
                    let events = bench.order(take_answer(A, ours, "hello"));
                    assert_eq!(events, malformed(A, ours));
                }
                6 => {
                    bench.ours(A, ours, None);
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
                9 => assert_eq!(bench.order(withdraw(A, theirs)), []),
                // It has begun, but A need not hear of it.
                _ => assert_eq!(bench.order(make(A, ours, Some(B))), no_news(A, ours)),
            }
            bench.hear_each_other(5004, 6000);
        }
        // The next round is as good as any.
        assert_eq!(bench.order(take_offer(A, their(3), &good)), [], "{how}");
        bench.ours(A, their(3), Some(B));
        bench.hear_each_other(7000, 6000);
    }
}

/// The exchange can have begun the next round before it hears that a phone has taken back its offer.
#[test]
fn an_offer_that_is_taken_back_during_the_next_round() {
    let withdraw = |bench: &mut Bench, id| {
        assert_eq!(bench.order(SoundOrder::Withdraw { leg: A, id }), []);
    };
    // A moves to another port and gets our answer. Then we begin a round.
    let begun = || {
        let mut bench = Bench::new([10000, 10002]);
        bench.call("8", "8");
        bench.hear_each_other(5004, 6000);
        let offer = sdp(A_IP, 7000, "8");
        assert_eq!(bench.order(take_offer(A, their(1), &offer)), []);
        bench.ours(A, their(1), Some(B));
        bench.hear_each_other(7000, 6000);
        bench.ours(A, our(1), None);
        bench.hear_each_other(7000, 6000);
        bench
    };

    // Then A refuses our offer.
    let mut bench = begun();
    withdraw(&mut bench, their(1));
    bench.hear_each_other(5004, 6000);
    withdraw(&mut bench, our(1));
    bench.hear_each_other(5004, 6000);

    // Our offer was of no use before A had it.
    let mut bench = begun();
    withdraw(&mut bench, our(1));
    bench.hear_each_other(7000, 6000);
    withdraw(&mut bench, their(1));
    bench.hear_each_other(5004, 6000);

    // The same once more changes nothing, and neither does a round that there never was.
    for is_open in [true, false] {
        let mut bench = begun();
        withdraw(&mut bench, their(1));
        if !is_open {
            withdraw(&mut bench, our(1));
            withdraw(&mut bench, our(1));
        }
        withdraw(&mut bench, their(1));
        withdraw(&mut bench, their(9));
        bench.hear_each_other(5004, 6000);
    }

    // Or A agrees to our offer, whether it has taken back its own or not. That one stays, and
    // nothing older comes back when others fail.
    for is_taken_back in [true, false] {
        let mut bench = begun();
        if is_taken_back {
            withdraw(&mut bench, their(1));
        }
        let answer = sdp(A_IP, 7002, "8");
        assert_eq!(bench.order(take_answer(A, our(1), &answer)), []);
        for n in 2..5 {
            bench.hear_each_other(7002, 6000);
            bench.ours(A, our(n), None);
            bench.hear_each_other(7002, 6000);
            withdraw(&mut bench, our(n));
        }
        bench.hear_each_other(7002, 6000);
    }

    // A has not taken anything back, so what it has offered stays.
    let mut bench = begun();
    withdraw(&mut bench, THEIRS);
    bench.hear_each_other(7000, 6000);
    withdraw(&mut bench, our(1));
    for n in 2..5 {
        bench.hear_each_other(7000, 6000);
        bench.ours(A, our(n), None);
        bench.hear_each_other(7000, 6000);
        withdraw(&mut bench, our(n));
    }
    bench.hear_each_other(7000, 6000);

    // If A was on hold in between, it is not any more.
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    let hold = sdp(A_IP, 5004, "8") + "a=sendonly\r\n";
    bench.order(take_offer(A, their(1), &hold));
    bench.ours(A, their(1), Some(B));
    bench.ours(A, our(1), None);
    let (leg, id) = (A, their(1));
    let events = bench.order(SoundOrder::Withdraw { leg, id });
    assert_eq!(events, [direction(A, true, true)]);
    bench.hear_each_other(5004, 6000);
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

/// A phone can call without saying anything about its sound. Then it answers in its ACK.
#[test]
fn a_phone_that_wants_our_offer() {
    let mut bench = Bench::new([10000, 10002]);
    bench.open(A, A_IP);
    bench.open(B, B_IP);
    bench.ours(B, OURS, None);
    bench.take_answer(B, &sdp(B_IP, 6000, "8 101"));
    let first = bench.late_offer(A, THEIRS, B);
    assert_eq!(line(&first, "m="), "m=audio 10000 RTP/AVP 8 0 101");
    assert_eq!(line(&first, "a=send"), "a=sendrecv");
    bench.join(A, B);
    assert_eq!(bench.packet(10002, B_AT, &rtp(8, 1, 0, 1, b"1")), []);
    let answer = sdp(A_IP, 5004, "8");
    assert_eq!(bench.order(take_answer(A, THEIRS, &answer)), []);
    bench.hear_each_other(5004, 6000);
    bench.spoken += 1;
    let packet = rtp(0, bench.spoken, 0, 1, b"1");
    assert_eq!(bench.heard(10002, B_AT, &packet).number, 8);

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
            for (done, wrong) in [1, 2]
                .iter()
                .flat_map(|done| wrong.map(|wrong| (*done, wrong)))
            {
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

/// The phone may use new numbers as soon as it has our offer. Its answer can come after that.
#[test]
fn sound_can_be_faster_than_the_answer() {
    let mut bench = Bench::new([10000, 10002]);
    let digits = "a=rtpmap:96 telephone-event/8000\r\n";
    bench.open(A, A_IP);
    bench.take_offer(A, &(sdp(A_IP, 5004, "8 96") + digits));
    bench.open(B, B_IP);
    bench.make_offer(B, A);
    bench.take_answer(B, &sdp(B_IP, 6000, "8 101"));
    bench.make_answer(A, B);
    bench.join(A, B);
    bench.hear_each_other(5004, 6000);
    let key = |sequence| rtp(101, sequence, 0, 1, &[5, 10, 0, 1]);
    assert_eq!(bench.packet(10000, A_AT, &key(1002)), []);
    // We always have the same number for digits, and it is not the one of A.
    let offer = bench.ours(A, our(1), None);
    assert_eq!(line(&offer, "m="), "m=audio 10000 RTP/AVP 8 0 101");
    assert_eq!(bench.heard(10000, A_AT, &key(1003)).number, 101);
}

/// What B hears of a new offer of A. Often that is nothing, because B can go on as it does.
#[test]
fn a_phone_is_asked_only_if_something_changes_for_it() {
    for (more, port, formats, expected) in [
        // The same again, on hold, without any sound, at another port, in another order.
        ("", 5004, "8 0 101", None),
        ("a=sendonly\r\n", 5004, "8 0 101", None),
        ("a=inactive\r\n", 5004, "8 0 101", None),
        ("", 5006, "8 0 101", None),
        ("", 5004, "101 0 8", None),
        // One kind of G.711 is as good as both, and keys that are gone during a hold may come back.
        ("", 5004, "0 101", None),
        ("a=sendonly\r\n", 5004, "8 0", None),
        ("a=inactive\r\n", 5004, "0", None),
        ("a=recvonly\r\n", 5004, "8", None),
        // Now they are gone for good, and B sends its tones as sound.
        ("", 5004, "8 0", Some("8 0")),
        ("", 5004, "0", Some("0 8")),
        // The packets of B do not fit any more. If it has to be asked, it hears all that is new,
        // and keeps its keys during a hold.
        ("a=ptime:30\r\n", 5004, "8 0 101", Some("8 0 101")),
        ("a=ptime:30\r\n", 5004, "0", Some("0 8")),
        ("a=ptime:30\r\na=sendonly\r\n", 5004, "0", Some("0 8 101")),
    ] {
        for [(one, address), (other, _)] in [[(A, A_IP), (B, B_IP)], [(B, B_IP), (A, A_IP)]] {
            let mut bench = Bench::new([10000, 10002]);
            bench.call("8 0 101", "8 0 101");
            let offer = sdp(address, port, formats) + more;
            // Again and again. A phone that does not want what it hears is asked again.
            for n in 1..4 {
                assert_eq!(bench.order(take_offer(one, their(n), &offer)), []);
                if let Some(expected) = expected {
                    let asked = bench.ours(other, our(n), Some(one));
                    let is_right = line(&asked, "m=").ends_with(&format!(" RTP/AVP {expected}"));
                    assert!(is_right, "{asked}");
                    let (leg, id) = (other, our(n));
                    assert_eq!(bench.order(SoundOrder::Withdraw { leg, id }), []);
                } else {
                    let events = bench.order(make(other, our(n), Some(one)));
                    assert_eq!(events, no_news(other, our(n)), "{formats} {more}");
                }
                bench.ours(one, their(n), Some(other));
            }
        }
    }
}

/// A phone can leave them out while it holds the call. The other one does not have to give them up
/// for that. It keeps them also if it is asked for packets of another length meanwhile, and if it
/// agrees again, as some phones do every few minutes: with an offer, or `late` with an answer to
/// ours. If the phone goes on without them, the other one gives them up, and it hears of it when
/// they are back.
#[test]
fn keys_that_a_phone_leaves_out_come_back() {
    let [a, b] = [(A, A_IP, 5004, 10000, A_AT), (B, B_IP, 6000, 10002, B_AT)];
    for (one, other) in [(a, b), (b, a)] {
        for late in [false, true] {
            for length in ["", "a=ptime:30\r\n"] {
                let mut bench = Bench::new([10000, 10002]);
                bench.call("8 101", "8 101");
                leaves_keys_out(&mut bench, (one, other), late, length);
                bench.hear_each_other(5004, 6000);
            }
        }
    }
}

/// Its leg, where it says that it is, our port, and where it sends from.
type Place = (LegId, &'static str, u16, u16, &'static str);

fn leaves_keys_out(bench: &mut Bench, (one, other): (Place, Place), late: bool, length: &str) {
    let key = |bench: &mut Bench, (_, _, _, port, from): Place| {
        bench.spoken += 1;
        let packet = rtp(101, bench.spoken, 0, 1, &[5, 0x0a, 0, 160]);
        let heard = bench.packet(port, from, &packet);
        heard.first().map(|packet| Heard::read(packet).number)
    };
    let names = |sdp: &str, formats: &str| {
        let is_right = line(sdp, "m=").ends_with(&format!(" RTP/AVP {formats}"));
        assert!(is_right, "not {formats}: {sdp}");
    };
    let agrees = sdp(other.1, other.2, "8 101");
    let (with, without) = (("8 0 101", "8 101"), ("8 0", "8"));
    for (n, formats, more, (offered, answered), arrives) in [
        (1, "8", "a=sendonly\r\n", with, None),
        (2, "8", "", without, None),
        (3, "8 101", "", with, Some(101)),
        (4, "8", "a=inactive\r\n", with, None),
        (5, "8 101", "", with, Some(101)),
    ] {
        let what = format!("{formats} {more} {length} {late}");
        let says = sdp(one.1, one.2, formats) + length + more;
        assert_eq!(bench.order(take_offer(one.0, their(n), &says)), []);
        if n == 2 || n == 3 || n == 1 && !length.is_empty() {
            names(&bench.ours(other.0, our(n), Some(one.0)), offered);
            assert_eq!(bench.order(take_answer(other.0, our(n), &agrees)), []);
        } else {
            let asked = bench.order(make(other.0, our(n), Some(one.0)));
            assert_eq!(asked, no_news(other.0, our(n)), "{what}");
        }
        bench.ours(one.0, their(n), Some(other.0));
        assert_eq!(key(bench, other), arrives, "{what}");

        // The other one agrees again.
        if late {
            names(&bench.late_offer(other.0, their(n), one.0), offered);
            assert_eq!(bench.order(take_answer(other.0, their(n), &agrees)), []);
        } else {
            assert_eq!(bench.order(take_offer(other.0, their(n), &agrees)), []);
        }
        let asked = bench.order(make(one.0, our(n), Some(other.0)));
        assert_eq!(asked, no_news(one.0, our(n)), "{what}");
        if !late {
            names(&bench.ours(other.0, their(n), Some(one.0)), answered);
        }
        assert_eq!(key(bench, other), arrives, "{what}");
    }
    assert_eq!(key(bench, one), Some(101));
}

/// It could end that by its answer, though nobody has pressed anything. When it goes on, it hears
/// what has changed, or the other one does.
#[test]
fn a_phone_that_holds_the_call_is_not_asked_because_of_keys() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8 101", "8 101");
    let hold = "a=sendonly\r\n";
    let named = |sdp: &str| {
        line(sdp, "m=")
            .split(" RTP/AVP ")
            .last()
            .unwrap()
            .to_owned()
    };
    for (n, says, answered) in [(1, "8", "8"), (3, "8 101", "8 101")] {
        let offer = sdp(A_IP, 5004, "8 101") + hold;
        assert_eq!(bench.order(take_offer(A, their(n), &offer)), []);
        bench.ours(A, their(n), Some(B));

        let offer = sdp(B_IP, 6000, says);
        assert_eq!(bench.order(take_offer(B, their(n), &offer)), []);
        assert_eq!(bench.order(make(A, our(n), Some(B))), no_news(A, our(n)));
        assert_eq!(named(&bench.ours(B, their(n), Some(A))), "8");

        let offer = sdp(A_IP, 5004, "8 101");
        assert_eq!(bench.order(take_offer(A, their(n + 1), &offer)), []);
        if n == 3 {
            assert_eq!(named(&bench.ours(B, our(n), Some(A))), "8 0 101");
            let answer = sdp(B_IP, 6000, "8 101");
            assert_eq!(bench.order(take_answer(B, our(n), &answer)), []);
        }
        assert_eq!(named(&bench.ours(A, their(n + 1), Some(B))), answered);
        let id = our(n + 1);
        assert_eq!(bench.order(make(A, id, Some(B))), no_news(A, id));
        assert_eq!(bench.order(make(B, id, Some(A))), no_news(B, id));
    }
}

/// Both hold the call and leave them out. When both go on with them, they are there again.
#[test]
fn keys_come_back_after_both_have_left_them_out() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8 101", "8 101");
    let says = |leg: LegId, formats: &str, more: &str| match leg == A {
        true => sdp(A_IP, 5004, formats) + more,
        false => sdp(B_IP, 6000, formats) + more,
    };
    let hold = "a=sendonly\r\n";
    for (n, leg, other, formats, more) in [
        (1, A, B, "8", hold),
        (1, B, A, "8", hold),
        (2, A, B, "8 101", ""),
    ] {
        let offer = says(leg, formats, more);
        assert_eq!(bench.order(take_offer(leg, their(n), &offer)), []);
        // As long as one of them holds the call, nobody is asked.
        let asked = bench.order(make(other, our(n), Some(leg)));
        assert_eq!(asked, no_news(other, our(n)), "{n} {formats}");
        let answer = bench.ours(leg, their(n), Some(other));
        assert!(!line(&answer, "m=").ends_with(" 101"), "{answer}");
    }
    let offer = says(B, "8 101", "");
    assert_eq!(bench.order(take_offer(B, their(2), &offer)), []);
    let asked = bench.ours(A, our(2), Some(B));
    assert_eq!(line(&asked, "m="), "m=audio 10000 RTP/AVP 8 0 101");
    let agrees = says(A, "8 101", "");
    assert_eq!(bench.order(take_answer(A, our(2), &agrees)), []);
    let answer = bench.ours(B, their(2), Some(A));
    assert_eq!(line(&answer, "m="), "m=audio 10002 RTP/AVP 8 101");
    assert_eq!(bench.order(make(A, our(3), Some(B))), no_news(A, our(3)));
}

/// It has gone on without them, and then the other one has given them up for it. Now it asks for
/// our offer, so it can only answer what we name.
#[test]
fn a_phone_that_asks_for_our_offer_can_have_its_keys_back() {
    let formats = |sdp: &str| {
        line(sdp, "m=")
            .split(' ')
            .skip(3)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (a, b) = ((A, A_IP, 5004), (B, B_IP, 6000));
    for ((one, ip, port), (other, other_ip, other_port)) in [(a, b), (b, a)] {
        for wants_them in [false, true] {
            let mut bench = Bench::new([10000, 10002]);
            bench.call("8 101", "8 101");
            assert_eq!(
                bench.order(take_offer(one, their(1), &sdp(ip, port, "8"))),
                []
            );
            assert_eq!(formats(&bench.ours(other, our(1), Some(one))), "8 0");
            let agrees =
                |n, formats| take_answer(other, our(n), &sdp(other_ip, other_port, formats));
            assert_eq!(bench.order(agrees(1, "8")), []);
            bench.ours(one, their(1), Some(other));

            // Each time, as long as it has not said that it does without.
            for n in 2..4 {
                assert_eq!(formats(&bench.late_offer(one, their(n), other)), "8 0 101");
                let answer = if wants_them { "8 101" } else { "8" };
                let answer = take_answer(one, their(n), &sdp(ip, port, answer));
                assert_eq!(bench.order(answer), []);
                if wants_them && n == 2 {
                    assert_eq!(formats(&bench.ours(other, our(n), Some(one))), "8 0 101");
                    assert_eq!(bench.order(agrees(n, "8 101")), []);
                } else {
                    let asked = bench.order(make(other, our(n), Some(one)));
                    assert_eq!(asked, no_news(other, our(n)));
                }
                assert_eq!(
                    bench.order(make(one, our(n), Some(other))),
                    no_news(one, our(n))
                );
            }
            for (port, from) in [(10000, A_AT), (10002, B_AT)] {
                bench.spoken += 1;
                let key = rtp(101, bench.spoken, 0, 1, &[5, 0x0a, 0, 160]);
                assert_eq!(!bench.packet(port, from, &key).is_empty(), wants_them);
            }
        }
    }
}

/// A has gone on without keys, and is asked only because B wants longer packets.
#[test]
fn a_phone_that_we_ask_for_another_reason_is_offered_no_keys() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8 101", "8 101");
    assert_eq!(
        bench.order(take_offer(A, their(1), &sdp(A_IP, 5004, "8"))),
        []
    );
    bench.ours(B, our(1), Some(A));
    bench.ours(A, their(1), Some(B));
    let longer = sdp(B_IP, 6000, "8") + "a=ptime:30\r\n";
    assert_eq!(bench.order(take_answer(B, our(1), &longer)), []);
    let offer = bench.ours(A, our(1), Some(B));
    assert_eq!(line(&offer, "m="), "m=audio 10000 RTP/AVP 8 0");
}

/// B has no keys at first, so our offer to A names none. When B takes them, A hears of it, but only
/// until it has said no. If it wants them later, it says so itself.
#[test]
fn a_phone_hears_once_that_the_other_one_takes_keys() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8 101", "8");
    let agrees = sdp(A_IP, 5004, "8");
    let offer = bench.late_offer(A, their(1), B);
    assert_eq!(line(&offer, "m="), "m=audio 10000 RTP/AVP 8 0");
    assert_eq!(bench.order(take_answer(A, their(1), &agrees)), []);
    for n in 1..4 {
        bench.ours(B, our(n), None);
        let takes_keys = sdp(B_IP, 6000, "8 101");
        assert_eq!(bench.order(take_answer(B, our(n), &takes_keys)), []);
        if n == 1 {
            let offer = bench.ours(A, our(n), Some(B));
            assert_eq!(line(&offer, "m="), "m=audio 10000 RTP/AVP 8 0 101");
            assert_eq!(bench.order(take_answer(A, our(n), &agrees)), []);
        } else {
            assert_eq!(bench.order(make(A, our(n), Some(B))), no_news(A, our(n)));
        }
    }
}

/// A holds the call while B offers less, and wants longer packets. Until A has agreed to that it can
/// go on sending all of it, and B need not understand that any more once it has an answer.
#[test]
fn nobody_gets_a_codec_that_he_has_given_up() {
    for has_crossed in [false, true] {
        let mut bench = Bench::new([10000, 10002]);
        bench.call("8 0 101", "8 0 101");
        let hold = sdp(A_IP, 5004, "8 0 101") + "a=sendonly\r\n";
        let less = sdp(B_IP, 6000, "0") + "a=ptime:30\r\n";
        let heard = |bench: &mut Bench| {
            [8, 0, 101].map(|number| {
                bench.spoken += 1;
                let packet = rtp(number, bench.spoken, 0, 1, &[5, 0x0a, 0, 160]);
                let heard = bench.packet(10000, A_AT, &packet);
                heard.first().map(|packet| Heard::read(packet).number)
            })
        };
        let all = [Some(8), Some(0), Some(101)];
        let less_than_that = [Some(0), Some(0), None];
        assert_eq!(bench.order(take_offer(A, their(1), &hold)), []);
        assert_eq!(bench.order(make(B, our(1), Some(A))), no_news(B, our(1)));
        // This names what B is giving up, because we have not looked at that yet.
        let answer = bench.ours(A, their(1), Some(B));
        assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8 0 101");
        assert_eq!(bench.order(take_offer(B, their(1), &less)), []);
        let asked = bench.ours(A, our(1), Some(B));
        assert_eq!(line(&asked, "m="), "m=audio 10000 RTP/AVP 0 8");
        assert_eq!(heard(&mut bench), all);

        let agrees = sdp(A_IP, 5004, "0") + "a=sendonly\r\n";
        if has_crossed {
            // Our offer has met one of A, and B need not wait for the next one.
            let (leg, id) = (A, our(1));
            assert_eq!(bench.order(SoundOrder::Withdraw { leg, id }), []);
            bench.ours(B, their(1), Some(A));
            assert_eq!(heard(&mut bench), less_than_that);
            bench.ours(A, our(2), Some(B));
            assert_eq!(bench.order(take_answer(A, our(2), &agrees)), []);
        } else {
            assert_eq!(bench.order(take_answer(A, our(1), &agrees)), []);
            assert_eq!(heard(&mut bench), all);
            bench.ours(B, their(1), Some(A));
        }
        assert_eq!(heard(&mut bench), less_than_that);
    }
}

/// Also if both have agreed on another port in this round, and in every kind of call.
#[test]
fn a_second_answer_that_fails_leaves_the_first_one() {
    let no_codec = Unusable::NoCommonCodec;
    for lane in [Lane::Ordinary, Lane::Emergency] {
        let [a, b, c] = [A, B, C].map(|leg| LegId { lane, ..leg });
        let mut bench = Bench::new([10000, 10002, 10004]);
        bench.call_between([a, b], "8", "8");
        bench.open(c, C_IP);
        bench.take_offer(c, &sdp(C_IP, 6000, "8 101"));

        // Ours, because it should be like that of a phone that also has keys.
        let offer = take_offer(a, their(1), &too_long_with_keys(7000));
        assert_eq!(bench.order(offer), []);
        bench.ours(a, their(1), Some(b));
        bench.hear_each_other(7000, 6000);
        let events = bench.order(make(a, their(1), Some(c)));
        assert_eq!(events, unusable(a, their(1), Unusable::Malformed));
        bench.hear_each_other(7000, 6000);
        bench.ours(a, their(1), Some(b));

        // And the one of the phone.
        let [good, useless] = ["8", "18"].map(|formats| sdp(B_IP, 7100, formats));
        let answer = |n, sdp: &str| take_answer(b, our(n), sdp);
        let is_useless = |n| unusable(b, our(n), no_codec);
        bench.ours(b, our(1), None);
        assert_eq!(bench.order(answer(1, &good)), []);
        bench.hear_each_other(7000, 7100);
        assert_eq!(bench.order(answer(1, &useless)), is_useless(1));
        bench.hear_each_other(7000, 7100);
        // It goes by what it said last, so it is asked again. If that is good, it need not be.
        bench.ours(b, our(2), Some(a));
        assert_eq!(bench.order(answer(2, &useless)), is_useless(2));
        bench.ours(b, our(3), Some(a));
        assert_eq!(bench.order(answer(3, &good)), []);
        assert_eq!(bench.order(answer(3, &useless)), is_useless(3));
        assert_eq!(bench.order(answer(3, &good)), []);
        assert_eq!(bench.order(make(b, our(4), Some(a))), no_news(b, our(4)));
        bench.hear_each_other(7000, 7100);
    }
}

/// It goes by its own answer, whatever we think of that. So the next offer is made in any case.
#[test]
fn a_phone_that_gave_a_useless_answer_is_asked_again() {
    for useless in ["hello".to_owned(), sdp(B_IP, 6000, "18")] {
        let mut bench = Bench::new([10000, 10002]);
        bench.call("8 0", "8 0");
        assert_eq!(bench.order(make(B, our(1), Some(A))), no_news(B, our(1)));
        bench.ours(B, our(2), None);
        let events = bench.order(take_answer(B, our(2), &useless));
        assert!(matches!(events[..], [SoundEvent::Unusable { .. }]));
        // Until it has agreed to one.
        for n in 3..6 {
            bench.ours(B, our(n), Some(A));
            let id = our(n);
            assert_eq!(bench.order(SoundOrder::Withdraw { leg: B, id }), []);
        }
        // An offer of its own that it takes back is not enough.
        let good = sdp(B_IP, 6000, "8 0");
        assert_eq!(bench.order(take_offer(B, their(1), &good)), []);
        bench.ours(B, their(1), Some(A));
        assert_eq!(bench.order(make(B, our(6), Some(A))), no_news(B, our(6)));
        let id = their(1);
        assert_eq!(bench.order(SoundOrder::Withdraw { leg: B, id }), []);
        bench.ours(B, our(7), Some(A));
        assert_eq!(bench.order(take_answer(B, our(7), &good)), []);
        assert_eq!(bench.order(make(B, our(8), Some(A))), no_news(B, our(8)));
        bench.hear_each_other(5004, 6000);
    }
}

/// Then both send and understand the same, whoever began.
#[test]
fn two_phones_agree_on_the_same_in_the_end() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8 101", "8");
    let answers = |bench: &mut Bench, n, formats| {
        bench.ours(B, our(n), None);
        let answer = sdp(B_IP, 6000, formats);
        assert_eq!(bench.order(take_answer(B, our(n), &answer)), []);
    };
    // B agrees to more than A knows of.
    answers(&mut bench, 1, "0 101");
    let offer = bench.ours(A, our(1), Some(B));
    assert_eq!(line(&offer, "m="), "m=audio 10000 RTP/AVP 0 8 101");
    let answer = sdp(A_IP, 5004, "8 101");
    assert_eq!(bench.order(take_answer(A, our(1), &answer)), []);
    assert_eq!(bench.order(make(B, our(2), Some(A))), no_news(B, our(2)));
    // It agrees to less later, and so does A, once.
    answers(&mut bench, 3, "8");
    let offer = bench.ours(A, our(2), Some(B));
    assert_eq!(line(&offer, "m="), "m=audio 10000 RTP/AVP 8 0");
    assert_eq!(bench.order(take_answer(A, our(2), &answer)), []);
    assert_eq!(bench.order(make(A, our(3), Some(B))), no_news(A, our(3)));
    assert_eq!(bench.order(make(B, our(4), Some(A))), no_news(B, our(4)));

    // B offers all that it can do each time. But A has agreed to one codec, and that is enough.
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8 0", "8");
    let offer = sdp(B_IP, 6000, "8 0");
    assert_eq!(bench.order(take_offer(B, their(1), &offer)), []);
    assert_eq!(bench.order(make(A, our(1), Some(B))), no_news(A, our(1)));
    let answer = bench.ours(B, their(1), Some(A));
    assert_eq!(line(&answer, "m="), "m=audio 10002 RTP/AVP 8");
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
    // Our own offer counts as well, also if nothing comes of it, but not one that we do not make.
    assert_eq!(bench.order(make(A, our(0), Some(B))), no_news(A, our(0)));
    let offer = bench.ours(A, our(1), None);
    assert_eq!(version(&offer), (session.clone(), one + 3));
    bench.order(SoundOrder::Withdraw { leg: A, id: our(1) });
    assert_eq!(version(&answer(&mut bench, "")), (session, one + 4));
}

#[test]
fn the_codec_stays_in_later_rounds() {
    let mut bench = Bench::new([10000, 10002]);
    let (_, answer) = bench.call("0 8", "8 0");
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8 0");
    // By the order of the offer the other one would come first.
    bench.order(take_offer(A, their(1), &sdp(A_IP, 5004, "0 8")));
    let answer = bench.ours(A, their(1), None);
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 8 0");
    // Also what the phone has chosen itself.
    bench.ours(A, our(0), None);
    bench.order(take_answer(A, our(0), &sdp(A_IP, 5004, "0")));
    bench.order(take_offer(A, their(2), &sdp(A_IP, 5004, "8 0")));
    let answer = bench.ours(A, their(2), None);
    assert_eq!(line(&answer, "m="), "m=audio 10000 RTP/AVP 0 8");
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

        bench.ours(A, our(n), None);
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
    /// We would offer what the phone knows already, unless it has given a useless answer, or we
    /// answer it.
    NoNews,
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
    /// Its last answer was of no use.
    is_astray: bool,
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
            // Whatever the other phone has said, there is always something new in this one.
            (Turn::Ours, None) => make(leg, id, None),
            (Turn::NoNews | Turn::Late, None) => SoundOrder::MakeOffer { leg, id, like },
            (_, None) => take_offer(leg, id, &text),
            // Only one of the two can be next in a round.
            (_, Some((_, Some(_)))) => SoundOrder::MakeAnswer { leg, id, like },
            (Turn::Ours | Turn::NoNews | Turn::Late, Some(_)) => return,
            (_, Some(_)) => take_answer(leg, id, &text),
        };
        let events = bench.order(order.clone());
        match order {
            SoundOrder::Withdraw { .. } => {
                assert_eq!(events, []);
                self.open = None;
            }
            SoundOrder::MakeOffer { .. } if matches!(turn, Turn::NoNews) && !self.is_astray => {
                assert_eq!(events, no_news(leg, id));
            }
            SoundOrder::MakeOffer { .. } => {
                assert!(matches!(events[..], [SoundEvent::Ours { .. }]));
                self.open = Some((id, None));
            }
            SoundOrder::MakeAnswer { .. } => {
                assert!(matches!(events[..], [SoundEvent::Ours { .. }]));
                self.agreed = self.open.take().unwrap().1.unwrap();
                self.is_astray = false;
            }
            _ if named.is_none() => {
                assert_eq!(events, unusable(self.leg, id, Unusable::NoCommonCodec));
                self.is_astray |= self.open.take().is_some();
            }
            SoundOrder::TakeOffer { .. } => {
                assert_eq!(events, []);
                self.open = Some((id, named));
            }
            _ => {
                assert_eq!(events, []);
                self.agreed = named.unwrap();
                self.open = None;
                self.is_astray = false;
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
        1 => Just(Turn::NoNews),
        1 => Just(Turn::Late),
        1 => Just(Turn::Withdraw),
    ]), 1..60)) {
        let mut bench = Bench::new([10000, 10002]);
        bench.call("8", "8");
        let model = |leg, address, agreed| {
            Model { leg, address, agreed, open: None, rounds: 0, is_astray: false }
        };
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
