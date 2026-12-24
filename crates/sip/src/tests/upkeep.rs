//! What the engine asks for, apart from calls: hard times, a restart, and faults.

use types::Registration;

use super::*;

// More to do than the engine can manage.

#[test]
fn a_busy_engine_takes_only_calls_for_help() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let mut ben = Phone::ben();
    let uri = "sip:101@192.168.1.2";
    let contact = format!("Contact: <sip:{BEN}@{BEN_AT}>\r\n");
    let invite = ben.request("INVITE", uri, &format!("<{uri}>"), &contact);
    world.sip.busy(true);
    for _ in 0..2 {
        world.send(BEN_AT, &invite);
        world.got_one(BEN_AT, "503");
    }
    assert_eq!(world.sip.legs.iter().count(), 1);
    assert_eq!(world.sip.next_due(), None);
    world.no_event();

    // What has begun goes on.
    world.send(ANNA_AT, &caller.invite);
    world.got_one(ANNA_AT, "100");
    answer(&mut world, caller.leg);
    let ok = world.got_one(ANNA_AT, "200");
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    world.event();
    ben.register(&mut world);
    ben.invite(&mut world, "000");
    world.got_one(BEN_AT, "100");
    let SignalEvent::Called { leg, .. } = world.event() else {
        panic!("no call");
    };
    assert_eq!(leg.lane, Lane::Emergency);

    world.sip.busy(false);
    ben.invite(&mut world, "101");
    world.got_one(BEN_AT, "100");
    world.event();
}

// A restart.

fn kept(world: &mut World) -> Vec<Registration> {
    let mut kept = Vec::new();
    world.act(|sip, now, _| kept = sip.registrations(now));
    kept
}

fn restore(world: &mut World, kept: &[Registration]) {
    world.act(|sip, now, out| sip.restore(now, kept.to_vec(), out));
}

/// Where Ben's phone was.
fn ben_was_here() -> Registration {
    Registration {
        device: DeviceId::parse(BEN).unwrap(),
        contact: format!("sip:{BEN}@{BEN_AT};x=y").into(),
        address: BEN_AT.parse().unwrap(),
        seconds_left: 3000,
    }
}

#[track_caller]
fn ben_is_here(event: SignalEvent) -> ContactId {
    let SignalEvent::Registered {
        device,
        contact,
        address,
    } = event
    else {
        panic!("{event:?}");
    };
    assert_eq!((device.as_str(), &*address.to_string()), (BEN, "192.168.1.12"));
    contact
}

#[test]
fn a_phone_can_be_called_after_a_restart() {
    let mut world = World::new();
    Phone::anna().register(&mut world);
    Phone::ben().register(&mut world);
    world.wait(600.0);
    let all = kept(&mut world);
    assert_eq!(all.len(), 2);
    assert_eq!(all[1], ben_was_here());

    let mut world = World::new();
    restore(&mut world, &all);
    assert_eq!(kept(&mut world), all);
    let anna = world.events.pop_front();
    assert!(matches!(anna, Some(SignalEvent::Registered { .. })));
    let contact = ben_is_here(world.event());
    call(&mut world, leg(1), contact);
    let invite = world.got_one(BEN_AT, "INVITE");
    let start = format!("INVITE sip:{BEN}@{BEN_AT};x=y SIP/2.0");
    assert_eq!(invite.start(), start);
    world.end(leg(1), Cause::HungUp);

    // It comes back before its time is over, and is still the same phone.
    world.wait(2000.0);
    world.got(BEN_AT);
    assert_eq!(Phone::ben().register(&mut world), contact);
    world.wait(1000.0);
    let device = DeviceId::parse(ANNA).unwrap();
    assert_eq!(world.event(), SignalEvent::Unregistered { device });
}

#[test]
fn what_was_kept_has_to_make_sense() {
    let good = ben_was_here();
    let place = |place: &str| -> Registration {
        let contact = place.into();
        Registration {
            contact,
            ..good.clone()
        }
    };
    let at = |address: &str| -> Registration {
        let address = address.parse().unwrap();
        Registration {
            address,
            ..good.clone()
        }
    };
    let nobody = DeviceId::parse("d00000000000000c3").unwrap();
    for bad in [
        Registration {
            device: nobody,
            ..good.clone()
        },
        Registration {
            seconds_left: 0,
            ..good.clone()
        },
        at("203.0.113.9:5060"),
        at("192.168.1.12:0"),
        place(""),
        place("hello"),
        place("tel:102"),
        place("sip:ben@192.168.1.12?Subject=x"),
        place("sip:ben@192.168.1.12\r\nEvil: yes"),
    ] {
        let mut world = World::new();
        restore(&mut world, std::slice::from_ref(&bad));
        assert!(world.events.is_empty(), "{bad:?}");
        assert_eq!(kept(&mut world), []);
    }
    let mut world = World::new();
    let seconds_left = u32::MAX;
    let long = Registration {
        seconds_left,
        ..good
    };
    restore(&mut world, &[long.clone(), long]);
    ben_is_here(world.event());
    assert_eq!(kept(&mut world)[0].seconds_left, 3600);
}

#[test]
fn a_phone_that_was_quicker_knows_better() {
    let mut world = World::new();
    let moved = "192.168.1.12:40001";
    Phone::new(BEN, "ben's", moved).register(&mut world);
    let before = kept(&mut world);
    restore(&mut world, &[ben_was_here()]);
    world.no_event();
    assert_eq!(kept(&mut world), before);
}

// Messages that got lost between the exchange and us.

fn check(world: &mut World, lane: Lane, legs: &[LegId]) {
    let legs = legs.to_vec();
    world.order(SignalOrder::Check { lane, legs });
}

#[test]
fn a_leg_that_only_one_side_knows() {
    let mut world = World::new();
    let anna = Caller::calls(&mut world, "102").leg;
    let (ben, invite) = ring_ben(&mut world, 1);
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    world.event();
    world.wait(4.9);
    // The exchange may not have heard of them yet.
    check(&mut world, Lane::Ordinary, &[]);
    world.wait(0.1);
    check(&mut world, Lane::Ordinary, &[ben, anna]);
    check(&mut world, Lane::Emergency, &[]);
    world.nothing_went_out();
    world.no_event();

    check(&mut world, Lane::Ordinary, &[anna, leg(7), ben]);
    assert_eq!(world.event(), gone(leg(7), Gone::Broken));
    check(&mut world, Lane::Ordinary, &[ben]);
    world.got_one(ANNA_AT, "500");
    check(&mut world, Lane::Ordinary, &[]);
    world.got_one(BEN_AT, "CANCEL");
    // They are finishing, and there is nothing more to say about them.
    check(&mut world, Lane::Ordinary, &[ben, anna]);
    world.nothing_went_out();
    world.no_event();
    world.wait(60.0);
    world.packets.clear();
    world.no_leg_is_left();
    check(&mut world, Lane::Ordinary, &[ben]);
    assert_eq!(world.event(), gone(ben, Gone::Broken));
}
