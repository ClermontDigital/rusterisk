//! What the engine asks for, apart from calls: hard times, a restart, and faults.

use std::panic::{AssertUnwindSafe, catch_unwind};

use types::{OfferId, Presence, Random, Registration, Rejection, Side, limits};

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
    world.sip.take(NewCalls::OnlyForHelp);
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

    world.sip.take(NewCalls::All);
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
        seconds_left: 3500,
        signed_with: signed_with(BEN, "ben's"),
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
    world.wait(100.0);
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
    world.wait(150.0);
    world.got(BEN_AT);
    assert_eq!(Phone::ben().register(&mut world), contact);
    world.wait(3382.0);
    let device = DeviceId::parse(ANNA).unwrap();
    assert_eq!(world.event(), SignalEvent::Unregistered { device });
}

#[test]
fn a_phone_that_does_not_come_back_after_a_restart() {
    // As without one: it has a little longer than it knows, and one that replies when it is asked
    // may have its own idea of the time.
    for (seconds_left, replies, stays) in [
        (200, true, 232.0),
        (200, false, 232.0),
        (3500, true, 3532.0),
        (3500, false, 332.0),
    ] {
        let mut world = World::new();
        world.phones_say_yes = replies;
        let ben = Registration {
            seconds_left,
            ..ben_was_here()
        };
        restore(&mut world, &[ben]);
        ben_is_here(world.event());
        world.wait(stays - 1.0);
        world.no_event();
        world.wait(1.0);
        let device = DeviceId::parse(BEN).unwrap();
        assert_eq!(world.event(), SignalEvent::Unregistered { device });
    }
}

/// Even if its time is over for us, a phone that comes back late must not miss a call.
#[test]
fn a_phone_that_is_late_is_not_lost_in_a_restart() {
    let mut world = World::new();
    world.phones_say_yes = false;
    let to = format!("<sip:{BEN}@a>");
    let here = format!("Contact: <sip:{BEN}@{BEN_AT}>;expires=60\r\n");
    let mut ben = Phone::ben();
    ben.signed(&mut world, "REGISTER", "sip:192.168.1.2", &to, &here);
    world.wait(80.0);
    let late = kept(&mut world);
    let mut world = World::new();
    restore(&mut world, &late);
    ben_is_here(world.event());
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
    let with = |signed_with| -> Registration {
        Registration {
            signed_with,
            ..good.clone()
        }
    };
    let nobody = DeviceId::parse("d00000000000000c3").unwrap();
    for bad in [
        with(None),
        with(signed_with(BEN, "another")),
        with(signed_with(ANNA, "anna's")),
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
        place(&format!("sip:ben@192.168.1.12;x={}", "y".repeat(512))),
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

/// Without the exchange, somebody else has to end them, and nobody waits until they are older.
#[test]
fn every_leg_is_open_until_it_ends_and_those_for_help_come_first() {
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    let anna = Caller::calls(&mut world, "102").leg;
    let help = LegId {
        lane: Lane::Emergency,
        ..leg(1)
    };
    call(&mut world, help, contact);
    world.got_one(BEN_AT, "INVITE");
    assert_eq!(world.sip.open(), [help, anna]);
    world.end(anna, Cause::Broken);
    // It still waits for the ACK of the phone.
    world.got_one(ANNA_AT, "500");
    assert_eq!(world.sip.legs(Lane::Ordinary), 1);
    assert_eq!(world.sip.open(), [help]);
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
pub fn breaks(world: &mut World, mut out: Out, act: impl FnOnce(&mut Sip, Now, &mut Out)) -> Out {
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

/// As the engine does it: a leg that has broken gets its end at once, so that its phone hears of it.
fn breaks_and_ends(world: &mut World, leg: LegId, act: impl FnOnce(&mut Sip, Now, &mut Out)) {
    let out = breaks(world, Out::default(), act);
    assert_eq!(out, only(gone(leg, Gone::Broken)));
    world.end(leg, Cause::Broken);
    world.no_event();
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
                shown: None,
                sdp: sdp(ANSWER),
            },
            false => SignalOrder::End {
                leg,
                why: Cause::NotFound,
            },
        };
        breaks_and_ends(&mut world, leg, |sip, now, out| sip.order(now, order, out));
        let no = world.got_one(ANNA_AT, "500");
        // It was on its way when the phone asked again.
        world.send(ANNA_AT, &caller.invite);
        assert_eq!(world.got_one(ANNA_AT, "500"), no);
        assert_eq!(world.repeats(1.0, ANNA_AT), each(&[0.5], "500"));
        world.send(ANNA_AT, &caller.about_invite("ACK", no.header("To")));
        answer(&mut world, leg);
        world.wait(5.0);
        world.nothing_went_out();
        // The other call does not notice.
        world.end(other, Cause::HungUp);
        let bye = world.got_one(BEN_AT, "BYE");
        world.send(BEN_AT, &bye.reply("200 OK", "", ""));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

/// Without a CANCEL it would ring on for nobody.
#[test]
fn a_fault_while_a_phone_rings() {
    for knows_it in [false, true] {
        let mut world = World::new();
        let (leg, invite) = ring_ben(&mut world, 1);
        let ringing = invite.reply("180 Ringing", "ben", "");
        if knows_it {
            world.send(BEN_AT, &ringing);
            world.event();
        }
        next_steps_break(&mut world, leg, 1);
        breaks_and_ends(&mut world, leg, |sip, now, out| {
            sip.received(now, path(BEN_AT), ringing.as_bytes(), out);
        });
        if !knows_it {
            // What broke has never been. But the phone says it again when it is asked again.
            world.nothing_went_out();
            world.wait(0.5);
            world.got_one(BEN_AT, "INVITE");
            world.send(BEN_AT, &ringing);
        }
        let cancel = world.got_one(BEN_AT, "CANCEL");
        world.send(BEN_AT, &cancel.reply("200 OK", "ben", ""));
        world.send(BEN_AT, &invite.reply("487 Ended", "ben", ""));
        world.got_one(BEN_AT, "ACK");
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

#[test]
fn a_fault_in_a_call_hangs_up() {
    for method in ["OPTIONS", "INVITE", "BYE"] {
        let mut world = World::new();
        let (caller, ok) = Caller::talks(&mut world);
        next_steps_break(&mut world, caller.leg, 1);
        let request = caller.within(method, &ok, "");
        breaks_and_ends(&mut world, caller.leg, |sip, now, out| {
            sip.received(now, path(ANNA_AT), request.as_bytes(), out);
        });
        let bye = world.got_one(ANNA_AT, "BYE");
        // Its own request had no reply, so it comes again.
        world.send(ANNA_AT, &request);
        world.got_one(ANNA_AT, if method == "INVITE" { "481" } else { "200" });
        world.send(ANNA_AT, &bye.reply("200 OK", "", ""));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

/// The phone has to know that the call was answered before it can be told that it is over.
#[test]
fn a_fault_before_the_phone_confirms_the_answer() {
    for confirms in [true, false] {
        let mut world = World::new();
        let caller = Caller::calls(&mut world, "102");
        let leg = caller.leg;
        answer(&mut world, leg);
        let ok = world.got_one(ANNA_AT, "200");
        let ack = caller.within("ACK", &ok, "");
        next_steps_break(&mut world, leg, 1);
        breaks_and_ends(&mut world, leg, |sip, now, out| {
            sip.received(now, path(ANNA_AT), ack.as_bytes(), out);
        });
        world.nothing_went_out();
        if confirms {
            // What broke has never been, so the answer comes again.
            world.wait(0.5);
            assert_eq!(world.got_one(ANNA_AT, "200"), ok);
            world.send(ANNA_AT, &ack);
        } else {
            assert_eq!(world.repeats(31.9, ANNA_AT), each(&OFTEN, "200"));
            world.wait(0.1);
        }
        world.got_one(ANNA_AT, "BYE");
        world.no_event();
    }
}

#[test]
fn a_fault_during_a_change_hangs_up() {
    for by in [Side::Them, Side::Us] {
        let mut world = World::new();
        let (caller, ok) = Caller::talks(&mut world);
        let leg = caller.leg;
        let expected = match by {
            Side::Them => {
                let hold = caller.within("INVITE", &ok, &with_body(OFFER));
                world.send(ANNA_AT, &hold);
                world.got_one(ANNA_AT, "100");
                assert!(matches!(world.event(), SignalEvent::Offered { .. }));
                &["487", "BYE"][..]
            }
            Side::Us => {
                let (id, sdp) = (OfferId { by, n: 0 }, sdp(OFFER));
                world.order(SignalOrder::Offer { leg, id, sdp });
                world.got_one(ANNA_AT, "INVITE");
                &["BYE"]
            }
        };
        next_steps_break(&mut world, leg, 1);
        breaks_and_ends(&mut world, leg, |sip, now, out| {
            sip.order(now, SignalOrder::Progress { leg, early: None }, out);
        });
        world.got_all(ANNA_AT, expected);
    }
}

/// Whoever hears at once that it did not work can try another way.
#[test]
fn a_fault_before_a_call_for_help_is_answered() {
    let mut world = World::new();
    let leg = Caller::calls(&mut world, "000").leg;
    assert_eq!(leg.lane, Lane::Emergency);
    next_steps_break(&mut world, leg, 1);
    breaks_and_ends(&mut world, leg, |sip, now, out| {
        sip.order(now, SignalOrder::Progress { leg, early: None }, out);
    });
    world.got_one(ANNA_AT, "503");
}

/// Something that breaks every time must not go on for ever.
#[test]
fn a_leg_that_breaks_again_is_dropped() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    next_steps_break(&mut world, leg, 2);
    for (why, expected) in [
        (Cause::Busy, only(gone(leg, Gone::Broken))),
        // The exchange knows already.
        (Cause::Broken, Out::default()),
    ] {
        let out = breaks(&mut world, Out::default(), |sip, now, out| {
            sip.order(now, SignalOrder::End { leg, why }, out);
        });
        assert_eq!(out, expected);
    }
    world.knows_whoever_is_there();
    world.no_leg_is_left();
    // The phone asks again, and nobody lets it wait.
    world.send(ANNA_AT, &caller.invite);
    world.got_one(ANNA_AT, "401");

    // The same while it says goodbye.
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    next_steps_break(&mut world, leg, 1);
    breaks_and_ends(&mut world, leg, |sip, now, out| {
        sip.order(now, SignalOrder::Progress { leg, early: None }, out);
    });
    world.got_one(ANNA_AT, "500");
    next_steps_break(&mut world, leg, 1);
    assert_eq!(a_timer_breaks(&mut world), Out::default());
    world.knows_whoever_is_there();
    world.no_leg_is_left();
    assert_eq!(world.sip.next_due(), None);
}

/// The next timer.
fn a_timer_breaks(world: &mut World) -> Out {
    world.now = world.sip.next_due().unwrap();
    breaks(world, Out::default(), |sip, now, out| sip.due(now, out))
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
    next_steps_break(&mut world, leg, 1);
    assert_eq!(a_timer_breaks(&mut world), Out::default());
    // The phone may not know yet.
    world.act(|sip, now, out| sip.due(now, out));
    world.got_one(BEN_AT, "BYE");
    next_steps_break(&mut world, leg, 1);
    assert_eq!(a_timer_breaks(&mut world), Out::default());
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
    next_steps_break(&mut world, leg(2), 1);

    let out = a_timer_breaks(&mut world);
    // The first one was done already, and it stays done.
    assert_eq!(out.packets.len(), 1);
    assert_eq!(out.events, [gone(leg(2), Gone::Broken)]);
    // The others are still due, and the fault does not come again.
    assert_eq!(world.sip.next_due(), Some(world.now));
    world.act(|sip, now, out| {
        let (leg, why) = (leg(2), Cause::Broken);
        sip.order(now, SignalOrder::End { leg, why }, out);
        sip.due(now, out);
    });
    world.got_all(BEN_AT, &["INVITE", "INVITE"]);
    world.no_event();
    assert_eq!(world.sip.legs.iter().count(), 3);
}

/// The next steps of this leg, this many of them.
fn next_steps_break(world: &mut World, leg: LegId, faults: usize) {
    let mut leg = world.sip.legs.take(leg).unwrap();
    leg.faults = faults;
    world.sip.legs.put(world.now, leg);
}

#[test]
fn a_connected_call_for_help_survives_a_fault() {
    let mut world = World::new();
    let (caller, ok) = Caller::talks_to(&mut world, "000");
    let leg = caller.leg;
    next_steps_break(&mut world, leg, 2);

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
fn a_fault_says_nothing_about_a_phone() {
    let mut world = World::new();
    let (caller, _) = Caller::talks_to(&mut world, "000");
    let leg = caller.leg;
    next_steps_break(&mut world, leg, 1);
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.order(now, SignalOrder::Ask { leg }, out);
    });
    let phone = Presence::Replied;
    assert_eq!(out, only(SignalEvent::Asked { leg, phone }));
    assert_eq!(world.sip.open(), [leg]);
}

#[test]
fn a_timer_that_breaks_a_call_for_help_rests() {
    let mut world = World::new();
    let leg = Caller::calls(&mut world, "000").leg;
    answer(&mut world, leg);
    world.got_one(ANNA_AT, "200");
    next_steps_break(&mut world, leg, 3);
    for _ in 0..3 {
        assert_eq!(a_timer_breaks(&mut world), Out::default());
        let next = world.now + Duration::from_secs(1);
        assert_eq!(world.sip.next_due(), Some(next));
    }
    world.wait(1.0);
    world.got_one(ANNA_AT, "200");
    world.no_event();
}

#[test]
fn a_call_for_help_that_breaks_again_and_again_does_not_fill_the_log() {
    let lines = Lines::default();
    with_log(&lines, || {
        let mut world = World::new();
        let leg = Caller::calls(&mut world, "000").leg;
        answer(&mut world, leg);
        next_steps_break(&mut world, leg, 15);
        // One in a second.
        for _ in 0..15 {
            a_timer_breaks(&mut world);
        }
    });
    assert_eq!(lines.lock().unwrap().len(), 2);
}

#[test]
fn a_fault_while_a_call_for_help_ends_does_not_keep_it() {
    for what in ["BYE", "End", "Check"] {
        let mut world = World::new();
        let (caller, ok) = Caller::talks_to(&mut world, "000");
        let leg = caller.leg;
        next_steps_break(&mut world, leg, 1);
        world.now += Duration::from_secs(10);
        breaks_and_ends(&mut world, leg, |sip, now, out| {
            let order = match what {
                "End" => SignalOrder::End {
                    leg,
                    why: Cause::HungUp,
                },
                "Check" => SignalOrder::Check {
                    lane: Lane::Emergency,
                    legs: Vec::new(),
                },
                _ => {
                    let bye = caller.within("BYE", &ok, "");
                    sip.received(now, path(ANNA_AT), bye.as_bytes(), out);
                    return;
                }
            };
            sip.order(now, order, out);
        });
        world.got_one(ANNA_AT, "BYE");
    }
}

/// With this, nothing can begin.
pub struct Broken;

impl Random for Broken {
    fn fill(&mut self, _: &mut [u8]) {
        panic!("it is broken");
    }
}

#[test]
fn a_fault_before_there_is_a_leg() {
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
        record: record(),
        to: bens_phone(contact),
        shown: Shown {
            number: None,
            name: None,
        },
        call: None,
        may_be_help: false,
        sdp: sdp(OFFER),
    };
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.order(now, order, out);
    });
    assert_eq!(out, only(gone(leg(1), Gone::Broken)));
    // It has not heard of this one yet, but the phone would wait.
    let more = format!("Contact: <sip:a@b>\r\n{}", with_body(OFFER));
    let invite = anna.request("INVITE", "sip:102@192.168.1.2", "<sip:102@a>", &more);
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.received(now, path(ANNA_AT), invite.as_bytes(), out);
    });
    assert_eq!(out.events, []);
    let [(to, reply)] = &out.packets[..] else {
        panic!("{out:?}");
    };
    assert_eq!(*to, path(ANNA_AT));
    assert!(reply.starts_with(b"SIP/2.0 500 "));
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
fn a_call_for_help_that_breaks_at_once_is_told_all_the_same() {
    struct BreaksLater(bool);
    impl Random for BreaksLater {
        fn fill(&mut self, bytes: &mut [u8]) {
            assert!(!self.0, "it is broken");
            self.0 = true;
            bytes.fill(7);
        }
    }
    let mut world = World::new();
    let mut anna = Phone::anna();
    anna.register(&mut world);
    world.sip.random = Box::new(BreaksLater(false));
    let more = format!("Contact: <sip:a@b>\r\n{}", with_body(OFFER));
    let invite = anna.request("INVITE", "sip:000@192.168.1.2", "<sip:000@a>", &more);
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.received(now, path(ANNA_AT), invite.as_bytes(), out);
    });
    // The exchange has not heard of a leg, so it hears of none.
    let [SignalEvent::InVain { count: 1, .. }] = &out.events[..] else {
        panic!("{out:?}");
    };
    let [(_, reply)] = &out.packets[..] else {
        panic!("{out:?}");
    };
    assert!(reply.starts_with(b"SIP/2.0 503 "));
    world.no_leg_is_left();
}

/// Also when nobody knows yet who calls.
#[test]
fn a_call_that_breaks_during_the_sign_in_gets_a_reply() {
    for (number, code) in [("102", "500"), ("000", "503")] {
        let mut world = World::new();
        let mut nobody = Phone::new(crate::auth::FAULTY_NAME, "any", ANNA_AT);
        let uri = format!("sip:{number}@192.168.1.2");
        let write = |phone: &mut Phone| {
            let more = format!("Contact: <sip:a@b>\r\n{}", with_body(OFFER));
            phone.request("INVITE", &uri, "<sip:x@y>", &more)
        };
        world.send(ANNA_AT, &write(&mut nobody));
        nobody.take_challenge(&world.got_one(ANNA_AT, "401"));
        let invite = write(&mut nobody);
        let out = breaks(&mut world, Out::default(), |sip, now, out| {
            sip.received(now, path(ANNA_AT), invite.as_bytes(), out);
        });
        assert_eq!(out.events, []);
        let [(to, reply)] = &out.packets[..] else {
            panic!("{out:?}");
        };
        assert_eq!(*to, path(ANNA_AT));
        assert!(reply.starts_with(format!("SIP/2.0 {code} ").as_bytes()));
        world.no_leg_is_left();
    }
}

/// Not once more while everything is put right again, because nothing would be left then.
#[test]
fn a_fault_while_a_call_in_vain_is_counted_comes_once() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    for _ in 0..limits::EMERGENCY_LEGS_PER_DEVICE {
        anna.invite(&mut world, "000");
    }
    world.packets.clear();
    world.events.clear();
    world.sip.dials.breaks = true;
    let more = format!("Contact: <sip:a@b>\r\n{}", with_body(OFFER));
    let invite = anna.request("INVITE", "sip:000@192.168.1.2", "<sip:000@a>", &more);
    let lines = Lines::default();
    let out = with_log(&lines, || {
        breaks(&mut world, Out::default(), |sip, now, out| {
            sip.received(now, path(ANNA_AT), invite.as_bytes(), out);
        })
    });
    assert_eq!(out.events, []);
    let [(_, reply)] = &out.packets[..] else {
        panic!("{out:?}");
    };
    assert!(reply.starts_with(b"SIP/2.0 503 "));
    // It is in the log all the same.
    let lines = lines.lock().unwrap();
    assert!(lines[0].contains("was not taken"), "{lines:?}");

    world.sip.dials.breaks = false;
    anna.invite(&mut world, "000");
    world.got_one(ANNA_AT, "503");
    let SignalEvent::InVain { count: 1, .. } = world.event() else {
        panic!("nobody hears of it");
    };
}

#[test]
fn a_fault_in_a_new_site_leaves_the_last_one() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    ben.register(&mut world);
    let mut new = Site::clone(&site(&[(ANNA, "a new one")]));
    new.revision = crate::auth::FAULTY_SITE;
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.site(now, Arc::new(new), out);
    });
    assert_eq!(out, Out::default());
    ben.register(&mut world);
    Phone::anna().register(&mut world);
}

#[test]
fn nothing_to_recover_from() {
    let mut world = World::new();
    // What has begun by now is over.
    world.sip.recover(&mut Out::default());
    let mut out = only(gone(leg(1), Gone::HungUp));
    world.sip.recover(&mut out);
    assert_eq!(out, only(gone(leg(1), Gone::HungUp)));
}
