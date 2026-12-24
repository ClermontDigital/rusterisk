//! What the engine asks for, apart from calls: hard times, a restart, and faults.

use std::panic::{AssertUnwindSafe, catch_unwind};

use types::{OfferId, Random, Registration, Rejection, Side};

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
    assert_eq!(
        (device.as_str(), &*address.to_string()),
        (BEN, "192.168.1.12")
    );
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
    let Some(SignalEvent::Registered { contact: annas, .. }) = anna else {
        panic!("{anna:?}");
    };
    let contact = ben_is_here(world.event());
    assert_ne!(contact, annas);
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
fn a_phone_that_does_not_come_back_after_a_restart() {
    let mut world = World::new();
    restore(&mut world, &[ben_was_here()]);
    ben_is_here(world.event());
    world.wait(2999.0);
    world.no_event();
    world.wait(1.0);
    let device = DeviceId::parse(BEN).unwrap();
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

// Faults of our own.

/// Does something that breaks, and gives what is in `out` afterwards.
fn breaks(world: &mut World, mut out: Out, act: impl FnOnce(&mut Sip, Now, &mut Out)) -> Out {
    let now = Now {
        since_start: world.now,
        wall: Timestamp::UNIX_EPOCH,
    };
    let act = AssertUnwindSafe(|| act(&mut world.sip, now, &mut out));
    assert!(catch_unwind(act).is_err(), "it did not break");
    world.sip.recover(&mut out);
    out
}

fn only(event: SignalEvent) -> Out {
    Out {
        events: vec![event],
        ..Out::default()
    }
}

#[test]
fn a_fault_ends_one_leg_and_leaves_nothing_of_it() {
    for answers in [false, true] {
        let mut world = World::new();
        let (other, _) = talk_to_ben(&mut world, 1);
        let caller = Caller::calls(&mut world, "*991");
        let leg = caller.leg;
        let order = match answers {
            true => SignalOrder::Answer {
                leg,
                sdp: sdp(ANSWER),
            },
            false => SignalOrder::End {
                leg,
                why: Cause::NotFound,
            },
        };
        let out = breaks(&mut world, Out::default(), |sip, now, out| {
            sip.order(now, order, out);
        });
        assert_eq!(out, only(gone(leg, Gone::Broken)));

        // Neither side finds it any more.
        answer(&mut world, leg);
        world.nothing_went_out();
        world.send(ANNA_AT, &caller.cancel());
        world.got_one(ANNA_AT, "481");
        world.no_event();
        // The other call does not notice.
        world.end(other, Cause::HungUp);
        let bye = world.got_one(BEN_AT, "BYE");
        world.send(BEN_AT, &bye.reply("200 OK", "", ""));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_leg_is_left();
    }
}

#[test]
fn a_fault_takes_nothing_from_what_was_done_before() {
    let mut world = World::new();
    let good = Caller::calls(&mut world, "102").leg;
    let mut anna = Phone::new(ANNA, "anna's", "192.168.1.11:40001");
    anna.n = 100;
    anna.invite(&mut world, "*991");
    world.packets.clear();
    let SignalEvent::Called { leg: bad, .. } = world.event() else {
        panic!("no call");
    };
    let ring = |leg| SignalOrder::Progress { leg, early: None };
    let mut out = Out::default();
    let now = Now {
        since_start: world.now,
        wall: Timestamp::UNIX_EPOCH,
    };
    let missing = SignalOrder::Check {
        lane: Lane::Emergency,
        legs: vec![leg(7)],
    };
    world.sip.order(now, missing, &mut out);
    world.sip.order(now, ring(good), &mut out);
    let before = out.clone();
    assert_eq!(before.packets.len(), 1);
    let out = breaks(&mut world, out, |sip, now, out| {
        sip.order(now, ring(bad), out);
    });
    assert_eq!(out.packets, before.packets);
    let events = [leg(7), bad].map(|leg| gone(leg, Gone::Broken));
    assert_eq!(out.events, events);
}

#[test]
fn a_fault_after_the_end_is_not_reported() {
    let mut world = World::new();
    let (leg, _) = talk_to_ben(&mut world, 1);
    world.end(leg, Cause::HungUp);
    world.got_one(BEN_AT, "BYE");
    every_step_breaks(&mut world, leg, true);
    world.now = world.sip.next_due().unwrap();
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.due(now, out)
    });
    assert_eq!(out, Out::default());
    world.no_leg_is_left();
}

#[test]
fn a_fault_in_a_timer_does_not_hold_up_the_others() {
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    for n in 1..=3 {
        call(&mut world, leg(n), contact);
    }
    world.packets.clear();
    every_step_breaks(&mut world, leg(2), true);

    world.now += Duration::from_millis(500);
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.due(now, out)
    });
    // The first one was done already, and it stays done.
    assert_eq!(out.packets.len(), 1);
    assert_eq!(out.events, [gone(leg(2), Gone::Broken)]);
    // The last one is still due, and its fault does not come again.
    assert_eq!(world.sip.next_due(), Some(world.now));
    world.act(|sip, now, out| sip.due(now, out));
    world.got_one(BEN_AT, "INVITE");
    world.no_event();
    assert_eq!(world.sip.legs.iter().count(), 2);
}

/// Every step of this leg from now on.
fn every_step_breaks(world: &mut World, leg: LegId, is_faulty: bool) {
    let mut leg = world.sip.legs.take(leg).unwrap();
    leg.is_faulty = is_faulty;
    world.sip.legs.put(world.now, leg);
}

#[test]
fn a_connected_call_for_help_survives_a_fault() {
    let mut world = World::new();
    let (caller, ok) = Caller::talks_to(&mut world, "000");
    let leg = caller.leg;
    every_step_breaks(&mut world, leg, true);

    // Both sides hear that it did not work, and go on as before.
    let hold = caller.within("INVITE", &ok, &with_body(OFFER));
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.received(now, path(ANNA_AT), hold.as_bytes(), out);
    });
    assert_eq!(out.events, []);
    let [(to, reply)] = &out.packets[..] else {
        panic!("{out:?}");
    };
    assert_eq!(*to, path(ANNA_AT));
    assert!(reply.starts_with(b"SIP/2.0 500 "));
    let id = OfferId { by: Side::Us, n: 0 };
    let sdp = sdp(ANSWER);
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.order(now, SignalOrder::Offer { leg, id, sdp }, out);
    });
    let why = Rejection::NotAcceptable;
    assert_eq!(out, only(SignalEvent::Rejected { leg, id, why }));

    every_step_breaks(&mut world, leg, false);
    world.send(ANNA_AT, &hold);
    world.got_one(ANNA_AT, "100");
    assert!(matches!(world.event(), SignalEvent::Offered { .. }));
    world.send(ANNA_AT, &caller.within("BYE", &ok, ""));
    world.got_all(ANNA_AT, &["200", "487"]);
    assert_eq!(world.event(), gone(leg, Gone::HungUp));
    world.wait(60.0);
    world.packets.clear();
    world.no_leg_is_left();
}

#[test]
fn a_timer_that_breaks_a_call_for_help_rests() {
    let mut world = World::new();
    let leg = Caller::calls(&mut world, "000").leg;
    answer(&mut world, leg);
    world.got_one(ANNA_AT, "200");
    every_step_breaks(&mut world, leg, true);
    for _ in 0..3 {
        world.now = world.sip.next_due().unwrap();
        let out = breaks(&mut world, Out::default(), |sip, now, out| {
            sip.due(now, out)
        });
        assert_eq!(out, Out::default());
        let next = world.now + Duration::from_secs(1);
        assert_eq!(world.sip.next_due(), Some(next));
    }
    every_step_breaks(&mut world, leg, false);
    world.wait(1.0);
    world.got_one(ANNA_AT, "200");
    world.no_event();
}

#[test]
fn a_fault_ends_a_call_that_cannot_or_need_not_go_on() {
    for (number, is_answered, what) in [
        ("000", true, "BYE"),
        ("000", true, "End"),
        ("000", true, "Check"),
        ("000", false, "Progress"),
        ("102", true, "OPTIONS"),
    ] {
        let mut world = World::new();
        let caller = Caller::calls(&mut world, number);
        let leg = caller.leg;
        let mut request = String::new();
        if is_answered {
            answer(&mut world, leg);
            let ok = world.got_one(ANNA_AT, "200");
            world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
            assert_eq!(world.event(), SignalEvent::Confirmed { leg });
            request = caller.within(what, &ok, "");
        }
        every_step_breaks(&mut world, leg, true);
        world.now += Duration::from_secs(10);
        let out = breaks(&mut world, Out::default(), |sip, now, out| {
            let order = match what {
                "End" => SignalOrder::End {
                    leg,
                    why: Cause::HungUp,
                },
                "Check" => SignalOrder::Check {
                    lane: Lane::Emergency,
                    legs: Vec::new(),
                },
                "Progress" => SignalOrder::Progress { leg, early: None },
                _ => {
                    sip.received(now, path(ANNA_AT), request.as_bytes(), out);
                    return;
                }
            };
            sip.order(now, order, out);
        });
        assert_eq!(out, only(gone(leg, Gone::Broken)), "{number} {what}");
        world.no_leg_is_left();
    }
}

#[test]
fn a_fault_before_there_is_a_leg() {
    struct Broken;
    impl Random for Broken {
        fn fill(&mut self, _: &mut [u8]) {
            panic!("it is broken");
        }
    }
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    let mut anna = Phone::anna();
    anna.invite(&mut world, "102");
    world.packets.clear();
    world.event();
    let random = std::mem::replace(&mut world.sip.random, Box::new(Broken));

    // The exchange knows a leg that it calls, so it has to hear of it.
    let order = SignalOrder::Call {
        leg: leg(1),
        to: bens_phone(contact),
        shown: Shown {
            number: None,
            name: None,
        },
        call: None,
        sdp: sdp(OFFER),
    };
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.order(now, order, out);
    });
    assert_eq!(out, only(gone(leg(1), Gone::Broken)));
    // It has not heard of this one yet.
    let more = format!("Contact: <sip:a@b>\r\n{}", with_body(OFFER));
    let invite = anna.request("INVITE", "sip:102@192.168.1.2", "<sip:102@a>", &more);
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.received(now, path(ANNA_AT), invite.as_bytes(), out);
    });
    assert_eq!(out, Out::default());
    assert_eq!(world.sip.legs.iter().count(), 1);

    // Everything goes on once that is over.
    world.sip.random = random;
    call(&mut world, leg(2), contact);
    world.got_one(BEN_AT, "INVITE");
    anna.invite(&mut world, "102");
    world.got_one(ANNA_AT, "100");
    world.event();
}

#[test]
fn nothing_to_recover_from() {
    let mut world = World::new();
    let mut out = only(gone(leg(1), Gone::HungUp));
    world.sip.recover(&mut out);
    assert_eq!(out, only(gone(leg(1), Gone::HungUp)));
}
