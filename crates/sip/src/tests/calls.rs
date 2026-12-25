use types::{FullNumber, OfferId, Refusal, Rejection, Side, ToSend, TrunkId};

use super::{lines::urgent, *};
use crate::{
    asking::Outside,
    leg::{Context, Leg, NewCall, Party},
    lines::Reach,
    message::{Parsed, parse},
};

#[test]
fn a_whole_call() {
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);

    // Anna dials.
    let mut anna = Phone::anna();
    anna.invite(&mut world, "102");
    let trying = world.got_one(ANNA_AT, "100");
    assert!(!trying.header("To").contains("tag="));
    let SignalEvent::Called {
        leg: a,
        record: name,
        from,
        address,
        is_at_home,
        dialled,
        unknown: None,
        shown: None,
        sdp: offer,
    } = world.event()
    else {
        panic!("no call");
    };
    assert_eq!(from, types::Caller::Device(DeviceId::parse(ANNA).unwrap()));
    assert_eq!(address, direct(ANNA_AT));
    // It has not signed in anywhere.
    assert!(!is_at_home);
    assert_eq!(dialled.as_str(), "102");
    assert_eq!((a.maker, a.lane), (Maker::Signalling, Lane::Ordinary));
    assert_eq!(offer, Some(sdp(OFFER)));

    assert_eq!(trying.header("X-Rusterisk-Call"), name.to_string());

    // Ben's phone rings.
    let b = leg(1);
    call(&mut world, b, contact);
    let invite = world.got_one(BEN_AT, "INVITE");
    assert_eq!(invite.body(), OFFER);
    assert_eq!(invite.header("X-Rusterisk-Call"), record().to_string());
    assert_eq!(world.tried, []);
    world.send(BEN_AT, &invite.reply("100 Trying", "", ""));
    assert_eq!(world.tried, [b]);
    world.no_event();
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    assert_eq!(
        world.event(),
        SignalEvent::Rings {
            leg: b,
            early: None
        }
    );
    world.order(SignalOrder::Progress {
        leg: a,
        early: None,
    });
    let ringing = world.got_one(ANNA_AT, "180");

    // He answers.
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    let answered = SignalEvent::Answered {
        leg: b,
        sdp: Some(sdp(ANSWER)),
    };
    assert_eq!(world.event(), answered);
    let ack = world.got_one(BEN_AT, "ACK");
    assert_eq!(ack.start(), format!("ACK sip:ben@{BEN_AT} SIP/2.0"));
    assert_eq!(ack.tag("To"), "ben");
    world.order(SignalOrder::Answer {
        leg: a,
        shown: None,
        sdp: sdp(ANSWER),
    });
    let ok = world.got_one(ANNA_AT, "200");
    assert_eq!(ok.body(), ANSWER);
    assert_eq!(ok.tag("To"), ringing.tag("To"));
    let caller = Caller {
        phone: anna,
        invite: String::new(),
        leg: a,
    };
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    assert_eq!(world.event(), SignalEvent::Confirmed { leg: a });

    // They talk for more than an hour, and nothing is sent. That Ben's phone does not renew its
    // sign-in changes nothing for them.
    world.wait(3700.0);
    world.nothing_went_out();
    let device = DeviceId::parse(BEN).unwrap();
    assert_eq!(world.event(), SignalEvent::Unregistered { device });

    // Anna hangs up, and then Ben's phone is told.
    world.send(ANNA_AT, &caller.within("BYE", &ok, ""));
    world.got_one(ANNA_AT, "200");
    assert_eq!(
        world.event(),
        SignalEvent::Gone {
            leg: a,
            why: Gone::HungUp
        }
    );
    world.end(b, Cause::HungUp);
    let bye = world.got_one(BEN_AT, "BYE");
    assert_eq!(bye.header("To"), ack.header("To"));
    assert_eq!(bye.header("From"), ack.header("From"));
    world.send(BEN_AT, &bye.reply("200 OK", "", ""));

    world.wait(32.0);
    world.nothing_went_out();
    world.no_event();
    world.no_leg_is_left();
}

// Calls from a phone.

#[test]
fn a_repeated_invite_gets_the_last_reply_again() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    world.send(ANNA_AT, &caller.invite);
    world.got_one(ANNA_AT, "100");
    world.order(SignalOrder::Progress { leg, early: None });
    let ringing = world.got_one(ANNA_AT, "180");
    world.send(ANNA_AT, &caller.invite);
    assert_eq!(world.got_one(ANNA_AT, "180"), ringing);
    answer(&mut world, leg);
    let ok = world.got_one(ANNA_AT, "200");
    world.send(ANNA_AT, &caller.invite);
    assert_eq!(world.got_one(ANNA_AT, "200"), ok);
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    assert_eq!(world.event(), SignalEvent::Confirmed { leg });
    // One that was late, and from another port. The phone has its answer.
    world.send("192.168.1.11:999", &caller.invite);
    world.send(ANNA_AT, &caller.invite);
    world.nothing_went_out();
    world.no_event();
}

#[test]
fn a_repeat_from_another_port_is_the_same_call() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let port = "192.168.1.11:40001";
    world.send(port, &caller.invite);
    world.got_one(port, "100");
    world.no_event();
    answer(&mut world, caller.leg);
    world.got_one(port, "200");
}

#[test]
fn an_answer_is_repeated_until_the_phone_knows() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    answer(&mut world, leg);
    let ok = world.got_one(ANNA_AT, "200");
    assert_eq!(world.repeats(5.0, ANNA_AT), each(&OFTEN[..3], "200"));
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    assert_eq!(world.event(), SignalEvent::Confirmed { leg });
    // The phone repeats it, too, because it got the answer four times.
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    world.wait(100.0);
    world.nothing_went_out();
    world.no_event();
}

#[test]
fn an_ack_that_never_comes() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    answer(&mut world, caller.leg);
    world.got_one(ANNA_AT, "200");
    assert_eq!(world.repeats(31.9, ANNA_AT), each(&OFTEN, "200"));
    world.no_event();
    world.wait(0.1);
    assert_eq!(world.event(), gone(caller.leg, Gone::Lost));
    world.got_one(ANNA_AT, "BYE");
    assert_eq!(world.repeats(100.0, ANNA_AT), each(&OFTEN, "BYE"));
    world.no_event();
    world.no_leg_is_left();
}

#[test]
fn an_ack_for_another_request_is_none() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    answer(&mut world, caller.leg);
    let ok = world.got_one(ANNA_AT, "200");
    let ack = caller.within("ACK", &ok, "");
    let number = ok.header("CSeq").split(' ').next().unwrap();
    for wrong in [
        ack.replace(&format!("CSeq: {number}"), "CSeq: 99"),
        ack.replace(ok.header("Call-ID"), "another"),
        ack.replace(ok.tag("From"), "another"),
        ack.replace(ok.tag("To"), "another"),
    ] {
        assert_ne!(wrong, ack);
        world.send(ANNA_AT, &wrong);
        world.no_event();
    }
    world.nothing_went_out();
}

#[test]
fn the_end_before_the_ack_waits_for_it() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    answer(&mut world, caller.leg);
    let ok = world.got_one(ANNA_AT, "200");
    world.end(caller.leg, Cause::HungUp);
    world.nothing_went_out();
    assert_eq!(world.repeats(1.0, ANNA_AT), each(&[0.5], "200"));
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    let bye = world.got_one(ANNA_AT, "BYE");
    assert_eq!(bye.header("From"), ok.header("To"));
    assert_eq!(bye.header("To"), ok.header("From"));
    world.send(ANNA_AT, &bye.reply("200 OK", "", ""));
    world.wait(60.0);
    world.nothing_went_out();
    world.no_event();
    world.no_leg_is_left();
}

#[test]
fn the_end_before_an_ack_that_never_comes() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    answer(&mut world, caller.leg);
    world.got_one(ANNA_AT, "200");
    world.end(caller.leg, Cause::HungUp);
    assert_eq!(world.repeats(31.9, ANNA_AT), each(&OFTEN, "200"));
    world.wait(0.1);
    world.got_one(ANNA_AT, "BYE");
    world.no_event();
}

#[test]
fn timers_that_come_late_do_not_lose_the_bye() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    answer(&mut world, caller.leg);
    world.end(caller.leg, Cause::HungUp);
    world.wait_with_delay(32.05, 0.02);
    // The time of the leg is over, and its last answer is still being repeated.
    world.got(ANNA_AT);
    world.send(ANNA_AT, &caller.invite);
    world.got_one(ANNA_AT, "200");
    world.wait_with_delay(0.2, 0.02);
    world.got_one(ANNA_AT, "BYE");
    world.wait_with_delay(40.0, 0.02);
    world.no_leg_is_left();
}

#[test]
fn a_phone_hangs_up_and_its_ack_was_lost() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    answer(&mut world, caller.leg);
    let ok = world.got_one(ANNA_AT, "200");
    world.send(ANNA_AT, &caller.within("BYE", &ok, ""));
    world.got_one(ANNA_AT, "200");
    assert_eq!(world.event(), gone(caller.leg, Gone::HungUp));
    // It has hung up already, so there is no BYE at the end.
    assert_eq!(world.repeats(60.0, ANNA_AT), each(&OFTEN, "200"));
    world.no_event();
    world.no_leg_is_left();
}

#[test]
fn a_phone_that_has_hung_up_still_gets_its_answer() {
    // Also when we wanted to hang up as well, and waited for the ACK.
    for ends in [false, true] {
        let mut world = World::new();
        let caller = Caller::calls(&mut world, "102");
        answer(&mut world, caller.leg);
        let ok = world.got_one(ANNA_AT, "200");
        if ends {
            world.end(caller.leg, Cause::HungUp);
        }
        world.send(ANNA_AT, &caller.within("BYE", &ok, ""));
        world.got_one(ANNA_AT, "200");
        if !ends {
            assert_eq!(world.event(), gone(caller.leg, Gone::HungUp));
        }
        world.wait(0.5);
        assert_eq!(world.got_one(ANNA_AT, "200"), ok);
        world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

#[test]
fn the_caller_gives_up() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    world.order(SignalOrder::Progress { leg, early: None });
    let ringing = world.got_one(ANNA_AT, "180");
    world.send(ANNA_AT, &caller.cancel());
    let [ok, refused] = &world.got(ANNA_AT)[..] else {
        panic!("not two");
    };
    assert_eq!((ok.what(), refused.what()), ("200", "487"));
    assert!(ok.header("CSeq").ends_with("CANCEL") && refused.header("CSeq").ends_with("INVITE"));
    assert_eq!(ok.header("To"), ringing.header("To"));
    assert_eq!(refused.header("To"), ringing.header("To"));
    assert_eq!(world.event(), gone(leg, Gone::Cancelled));

    // The other side has answered at the same moment.
    answer(&mut world, leg);
    world.end(leg, Cause::HungUp);
    world.nothing_went_out();
    world.send(ANNA_AT, &caller.cancel());
    world.got_one(ANNA_AT, "200");
    assert_eq!(world.repeats(2.0, ANNA_AT), each(&OFTEN[..2], "487"));
    let ack = caller.about_invite("ACK", refused.header("To"));
    world.send(ANNA_AT, &ack);
    world.wait(60.0);
    world.nothing_went_out();
    world.no_event();
    world.no_leg_is_left();
}

#[test]
fn giving_up_after_the_answer_changes_nothing() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    answer(&mut world, caller.leg);
    let ok = world.got_one(ANNA_AT, "200");
    world.send(ANNA_AT, &caller.cancel());
    world.got_one(ANNA_AT, "200");
    world.no_event();
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    let leg = caller.leg;
    assert_eq!(world.event(), SignalEvent::Confirmed { leg });
}

#[test]
fn giving_up_with_a_bye() {
    // RFC 3261 lets the caller do this before there is an answer.
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    world.order(SignalOrder::Progress { leg, early: None });
    let ringing = world.got_one(ANNA_AT, "180");
    world.send(ANNA_AT, &caller.within("BYE", &ringing, ""));
    let got = world.got(ANNA_AT);
    let got: Vec<&str> = got.iter().map(Got::what).collect();
    assert_eq!(got, ["200", "487"]);
    assert_eq!(world.event(), gone(leg, Gone::Cancelled));
}

#[test]
fn giving_up_a_call_that_is_not_there() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let another = caller.cancel().replace("branch=z9hG4bK", "branch=z9hG4bKx");
    world.send(ANNA_AT, &another);
    world.got_one(ANNA_AT, "481");
    world.no_event();
}

#[test]
fn every_cause_has_a_reply_before_the_answer() {
    for (why, code) in [
        (Cause::HungUp, "480"),
        (Cause::NotFound, "404"),
        (Cause::Busy, "486"),
        (Cause::NoAnswer, "480"),
        (Cause::Offline, "480"),
        (Cause::Full, "503"),
        (Cause::DeviceFull, "503"),
        (Cause::NotAllowed, "403"),
        (Cause::NoCodec, "488"),
        (Cause::AnsweredElsewhere, "480"),
        (Cause::TooLong, "480"),
        (Cause::NoTrunk, "503"),
        (Cause::DeviceRemoved, "403"),
        (Cause::Broken, "500"),
        (Cause::LimitReached, "503"),
        (Cause::MadeRoom, "503"),
    ] {
        // Whoever calls for help always hears the same.
        for (number, code) in [("102", code), ("000", "503")] {
            let mut world = World::new();
            let caller = Caller::calls(&mut world, number);
            world.end(caller.leg, why);
            let refused = world.got_one(ANNA_AT, code);
            // A phone may hold back every call until then, also one for help.
            let says_when = usize::from(code == "500");
            assert_eq!(refused.all("Retry-After").len(), says_when, "{why:?}");
            assert_eq!(world.repeats(1.0, ANNA_AT), each(&[0.5], code));
            world.send(ANNA_AT, &caller.invite);
            assert_eq!(world.got_one(ANNA_AT, code), refused);
            let ack = caller.about_invite("ACK", refused.header("To"));
            world.send(ANNA_AT, &ack);
            // A late copy. The phone knows already.
            world.send(ANNA_AT, &caller.invite);
            world.wait(60.0);
            world.nothing_went_out();
            world.no_event();
            world.no_leg_is_left();
        }
    }
}

#[test]
fn a_refusal_that_nobody_confirms() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    world.end(caller.leg, Cause::Busy);
    world.got_one(ANNA_AT, "486");
    assert_eq!(world.repeats(100.0, ANNA_AT), each(&OFTEN, "486"));
    world.no_event();
    world.no_leg_is_left();
}

#[test]
fn sound_before_the_answer() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    let early = Some(sdp(ANSWER));
    world.order(SignalOrder::Progress { leg, early });
    assert_eq!(world.got_one(ANNA_AT, "183").body(), ANSWER);
    assert_eq!(world.repeats(60.0, ANNA_AT), each(&OFTEN[..3], "183"));
}

#[test]
fn the_caller_is_told_several_times_that_a_phone_rings() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    // While nothing rings, there is nothing to tell.
    assert_eq!(world.repeats(5.0, ANNA_AT), []);
    world.order(SignalOrder::Progress { leg, early: None });
    let ringing = world.got_one(ANNA_AT, "180");
    world.wait(0.5);
    assert_eq!(world.got_one(ANNA_AT, "180"), ringing);
    // Another phone rings, too. It begins anew.
    world.order(SignalOrder::Progress { leg, early: None });
    world.got_one(ANNA_AT, "180");
    assert_eq!(world.repeats(60.0, ANNA_AT), each(&OFTEN[..3], "180"));
    // Not any more when there is a final reply.
    world.order(SignalOrder::Progress { leg, early: None });
    world.got_one(ANNA_AT, "180");
    answer(&mut world, leg);
    world.got_one(ANNA_AT, "200");
    assert_eq!(world.repeats(5.0, ANNA_AT), each(&OFTEN[..3], "200"));
}

// Calls to a phone.

#[test]
fn a_phone_that_says_nothing() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    assert_eq!(world.repeats(31.9, BEN_AT), each(&SELDOM, "INVITE"));
    world.no_event();
    world.wait(0.1);
    let (code, why) = (0, Refusal::NoReply);
    assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
    // It wakes up after all.
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    let cancel = world.got_one(BEN_AT, "CANCEL");
    assert!(cancel.all("Reason").is_empty());
    world.send(BEN_AT, &cancel.reply("200 OK", "ben", ""));
    // Somebody has picked up at the same moment.
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    world.got_all(BEN_AT, &["ACK", "BYE"]);
    world.no_event();
}

#[test]
fn a_phone_that_has_said_only_100_is_called_again() {
    // Some say it again each time. That does not begin the count anew.
    for says_it_again in [false, true] {
        let mut world = World::new();
        let (leg, invite) = ring_ben(&mut world, 1);
        let before = size(&world);
        let trying = invite.reply("100 Trying", "", "");
        world.wait(0.3);
        world.send(BEN_AT, &trying);
        for wait in [1.0, 2.0, 4.0, 4.0] {
            world.wait(wait - 0.001);
            world.nothing_went_out();
            world.wait(0.001);
            assert_eq!(world.got_one(BEN_AT, "INVITE"), invite);
            if says_it_again {
                world.send(BEN_AT, &trying);
            }
        }
        // It may still ring for as long as the exchange lets it, and the message is not kept.
        assert!(size(&world) + invite.text.len() <= before);
        assert_eq!(world.repeats(140.0, BEN_AT), []);
        world.no_event();
        world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
        let early = None;
        assert_eq!(world.event(), SignalEvent::Rings { leg, early });
    }
}

#[test]
fn a_phone_that_says_more_than_100_is_not_called_again() {
    for status in ["180 Ringing", "183 Listen", "200 OK", "486 Busy"] {
        for has_said_100 in [true, false] {
            let mut world = World::new();
            let (_, invite) = ring_ben(&mut world, 1);
            let trying = invite.reply("100 Trying", "", "");
            if has_said_100 {
                world.send(BEN_AT, &trying);
                assert_eq!(world.repeats(2.0, BEN_AT), each(&TRYING[..1], "INVITE"));
            }
            world.send(BEN_AT, &invite.reply(status, "ben", ANSWER));
            assert_eq!(world.events.len(), 1, "{status}");
            // An older reply that was slower.
            world.send(BEN_AT, &trying);
            world.packets.retain(|(_, got)| got.what() != "ACK");
            assert_eq!(world.repeats(140.0, BEN_AT), [], "{status}");
            assert_eq!(world.events.len(), 1, "{status}");
        }
    }
}

/// Otherwise a phone that has forgotten the call would ring anew.
#[test]
fn after_a_cancel_a_phone_is_not_called_again() {
    for hangs_up in [false, true] {
        let mut world = World::new();
        let (leg, invite) = ring_ben(&mut world, 1);
        world.send(BEN_AT, &invite.reply("100 Trying", "", ""));
        assert_eq!(world.repeats(5.0, BEN_AT), each(&TRYING[..2], "INVITE"));
        if hangs_up {
            world.send(BEN_AT, &bye_before_the_answer(&invite));
            assert_eq!(world.event(), gone(leg, Gone::HungUp));
            world.got_all(BEN_AT, &["200", "CANCEL"]);
        } else {
            world.end(leg, Cause::NoAnswer);
            world.got_one(BEN_AT, "CANCEL");
        }
        assert_eq!(world.repeats(100.0, BEN_AT), each(&OFTEN, "CANCEL"));
        world.no_event();
        world.no_leg_is_left();
    }
    // The end came before the 100.
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    world.end(leg, Cause::NoAnswer);
    assert_eq!(world.repeats(1.0, BEN_AT), each(&SELDOM[..1], "INVITE"));
    world.send(BEN_AT, &invite.reply("100 Trying", "", ""));
    world.got_one(BEN_AT, "CANCEL");
    assert_eq!(world.repeats(100.0, BEN_AT), each(&OFTEN, "CANCEL"));
    world.no_event();
    world.no_leg_is_left();
}

/// On a line, only a call for help is worth it.
#[test]
fn who_is_called_again_after_a_100() {
    let phone = types::Caller::Device(DeviceId::parse(BEN).unwrap());
    let trunk = types::Caller::Trunk(TrunkId(1));
    let connection = Path::App { connection: 1 };
    let (ordinary, help) = (Lane::Ordinary, Lane::Emergency);
    for (peer, lane, path, times) in [
        (phone.clone(), ordinary, path(BEN_AT), 4),
        (phone, ordinary, connection, 0),
        (trunk.clone(), ordinary, path(BEN_AT), 0),
        (trunk, help, path(BEN_AT), 4),
    ] {
        let mut out = Out::default();
        let mut context = Context {
            now: Duration::ZERO,
            us: OFFICE.parse().unwrap(),
            random: &mut Repeatable::new(1),
            out: &mut out,
        };
        let mut leg = call_from_a_leg(peer, lane, path, &mut context);
        let (_, invite) = context.out.packets.remove(0);
        let text = String::from_utf8(invite.clone()).unwrap();
        let trying = Got { text }.reply("100 Trying", "", "");
        let Ok(Parsed::Response(trying)) = parse(trying.as_bytes(), None) else {
            panic!("no reply");
        };
        leg.response(&trying, &mut context);
        let mut repeats = Vec::new();
        while leg.is_open()
            && let Some(next) = leg.next_due()
        {
            context.now = next;
            leg.due(Outside::Unknown, &mut context);
            for (_, message) in context.out.packets.drain(..) {
                assert_eq!(message, invite);
                repeats.push(next.as_secs_f64());
            }
        }
        assert_eq!(repeats, &TRYING[..times]);
        assert!(leg.is_open());
    }
}

#[test]
fn the_first_reply_is_told_whatever_it_says() {
    for status in [
        "100 Trying",
        "180 Ringing",
        "200 OK",
        "401 Who are you",
        "503 Full",
    ] {
        let mut world = World::new();
        let (leg, invite) = ring_ben(&mut world, 1);
        assert_eq!(world.tried, []);
        world.send(BEN_AT, &invite.reply(status, "ben", ANSWER));
        assert_eq!(world.tried, [leg], "{status}");
    }
    // Nobody wants to know any more.
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    world.end(leg, Cause::NoAnswer);
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    world.got_one(BEN_AT, "CANCEL");
    assert_eq!(world.tried, []);
    // Nothing has come back.
    let mut world = World::new();
    ring_ben(&mut world, 1);
    world.wait(33.0);
    assert!(matches!(
        world.events.pop_front(),
        Some(SignalEvent::Refused { code: 0, .. })
    ));
    assert_eq!(world.tried, []);
}

#[test]
fn what_a_called_phone_is_sent() {
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    let id = types::CallId::generate(&mut Repeatable::new(3));
    world.order(SignalOrder::Call {
        leg: leg(1),
        record: record(),
        to: bens_phone(contact),
        shown: Shown {
            number: Some("#1 1\r\nEvil: yes".into()),
            name: Some("A \"b\" \\ c\r\nEvil: yes".into()),
        },
        call: Some(id),
        may_be_help: false,
        sdp: sdp(OFFER),
    });
    let invite = world.got_one(BEN_AT, "INVITE");
    // The address that the phone signed in with, with everything in it.
    assert_eq!(
        invite.start(),
        format!("INVITE sip:{BEN}@{BEN_AT};x=y SIP/2.0")
    );
    let from = "\"A \\\"b\\\" \\\\ cEvil: yes\" <sip:%231%201%0D%0AEvil%3A%20yes@192.168.1.2>";
    assert_eq!(invite.header("From").split(";tag=").next(), Some(from));
    assert_eq!(invite.header("X-PBX-Call-ID"), id.expose());
    assert_eq!(
        invite.header("Contact"),
        format!("<sip:rusterisk@{OFFICE}>")
    );
    assert_eq!(invite.header("Content-Type"), "application/sdp");
    assert!(
        invite
            .header("Via")
            .starts_with(&format!("SIP/2.0/UDP {OFFICE};rport;branch=z9hG4bK"))
    );
    assert_eq!(invite.header("Max-Forwards"), "70");
    assert_eq!(invite.header("Expires"), "140");
    assert!(invite.all("Evil").is_empty());
}

/// For someone who cannot sign in yet.
fn call_from_a_leg(peer: types::Caller, lane: Lane, path: Path, context: &mut Context<'_>) -> Leg {
    let party = Party {
        id: LegId { lane, ..leg(1) },
        record: record(),
        tag: "tag".into(),
        peer,
        path,
        reach: Reach::Inside,
    };
    let call = NewCall {
        party,
        call_id: "call".into(),
        target: "sip:0400000000@192.168.1.12".into(),
        from: "<sip:101@192.168.1.2>".into(),
        to: "<sip:0400000000@192.168.1.12>".into(),
        more: Vec::new(),
        sdp: &sdp(OFFER),
        signer: None,
    };
    Leg::call(call, context)
}

#[test]
fn a_hidden_caller() {
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    world.order(SignalOrder::Call {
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
    });
    let invite = world.got_one(BEN_AT, "INVITE");
    let from = "\"Anonymous\" <sip:anonymous@anonymous.invalid>;tag=";
    assert!(invite.header("From").starts_with(from));
    assert!(invite.all("X-PBX-Call-ID").is_empty());
}

#[test]
fn an_order_for_a_later_stage_harms_no_call() {
    let mut world = World::new();
    let numbers = vec![FullNumber::parse("+61733334444").unwrap()];
    world.order(SignalOrder::LetThrough { numbers });
    let (leg, _) = talk_to_ben(&mut world, 1);
    world.nothing_went_out();
    world.no_event();
    assert_eq!(world.sip.open(), [leg]);
}

#[test]
fn a_repeated_200_gets_the_ack_again() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    let ok = invite.reply("200 OK", "ben", ANSWER);
    world.send(BEN_AT, &ok);
    let ack = world.got_one(BEN_AT, "ACK");
    assert_eq!(
        ack.header("CSeq").split(' ').next(),
        invite.header("CSeq").split(' ').next()
    );
    assert_ne!(ack.header("Via"), invite.header("Via"));
    world.event();
    for wait in [0.5, 40.0] {
        world.wait(wait);
        world.send(BEN_AT, &ok);
        assert_eq!(world.got_one(BEN_AT, "ACK"), ack);
        world.no_event();
    }
    world.end(leg, Cause::HungUp);
    world.got_one(BEN_AT, "BYE");
    world.send(BEN_AT, &ok);
    assert_eq!(world.got_one(BEN_AT, "ACK"), ack);
}

#[test]
fn a_phone_that_says_yes_and_then_no() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    world.got_one(BEN_AT, "ACK");
    world.event();
    for status in ["486 Busy", "180 Ringing"] {
        world.send(BEN_AT, &invite.reply(status, "ben", ""));
        world.nothing_went_out();
        world.no_event();
    }
    world.end(leg, Cause::HungUp);
    world.got_one(BEN_AT, "BYE");
}

#[test]
fn the_answer_says_where_the_call_is() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    let ok = invite.reply("200 OK", "ben", "");
    let ok = ok.replace(
        &format!("Contact: <sip:ben@{BEN_AT}>"),
        "Record-Route: <sip:192.168.1.31;lr>, <sip:192.168.1.32;lr>\r\n\
         m: \"Ben, at home\" <sip:ben@192.168.7.7:7777;line=2>;q=1",
    );
    world.send(BEN_AT, &ok);
    assert_eq!(world.event(), SignalEvent::Answered { leg, sdp: None });
    let ack = world.got_one(BEN_AT, "ACK");
    world.end(leg, Cause::HungUp);
    // All of it still goes to the address that the phone signed in from.
    let bye = world.got_one(BEN_AT, "BYE");
    for got in [ack, bye] {
        let start = format!("{} sip:ben@192.168.7.7:7777;line=2 SIP/2.0", got.what());
        assert_eq!(got.start(), start);
        let routes = ["<sip:192.168.1.32;lr>", "<sip:192.168.1.31;lr>"];
        assert_eq!(got.all("Route"), routes);
    }
}

#[test]
fn two_phones_behind_one_address_answer() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    let first = invite.reply("200 OK", "ben", ANSWER);
    let second = invite.reply("200 OK", "eva", "");
    world.send(BEN_AT, &first);
    world.got_one(BEN_AT, "ACK");
    world.event();
    world.send(BEN_AT, &second);
    let [ack, bye] = &world.got(BEN_AT)[..] else {
        panic!("not two");
    };
    assert_eq!((ack.what(), bye.what()), ("ACK", "BYE"));
    assert_eq!((ack.tag("To"), bye.tag("To")), ("eva", "eva"));
    world.send(BEN_AT, &second);
    assert_eq!(world.got_one(BEN_AT, "ACK"), *ack);
    world.send(BEN_AT, &bye.reply("200 OK", "", ""));
    world.wait(60.0);
    world.nothing_went_out();
    world.no_event();
    // The first one is still talking.
    world.end(leg, Cause::HungUp);
    assert_eq!(world.got_one(BEN_AT, "BYE").tag("To"), "ben");
}

#[test]
fn a_hundred_phones_behind_one_address_answer() {
    let mut world = World::new();
    let (_, invite) = ring_ben(&mut world, 1);
    for n in 0..100 {
        world.send(BEN_AT, &invite.reply("200 OK", &n.to_string(), ANSWER));
    }
    let got = world.got(BEN_AT);
    assert_eq!(got.iter().filter(|got| got.what() == "ACK").count(), 4);
    assert_eq!(got.iter().filter(|got| got.what() == "BYE").count(), 3);
    world.event();
}

#[test]
fn the_end_before_the_first_reply_waits_for_it() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    world.end(leg, Cause::NoAnswer);
    world.nothing_went_out();
    // The call has to be repeated, or a phone whose reply was lost would ring for ever.
    assert_eq!(world.repeats(2.0, BEN_AT), each(&SELDOM[..2], "INVITE"));
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    let cancel = world.got_one(BEN_AT, "CANCEL");
    assert_eq!(cancel.header("Via"), invite.header("Via"));
    assert_eq!(cancel.header("To"), invite.header("To"));
    assert_eq!(cancel.header("From"), invite.header("From"));
    assert_eq!(
        cancel.start().split(' ').nth(1),
        invite.start().split(' ').nth(1)
    );
    assert_eq!(cancel.header("CSeq"), "1 CANCEL");
    assert!(cancel.all("Reason").is_empty());
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    world.nothing_went_out();
    assert_eq!(world.repeats(1.0, BEN_AT), each(&[0.5], "CANCEL"));

    world.send(BEN_AT, &cancel.reply("200 OK", "ben", ""));
    let refused = invite.reply("487 Request Terminated", "ben", "");
    for _ in 0..2 {
        world.send(BEN_AT, &refused);
        let ack = world.got_one(BEN_AT, "ACK");
        assert_eq!(ack.header("Via"), invite.header("Via"));
        assert_eq!(ack.tag("To"), "ben");
    }
    world.wait(60.0);
    world.nothing_went_out();
    world.no_event();
    world.no_leg_is_left();
}

#[test]
fn the_end_before_a_phone_that_never_replies() {
    let mut world = World::new();
    let (leg, _) = ring_ben(&mut world, 1);
    world.end(leg, Cause::NoAnswer);
    assert_eq!(world.repeats(60.0, BEN_AT), each(&SELDOM, "INVITE"));
    world.no_event();
    world.no_leg_is_left();
}

#[test]
fn an_answer_crosses_our_cancel() {
    // The phone has said that it rings, or nothing yet.
    for rang in [true, false] {
        let mut world = World::new();
        let (leg, invite) = ring_ben(&mut world, 1);
        if rang {
            world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
            world.event();
        }
        world.end(leg, Cause::AnsweredElsewhere);
        if rang {
            let cancel = world.got_one(BEN_AT, "CANCEL");
            let reason = "SIP;cause=200;text=\"Call completed elsewhere\"";
            assert_eq!(cancel.header("Reason"), reason);
            world.send(BEN_AT, &cancel.reply("200 OK", "ben", ""));
        }
        let ok = invite.reply("200 OK", "ben", ANSWER);
        world.send(BEN_AT, &ok);
        let [ack, bye] = &world.got(BEN_AT)[..] else {
            panic!("not two");
        };
        assert_eq!((ack.what(), bye.what()), ("ACK", "BYE"));
        world.send(BEN_AT, &ok);
        assert_eq!(world.got_one(BEN_AT, "ACK"), *ack);
        assert_eq!(world.repeats(2.0, BEN_AT), each(&OFTEN[..2], "BYE"));
        world.send(BEN_AT, &bye.reply("200 OK", "", ""));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

#[test]
fn a_late_answer_after_our_cancel_still_gets_its_bye_repeated() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    world.event();
    world.end(leg, Cause::NoAnswer);
    let cancel = world.got_one(BEN_AT, "CANCEL");
    world.send(BEN_AT, &cancel.reply("200 OK", "ben", ""));
    world.wait(31.0);
    world.nothing_went_out();
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    world.got(BEN_AT);
    assert_eq!(world.repeats(100.0, BEN_AT), each(&OFTEN, "BYE"));
    world.no_leg_is_left();
}

#[test]
fn a_phone_that_says_no() {
    for (code, why) in [
        (486, Refusal::Busy),
        (600, Refusal::Busy),
        (603, Refusal::Declined),
        (302, Refusal::Declined),
        (404, Refusal::NotFound),
        (403, Refusal::NotAllowed),
        (488, Refusal::NoCodec),
        (503, Refusal::Full),
        (480, Refusal::Unavailable),
        (500, Refusal::Unavailable),
    ] {
        let mut world = World::new();
        let (leg, invite) = ring_ben(&mut world, 1);
        let no = invite.reply(&format!("{code} No"), "ben", "");
        world.send(BEN_AT, &no);
        assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
        let ack = world.got_one(BEN_AT, "ACK");
        assert_eq!(ack.header("Via"), invite.header("Via"));
        assert_eq!(
            ack.start().split(' ').nth(1),
            invite.start().split(' ').nth(1)
        );
        world.send(BEN_AT, &no);
        assert_eq!(world.got_one(BEN_AT, "ACK"), ack);
        // The leg is dead, whatever is still said about it.
        world.end(leg, Cause::HungUp);
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

#[test]
fn a_called_phone_hangs_up() {
    let mut world = World::new();
    let (leg, ack) = talk_to_ben(&mut world, 1);
    let bye = from_ben("BYE", &ack);
    world.send(BEN_AT, &bye);
    world.got_one(BEN_AT, "200");
    assert_eq!(world.event(), gone(leg, Gone::HungUp));
    // Our reply was lost.
    world.wait(20.0);
    world.send(BEN_AT, &bye);
    world.got_one(BEN_AT, "200");
    world.no_event();
    world.wait(20.0);
    world.no_leg_is_left();
    world.send(BEN_AT, &bye);
    world.got_one(BEN_AT, "481");
}

/// A request of the phone that was called. `ours` is any of our requests in that call.
fn from_ben(method: &str, ours: &Got) -> String {
    let (from, to, call) = (
        ours.header("To"),
        ours.header("From"),
        ours.header("Call-ID"),
    );
    format!(
        "{method} sip:rusterisk@{OFFICE} SIP/2.0\r\n\
         Via: SIP/2.0/UDP {BEN_AT};branch=z9hG4bKben{method}\r\n\
         From: {from}\r\nTo: {to}\r\nCall-ID: {call}\r\nCSeq: 7 {method}\r\n\r\n"
    )
}

/// Its 200 was lost. This has its tag, which we have not seen in an answer.
fn bye_before_the_answer(invite: &Got) -> String {
    let here = format!("From: {}", invite.header("To"));
    from_ben("BYE", invite).replace(&here, &format!("{here};tag=ben"))
}

#[test]
fn both_sides_hang_up_at_once() {
    let mut world = World::new();
    let (leg, ack) = talk_to_ben(&mut world, 1);
    world.end(leg, Cause::HungUp);
    let ours = world.got_one(BEN_AT, "BYE");
    world.send(BEN_AT, &from_ben("BYE", &ack));
    world.got_one(BEN_AT, "200");
    world.no_event();
    // Ours is not repeated, because the phone knows.
    world.wait(5.0);
    world.nothing_went_out();
    world.send(BEN_AT, &ours.reply("481 Gone", "", ""));
    world.wait(60.0);
    world.nothing_went_out();
    world.no_event();
    world.no_leg_is_left();
}

#[test]
fn a_phone_hangs_up_before_we_know_that_it_has_answered() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    world.event();
    world.send(BEN_AT, &bye_before_the_answer(&invite));
    assert_eq!(world.event(), gone(leg, Gone::HungUp));
    let got = world.got(BEN_AT);
    let got: Vec<&str> = got.iter().map(Got::what).collect();
    assert_eq!(got, ["200", "CANCEL"]);
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    let got = world.got(BEN_AT);
    let got: Vec<&str> = got.iter().map(Got::what).collect();
    assert_eq!(got, ["ACK", "BYE"]);
    world.no_event();
}

#[test]
fn a_bye_that_nobody_answers() {
    let mut world = World::new();
    let (leg, _) = talk_to_ben(&mut world, 1);
    world.end(leg, Cause::TooLong);
    world.got_one(BEN_AT, "BYE");
    assert_eq!(world.repeats(100.0, BEN_AT), each(&OFTEN, "BYE"));
    world.no_leg_is_left();
}

// During a call.

#[test]
fn a_phone_that_changes_its_port() {
    let mut world = World::new();
    let (leg, _) = talk_to_ben(&mut world, 1);
    let moved = "192.168.1.12:40001";
    Phone::new(BEN, "ben's", moved).register(&mut world);
    world.end(leg, Cause::HungUp);
    world.got_one(moved, "BYE");
    // Also what is under way already.
    let moved_again = "192.168.1.12:40002";
    let mut ben = Phone::new(BEN, "ben's", moved_again);
    ben.register(&mut world);
    assert_eq!(world.repeats(1.0, moved_again), each(&[0.5], "BYE"));
}

#[test]
fn a_phone_that_changes_its_address() {
    let mut world = World::new();
    let (leg, ack) = talk_to_ben(&mut world, 1);
    let moved = "192.168.1.99:5060";
    // Nobody can speak for the phone from another address, before it has signed in there.
    let bye = from_ben("BYE", &ack);
    world.send(moved, &bye);
    world.got_one(moved, "481");
    world.no_event();
    let mut ben = Phone::new(BEN, "ben's", moved);
    ben.register(&mut world);
    world.send(moved, &bye);
    world.got_one(moved, "200");
    assert_eq!(world.event(), gone(leg, Gone::HungUp));
}

#[test]
fn a_phone_that_signs_in_only_during_the_call() {
    let mut world = World::new();
    let (caller, _) = Caller::talks(&mut world);
    let moved = "192.168.1.11:40001";
    Phone::new(ANNA, "anna's", moved).register(&mut world);
    world.end(caller.leg, Cause::HungUp);
    world.got_one(moved, "BYE");
}

#[test]
fn another_phone_with_the_same_name_does_not_get_the_call() {
    another_phone_signs_in(false);
}

#[test]
fn a_phone_that_begins_anew_in_another_network() {
    another_phone_signs_in(true);
}

fn another_phone_signs_in(knows_the_call: bool) {
    let mut world = World::new();
    let (leg, ack) = talk_to_ben(&mut world, 1);
    let elsewhere = "192.168.1.99:5060";
    let mut other = Phone::new(BEN, "ben's", elsewhere);
    let request = other.request("REGISTER", "sip:192.168.1.2", &format!("<sip:{BEN}@a>"), "");
    world.send(elsewhere, &request);
    let challenge = world.got_one(elsewhere, "401");
    other.take_challenge(&challenge);
    let contact = format!("Contact: <sip:{BEN}@{elsewhere}>\r\n");
    let request = other.request(
        "REGISTER",
        "sip:192.168.1.2",
        &format!("<sip:{BEN}@a>"),
        &contact,
    );
    world.send(
        elsewhere,
        &request.replace("registrations-of", "other-registrations-of"),
    );
    world.got_one(elsewhere, "200");
    world.event();
    // Unless it knows the call. Then it is the same phone in another network.
    if knows_the_call {
        world.send(elsewhere, &from_ben("BYE", &ack));
        world.got_one(elsewhere, "200");
        assert_eq!(world.event(), gone(leg, Gone::HungUp));
    } else {
        world.end(leg, Cause::HungUp);
        world.got_one(BEN_AT, "BYE");
    }
}

/// It stays where it is when the device signs in at other addresses, however often.
#[test]
fn a_call_goes_with_its_phone_from_where_it_was() {
    let (there, further) = ("192.168.1.99:5060", "192.168.1.98:5060");
    for (starts, ends_at) in [(2, BEN_AT), (1, further)] {
        let mut world = World::new();
        let (leg, _) = talk_to_ben(&mut world, 1);
        let mut ben = Phone::ben();
        // One that has not been switched off since then is the same phone.
        ben.starts = starts;
        for at in [there, there, further, further] {
            ben.at = at.into();
            ben.nonce.clear();
            ben.register(&mut world);
        }
        world.end(leg, Cause::HungUp);
        world.got_one(ends_at, "BYE");
    }
}

#[test]
fn a_request_from_another_port_moves_the_call() {
    let mut world = World::new();
    let (caller, ok) = Caller::talks(&mut world);
    let moved = "192.168.1.11:40001";
    world.send(moved, &caller.within("OPTIONS", &ok, ""));
    world.got_one(moved, "200");
    world.end(caller.leg, Cause::HungUp);
    world.got_one(moved, "BYE");
}

#[test]
fn nobody_else_can_end_a_call() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let elsewhere = "192.168.1.66:5060";
    world.send(elsewhere, &caller.cancel());
    world.got_one(elsewhere, "481");
    answer(&mut world, caller.leg);
    let ok = world.got_one(ANNA_AT, "200");
    for method in ["ACK", "BYE"] {
        world.send(elsewhere, &caller.within(method, &ok, ""));
    }
    world.got_one(elsewhere, "481");
    world.no_event();
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    world.event();

    // With a wrong tag, not even the phone itself can.
    let bye = caller.within("BYE", &ok, "");
    for wrong in [
        bye.replace(ok.tag("From"), "another"),
        bye.replace(ok.tag("To"), "another"),
        bye.replace(ok.header("Call-ID"), "another"),
    ] {
        world.send(ANNA_AT, &wrong);
        world.got_one(ANNA_AT, "481");
        world.no_event();
    }
}

#[test]
fn nobody_else_can_answer_a_call() {
    let mut world = World::new();
    let (_, invite) = ring_ben(&mut world, 1);
    world.send("192.168.1.66:5060", &invite.reply("200 OK", "eva", ANSWER));
    world.nothing_went_out();
    world.no_event();
    let ok = invite.reply("200 OK", "ben", ANSWER);
    for wrong in [
        ok.replace(invite.header("Call-ID"), "another"),
        ok.replace("branch=z9hG4bK", "branch=z9hG4bKx"),
        ok.replace("-0\r\n", "-1\r\n"),
        ok.replace("CSeq: 1 INVITE", "CSeq: 2 INVITE"),
        ok.replace("CSeq: 1 INVITE", "CSeq: 1 BYE"),
    ] {
        world.send(BEN_AT, &wrong);
        world.nothing_went_out();
        world.no_event();
    }
}

#[test]
fn a_request_that_we_do_not_know() {
    let mut world = World::new();
    let (caller, ok) = Caller::talks(&mut world);
    world.send(ANNA_AT, &caller.within("INFO", &ok, ""));
    let refused = world.got_one(ANNA_AT, "405");
    assert_eq!(
        refused.header("Allow"),
        "INVITE, ACK, CANCEL, BYE, OPTIONS, REGISTER"
    );
    world.no_event();
    world.send(ANNA_AT, &caller.within("BYE", &ok, ""));
    world.got_one(ANNA_AT, "200");
    assert_eq!(world.event(), gone(caller.leg, Gone::HungUp));
}

// What the exchange says.

/// Also what was said before the end, if the end has overtaken it.
#[test]
fn a_dead_leg_stays_dead() {
    let ended: [fn(&mut World) -> LegId; 5] = [
        |world| {
            let leg = Caller::calls(world, "102").leg;
            world.end(leg, Cause::Busy);
            world.got_one(ANNA_AT, "486");
            leg
        },
        |world| {
            let (leg, invite) = ring_ben(world, 1);
            world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
            world.event();
            world.end(leg, Cause::HungUp);
            world.got_one(BEN_AT, "CANCEL");
            leg
        },
        |world| {
            let leg = Caller::talks(world).0.leg;
            world.end(leg, Cause::MadeRoom);
            world.got_one(ANNA_AT, "BYE");
            leg
        },
        |world| {
            let (leg, _) = talk_to_ben(world, 1);
            world.end(leg, Cause::MadeRoom);
            world.got_one(BEN_AT, "BYE");
            leg
        },
        |_| leg(99),
    ];
    for end in ended {
        let mut world = World::new();
        let leg = end(&mut world);
        for by in [Side::Us, Side::Them] {
            let (id, why) = (OfferId { by, n: 1 }, Rejection::NotAcceptable);
            let (early, result) = (Some(sdp(ANSWER)), Ok(()));
            for order in [
                SignalOrder::Progress { leg, early },
                SignalOrder::Offer {
                    leg,
                    id,
                    sdp: sdp(OFFER),
                },
                SignalOrder::Accept {
                    leg,
                    id,
                    sdp: sdp(ANSWER),
                },
                SignalOrder::Reject { leg, id, why },
                SignalOrder::Ask { leg },
                SignalOrder::TransferResult { leg, result },
            ] {
                world.order(order);
            }
            answer(&mut world, leg);
            world.end(leg, Cause::HungUp);
        }
        world.nothing_went_out();
        world.no_event();
    }
}

#[test]
fn legs_do_not_depend_on_each_other() {
    // The lane for emergencies overtakes the other one, so orders for different legs can come in
    // any order.
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    let late = leg(5);
    let early = LegId {
        lane: Lane::Emergency,
        ..leg(9)
    };
    call(&mut world, early, contact);
    let first = world.got_one(BEN_AT, "INVITE");
    call(&mut world, late, contact);
    let second = world.got_one(BEN_AT, "INVITE");
    assert_ne!(first.header("Call-ID"), second.header("Call-ID"));
    world.end(early, Cause::HungUp);
    world.send(BEN_AT, &second.reply("180 Ringing", "x", ""));
    assert_eq!(
        world.event(),
        SignalEvent::Rings {
            leg: late,
            early: None
        }
    );
    world.nothing_went_out();
    world.send(BEN_AT, &first.reply("180 Ringing", "x", ""));
    world.got_one(BEN_AT, "CANCEL");
    world.no_event();
}

/// The end of a leg that makes room for a call for help takes the lane for emergencies.
#[test]
fn a_leg_that_has_ended_before_it_began_does_not_begin() {
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    let number = ToSend::Number(FullNumber::parse("+61733334444").unwrap());
    let trunk = TrunkId(1);
    for (n, to) in [
        (1, bens_phone(contact)),
        (2, Destination::Trunk { trunk, number }),
    ] {
        let leg = leg(n);
        world.end(leg, Cause::MadeRoom);
        world.order(SignalOrder::Call {
            leg,
            record: record(),
            to,
            shown: Shown {
                number: None,
                name: None,
            },
            call: None,
            may_be_help: false,
            sdp: sdp(OFFER),
        });
        // What else has waited behind that.
        let (lane, legs) = (Lane::Ordinary, vec![leg]);
        world.order(SignalOrder::Ask { leg });
        world.order(SignalOrder::Check { lane, legs });
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
    // In their usual order.
    call(&mut world, leg(3), contact);
    let invite = world.got_one(BEN_AT, "INVITE");
    world.end(leg(3), Cause::MadeRoom);
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    world.got_one(BEN_AT, "CANCEL");
    world.no_event();
}

#[test]
fn only_so_many_ends_that_came_early_are_kept() {
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    let most = types::limits::ENDED_CALLS;
    let last = u64::try_from(most).unwrap();
    for n in 0..=last {
        world.end(leg(n), Cause::MadeRoom);
    }
    assert_eq!(world.sip.ended_early.len(), most);
    call(&mut world, leg(1), contact);
    call(&mut world, leg(last), contact);
    world.nothing_went_out();
    // The oldest one has given way.
    call(&mut world, leg(0), contact);
    world.got_one(BEN_AT, "INVITE");
}

#[test]
fn a_phone_that_has_just_moved_rings_where_it_is_now() {
    let mut world = World::new();
    let old = Phone::ben().register(&mut world);
    let moved = "192.168.1.12:40001";
    let new = Phone::new(BEN, "ben's", moved).register(&mut world);
    assert_ne!(old, new);
    call(&mut world, leg(1), old);
    let invite = world.got_one(moved, "INVITE");
    assert_eq!(
        invite.start(),
        format!("INVITE sip:{BEN}@{moved};x=y SIP/2.0")
    );
    world.no_event();
}

#[test]
fn a_phone_that_has_just_left() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    let contact = ben.register(&mut world);
    let to = format!("<sip:{BEN}@192.168.1.2>");
    let leaves = "Contact: *\r\nExpires: 0\r\n";
    ben.signed(&mut world, "REGISTER", "sip:192.168.1.2", &to, leaves);
    world.got_one(BEN_AT, "200");
    let device = DeviceId::parse(BEN).unwrap();
    assert_eq!(world.event(), SignalEvent::Unregistered { device });
    let leg = leg(1);
    call(&mut world, leg, contact);
    let (code, why) = (0, Refusal::Unavailable);
    assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
    world.nothing_went_out();
}

#[test]
fn a_leg_is_called_once() {
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    call(&mut world, leg(1), contact);
    world.got_one(BEN_AT, "INVITE");
    call(&mut world, leg(1), contact);
    world.nothing_went_out();
    world.no_event();
}

#[test]
fn an_order_from_a_later_stage_ends_the_leg() {
    let mut world = World::new();
    let (leg, _) = talk_to_ben(&mut world, 1);
    let result = Ok(());
    world.order(SignalOrder::TransferResult { leg, result });
    assert_eq!(world.event(), gone(leg, Gone::Broken));
    world.got_one(BEN_AT, "BYE");
}

// Limits.

#[test]
fn emergency_calls_have_a_lane_and_room_of_their_own() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    for _ in 0..types::limits::LEGS {
        anna.invite(&mut world, "102");
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Called { leg, .. } = world.event() else {
            panic!("no call");
        };
        assert_eq!(leg.lane, Lane::Ordinary);
        world.wait(0.06);
    }
    let invite = anna.invite(&mut world, "102");
    let full = world.got_one(ANNA_AT, "503");
    world.no_event();
    let nobody = Caller {
        phone: anna,
        invite,
        leg: leg(0),
    };
    world.send(ANNA_AT, &nobody.about_invite("ACK", full.header("To")));
    let mut anna = nobody.phone;
    for number in ["000", "%30%30%30", "+61112", "0-0-0;phone-context=+61"] {
        anna.invite(&mut world, number);
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Called { leg, dialled, .. } = world.event() else {
            panic!("no call");
        };
        assert_eq!(leg.lane, Lane::Emergency, "{number}");
        assert!(dialled.emergency().is_some());
        world.end(leg, Cause::NoTrunk);
        world.got_one(ANNA_AT, "503");
    }
}

#[test]
fn a_leg_keeps_to_its_budget() {
    let mut world = World::new();
    let (_, invite) = ring_ben(&mut world, 1);
    for n in 0..10 {
        let ok = invite.reply("200 OK", &n.to_string(), ANSWER);
        let ok = ok.replacen("Contact", &format!("{}Contact", long_routes()), 1);
        assert!(ok.len() < types::limits::SIP_BYTES_UDP);
        world.send(BEN_AT, &ok);
    }
    let size = size(&world);
    assert!(
        (50_000..=types::limits::LEG_BYTES).contains(&size),
        "{size}"
    );
}

#[test]
fn what_a_phone_has_received_is_not_kept() {
    let mut world = World::new();
    let (_, invite) = ring_ben(&mut world, 1);
    let before = size(&world);
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    assert!(size(&world) + invite.text.len() <= before);
}

#[test]
fn what_is_left_of_a_call_is_small() {
    let most = types::limits::ENDED_BYTES;
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    answer(&mut world, caller.leg);
    world.end(caller.leg, Cause::HungUp);
    assert!(size(&world) <= most, "{}", size(&world));

    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    for tag in ["ben", "eva", "ida", "tom"] {
        world.send(BEN_AT, &invite.reply("200 OK", tag, ANSWER));
    }
    world.end(leg, Cause::HungUp);
    assert!(size(&world) <= most, "{}", size(&world));
    // Each of the four still hears that it is over.
    world.got(BEN_AT);
    assert_eq!(world.repeats(1.0, BEN_AT), each(&[0.5; 4], "BYE"));
}

#[test]
fn a_call_with_very_long_messages_leaves_nothing() {
    let mut world = World::new();
    let more = format!(
        "Contact: <sip:a@b>\r\n{}{}",
        long_routes(),
        with_body(OFFER)
    );
    let uri = "sip:102@192.168.1.2";
    Phone::anna().signed(&mut world, "INVITE", uri, "<sip:102@a>", &more);
    world.got_one(ANNA_AT, "100");
    let SignalEvent::Called { leg, .. } = world.event() else {
        panic!("no call");
    };
    assert!(size(&world) > types::limits::ENDED_BYTES);
    world.end(leg, Cause::Busy);
    world.got_one(ANNA_AT, "486");
    world.no_leg_is_left();
    assert_eq!(world.sip.next_due(), None);
}

#[test]
fn what_is_left_of_calls_has_a_limit() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    let mut first = None;
    for _ in 0..types::limits::ENDED_CALLS + 1 {
        let invite = anna.invite(&mut world, "102");
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Called { leg, .. } = world.event() else {
            panic!("no call");
        };
        world.end(leg, Cause::NotFound);
        let refused = world.got_one(ANNA_AT, "404");
        let phone = anna;
        let caller = Caller { phone, invite, leg };
        let ack = caller.about_invite("ACK", refused.header("To"));
        world.send(ANNA_AT, &ack);
        world.wait(0.06);
        first.get_or_insert(caller.invite);
        anna = caller.phone;
    }
    let left = world.sip.legs.iter().count();
    assert_eq!(left, types::limits::ENDED_CALLS);
    // The oldest one had to go, so its request is a new one, with a counter that was used before.
    world.send(ANNA_AT, &first.unwrap());
    world.got_one(ANNA_AT, "401");
}

#[test]
fn a_phone_that_calls_again_and_again_takes_no_room_from_another() {
    let mut world = World::new();
    let (bens, _) = talk_to_ben(&mut world, 1);
    world.end(bens, Cause::HungUp);
    world.got_one(BEN_AT, "BYE");
    let mut anna = Phone::anna();
    let most = types::limits::ENDED_CALLS;
    // One more of each kind than there is room for.
    for n in 0..2 * most + 2 {
        let invite = anna.invite(&mut world, if n % 2 == 0 { "000" } else { "102" });
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Called { leg, .. } = world.event() else {
            panic!("no call");
        };
        world.end(leg, Cause::NoTrunk);
        let refused = world.got_one(ANNA_AT, "503");
        let phone = anna;
        let caller = Caller { phone, invite, leg };
        world.send(ANNA_AT, &caller.about_invite("ACK", refused.header("To")));
        anna = caller.phone;
        world.wait(0.03);
        // Ben's phone does not answer, so our BYE goes out again.
        world.packets.clear();
    }
    assert_eq!(world.sip.legs.iter().count(), 2 * most);
    assert!(world.sip.legs.has(bens));
    assert!(!world.repeats(4.0, BEN_AT).is_empty());
}

/// All strangers together have one share of what is kept, from however many addresses they call. A
/// line has a share of its own.
#[test]
fn calls_of_strangers_and_of_a_line_take_no_room_from_others() {
    let line = |n| types::Caller::Trunk(TrunkId(n));
    for peer in [types::Caller::Stranger(types::WayIn::LocalNetwork), line(1)] {
        let mut world = World::new();
        let (bens, _) = talk_to_ben(&mut world, 1);
        world.end(bens, Cause::HungUp);
        world.got_one(BEN_AT, "BYE");
        ends_a_call(&mut world, leg(2), line(2));
        let most = types::limits::ENDED_CALLS;
        for n in 0..=u64::try_from(most).unwrap() {
            world.now += Duration::from_micros(500);
            ends_a_call(&mut world, leg(10 + n), peer.clone());
        }
        assert_eq!(world.sip.legs.iter().count(), most);
        assert!(world.sip.legs.has(bens));
        assert!(world.sip.legs.has(leg(2)));
        // Ben's phone has not answered yet, so our BYE goes out again.
        world.wait(4.0);
        let is_bye = |(to, got): &(Path, Got)| *to == path(BEN_AT) && got.what() == "BYE";
        assert!(world.packets.iter().any(is_bye));
    }
}

/// What gives a leg its name, in the lane for emergencies or in the other one.
type Named = fn(u64) -> LegId;

/// Not even those of one phone, or of one line, on which all phones call.
#[test]
fn calls_for_help_and_all_others_take_no_room_from_each_other() {
    let most = types::limits::ENDED_CALLS;
    let line = types::Caller::Trunk(TrunkId(1));
    for peer in [line, types::Caller::Device(DeviceId::parse(ANNA).unwrap())] {
        let ways: [(LegId, Named); 2] = [(urgent(1), leg), (leg(1), urgent)];
        for (kept, others) in ways {
            let mut world = World::new();
            ends_a_call(&mut world, kept, peer.clone());
            for n in 0..=u64::try_from(most).unwrap() {
                world.now += Duration::from_micros(500);
                ends_a_call(&mut world, others(10 + n), peer.clone());
            }
            assert_eq!(world.sip.legs.iter().count(), most + 1);
            assert!(world.sip.legs.has(kept));
        }
    }
}

/// If it answers after all, 000 has to hear that nobody is there any more.
#[test]
fn what_is_left_of_a_call_for_help_on_a_line_goes_last() {
    let most = u64::try_from(types::limits::ENDED_CALLS).unwrap();
    let line = types::Caller::Trunk(TrunkId(1));
    let phone = types::Caller::Device(DeviceId::parse(ANNA).unwrap());
    let mut world = World::new();
    // The line has four times as many as the phone, and older ones.
    for n in 0..most {
        world.now += Duration::from_micros(500);
        let peer = if n % 5 == 4 { &phone } else { &line };
        ends_a_call(&mut world, urgent(n), peer.clone());
    }
    let left = |world: &World, n| world.sip.legs.has(urgent(n));
    for n in 0..=most / 5 {
        assert!(left(&world, 0));
        assert_eq!(left(&world, 4), n == 0);
        world.now += Duration::from_micros(500);
        ends_a_call(&mut world, urgent(most + n), line.clone());
    }
    // Only the line has some now, and more than there is room for.
    assert!(!left(&world, 0));
    assert!(left(&world, 1));
    assert_eq!(world.sip.legs.iter().count(), types::limits::ENDED_CALLS);
}

/// What is left of a call to someone at an address of their own.
fn ends_a_call(world: &mut World, id: LegId, peer: types::Caller) {
    let mut out = Out::default();
    let mut context = Context {
        now: world.now,
        us: OFFICE.parse().unwrap(),
        random: &mut Repeatable::new(1),
        out: &mut out,
    };
    let n = id.n;
    let address = format!("192.168.{}.{}:5060", 20 + n / 200, 1 + n % 200);
    let mut ended = call_from_a_leg(peer, id.lane, path(&address), &mut context);
    ended.id = id;
    ended.tag = n.to_string().into();
    ended.end(Cause::HungUp, &mut context);
    world.sip.legs.put(world.now, ended);
}

#[test]
fn whoever_dials_for_help_again_and_again_always_gets_through() {
    let mut world = World::new();
    let mut phone = Phone::anna();
    // As fast as fingers can, for a minute.
    for n in 0..300 {
        let invite = phone.invite(&mut world, "000");
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Called { leg, .. } = world.event() else {
            panic!("no call");
        };
        assert_eq!(leg.lane, Lane::Emergency);
        let caller = Caller { phone, invite, leg };
        let cancel = caller.about_invite("CANCEL", "<sip:000@192.168.1.2>");
        world.send(ANNA_AT, &cancel);
        let ended = world.got_all(ANNA_AT, &["200", "487"]).remove(1);
        assert_eq!(world.event(), gone(leg, Gone::Cancelled));
        // Some get lost, and then there is more to repeat.
        if n % 3 != 0 {
            world.send(ANNA_AT, &caller.about_invite("ACK", ended.header("To")));
        }
        world.wait(0.2);
        world.packets.clear();
        phone = caller.phone;
    }
    world.wait(60.0);
    world.packets.clear();
    world.no_leg_is_left();
}

#[test]
fn legs_count_until_nothing_is_left_of_them() {
    let mut world = World::new();
    assert_eq!(world.legs(), [0, 0]);
    let help = Caller::calls(&mut world, "000");
    assert_eq!(world.legs(), [0, 1]);
    let (leg, _) = talk_to_ben(&mut world, 1);
    assert_eq!(world.legs(), [1, 1]);
    world.end(help.leg, Cause::HungUp);
    world.end(leg, Cause::HungUp);
    assert_eq!(world.legs(), [1, 1]);
    world.wait(60.0);
    assert_eq!(world.legs(), [0, 0]);
}
