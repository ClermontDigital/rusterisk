//! How many calls for help there can be at once, and what becomes of one more.

use types::{GivenName, OfferId, Presence, Rejection, Side, TrunkId, limits};

use super::{registering::with_a_trunk, *};
use crate::{
    gate::For,
    leg::{Leg, Party},
    lines::Reach,
    message::{Parsed, parse},
    whose::Whose,
};

const NUMBER: &str = "sip:000@192.168.1.2";

/// Another call for help that is there already.
fn is_calling(world: &mut World, n: usize, whose: Option<Whose>) {
    let at = "192.168.1.77:5060";
    let mut phone = Phone::new("another", "", at);
    phone.n = u32::try_from(n).unwrap();
    let request = phone.request("INVITE", NUMBER, "<sip:000@a>", "");
    let Ok(Parsed::Request(request)) = parse(request.as_bytes(), path(at).remote()) else {
        panic!("it cannot be read");
    };
    let party = Party {
        id: LegId {
            lane: Lane::Emergency,
            ..leg(u64::try_from(n).unwrap())
        },
        record: record(),
        tag: n.to_string().into(),
        peer: types::Caller::Stranger(WayIn::LocalNetwork),
        path: path(at),
        reach: Reach::Inside,
    };
    let mut leg = Leg::received(world.now, party, &request, "sip:a@b");
    leg.whose = whose;
    world.sip.legs.put(world.now, leg);
}

/// What the exchange hears of a call that has no room.
#[track_caller]
fn is_in_vain(world: &mut World, at: &str, is_home: bool) {
    let event = world.event();
    let SignalEvent::InVain {
        from: types::Caller::Device(_),
        address,
        is_at_home,
        dialled,
        count: 1,
        ..
    } = &event
    else {
        panic!("{event:?}");
    };
    assert_eq!(*address, direct(at));
    assert_eq!((*is_at_home, dialled.as_str()), (is_home, "000"));
}

/// Calls 000 a second later, so that the exchange hears of each call alone. `None`: there was no
/// room, and the exchange has heard of that.
#[track_caller]
fn dials(world: &mut World, phone: &mut Phone, is_home: bool) -> Option<LegId> {
    world.wait(1.0);
    world.packets.clear();
    phone.invite(world, "000");
    let got = world.got(&phone.at);
    let codes: Vec<&str> = got.iter().map(Got::what).collect();
    if codes == ["503"] {
        is_in_vain(world, &phone.at, is_home);
        return None;
    }
    assert_eq!(codes, ["100"]);
    let event = world.event();
    let SignalEvent::Called {
        leg, is_at_home, ..
    } = event
    else {
        panic!("{event:?}");
    };
    assert_eq!(is_at_home, is_home);
    Some(leg)
}

/// Then there has to be an entry about it all the same, and it never becomes a call.
#[test]
fn a_call_for_help_that_nobody_has_room_for() {
    let mut world = World::new();
    for n in 0..limits::EMERGENCY_LEGS {
        assert!(world.sip.has_room(Lane::Emergency, None));
        is_calling(&mut world, n, None);
    }
    let mut phone = Phone::anna();
    let invite = phone.invite(&mut world, "000");
    let no = world.got_one(ANNA_AT, "503");
    // With it, a phone would not try again for a while.
    assert!(no.all("Retry-After").is_empty());
    is_in_vain(&mut world, ANNA_AT, false);
    let open = world.sip.legs.count_open(Lane::Emergency);
    assert_eq!(open, limits::EMERGENCY_LEGS);
    assert_eq!(world.repeats(1.0, ANNA_AT), each(&[0.5], "503"));
    let leg = leg(0);
    let caller = Caller { phone, invite, leg };
    world.send(ANNA_AT, &caller.about_invite("ACK", no.header("To")));
    world.wait(10.0);
    world.nothing_went_out();
    world.no_event();
}

/// Whoever has its password somewhere else takes nothing from the phone at home.
#[test]
fn a_device_has_three_calls_for_help_at_home_and_three_elsewhere() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    let contact = ben.register(&mut world);
    // Emergency services call back. That is not one of his.
    let back = LegId {
        lane: Lane::Emergency,
        ..leg(1)
    };
    call(&mut world, back, contact);
    world.packets.clear();
    let most = limits::EMERGENCY_LEGS_PER_DEVICE;
    let mut first = None;
    for n in 0..most + 2 {
        let leg = dials(&mut world, &mut ben, true);
        assert_eq!(leg.is_some(), n < most, "{n}");
        first = first.or(leg);
    }
    let others = ["192.168.1.98:5060", "192.168.1.99:5060"];
    let mut others = others.map(|at| Phone::new(BEN, "ben's", at));
    for n in 0..most + 2 {
        let leg = dials(&mut world, &mut others[n % 2], false);
        assert_eq!(leg.is_some(), n < most, "{n}");
    }
    // Nobody else notices.
    assert!(dials(&mut world, &mut Phone::anna(), false).is_some());
    // One that is over makes room, and only where it was.
    world.end(first.unwrap(), Cause::NoTrunk);
    world.packets.clear();
    assert_eq!(dials(&mut world, &mut others[0], false), None);
    assert!(dials(&mut world, &mut ben, true).is_some());
    assert_eq!(dials(&mut world, &mut ben, true), None);
}

/// Somebody who has not signed in, on a local network or over TLS with the name of a phone. The
/// first name is Anna's. One of them can have several addresses, or several ways to write one.
fn stranger(over_tls: bool, n: usize, address: usize) -> Whose {
    let (way_in, address) = if over_tls {
        let name = match n {
            1 => ANNA.to_owned(),
            _ => format!("d{n:016x}"),
        };
        let name = GivenName::new(DeviceId::parse(&name).unwrap());
        let address = format!("203.0.{n}.{address}").parse().unwrap();
        (WayIn::Tls(name), Where::Front(address))
    } else {
        let how = ["", "::ffff:"][address % 2];
        let address = format!("{how}192.168.7.{n}").parse().unwrap();
        (WayIn::LocalNetwork, Where::Direct(address))
    };
    Whose::new(&types::Caller::Stranger(way_in), address, false).unwrap()
}

/// 30 strangers call for help, each five times at once. Gives how many get through. No phone can do
/// that yet, so the calls are put in here.
fn strangers_call(world: &mut World, over_tls: bool) -> usize {
    let mut all = 0;
    for n in 1..=30 {
        let mut own = 0;
        for address in 0..5 {
            let whose = stranger(over_tls, n, address);
            if world.sip.has_room(Lane::Emergency, Some(&whose)) {
                let number = all + if over_tls { 100 } else { 0 };
                is_calling(world, number, Some(whose));
                own += 1;
                all += 1;
            }
        }
        assert!(own <= limits::LEGS_PER_STRANGER, "{own}");
        assert!(n > 1 || own == limits::LEGS_PER_STRANGER, "{own}");
    }
    all
}

#[test]
fn strangers_have_a_share_of_the_room_for_help() {
    let people = [(ANNA, "anna's")];
    for (revision, devices, most) in [
        (1, &people[..], limits::STRANGER_LEGS),
        // There is a list, and nobody is in it.
        (1, &people[..0], limits::STRANGER_LEGS),
        // Only what was left of another one, with the phones in it.
        (0, &people[..], limits::STRANGER_LEGS),
        (0, &people[..0], limits::STRANGER_LEGS_WITHOUT_LIST),
    ] {
        // Whoever comes first takes nothing from those who come the other way.
        for ways in [[false, true], [true, false]] {
            let mut new = Site::clone(&site(devices));
            new.revision = revision;
            let mut world = World::with(Arc::new(new));
            for over_tls in ways {
                let most = if over_tls {
                    limits::STRANGER_LEGS
                } else {
                    most
                };
                assert_eq!(strangers_call(&mut world, over_tls), most, "{over_tls}");
            }
            // As soon as there are phones, the smaller share holds again. No call ends for that.
            world.act(|sip, now, out| sip.site(now, site(&people), out));
            world.no_event();
            world.nothing_went_out();
            let open = world.sip.legs.count_open(Lane::Emergency);
            assert_eq!(open, most + limits::STRANGER_LEGS);
            for over_tls in ways {
                let other = stranger(over_tls, 31, 0);
                assert!(!world.sip.has_room(Lane::Emergency, Some(&other)));
            }
            // Somebody has given her name, and that takes nothing from her.
            assert!(dials(&mut world, &mut Phone::anna(), false).is_some());
        }
    }
}

#[test]
fn calls_of_phones_take_no_room_from_strangers() {
    let mut world = World::new();
    for phone in [&mut Phone::anna(), &mut Phone::ben()] {
        while dials(&mut world, phone, false).is_some() {}
    }
    for over_tls in [false, true] {
        let calls = strangers_call(&mut world, over_tls);
        assert_eq!(calls, limits::STRANGER_LEGS, "{over_tls}");
    }
}

/// How many calls the exchange has heard of that nobody took, in how many events.
#[track_caller]
pub fn counts_in_vain(world: &mut World) -> (u32, usize) {
    let counts = world.events.drain(..).filter_map(|event| match event {
        SignalEvent::InVain { count, .. } => Some(count),
        SignalEvent::Called { .. } => None,
        other => panic!("{other:?}"),
    });
    let counts: Vec<u32> = counts.collect();
    (counts.iter().sum(), counts.len())
}

#[test]
fn whoever_dials_too_often_takes_nothing_from_the_phone_at_home() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    ben.register(&mut world);
    let mut other = Phone::new(BEN, "ben's", "192.168.1.99:5060");
    for n in 0..30 {
        other.invite(&mut world, "000");
        let is_taken = n < limits::EMERGENCY_LEGS_PER_DEVICE;
        world.got_one(&other.at, if is_taken { "100" } else { "503" });
    }
    let refused = 30 - u32::try_from(limits::EMERGENCY_LEGS_PER_DEVICE).unwrap();
    assert_eq!(counts_in_vain(&mut world), (1, 1));
    ben.invite(&mut world, "000");
    world.got_one(BEN_AT, "100");
    let SignalEvent::Called { is_at_home, .. } = world.event() else {
        panic!("no call");
    };
    assert!(is_at_home);
    world.wait(1.0);
    assert_eq!(counts_in_vain(&mut world), (refused - 1, 1));
    world.wait(10.0);
    world.no_event();
}

/// The exchange has no room for what it should hear now. The engine gives everything back, and ends
/// the legs that nobody knows.
fn nothing_is_heard(world: &mut World) {
    for event in std::mem::take(&mut world.events) {
        let leg = match &event {
            SignalEvent::Called { leg, .. } => Some(*leg),
            _ => None,
        };
        world.act(|sip, now, out| sip.not_heard(now, event, out));
        if let Some(leg) = leg {
            world.end(leg, Cause::Broken);
        }
    }
}

#[test]
fn a_call_for_help_that_the_exchange_has_not_heard_is_told_a_second_later() {
    let mut world = World::new();
    let other = "192.168.1.99:5060";
    let mut phones = [Phone::ben(), Phone::anna(), Phone::new(BEN, "ben's", other)];
    phones[0].register(&mut world);
    let mut expected = Vec::new();
    for phone in &mut phones {
        phone.invite(&mut world, "000");
        nothing_is_heard(&mut world);
        let got = world.got(&phone.at);
        assert_eq!(
            got.iter().map(Got::what).collect::<Vec<_>>(),
            ["100", "503"]
        );
        assert!(got[1].all("Retry-After").is_empty());
        let address = direct(&phone.at);
        expected.push((address, phone.at == BEN_AT, "000".to_owned(), 1));
    }
    expected.sort();
    // The second time there is no room for that either.
    for is_heard in [false, true] {
        world.no_event();
        world.wait(0.9);
        world.no_event();
        world.wait(0.1);
        let told = world.events.iter().map(|event| match event {
            SignalEvent::InVain {
                from: types::Caller::Device(_),
                address,
                is_at_home,
                dialled,
                count,
                ..
            } => (*address, *is_at_home, dialled.as_str().to_owned(), *count),
            other => panic!("{other:?}"),
        });
        let mut told: Vec<_> = told.collect();
        told.sort();
        assert_eq!(told, expected);
        match is_heard {
            true => world.events.clear(),
            false => nothing_is_heard(&mut world),
        }
    }
    world.wait(10.0);
    world.no_event();
}

/// What the exchange would have heard of a call of somebody on this address who has not signed in.
fn call_of_stranger(world: &mut World, address: &str) -> SignalEvent {
    let from = types::Caller::Stranger(WayIn::LocalNetwork);
    let address = Where::Direct(address.parse().unwrap());
    let whose = Whose::new(&from, address, false).unwrap();
    world.sip.dials.take(world.now, &whose, None);
    SignalEvent::Called {
        leg: LegId {
            lane: Lane::Emergency,
            ..leg(1)
        },
        record: record(),
        from,
        address,
        is_at_home: false,
        dialled: types::Dialled::parse("000").unwrap(),
        unknown: None,
        shown: None,
        sdp: None,
    }
}

#[test]
fn strangers_whom_the_exchange_has_not_heard_are_told_one_by_one() {
    let mut world = World::new();
    for address in ["192.168.7.1", "192.168.7.2", "::ffff:192.168.7.1"] {
        let event = call_of_stranger(&mut world, address);
        world.act(|sip, now, out| sip.not_heard(now, event, out));
        world.no_event();
    }
    world.wait(1.0);
    let told = world.events.drain(..).map(|event| match event {
        SignalEvent::InVain { address, count, .. } => (address.ip().to_string(), count),
        other => panic!("{other:?}"),
    });
    let mut told: Vec<_> = told.collect();
    told.sort();
    let expected = [("192.168.7.1", 2), ("192.168.7.2", 1)];
    assert_eq!(told, expected.map(|(address, n)| (address.to_owned(), n)));
    world.wait(10.0);
    world.no_event();
}

#[test]
fn only_a_call_for_help_that_the_exchange_has_not_heard_is_kept() {
    let mut world = World::new();
    let lines = Lines::default();
    with_log(&lines, || {
        Phone::anna().invite(&mut world, "102");
        let SignalEvent::Called { leg, .. } = world.events[0] else {
            panic!("no call");
        };
        world.events.push_back(SignalEvent::Confirmed { leg });
        let why = Gone::HungUp;
        world.events.push_back(SignalEvent::Gone { leg, why });
        nothing_is_heard(&mut world);
        world.wait(10.0);
        world.no_event();
        assert_eq!(*lines.lock().unwrap(), [""; 0]);

        // What was a number in an event before has its line in the log already.
        let event = call_of_stranger(&mut world, "192.168.7.1");
        let again = event.clone().in_vain().unwrap();
        world.act(|sip, now, out| sip.not_heard(now, again, out));
        assert_eq!(*lines.lock().unwrap(), [""; 0]);
        world.act(|sip, now, out| sip.not_heard(now, event, out));
        let lines = lines.lock().unwrap();
        let [line] = &lines[..] else {
            panic!("{lines:?}");
        };
        for part in ["ERROR", "was not taken", "no room", "192.168.7.1"] {
            assert!(line.contains(part), "{line}");
        }
    });
    world.wait(1.0);
    assert_eq!(counts_in_vain(&mut world), (2, 1));
}

#[test]
fn before_a_stop_the_exchange_hears_of_everything_that_waits() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    for _ in 0..30 {
        anna.invite(&mut world, "000");
    }
    let refused = 30 - u32::try_from(limits::EMERGENCY_LEGS_PER_DEVICE).unwrap();
    assert_eq!(counts_in_vain(&mut world), (1, 1));
    let stranger = call_of_stranger(&mut world, "192.168.7.1");
    world.act(|sip, now, out| sip.not_heard(now, stranger, out));
    world.act(Sip::tell_all);
    assert_eq!(counts_in_vain(&mut world), (refused, 2));
    world.act(Sip::tell_all);
    world.wait(10.0);
    world.no_event();
}

/// So nobody takes up memory who only sends something, and no phone that signs in.
#[test]
fn only_a_call_for_help_that_answers_a_challenge_is_counted() {
    let mut world = World::new();
    let counts = |world: &World| format!("{:?}", world.sip.dials);
    let nobody = counts(&world);
    let more = format!("Contact: <sip:a@b>\r\n{}", with_body(OFFER));
    let mut anna = Phone::anna();
    anna.invite(&mut world, "102");
    world.got_one(ANNA_AT, "100");
    world.event();
    for n in 20..50 {
        let at = format!("192.168.1.{n}:5060");
        let mut phone = Phone::new(ANNA, "not hers", &at);
        for (method, uri) in [
            ("INVITE", "sip:102@192.168.1.2"),
            ("REGISTER", "sip:192.168.1.2"),
        ] {
            phone.signed(&mut world, method, uri, "<sip:a@a>", &more);
            world.got_one(&at, "401");
        }
        // The challenge of somebody else.
        phone.nonce.clone_from(&anna.nonce);
        phone.signed(&mut world, "INVITE", NUMBER, "<sip:000@a>", &more);
        world.got_one(&at, "401");
    }
    Phone::ben().register(&mut world);
    assert_eq!(counts(&world), nobody);
    for phone in [&mut anna, &mut Phone::new(ANNA, "not hers", BEN_AT)] {
        let before = counts(&world);
        phone.invite(&mut world, "000");
        world.got_one(&phone.at, "100");
        assert_ne!(counts(&world), before);
    }
}

/// A call for help that is connected, as if this one had made it. With our yes.
fn talks(world: &mut World, n: usize, peer: &types::Caller, at: &str) -> (Caller, Got) {
    is_calling(world, n, None);
    let id = LegId {
        lane: Lane::Emergency,
        ..leg(u64::try_from(n).unwrap())
    };
    let mut leg = world.sip.legs.take(id).unwrap();
    leg.peer = peer.clone();
    if let types::Caller::Trunk(line) = peer {
        leg.record = None;
        // Its line lets it in.
        world.sip.gate.keep(For::Leg(id), *line);
    }
    (leg.path, leg.invited_from) = (path(at), path(at));
    world.sip.legs.put(world.now, leg);
    let phone = Caller {
        phone: Phone::anna(),
        invite: String::new(),
        leg: id,
    };
    answer(world, id);
    let ok = world.got_one(at, "200");
    world.send(at, &phone.within("ACK", &ok, ""));
    // It wanted our offer and has not answered it. Nobody acts on that here.
    let (leg, by) = (id, Side::Them);
    let (id, why) = (OfferId { by, n: 0 }, Rejection::NotAcceptable);
    let rejected = SignalEvent::Rejected { leg, id, why };
    world.events(&[SignalEvent::Confirmed { leg }, rejected]);
    (phone, ok)
}

/// Nobody can see whether the phone of a stranger has begun anew, or the machine of a provider.
#[test]
fn whoever_has_no_sign_in_is_gone_with_a_481_alone() {
    use types::Caller::{Device, Stranger, Trunk};
    let phone = "192.168.1.77:5060";
    let anna = DeviceId::parse(ANNA).unwrap();
    for (peer, at, presence) in [
        (Stranger(WayIn::LocalNetwork), phone, Presence::Gone),
        (
            Stranger(WayIn::Tls(GivenName::new(anna.clone()))),
            phone,
            Presence::Gone,
        ),
        (Device(anna), phone, Presence::Replied),
        (Trunk(TrunkId(1)), "1/192.168.1.77:5060", Presence::Gone),
    ] {
        let mut world = World::with(with_a_trunk("192.168.1.77"));
        let (Caller { leg, .. }, _) = talks(&mut world, 1, &peer, at);
        world.order(SignalOrder::Ask { leg });
        let question = world.got_one(at, "OPTIONS");
        world.send(at, &question.reply("481 Unknown", "", ""));
        let asked = SignalEvent::Asked {
            leg,
            phone: presence,
        };
        assert_eq!(world.event(), asked, "{peer:?}");
        // That alone ends no call.
        world.nothing_went_out();
        world.no_event();
        assert_eq!(world.sip.open(), [leg]);
    }
}

#[test]
fn whoever_is_no_device_asks_twenty_times_a_second_in_each_call() {
    use types::Caller::{Stranger, Trunk};
    let phone = "192.168.1.77:5060";
    let given = GivenName::new(DeviceId::parse(ANNA).unwrap());
    for (peer, at) in [
        (Stranger(WayIn::LocalNetwork), phone),
        (Stranger(WayIn::Tls(given)), phone),
        (Trunk(TrunkId(1)), "1/192.168.1.77:5060"),
    ] {
        let mut world = World::with(with_a_trunk("192.168.1.77"));
        let calls = [1, 2].map(|n| talks(&mut world, n, &peer, at));
        let ask = |world: &mut World, (phone, ok): &(Caller, Got), method: &str, code: &str| {
            world.packets.clear();
            world.send(at, &phone.within(method, ok, ""));
            world.got_one(at, code);
        };
        for n in 0..30 {
            let is_too_much = n >= limits::REQUESTS_PER_SECOND;
            let code = match peer {
                _ if !is_too_much => "200",
                // After a 500, a provider may leave the line alone for minutes.
                Trunk(_) => "491",
                _ => "500",
            };
            ask(&mut world, &calls[0], "OPTIONS", code);
        }
        // Another call has its own room, and hanging up needs none.
        ask(&mut world, &calls[1], "OPTIONS", "200");
        world.wait(1.0);
        ask(&mut world, &calls[0], "OPTIONS", "200");
        for _ in 0..30 {
            ask(&mut world, &calls[0], "BYE", "200");
        }
    }
}

#[test]
fn the_log_says_once_a_minute_that_calls_for_help_were_not_taken() {
    let lines = Lines::default();
    with_log(&lines, || {
        let mut world = World::new();
        let mut anna = Phone::anna();
        for _ in 0..limits::EMERGENCY_LEGS_PER_DEVICE + 2 {
            anna.invite(&mut world, "000");
        }
        world.wait(limits::EMERGENCY_LOG_EVERY.as_secs_f64());
        for _ in 0..30 {
            anna.invite(&mut world, "000");
        }
    });
    let lines = lines.lock().unwrap();
    let lines: Vec<&String> = lines.iter().filter(|it| it.contains("not taken")).collect();
    let [first, second] = lines[..] else {
        panic!("{lines:?}");
    };
    for (line, unsaid) in [(first, "unsaid=0 "), (second, "unsaid=1 ")] {
        for part in ["ERROR ", unsaid, SHORT, "address=192.168.1.11 ", "no room"] {
            assert!(line.contains(part), "no {part:?} in {line}");
        }
    }
}
