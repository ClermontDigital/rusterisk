//! How many calls for help there can be at once, and what becomes of one more.

use std::net::IpAddr;

use types::limits;

use super::*;
use crate::{
    leg::{Leg, Party},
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
        peer: types::Caller::Stranger,
        path: path(at),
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
    assert_eq!(*address, path(at).remote().unwrap().ip());
    assert_eq!((*is_at_home, dialled.as_str()), (is_home, "000"));
}

/// Calls 000. `None`: there was no room, and the exchange has heard of that.
#[track_caller]
fn dials(world: &mut World, phone: &mut Phone, is_home: bool) -> Option<LegId> {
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

/// 30 addresses call for help without a sign-in, each five times at once. Gives how many get
/// through. No phone can do that yet, so the calls are put in here.
fn strangers_call(world: &mut World) -> usize {
    let mut all = 0;
    for n in 1..=30 {
        let mut own = 0;
        for how in ["", "::ffff:", "", "::ffff:", ""] {
            let address: IpAddr = format!("{how}192.168.7.{n}").parse().unwrap();
            let whose = Whose::new(&types::Caller::Stranger, address, false);
            if world.sip.has_room(Lane::Emergency, whose.as_ref()) {
                is_calling(world, all, whose);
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
        let mut new = Site::clone(&site(devices));
        new.revision = revision;
        let mut world = World::with(Arc::new(new));
        assert_eq!(strangers_call(&mut world), most);
        // As soon as there are phones, the smaller share holds again. No call ends for that.
        world.act(|sip, now, out| sip.site(now, site(&people), out));
        world.no_event();
        world.nothing_went_out();
        assert_eq!(world.sip.legs.count_open(Lane::Emergency), most);
        let other = Whose::Stranger("192.168.8.1".parse().unwrap());
        assert!(!world.sip.has_room(Lane::Emergency, Some(&other)));
        assert!(dials(&mut world, &mut Phone::anna(), false).is_some());
    }
}

#[test]
fn calls_of_phones_take_no_room_from_strangers() {
    let mut world = World::new();
    for phone in [&mut Phone::anna(), &mut Phone::ben()] {
        while dials(&mut world, phone, false).is_some() {}
    }
    assert_eq!(strangers_call(&mut world), limits::STRANGER_LEGS);
}
