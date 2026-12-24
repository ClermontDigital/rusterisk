//! Whether a phone is still there: every 30 seconds, and when the exchange asks during a call.

use std::collections::BTreeSet;

use types::{ContactState, OfferId, Presence, Refusal, Registration, Side};

use super::*;
use crate::asking::Asking;

fn new_world() -> World {
    let mut world = World::new();
    world.phones_say_yes = false;
    world
}

/// Goes on to the next question for Ben's phone. Gives how long that took.
#[track_caller]
fn next_question(world: &mut World) -> (f64, Got) {
    let start = world.now;
    loop {
        world.now = world.sip.next_due().expect("nobody asks any more");
        world.act(|sip, now, out| sip.due(now, out));
        if !world.packets.is_empty() {
            let after = (world.now - start).as_secs_f64();
            return (after, world.got_one(BEN_AT, "OPTIONS"));
        }
    }
}

/// How often a question is sent before the next one comes.
fn until_the_next() -> Vec<(f64, String)> {
    let mut times = OFTEN[..9].to_vec();
    times.push(30.0);
    each(&times, "OPTIONS")
}

fn state(contact: ContactId, state: ContactState) -> SignalEvent {
    SignalEvent::Contact { contact, state }
}

/// Ben's phone replies to the next question.
#[track_caller]
fn replies(world: &mut World) {
    let (_, question) = next_question(world);
    world.send(BEN_AT, &question.reply("200 OK", "ben", ""));
}

/// Ben's phone replies to one more question, and then not any more.
#[track_caller]
fn becomes_silent(world: &mut World, contact: ContactId) {
    replies(world);
    let (after, _) = next_question(world);
    assert_eq!(after, 30.0);
    assert_eq!(world.repeats(30.0, BEN_AT), until_the_next());
    assert_eq!(world.event(), state(contact, ContactState::Failed));
}

fn silent_ben(world: &mut World) -> (Phone, ContactId) {
    let mut ben = Phone::ben();
    let contact = ben.register(world);
    becomes_silent(world, contact);
    (ben, contact)
}

/// Signs in again, also when the last challenge is too old by now.
#[track_caller]
fn renews(world: &mut World, ben: &mut Phone) -> ContactId {
    ben.nonce.clear();
    ben.register(world)
}

/// Signs in again after it was silent, and so is heard again.
#[track_caller]
fn is_heard(world: &mut World, ben: &mut Phone, contact: ContactId) {
    let to = format!("<sip:{BEN}@a>");
    let here = format!("Contact: <sip:{BEN}@{BEN_AT}>\r\n");
    ben.signed(world, "REGISTER", "sip:192.168.1.2", &to, &here);
    world.got_one(BEN_AT, "200");
    let alive = state(contact, ContactState::Alive);
    assert_eq!(world.events.pop_front(), Some(alive));
    assert!(matches!(world.event(), SignalEvent::Registered { .. }));
}

/// As after a restart of the engine. The phone does not notice that.
fn restore_ben(world: &mut World) -> ContactId {
    let ben = Registration {
        device: DeviceId::parse(BEN).unwrap(),
        contact: format!("sip:{BEN}@{BEN_AT}").into(),
        address: BEN_AT.parse().unwrap(),
        seconds_left: 300,
    };
    world.act(|sip, now, out| sip.restore(now, vec![ben], out));
    let SignalEvent::Registered { contact, .. } = world.event() else {
        panic!("not here");
    };
    contact
}

#[track_caller]
fn is_not_rung(world: &mut World, n: u64, contact: ContactId) {
    call(world, leg(n), contact);
    let (leg, code, why) = (leg(n), 0, Refusal::Unavailable);
    assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
    world.nothing_went_out();
}

#[test]
fn a_phone_is_asked_every_30_seconds() {
    let mut world = new_world();
    let mut ben = Phone::ben();
    let contact = ben.register(&mut world);
    let (after, first) = next_question(&mut world);
    assert!((30.0..60.0).contains(&after), "{after}");
    let start = format!("OPTIONS sip:{BEN}@{BEN_AT};x=y SIP/2.0");
    assert_eq!(first.start(), start);
    assert_eq!(first.header("To"), format!("<sip:{BEN}@{BEN_AT};x=y>"));
    assert_eq!(first.header("CSeq"), "1 OPTIONS");
    assert_eq!(first.body(), "");
    assert!(!first.tag("From").is_empty());
    world.wait(0.2);
    world.send(BEN_AT, &first.reply("200 OK", "ben", ""));
    // To renew its sign-in changes nothing.
    world.wait(10.0);
    assert_eq!(ben.register(&mut world), contact);
    let (after, second) = next_question(&mut world);
    assert_eq!((after * 10.0).round(), 198.0);
    assert_eq!(second.header("CSeq"), "2 OPTIONS");
    assert_eq!(second.header("Call-ID"), first.header("Call-ID"));
    assert_ne!(second.header("Via"), first.header("Via"));
    world.send(BEN_AT, &second.reply("200 OK", "ben", ""));
    let (after, _) = next_question(&mut world);
    assert_eq!(after, 30.0);
    world.no_event();
    // Nobody asks a phone that has left.
    let (to, leaves) = (format!("<sip:{BEN}@a>"), "Contact: *\r\nExpires: 0\r\n");
    ben.signed(&mut world, "REGISTER", "sip:192.168.1.2", &to, leaves);
    world.got_one(BEN_AT, "200");
    assert_eq!(world.repeats(100.0, BEN_AT), []);
}

#[test]
fn any_reply_says_that_a_phone_is_there() {
    for status in [
        "200 OK",
        "100 Trying",
        "401 Unauthorized",
        "404 Not Found",
        "405 Method Not Allowed",
        "481 Unknown",
        "486 Busy Here",
        "503 Service Unavailable",
        "603 Decline",
    ] {
        let mut world = new_world();
        let contact = Phone::ben().register(&mut world);
        for _ in 0..3 {
            let (_, question) = next_question(&mut world);
            world.wait(1.0);
            world.got_one(BEN_AT, "OPTIONS");
            world.send(BEN_AT, &question.reply(status, "ben", ""));
            assert_eq!(world.repeats(28.9, BEN_AT), [], "{status}");
        }
        world.no_event();
        call(&mut world, leg(1), contact);
        world.got_one(BEN_AT, "INVITE");
    }
}

#[test]
fn a_phone_that_does_not_reply_is_not_rung() {
    let mut world = new_world();
    let (_, contact) = silent_ben(&mut world);
    is_not_rung(&mut world, 1, contact);
    // It is said once, and the phone is still asked.
    assert_eq!(world.repeats(30.0, BEN_AT), until_the_next());
    world.no_event();
    is_not_rung(&mut world, 2, contact);
    let (_, question) = next_question(&mut world);
    world.send(BEN_AT, &question.reply("200 OK", "ben", ""));
    assert_eq!(world.event(), state(contact, ContactState::Alive));
    call(&mut world, leg(3), contact);
    world.got_one(BEN_AT, "INVITE");
    world.no_event();
}

/// Some phones know nothing of `OPTIONS`. Nobody may miss a call because of that.
#[test]
fn a_phone_that_never_replies_is_rung_all_the_same() {
    for is_restored in [false, true] {
        let lines = Lines::default();
        with_log(&lines, || {
            let (mut world, mut ben) = (new_world(), Phone::ben());
            let contact = match is_restored {
                true => restore_ben(&mut world),
                false => ben.register(&mut world),
            };
            let mut questions = BTreeSet::new();
            for _ in 0..10 {
                world.wait(60.0);
                let got = world.got(BEN_AT);
                questions.extend(got.iter().map(|got| got.header("CSeq").to_owned()));
                assert_eq!(renews(&mut world, &mut ben), contact);
            }
            // It is asked less often than the others.
            assert_eq!(questions.len(), 2, "{questions:?}");
            world.no_event();
            call(&mut world, leg(1), contact);
            world.got_one(BEN_AT, "INVITE");
        });
        let lines = lines.lock().unwrap();
        let about: Vec<&String> = lines.iter().filter(|line| line.contains(BEN)).collect();
        assert_eq!(about.len(), 1, "{about:?}");
        assert!(about[0].contains("does not reply to OPTIONS"), "{about:?}");
    }
}

/// One lost packet, or several, do not take a phone out of service.
#[test]
fn a_question_is_repeated_until_the_next_one() {
    let mut world = new_world();
    let contact = Phone::ben().register(&mut world);
    replies(&mut world);
    for lost in [1, 5, 9] {
        let (_, question) = next_question(&mut world);
        // The first one and all but the last of its copies.
        world.wait(OFTEN[lost - 1]);
        assert_eq!(world.got(BEN_AT).len(), lost);
        world.send(BEN_AT, &question.reply("200 OK", "ben", ""));
    }
    world.no_event();
    call(&mut world, leg(1), contact);
    world.got_one(BEN_AT, "INVITE");
    world.no_event();
}

/// It may be another phone, which knows nothing of `OPTIONS`.
#[test]
fn a_phone_in_another_place_has_not_replied_yet() {
    let mut world = new_world();
    let contact = Phone::ben().register(&mut world);
    replies(&mut world);
    let moved = "192.168.1.99:5060";
    let new = Phone::new(BEN, "ben's", moved).register(&mut world);
    assert_ne!(new, contact);
    world.wait(200.0);
    assert!(!world.got(moved).is_empty());
    world.no_event();
    call(&mut world, leg(1), new);
    world.got_one(moved, "INVITE");
}

/// Emergency services call back.
#[test]
fn a_call_for_help_rings_a_silent_phone_all_the_same() {
    let mut world = new_world();
    let (_, contact) = silent_ben(&mut world);
    let help = LegId {
        lane: Lane::Emergency,
        ..leg(1)
    };
    call(&mut world, help, contact);
    world.got_one(BEN_AT, "INVITE");
    world.no_event();
}

#[test]
fn whatever_a_phone_signs_says_that_it_is_there() {
    let mut world = new_world();
    let (mut ben, contact) = silent_ben(&mut world);
    ben.invite(&mut world, "101");
    world.got_one(BEN_AT, "100");
    let alive = state(contact, ContactState::Alive);
    assert_eq!(world.events.pop_front(), Some(alive));
    assert!(matches!(world.event(), SignalEvent::Called { .. }));
    call(&mut world, leg(1), contact);
    world.got_one(BEN_AT, "INVITE");
    world.no_event();

    let mut world = new_world();
    let (mut ben, contact) = silent_ben(&mut world);
    is_heard(&mut world, &mut ben, contact);
    call(&mut world, leg(1), contact);
    let invite = world.got_one(BEN_AT, "INVITE");
    world.send(BEN_AT, &invite.reply("486 Busy Here", "ben", ""));
    world.got_one(BEN_AT, "ACK");
    assert!(matches!(world.event(), SignalEvent::Refused { .. }));
    // It is still asked, and it can become silent again.
    becomes_silent(&mut world, contact);
    is_not_rung(&mut world, 2, contact);
}

#[test]
fn the_status_says_whether_a_phone_still_replies() {
    let mut world = new_world();
    let replies_now = |world: &World| world.phones()[0].replies;
    let mut ben = Phone::ben();
    let contact = ben.register(&mut world);
    assert_eq!(replies_now(&world), None);
    becomes_silent(&mut world, contact);
    assert_eq!(replies_now(&world), Some(false));
    // It works. Nobody knows what its silence means.
    is_heard(&mut world, &mut ben, contact);
    assert_eq!(replies_now(&world), None);
    replies(&mut world);
    assert_eq!(replies_now(&world), Some(true));
}

/// Nobody may miss a call because a phone that works has stopped replying to `OPTIONS`.
#[test]
fn a_phone_that_does_not_reply_any_more_and_still_works_is_rung() {
    let mut world = new_world();
    let (mut ben, contact) = silent_ben(&mut world);
    is_heard(&mut world, &mut ben, contact);
    for n in 0..60 {
        call(&mut world, leg(n), contact);
        world.got_one(BEN_AT, "INVITE");
        world.end(leg(n), Cause::HungUp);
        world.wait(60.0);
        world.packets.clear();
        world.no_event();
        if n % 2 == 1 {
            assert_eq!(renews(&mut world, &mut ben), contact);
        }
    }
}

#[test]
fn nobody_else_can_say_that_a_phone_is_there() {
    let mut world = new_world();
    let (mut ben, contact) = silent_ben(&mut world);
    let elsewhere = "192.168.1.99:5060";
    // Without a signature.
    ben.nonce.clear();
    let options = ben.request("OPTIONS", "sip:192.168.1.2", "<sip:a@b>", "");
    world.send(BEN_AT, &options);
    world.got_one(BEN_AT, "200");
    // To an older question, with another branch, and from somewhere else.
    let (_, old) = next_question(&mut world);
    world.got(BEN_AT);
    world.wait(30.0);
    let question = world.got(BEN_AT).pop().unwrap();
    assert_ne!(old.header("Via"), question.header("Via"));
    world.send(BEN_AT, &old.reply("200 OK", "ben", ""));
    let reply = question.reply("200 OK", "ben", "");
    world.send(BEN_AT, &reply.replace("z9hG4bKd", "z9hG4bKe"));
    world.send(BEN_AT, &reply.replace(" OPTIONS\r\n", " BYE\r\n"));
    world.send(elsewhere, &reply);
    // The same name in another place, which nobody has signed in.
    let mut other = Phone::new(BEN, "ben's", elsewhere);
    other.invite(&mut world, "101");
    world.got_one(elsewhere, "100");
    assert!(matches!(world.event(), SignalEvent::Called { .. }));
    is_not_rung(&mut world, 1, contact);
    world.send(BEN_AT, &reply);
    assert_eq!(world.event(), state(contact, ContactState::Alive));
}

#[test]
fn a_phone_that_signs_in_elsewhere_is_there() {
    let mut world = new_world();
    let (_, old) = silent_ben(&mut world);
    let moved = "192.168.1.99:5060";
    let new = Phone::new(BEN, "ben's", moved).register(&mut world);
    assert_ne!(new, old);
    call(&mut world, leg(1), new);
    world.got_one(moved, "INVITE");
    world.no_event();
}

#[test]
fn a_call_goes_on_while_a_phone_does_not_reply() {
    let mut world = new_world();
    let (leg, _) = talk_to_ben(&mut world, 1);
    replies(&mut world);
    world.wait(65.0);
    world.packets.clear();
    assert!(matches!(world.event(), SignalEvent::Contact { .. }));
    assert_eq!(world.sip.open(), [leg]);
}

#[test]
fn after_a_restart_phones_are_asked_at_once() {
    let mut world = new_world();
    restore_ben(&mut world);
    let (after, _) = next_question(&mut world);
    assert!(after < 30.0, "{after}");

    let mut world = new_world();
    let contact = restore_ben(&mut world);
    becomes_silent(&mut world, contact);
    is_not_rung(&mut world, 1, contact);
}

#[test]
fn phones_are_not_asked_all_at_once() {
    let device = DeviceId::parse(BEN).unwrap();
    let mut random = Repeatable::new(3);
    let mut in_each_second = [0; 30];
    for _ in 0..3000 {
        let asking = Asking::new(&device, Duration::ZERO, &mut random);
        let second = usize::try_from(asking.next_due().as_secs()).unwrap();
        in_each_second[second] += 1;
    }
    let is_even = in_each_second.iter().all(|n| (50..150).contains(n));
    assert!(is_even, "{in_each_second:?}");
}

/// Whoever looks for a bad cable wants to know how often, and not every single time.
#[test]
fn the_log_says_once_an_hour_that_a_phone_is_gone_and_back() {
    let lines = Lines::default();
    let said = || std::mem::take(&mut *lines.lock().unwrap());
    let is_about = |said: &[String], parts: &[&str]| {
        assert_eq!(said.len(), parts.len(), "{said:?}");
        for (line, part) in said.iter().zip(parts) {
            assert!(line.contains(part), "no {part:?} in {line}");
            assert!(line.contains(&format!("device={BEN} address=192.168.1.12:5060")));
        }
    };
    with_log(&lines, || {
        let mut world = new_world();
        let mut ben = Phone::ben();
        let contact = ben.register(&mut world);
        // An outage every 90 seconds, for an hour.
        for n in 0..=40 {
            becomes_silent(&mut world, contact);
            replies(&mut world);
            assert_eq!(world.event(), state(contact, ContactState::Alive));
            assert_eq!(renews(&mut world, &mut ben), contact);
            match n {
                0 => is_about(&said(), &["unsaid=0 ", "is there again"]),
                40 => is_about(&said(), &["unsaid=39 ", "is there again"]),
                _ => is_about(&said(), &[]),
            }
        }
    });
}

/// Also when it was away for so long that it has to sign in, or when it has left, and then goes
/// again.
#[test]
fn the_log_remembers_a_phone_that_was_signed_out() {
    for leaves in [false, true] {
        let lines = Lines::default();
        with_log(&lines, || {
            let mut world = new_world();
            let (mut ben, contact) = silent_ben(&mut world);
            let device = DeviceId::parse(BEN).unwrap();
            let unregistered = SignalEvent::Unregistered { device };
            if leaves {
                let (to, all) = (format!("<sip:{BEN}@a>"), "Contact: *\r\nExpires: 0\r\n");
                ben.signed(&mut world, "REGISTER", "sip:192.168.1.2", &to, all);
                world.events(&[state(contact, ContactState::Alive), unregistered]);
            } else {
                world.wait(300.0);
                world.events(&[unregistered]);
            }
            world.packets.clear();
            let contact = renews(&mut world, &mut ben);
            let mut said = std::mem::take(&mut *lines.lock().unwrap());
            if !leaves {
                let line = said.remove(1);
                for part in [
                    "did not sign in again in time",
                    &format!("device={BEN} address=192.168.1.12:5060"),
                ] {
                    assert!(line.contains(part), "no {part:?} in {line}");
                }
            }
            assert_eq!(said.len(), 2, "{said:?}");
            becomes_silent(&mut world, contact);
            replies(&mut world);
            assert_eq!(world.event(), state(contact, ContactState::Alive));
        });
        assert_eq!(*lines.lock().unwrap(), [""; 0]);
    }
}

// During a call.

fn asked(leg: LegId, phone: Presence) -> SignalEvent {
    SignalEvent::Asked { leg, phone }
}

/// Everything that a phone says to it is an answer.
#[test]
fn a_phone_is_asked_during_a_call() {
    for status in ["200 OK", "405 Not Allowed", "481 Unknown", "500 Error"] {
        let mut world = World::new();
        let (leg, ack) = talk_to_ben(&mut world, 1);
        for cseq in ["2 OPTIONS", "3 OPTIONS"] {
            world.order(SignalOrder::Ask { leg });
            let question = world.got_one(BEN_AT, "OPTIONS");
            for name in ["From", "To", "Call-ID"] {
                assert_eq!(question.header(name), ack.header(name));
            }
            assert_eq!(question.header("CSeq"), cseq);
            // One question is enough.
            world.order(SignalOrder::Ask { leg });
            world.nothing_went_out();
            world.no_event();
            assert_eq!(world.repeats(1.0, BEN_AT), each(&OFTEN[..1], "OPTIONS"));
            let reply = question.reply(status, "", "");
            world.send(BEN_AT, &reply);
            assert_eq!(world.event(), asked(leg, Presence::Replied), "{status}");
            world.send(BEN_AT, &reply);
            assert_eq!(world.repeats(40.0, BEN_AT), []);
            world.no_event();
        }
        world.end(leg, Cause::HungUp);
        let bye = world.got_one(BEN_AT, "BYE");
        assert_eq!(bye.header("CSeq"), "4 BYE");
    }
}

#[test]
fn a_phone_that_says_nothing_during_a_call() {
    let mut world = World::new();
    let (leg, _) = talk_to_ben(&mut world, 1);
    world.order(SignalOrder::Ask { leg });
    world.got_one(BEN_AT, "OPTIONS");
    assert_eq!(world.repeats(31.9, BEN_AT), each(&OFTEN, "OPTIONS"));
    world.no_event();
    world.wait(0.1);
    assert_eq!(world.event(), asked(leg, Presence::Mute));
    // Whether that ends the call is not for us to say.
    assert_eq!(world.sip.open(), [leg]);
    world.order(SignalOrder::Ask { leg });
    let question = world.got_one(BEN_AT, "OPTIONS");
    world.send(BEN_AT, &question.reply("200 OK", "", ""));
    assert_eq!(world.event(), asked(leg, Presence::Replied));
}

/// Signs Ben's phone in after it was switched off and on again.
fn starts_again(world: &mut World) {
    let mut ben = Phone::ben();
    ben.starts = 2;
    ben.register(world);
}

#[test]
fn a_phone_that_was_switched_off_has_forgotten_its_call() {
    for (starts_before, starts_during, phone) in [
        (false, false, Presence::Replied),
        (false, true, Presence::Gone),
        // It knows this call. It says 481 for a reason of its own.
        (true, false, Presence::Replied),
    ] {
        let mut world = World::new();
        let contact = Phone::ben().register(&mut world);
        if starts_before {
            starts_again(&mut world);
        }
        let leg = leg(1);
        call(&mut world, leg, contact);
        let invite = world.got_one(BEN_AT, "INVITE");
        world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
        world.got_one(BEN_AT, "ACK");
        world.event();
        if starts_during {
            starts_again(&mut world);
        }
        for (status, phone) in [("200 OK", Presence::Replied), ("481 Unknown", phone)] {
            world.order(SignalOrder::Ask { leg });
            let question = world.got_one(BEN_AT, "OPTIONS");
            world.send(BEN_AT, &question.reply(status, "", ""));
            assert_eq!(world.event(), asked(leg, phone), "{status}");
        }
        assert_eq!(world.sip.open(), [leg]);
    }
}

/// After a restart of ours, nobody knows under which name the phone was signed in before.
#[test]
fn a_phone_that_signs_in_after_our_restart_still_knows_its_call() {
    let mut world = World::new();
    let contact = restore_ben(&mut world);
    let leg = leg(1);
    call(&mut world, leg, contact);
    let invite = world.got_one(BEN_AT, "INVITE");
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    world.got_one(BEN_AT, "ACK");
    world.event();
    let says = |world: &mut World, phone| {
        world.order(SignalOrder::Ask { leg });
        let question = world.got_one(BEN_AT, "OPTIONS");
        world.send(BEN_AT, &question.reply("481 Unknown", "", ""));
        assert_eq!(world.event(), asked(leg, phone));
    };
    assert_eq!(Phone::ben().register(&mut world), contact);
    says(&mut world, Presence::Replied);
    starts_again(&mut world);
    says(&mut world, Presence::Gone);
}

/// Or it would overtake what has got lost, and the phone would refuse that.
#[test]
fn a_question_waits_for_its_turn() {
    let mut world = World::new();
    let (leg, _) = talk_to_ben(&mut world, 1);
    let (id, sdp) = (OfferId { by: Side::Us, n: 0 }, sdp(OFFER));
    world.order(SignalOrder::Offer { leg, id, sdp });
    let offer = world.got_one(BEN_AT, "INVITE");
    world.order(SignalOrder::Ask { leg });
    assert_eq!(world.repeats(1.0, BEN_AT), each(&OFTEN[..1], "INVITE"));
    world.send(BEN_AT, &offer.reply("200 OK", "", ANSWER));
    let got = world.got_all(BEN_AT, &["ACK", "OPTIONS"]);
    assert!(matches!(world.event(), SignalEvent::Accepted { .. }));
    world.send(BEN_AT, &got[1].reply("200 OK", "", ""));
    assert_eq!(world.event(), asked(leg, Presence::Replied));
}

#[test]
fn nothing_is_asked_before_a_call_and_after_it() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    world.order(SignalOrder::Ask { leg });
    world.nothing_went_out();
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    world.got_one(BEN_AT, "ACK");
    world.event();
    world.order(SignalOrder::Ask { leg });
    let question = world.got_one(BEN_AT, "OPTIONS");
    world.end(leg, Cause::HungUp);
    let bye = world.got_one(BEN_AT, "BYE");
    assert_eq!(world.repeats(1.0, BEN_AT), each(&OFTEN[..1], "BYE"));
    world.send(BEN_AT, &question.reply("200 OK", "", ""));
    world.send(BEN_AT, &bye.reply("200 OK", "", ""));
    world.order(SignalOrder::Ask { leg });
    world.wait(40.0);
    world.nothing_went_out();
    world.no_event();
    world.no_leg_is_left();
}
