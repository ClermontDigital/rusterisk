//! Calls that come in on a phone line.

use std::sync::atomic::{AtomicBool, Ordering};

use link::{Trunk, sample};
use types::{Dialled, EMERGENCY_NUMBERS, OfferId, Side, TrunkId, limits};

use super::{
    lines::{PROVIDER, beginnings, call_out, changes, line, mobile, second, with},
    signed::{account, asks, signature},
    signing_in::Breaks,
    upkeep::breaks,
    *,
};

const PUBLIC: &str = "198.51.100.7";
/// Another machine of the provider.
const OTHER: &str = "1/203.0.113.11:5060";
/// Two numbers of the site.
const MAIN: &str = "+61733334444";
const SALES: &str = "+61733335555";

fn world(lines: Vec<Trunk>) -> World {
    made_of(lines, Box::new(Repeatable::new(7)))
}

fn made_of(lines: Vec<Trunk>, random: Box<dyn Random>) -> World {
    let mut site = Site::clone(&with(lines));
    site.numbers = sample::small().numbers;
    let mut world = World::made_of(Arc::new(site), false, random);
    world.is_reached_at(Some(PUBLIC.parse().unwrap()));
    world
}

/// The call with this number, as the provider sends it. `more` begins with the headers that a call
/// can have in more than one way.
fn invite(n: u32, called: &str, more: &str) -> String {
    let more = match more.contains("\r\n\r\n") {
        true => more.to_owned(),
        false => format!("{more}{}", with_body(OFFER)),
    };
    format!(
        "INVITE sip:{called}@{PUBLIC}:5062 SIP/2.0\r\n\
         Via: SIP/2.0/UDP 203.0.113.10:5060;rport;branch=z9hG4bKin{n}\r\n\
         Max-Forwards: 69\r\n\
         From: \"Police\" <sip:0491570156@203.0.113.10>;tag=from{n}\r\n\
         To: <sip:{called}@203.0.113.10>\r\n\
         Call-ID: in{n}@203.0.113.10\r\n\
         CSeq: 1 INVITE\r\n\
         {more}"
    )
}

const CONTACT: &str = "Contact: <sip:0491570156@203.0.113.99:7000>\r\n";

fn usual(n: u32) -> String {
    invite(n, "0733335555", CONTACT)
}

/// The same request with another method: `CANCEL`, or the `ACK` of a refusal.
fn about(invite: &str, method: &str, tag: &str) -> String {
    let (head, _) = invite.split_once(CONTACT).unwrap();
    let to = |line: &str| match (line.starts_with("To: "), tag) {
        (true, tag) if !tag.is_empty() => format!("{line};tag={tag}"),
        _ => line.to_owned(),
    };
    let lines: Vec<String> = head.split("\r\n").map(to).collect();
    let text = lines.join("\r\n");
    text.replace("INVITE", method) + "Content-Length: 0\r\n\r\n"
}

/// Something in the call that `ok` has begun. An `ACK` has the number of its `INVITE`.
fn within(ok: &Got, n: u32, method: &str, body: &str) -> String {
    let (from, to, call) = (ok.header("From"), ok.header("To"), ok.header("Call-ID"));
    format!(
        "{method} sip:rusterisk@{PUBLIC}:5062 SIP/2.0\r\n\
         Via: SIP/2.0/UDP a;rport;branch=z9hG4bK{method}{n}\r\n\
         From: {from}\r\nTo: {to}\r\nCall-ID: {call}\r\nCSeq: {n} {method}\r\n{CONTACT}{}",
        with_body(body)
    )
}

/// The leg of a call that has just come in on this line, and rings nowhere yet.
#[track_caller]
fn comes_in(world: &mut World, line: u32) -> LegId {
    let SignalEvent::Called { leg, from, .. } = world.event() else {
        panic!("no call");
    };
    assert_eq!(from, types::Caller::Trunk(TrunkId(line)));
    assert_eq!(leg.lane, Lane::Ordinary);
    leg
}

/// Somebody outside calls, and the office answers.
fn talks(world: &mut World) -> (LegId, Got) {
    world.send(PROVIDER, &usual(1));
    world.got_one(PROVIDER, "100");
    let leg = comes_in(world, 1);
    answer(world, leg);
    let ok = world.got_one(PROVIDER, "200");
    world.send(PROVIDER, &within(&ok, 1, "ACK", ""));
    assert_eq!(world.event(), SignalEvent::Confirmed { leg });
    world.nothing_went_out();
    (leg, ok)
}

#[test]
fn a_whole_call() {
    let mut world = world(vec![line()]);
    world.send(PROVIDER, &usual(1));
    let trying = world.got_one(PROVIDER, "100");
    assert!(trying.all("Contact").is_empty());
    let SignalEvent::Called {
        leg,
        from,
        address,
        is_at_home,
        dialled,
        unknown,
        shown,
        sdp,
        ..
    } = world.event()
    else {
        panic!("no call");
    };
    assert_eq!((leg.lane, leg.maker), (Lane::Ordinary, Maker::Signalling));
    assert_eq!(from, types::Caller::Trunk(TrunkId(1)));
    assert_eq!(address, direct("203.0.113.10"));
    assert!(!is_at_home);
    assert_eq!((dialled.as_str(), unknown), (SALES, None));
    // Anybody can write a name there.
    let shown = shown.unwrap();
    assert_eq!(shown.number.as_deref(), Some("+61491570156"));
    assert_eq!(shown.name, None);
    assert_eq!(sdp, Some(self::sdp(OFFER)));

    world.order(SignalOrder::Progress { leg, early: None });
    let rings = world.got_one(PROVIDER, "180");
    let us = format!("<sip:rusterisk@{PUBLIC}:5062>");
    assert_eq!(rings.header("Contact"), us);
    answer(&mut world, leg);
    let ok = world.got_one(PROVIDER, "200");
    assert_eq!((ok.header("Contact"), ok.body()), (&*us, ANSWER));
    assert_eq!(ok.tag("To"), rings.tag("To"));
    // It has not heard that yet.
    assert_eq!(world.repeats(1.0, PROVIDER), each(&[0.5], "200"));
    world.no_event();
    world.send(PROVIDER, &within(&ok, 1, "ACK", ""));
    assert_eq!(world.event(), SignalEvent::Confirmed { leg });

    // The other end is heard, from each machine of the provider.
    world.send(PROVIDER, &within(&ok, 2, "OPTIONS", ""));
    world.got_one(PROVIDER, "200");
    world.send(OTHER, &within(&ok, 3, "INVITE", OFFER));
    world.got_one(OTHER, "100");
    let id = OfferId {
        by: Side::Them,
        n: 1,
    };
    let sdp = Some(self::sdp(OFFER));
    assert_eq!(world.event(), SignalEvent::Offered { leg, id, sdp });
    let sdp = self::sdp(ANSWER);
    world.order(SignalOrder::Accept { leg, id, sdp });
    let ok = world.got_one(OTHER, "200");
    world.send(OTHER, &within(&ok, 3, "ACK", ""));
    world.send(OTHER, &within(&ok, 4, "BYE", ""));
    world.got_one(OTHER, "200");
    assert_eq!(world.event(), gone(leg, Gone::HungUp));
    world.wait(60.0);
    world.nothing_went_out();
    world.no_leg_is_left();
}

/// What the provider has named in its `Contact` can be a machine that we do not reach.
#[test]
fn we_hang_up_where_the_call_came_from() {
    let mut world = world(vec![line()]);
    let (leg, _) = talks(&mut world);
    world.end(leg, Cause::HungUp);
    let bye = world.got_one(PROVIDER, "BYE");
    assert_eq!(bye.start(), "BYE sip:0491570156@203.0.113.99:7000 SIP/2.0");
    assert_eq!(world.repeats(1.0, PROVIDER), each(&[0.5], "BYE"));
    world.send(PROVIDER, &bye.reply("200 OK", "", ""));
    world.wait(60.0);
    world.nothing_went_out();
    world.no_event();
    world.no_leg_is_left();
}

/// Otherwise the call would stay up at the provider.
#[test]
fn what_we_want_in_a_call_can_be_signed() {
    let mut world = world(vec![account()]);
    let (leg, _) = talks(&mut world);
    world.end(leg, Cause::HungUp);
    let first = world.got_one(PROVIDER, "BYE");
    world.send(PROVIDER, &asks(&first, 1, "provider", "n1"));
    let bye = world.got_one(PROVIDER, "BYE");
    assert_eq!(signature(&bye).1, "n1");
}

/// Whoever has called for help may be called back.
#[test]
fn a_few_calls_come_in_although_memory_is_short() {
    let mut world = world(vec![line()]);
    let let_through = |world: &mut World, numbers: &[&str]| {
        let numbers = numbers.iter().map(|it| FullNumber::parse(it).unwrap());
        world.order(SignalOrder::LetThrough {
            numbers: numbers.collect(),
        });
    };
    let mut n = 0;
    let mut comes = |world: &mut World| {
        n += 1;
        world.wait(0.2);
        world.packets.clear();
        world.send(PROVIDER, &usual(n));
        let (_, got) = world.packets.back().unwrap();
        let is_taken = got.start().contains(" 100 ");
        assert_eq!(is_taken, !got.start().contains(" 486 "), "{}", got.start());
        is_taken.then(|| comes_in(world, 1))
    };
    let_through(&mut world, &[MAIN, SALES]);
    assert!(comes(&mut world).is_some());
    world.sip.take(NewCalls::CallsBack);
    let first = comes(&mut world);
    for _ in 1..limits::CALL_BACKS_LET_THROUGH {
        assert!(comes(&mut world).is_some());
    }
    assert_eq!(comes(&mut world), None);
    world.end(first.unwrap(), Cause::NoAnswer);
    assert!(comes(&mut world).is_some());
    assert_eq!(comes(&mut world), None);

    // Only for these numbers, and only as long as there is any memory at all.
    let mut world = self::world(vec![line()]);
    world.sip.take(NewCalls::CallsBack);
    assert_eq!(comes(&mut world), None);
    let_through(&mut world, &[SALES]);
    let_through(&mut world, &[MAIN]);
    assert_eq!(comes(&mut world), None);
    let_through(&mut world, &[SALES]);
    world.sip.take(NewCalls::OnlyForHelp);
    assert_eq!(comes(&mut world), None);
    world.sip.take(NewCalls::CallsBack);
    assert!(comes(&mut world).is_some());
}

#[test]
fn the_caller_gives_up() {
    let mut world = world(vec![line()]);
    let call = usual(1);
    world.send(PROVIDER, &call);
    world.got_one(PROVIDER, "100");
    let leg = comes_in(&mut world, 1);
    world.send(PROVIDER, &about(&call, "CANCEL", ""));
    let got = world.got_all(PROVIDER, &["200", "487"]);
    assert_eq!(world.event(), gone(leg, Gone::Cancelled));
    world.send(PROVIDER, &about(&call, "ACK", got[1].tag("To")));
    world.wait(60.0);
    world.nothing_went_out();
    world.no_event();
    world.no_leg_is_left();
}

#[test]
fn a_call_without_an_offer() {
    let mut world = world(vec![line()]);
    let nothing = format!("{CONTACT}{}", with_body(""));
    world.send(PROVIDER, &invite(1, "0733335555", &nothing));
    world.got_one(PROVIDER, "100");
    let SignalEvent::Called { leg, sdp: None, .. } = world.event() else {
        panic!("no call");
    };
    answer(&mut world, leg);
    let ok = world.got_one(PROVIDER, "200");
    assert_eq!(ok.body(), ANSWER);
    world.send(PROVIDER, &within(&ok, 1, "ACK", OFFER));
    let id = OfferId {
        by: Side::Them,
        n: 0,
    };
    let sdp = sdp(OFFER);
    world.events(&[
        SignalEvent::Confirmed { leg },
        SignalEvent::Accepted { leg, id, sdp },
    ]);
}

/// Some send more than the offer, such as what another telephone network has said.
#[test]
fn a_call_with_several_parts() {
    let mut world = world(vec![line()]);
    let body = format!(
        "--x\r\nContent-Type: application/isup\r\n\r\n1\r\n\
         --x\r\nContent-Type: application/sdp\r\n\r\n{OFFER}\r\n--x--\r\n"
    );
    let more = format!(
        "{CONTACT}Content-Type: multipart/mixed;boundary=x\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    world.send(PROVIDER, &invite(1, "0733335555", &more));
    world.got_one(PROVIDER, "100");
    let SignalEvent::Called { sdp: Some(sdp), .. } = world.event() else {
        panic!("no offer");
    };
    assert_eq!(sdp.as_str().trim_end(), OFFER.trim_end());
}

/// A provider may take 503 and its like for a line that does not work, and send no call for a while.
#[test]
fn every_cause_has_a_code_for_a_provider() {
    for (why, code) in [
        (Cause::HungUp, "480"),
        (Cause::NotFound, "404"),
        (Cause::Busy, "486"),
        (Cause::NoAnswer, "480"),
        (Cause::Offline, "480"),
        (Cause::Full, "486"),
        (Cause::DeviceFull, "486"),
        (Cause::NotAllowed, "480"),
        (Cause::NoCodec, "488"),
        (Cause::AnsweredElsewhere, "480"),
        (Cause::TooLong, "480"),
        (Cause::NoTrunk, "486"),
        (Cause::DeviceRemoved, "480"),
        (Cause::Broken, "486"),
        (Cause::LimitReached, "486"),
        (Cause::MadeRoom, "486"),
    ] {
        let mut world = world(vec![line()]);
        let call = usual(1);
        world.send(PROVIDER, &call);
        world.got_one(PROVIDER, "100");
        let leg = comes_in(&mut world, 1);
        world.end(leg, why);
        let no = world.got_one(PROVIDER, code);
        assert_eq!(world.repeats(1.0, PROVIDER), each(&[0.5], code));
        world.send(PROVIDER, &call);
        assert_eq!(world.got_one(PROVIDER, code), no, "{why:?}");
        world.send(PROVIDER, &about(&call, "ACK", no.tag("To")));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

/// The same in a call that is up.
#[test]
fn a_provider_that_asks_too_much_in_a_call_can_ask_again() {
    let mut world = world(vec![line()]);
    let (_, ok) = talks(&mut world);
    world.send(PROVIDER, &within(&ok, 2, "INVITE", OFFER));
    world.got_one(PROVIDER, "100");
    assert!(matches!(world.event(), SignalEvent::Offered { .. }));
    // The last one has no answer yet, and this one is older.
    for n in [3, 1] {
        let again = within(&ok, n, "INVITE", OFFER).replace("z9hG4bK", "z9hG4bKx");
        world.send(PROVIDER, &again);
        world.got_one(PROVIDER, "491");
    }
    for n in 0..100 {
        world.send(PROVIDER, &within(&ok, 10 + n, "OPTIONS", ""));
    }
    let codes: BTreeSet<String> = world
        .got(PROVIDER)
        .iter()
        .map(|got| got.what().to_owned())
        .collect();
    assert_eq!(codes, BTreeSet::from(["200".into(), "491".into()]));
    world.no_event();
}

/// One reply, and nothing of the call is left here. The exchange does not hear of it.
#[track_caller]
fn is_refused(world: &mut World, call: &str, code: &str) -> Got {
    let before = world.legs();
    world.send(PROVIDER, call);
    let no = world.got_one(PROVIDER, code);
    world.no_event();
    assert_eq!(world.legs(), before);
    // Somebody confirms that all the same.
    if call.contains(CONTACT) {
        world.send(PROVIDER, &about(call, "ACK", no.tag("To")));
    }
    world.nothing_went_out();
    no
}

#[test]
fn a_call_that_we_cannot_take_costs_nothing() {
    let mut world = world(vec![line()]);
    let more = format!("Require: 100rel\r\n{CONTACT}");
    let no = is_refused(&mut world, &invite(1, "0733335555", &more), "420");
    assert_eq!(no.header("Unsupported"), "100rel");
    is_refused(&mut world, &invite(2, "0733335555", ""), "400");
    let kind = "Content-Type: application/isup\r\nContent-Length: 1\r\n\r\n1";
    let more = format!("{CONTACT}{kind}");
    is_refused(&mut world, &invite(3, "0733335555", &more), "415");
    // Phones hear 505.
    let unreadable = usual(4).replacen("SIP/2.0", "SIP/3.0", 1);
    world.send(PROVIDER, &unreadable);
    world.got_one(PROVIDER, "400");
    world.no_event();
    world.wait(60.0);
    world.nothing_went_out();
    world.no_leg_is_left();
}

/// All of them in each form that somebody can write them in.
fn emergency_numbers() -> Vec<String> {
    let forms = |number: &str| {
        [
            number.to_owned(),
            format!("+61{number}"),
            format!("%2B61{number}"),
            format!("{number}%23"),
            format!("{number};phone-context=au"),
        ]
    };
    EMERGENCY_NUMBERS.into_iter().flat_map(forms).collect()
}

#[test]
fn a_call_from_outside_has_an_ordinary_place_or_none() {
    let refuse = |world: &mut World| world.sip.take(NewCalls::CallsBack);
    let fill = |world: &mut World| {
        for n in 0..limits::LEGS {
            call_out(world, leg(n.try_into().unwrap()), 1, mobile());
        }
        world.packets.clear();
    };
    for full in [refuse, fill] {
        let lines = Lines::default();
        let mut world = world(vec![line()]);
        full(&mut world);
        world.events.clear();
        with_log(&lines, || {
            let numbers = emergency_numbers();
            let numbers = numbers.iter().map(String::as_str).chain(["0733335555"]);
            for (n, number) in (1..).zip(numbers) {
                let no = is_refused(&mut world, &invite(n, number, CONTACT), "486");
                assert!(no.all("Retry-After").is_empty());
                // So that there are not too many within a second.
                world.wait(0.1);
                world.packets.clear();
            }
        });
        assert_eq!(world.sip.legs(Lane::Emergency), 0);
        let said = lines.lock().unwrap().join("\n");
        assert_eq!(said.matches("gets no place").count(), 1, "{said}");
    }
}

#[test]
fn nobody_calls_for_help_from_outside() {
    for number in emergency_numbers() {
        let mut world = world(vec![line()]);
        world.send(PROVIDER, &invite(1, &number, CONTACT));
        world.got_one(PROVIDER, "100");
        let SignalEvent::Called {
            leg,
            dialled,
            unknown,
            ..
        } = world.event()
        else {
            panic!("no call");
        };
        assert_eq!(leg.lane, Lane::Ordinary);
        assert_eq!(dialled.as_str(), MAIN);
        assert_eq!(unknown, Dialled::parse(&number));
        assert_eq!(world.sip.legs(Lane::Emergency), 0);
    }
}

// How many at once.

#[test]
fn a_call_gets_in_whatever_else_the_provider_sends() {
    let mut world = world(vec![line()]);
    let [.., question, _] = beginnings();
    for _ in 0..500 {
        world.send(PROVIDER, &question);
    }
    world.send(PROVIDER, &usual(1));
    for _ in 0..500 {
        world.send(PROVIDER, &question);
    }
    let got = world.got(PROVIDER);
    let count = |code: &str| got.iter().filter(|got| got.what() == code).count();
    assert_eq!(count("200"), limits::LINE_REPLIES_PER_SECOND);
    assert_eq!(count("100"), 1);
    let leg = comes_in(&mut world, 1);
    // Both are used up now, and the reply to this call got lost.
    for n in 2..20 {
        world.send(PROVIDER, &usual(n));
    }
    world.packets.clear();
    world.send(PROVIDER, &usual(1));
    world.got_one(PROVIDER, "100");
    world.order(SignalOrder::Progress { leg, early: None });
    world.got_one(PROVIDER, "180");
    world.send(PROVIDER, &usual(1));
    world.got_one(PROVIDER, "180");
}

#[test]
fn of_many_calls_at_once_some_wait_for_the_next_second() {
    let most = limits::LINE_CALLS_PER_SECOND;
    let mut world = world(vec![line(), second()]);
    let lines = Lines::default();
    with_log(&lines, || {
        for n in 1..=50 {
            world.send(PROVIDER, &usual(n));
            world.wait(0.01);
        }
    });
    let got = world.got(PROVIDER);
    assert!(got.iter().all(|got| got.what() == "100"));
    assert_eq!(got.len(), most);
    assert_eq!(world.legs(), [most, 0]);
    assert_eq!(world.events.drain(..).count(), most);
    // Another line has a pace of its own.
    let elsewhere = "3/203.0.113.10:5060";
    world.send(elsewhere, &usual(1));
    world.got_one(elsewhere, "100");
    comes_in(&mut world, 3);
    // Whoever has got nothing sends it again, each time after twice as long.
    let mut rings = None;
    for after in [0.5, 1.0, 2.0, 4.0] {
        world.wait(after);
        world.send(PROVIDER, &usual(50));
        if !world.got(PROVIDER).is_empty() {
            rings = rings.or(Some(after));
        }
    }
    assert_eq!(rings, Some(0.5));
    comes_in(&mut world, 1);
    let said = lines.lock().unwrap().join("\n");
    assert_eq!(said.matches("gets no reply yet").count(), 1, "{said}");
}

// The same call twice.

#[test]
fn a_call_that_comes_by_two_ways_rings_once() {
    let mut world = world(vec![line(), second()]);
    world.send(PROVIDER, &usual(1));
    world.got_one(PROVIDER, "100");
    let leg = comes_in(&mut world, 1);
    world.wait(0.05);
    let copy = usual(1).replace("z9hG4bKin", "z9hG4bKother");
    for at in [OTHER, PROVIDER] {
        world.send(at, &copy);
        world.got_one(at, "482");
        world.no_event();
    }
    // Also once somebody talks there.
    answer(&mut world, leg);
    world.got_one(PROVIDER, "200");
    world.send(OTHER, &copy);
    world.got_one(OTHER, "482");
    assert_eq!(world.legs(), [1, 0]);
    // These are other calls, although much of them is the same.
    let elsewhere = "3/203.0.113.10:5060";
    for (n, (at, line, old, new)) in [
        (elsewhere, 3, "in1@", "in1@"),
        (OTHER, 1, "in1@", "in2@"),
        (OTHER, 1, "tag=from1", "tag=from2"),
        (OTHER, 1, "CSeq: 1", "CSeq: 2"),
    ]
    .into_iter()
    .enumerate()
    {
        let branch = format!("z9hG4bKmore{n}");
        let other = usual(1).replace("z9hG4bKin", &branch).replace(old, new);
        world.send(at, &other);
        world.got_one(at, "100");
        comes_in(&mut world, line);
    }
}

/// The caller tries again after it was busy, and some providers change nothing but the branch.
#[test]
fn a_call_that_has_ended_can_come_again() {
    let mut world = world(vec![line()]);
    world.send(PROVIDER, &usual(1));
    world.got_one(PROVIDER, "100");
    let leg = comes_in(&mut world, 1);
    world.end(leg, Cause::Busy);
    world.got_one(PROVIDER, "486");
    world.send(PROVIDER, &usual(1).replace("z9hG4bKin", "z9hG4bKother"));
    world.got_one(PROVIDER, "100");
    assert_ne!(comes_in(&mut world, 1), leg);
}

// What can become of the line, and of us.

#[test]
fn a_call_in_goes_on_when_its_line_is_gone() {
    let mut world = world(vec![line()]);
    let (leg, ok) = talks(&mut world);
    changes(&mut world, Vec::new());
    world.send(PROVIDER, &usual(2));
    world.nothing_went_out();
    world.send(PROVIDER, &within(&ok, 2, "BYE", ""));
    world.got_one(PROVIDER, "200");
    assert_eq!(world.event(), gone(leg, Gone::HungUp));
}

#[test]
fn a_fault_of_ours_is_one_busy_call() {
    let is_broken = Arc::new(AtomicBool::new(false));
    let random = Box::new(Breaks(Repeatable::new(7), Arc::clone(&is_broken)));
    let mut world = made_of(vec![line()], random);
    is_broken.store(true, Ordering::Relaxed);
    let call = usual(1);
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.received(now, path(PROVIDER), call.as_bytes(), out);
    });
    is_broken.store(false, Ordering::Relaxed);
    let [(to, no)] = &out.packets[..] else {
        panic!("not one: {out:?}");
    };
    assert_eq!(*to, path(PROVIDER));
    assert!(no.starts_with(b"SIP/2.0 486 "));
    assert_eq!(out.events, []);
    world.no_leg_is_left();
    // The next one is taken.
    world.send(PROVIDER, &usual(2));
    world.got_one(PROVIDER, "100");
    comes_in(&mut world, 1);
}
