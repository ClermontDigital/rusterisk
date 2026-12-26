//! Whether a phone is still there: every 30 seconds, and when the exchange asks during a call.

use std::collections::BTreeSet;

use types::{ContactState, OfferId, Presence, Refusal, Registration, Side};

use super::{
    upkeep::{Broken, breaks},
    *,
};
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
        signed_with: signed_with(BEN, "ben's"),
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
        let about: Vec<&String> = lines.iter().filter(|line| line.contains(SHORT)).collect();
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

/// It is an ordinary call all the same.
#[test]
fn a_silent_phone_is_rung_if_emergency_services_may_be_calling_back() {
    let mut world = new_world();
    let (_, contact) = silent_ben(&mut world);
    is_not_rung(&mut world, 1, contact);
    call_that_may_be_help(&mut world, leg(2), contact, true);
    world.got_one(BEN_AT, "INVITE");
    world.no_event();
    is_not_rung(&mut world, 3, contact);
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
            assert!(line.contains("device=d000... address=192.168.1.12:5060"));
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
                    "device=d000... address=192.168.1.12:5060",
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
    assert_eq!(world.event(), asked(leg, Presence::Outside));
    // Whether that ends the call is not for us to say.
    assert_eq!(world.sip.open(), [leg]);
    world.order(SignalOrder::Ask { leg });
    let question = world.got_one(BEN_AT, "OPTIONS");
    world.send(BEN_AT, &question.reply("200 OK", "", ""));
    assert_eq!(world.event(), asked(leg, Presence::Replied));
}

/// Calls Ben's phone, and it answers.
#[track_caller]
fn ben_answers(world: &mut World, leg: LegId, contact: ContactId) {
    call(world, leg, contact);
    let invite = world.got_one(BEN_AT, "INVITE");
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    world.got_one(BEN_AT, "ACK");
    assert!(matches!(world.event(), SignalEvent::Answered { .. }));
}

/// The exchange asks, and the phone says nothing in the call. Gives what the exchange hears, and
/// after how many seconds.
#[track_caller]
fn without_a_reply(world: &mut World, leg: LegId) -> (Presence, f64) {
    let start = world.now;
    world.order(SignalOrder::Ask { leg });
    loop {
        // Not about this: whether it is there outside of the call.
        let presence = |event| match event {
            SignalEvent::Asked { leg: about, phone } => Some((about, phone)),
            _ => None,
        };
        if let Some((about, phone)) = world.events.drain(..).find_map(presence) {
            assert_eq!(about, leg);
            world.packets.clear();
            return (phone, (world.now - start).as_secs_f64());
        }
        world.now = world.sip.next_due().expect("nobody asks any more");
        world.act(|sip, now, out| sip.due(now, out));
    }
}

/// Somebody can be at such a phone and not speak, so this must not look like a phone without power.
#[test]
fn a_phone_that_replies_only_outside_a_call_can_still_be_reached() {
    let (mut world, mut ben, leg) = (World::new(), Phone::ben(), leg(1));
    let contact = ben.register(&mut world);
    ben_answers(&mut world, leg, contact);
    // For 3 hours.
    for n in 0..180 {
        let silence = without_a_reply(&mut world, leg);
        assert_eq!(silence, (Presence::Outside, 32.0));
        world.wait(28.0);
        world.packets.clear();
        world.no_event();
        if n % 4 == 3 {
            assert_eq!(renews(&mut world, &mut ben), contact);
        }
    }
    // Now it has lost its power, and after a while it is signed out as well.
    world.phones_say_yes = false;
    world.wait(1.0);
    for _ in 0..15 {
        assert_eq!(without_a_reply(&mut world, leg), (Presence::Gone, 32.0));
        world.wait(28.0);
    }
    assert_eq!(world.phones(), []);
    // What it means is not for us to say.
    assert_eq!(world.sip.open(), [leg]);
}

#[test]
fn a_phone_that_has_never_replied_is_mute() {
    let mut world = new_world();
    let contact = Phone::ben().register(&mut world);
    ben_answers(&mut world, leg(1), contact);
    // It has signed in before the question, and not at the same moment.
    world.wait(1.0);
    // Also when it is signed out by then.
    for _ in 0..15 {
        let silence = without_a_reply(&mut world, leg(1));
        assert_eq!(silence, (Presence::Mute, 32.0));
        world.wait(28.0);
    }
    assert_eq!(world.phones(), []);
}

#[test]
fn a_phone_that_has_replied_only_in_the_call_can_be_gone() {
    let mut world = new_world();
    let contact = Phone::ben().register(&mut world);
    let leg = leg(1);
    ben_answers(&mut world, leg, contact);
    world.wait(1.0);
    assert_eq!(without_a_reply(&mut world, leg).0, Presence::Mute);
    world.order(SignalOrder::Ask { leg });
    let questions = world.got(BEN_AT);
    world.send(BEN_AT, &questions[0].reply("200 OK", "", ""));
    assert_eq!(world.event(), asked(leg, Presence::Replied));
    assert_eq!(without_a_reply(&mut world, leg).0, Presence::Gone);
}

/// In a call for help the exchange cannot wait for long, because somebody else may need its place.
/// So the question outside of the call goes out at the same moment.
#[test]
fn how_soon_a_missing_reply_counts() {
    for (lane, seconds) in [(Lane::Emergency, 4.0), (Lane::Ordinary, 32.0)] {
        let mut world = new_world();
        let contact = Phone::ben().register(&mut world);
        let leg = LegId { lane, ..leg(1) };
        ben_answers(&mut world, leg, contact);
        // The next usual question is 29 seconds away.
        replies(&mut world);
        world.wait(1.0);
        world.phones_say_yes = true;
        let silence = without_a_reply(&mut world, leg);
        assert_eq!(silence, (Presence::Outside, seconds));
        world.phones_say_yes = false;
        assert_eq!(without_a_reply(&mut world, leg), (Presence::Gone, seconds));

        world.order(SignalOrder::Ask { leg });
        let questions = world.got(BEN_AT);
        assert!(questions.iter().all(|got| got.what() == "OPTIONS"));
        world.wait(seconds - 0.1);
        world.packets.clear();
        world.events.clear();
        world.send(BEN_AT, &questions[0].reply("200 OK", "", ""));
        assert_eq!(world.event(), asked(leg, Presence::Replied));

        // The end of the call has all its time, whichever call it is.
        world.phones_say_yes = true;
        world.end(leg, Cause::HungUp);
        world.got_one(BEN_AT, "BYE");
        assert_eq!(world.repeats(40.0, BEN_AT), each(&OFTEN, "BYE"));
    }
}

/// Or a phone would seem to be there for longer, because somebody asks for it.
#[test]
fn a_question_that_has_no_reply_yet_goes_out_again_and_keeps_its_time() {
    let mut world = new_world();
    let contact = Phone::ben().register(&mut world);
    let leg = leg(1);
    ben_answers(&mut world, leg, contact);
    replies(&mut world);
    let (_, question) = next_question(&mut world);
    world.wait(4.0);
    assert_eq!(world.got(BEN_AT).len(), 3);
    world.order(SignalOrder::Ask { leg });
    let got = world.got_all(BEN_AT, &["OPTIONS", "OPTIONS"]);
    assert!(!got[0].is_question());
    assert_eq!(got[1], question);
    world.wait(25.9);
    world.no_event();
    world.wait(0.1);
    assert_eq!(world.event(), state(contact, ContactState::Failed));
}

/// Another phone with the same password. Whether that one replies says nothing about this one.
#[test]
fn only_the_phone_at_the_address_of_the_call_counts() {
    let elsewhere = "192.168.1.99:5060";
    for (has_replied, phone) in [(false, Presence::Mute), (true, Presence::Gone)] {
        for other_replies in [true, false] {
            let mut world = World::new();
            Phone::new(ANNA, "anna's", elsewhere).register(&mut world);
            // It has replied before, whatever it does now.
            world.wait(65.0);
            let leg = Caller::talks(&mut world).0.leg;
            world.phones_say_yes = other_replies;
            world.order(SignalOrder::Ask { leg });
            let question = world.got_one(ANNA_AT, "OPTIONS");
            if has_replied {
                world.send(ANNA_AT, &question.reply("200 OK", "", ""));
                assert_eq!(world.event(), asked(leg, Presence::Replied));
            }
            assert_eq!(without_a_reply(&mut world, leg).0, phone);
        }
    }
}

/// The device signs in at another address, or leaves it. This is not about what we hear of that.
#[track_caller]
fn is_elsewhere(world: &mut World, ben: &mut Phone, stays: bool) {
    ben.at = "192.168.1.99:5060".into();
    ben.starts = 2;
    ben.nonce.clear();
    let to = format!("<sip:{BEN}@a>");
    let more = match stays {
        true => format!("Contact: <sip:{BEN}@{}>\r\n", ben.at),
        false => "Contact: *\r\nExpires: 0\r\n".into(),
    };
    ben.signed(world, "REGISTER", "sip:192.168.1.2", &to, &more);
    world.got_one(&ben.at, "200");
    world.events.clear();
}

/// It is gone only if it has replied in this very call before.
#[test]
fn a_phone_whose_device_is_signed_in_elsewhere_is_mute() {
    let (mut world, mut ben, leg) = (World::new(), Phone::ben(), leg(1));
    let contact = ben.register(&mut world);
    ben_answers(&mut world, leg, contact);
    // It replies outside of the call.
    world.wait(65.0);
    world.packets.clear();
    // For 3 hours. What is at the other address does not reply any more after the first one.
    for n in 0..180 {
        if n % 4 == 0 {
            is_elsewhere(&mut world, &mut ben, true);
        }
        world.phones_say_yes = n < 60;
        assert_eq!(without_a_reply(&mut world, leg), (Presence::Mute, 32.0));
        world.wait(28.0);
        world.packets.clear();
    }
    world.order(SignalOrder::Ask { leg });
    let question = world.got_one(BEN_AT, "OPTIONS");
    world.events.clear();
    world.send(BEN_AT, &question.reply("200 OK", "", ""));
    assert_eq!(world.event(), asked(leg, Presence::Replied));
    assert_eq!(without_a_reply(&mut world, leg), (Presence::Gone, 32.0));
}

/// It may have come back since then, and nobody has asked it.
#[test]
fn a_silence_from_before_the_device_was_elsewhere_does_not_count() {
    for stays in [true, false] {
        let (mut world, mut ben, leg) = (new_world(), Phone::ben(), leg(1));
        let mut contact = ben.register(&mut world);
        ben_answers(&mut world, leg, contact);
        // The second time is within the same hour, so the log does not mention it.
        for starts in [3, 4] {
            becomes_silent(&mut world, contact);
            assert_eq!(without_a_reply(&mut world, leg).0, Presence::Gone);
            is_elsewhere(&mut world, &mut ben, true);
            if !stays {
                is_elsewhere(&mut world, &mut ben, false);
            }
            assert_eq!(without_a_reply(&mut world, leg).0, Presence::Mute);
            (ben.at, ben.starts) = (BEN_AT.into(), starts);
            contact = renews(&mut world, &mut ben);
        }
    }
}

/// Whoever signs something is there, also if that is to sign out.
#[test]
fn a_phone_that_signs_something_is_not_gone() {
    for was_silent in [false, true] {
        for leaves in [false, true] {
            let mut world = new_world();
            let mut ben = Phone::ben();
            let contact = ben.register(&mut world);
            let leg = leg(1);
            ben_answers(&mut world, leg, contact);
            match was_silent {
                true => becomes_silent(&mut world, contact),
                false => replies(&mut world),
            }
            world.wait(1.0);
            world.order(SignalOrder::Ask { leg });
            world.wait(10.0);
            world.packets.clear();
            let (to, here) = (
                format!("<sip:{BEN}@a>"),
                format!("Contact: <sip:{BEN}@{BEN_AT}>\r\n"),
            );
            let more = match leaves {
                true => "Contact: *\r\nExpires: 0\r\n",
                false => here.as_str(),
            };
            ben.nonce.clear();
            ben.signed(&mut world, "REGISTER", "sip:192.168.1.2", &to, more);
            world.got_one(BEN_AT, "200");
            // Once it has signed out, it is not signed in at any address.
            let phone = match leaves {
                true => Presence::Mute,
                false => Presence::Outside,
            };
            assert_eq!(without_a_reply(&mut world, leg), (phone, 22.0));
        }
    }
}

/// Also one that calls before it signs in again.
#[test]
fn a_phone_that_calls_after_its_sign_in_was_over_is_not_gone() {
    for number in ["101", "000"] {
        let mut world = new_world();
        let (mut ben, _) = silent_ben(&mut world);
        world.wait(400.0);
        assert_eq!(world.phones(), []);
        world.packets.clear();
        world.events.clear();
        ben.nonce.clear();
        let invite = ben.invite(&mut world, number);
        world.got_one(BEN_AT, "100");
        let SignalEvent::Called { leg, .. } = world.event() else {
            panic!("no call");
        };
        answer(&mut world, leg);
        let ok = world.got_one(BEN_AT, "200");
        let phone = ben;
        let caller = Caller { phone, invite, leg };
        let ack = caller.within("ACK", &ok, "").replace(ANNA_AT, BEN_AT);
        world.send(BEN_AT, &ack);
        assert_eq!(world.event(), SignalEvent::Confirmed { leg });
        assert_eq!(without_a_reply(&mut world, leg).0, Presence::Mute);
    }
}

/// The exchange hears that only once.
#[test]
fn a_silent_phone_whose_call_breaks_is_there() {
    for (number, code) in [("101", "500"), ("000", "503")] {
        let mut world = new_world();
        let (mut ben, contact) = silent_ben(&mut world);
        let uri = format!("sip:{number}@192.168.1.2");
        let more = format!("Contact: <sip:a@b>\r\n{}", with_body(OFFER));
        let invite = ben.request("INVITE", &uri, "<sip:x@y>", &more);
        world.sip.random = Box::new(Broken);
        let out = breaks(&mut world, Out::default(), |sip, now, out| {
            sip.received(now, path(BEN_AT), invite.as_bytes(), out);
        });
        assert_eq!(out.events, [state(contact, ContactState::Alive)]);
        let [(_, reply)] = &out.packets[..] else {
            panic!("{out:?}");
        };
        assert!(reply.starts_with(format!("SIP/2.0 {code} ").as_bytes()));
    }
}

/// It may work and not reply to questions any more.
#[test]
fn a_silent_phone_that_answers_a_call_is_there() {
    let mut world = new_world();
    let (_, contact) = silent_ben(&mut world);
    let help = LegId {
        lane: Lane::Emergency,
        ..leg(1)
    };
    call_that_may_be_help(&mut world, help, contact, true);
    let invite = world.got_one(BEN_AT, "INVITE");
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    world.got_one(BEN_AT, "ACK");
    let alive = state(contact, ContactState::Alive);
    assert_eq!(world.events.pop_back(), Some(alive));
    assert!(matches!(world.event(), SignalEvent::Answered { .. }));
    world.wait(10.0);
    assert_eq!(without_a_reply(&mut world, help), (Presence::Mute, 4.0));
}

/// Also one that was not signed in when it was asked.
#[test]
fn a_phone_that_signs_in_again_is_not_gone() {
    let (mut world, mut ben, leg) = (new_world(), Phone::ben(), leg(1));
    let contact = ben.register(&mut world);
    ben_answers(&mut world, leg, contact);
    let (to, leaves) = (format!("<sip:{BEN}@a>"), "Contact: *\r\nExpires: 0\r\n");
    ben.signed(&mut world, "REGISTER", "sip:192.168.1.2", &to, leaves);
    world.got_one(BEN_AT, "200");
    world.event();
    world.order(SignalOrder::Ask { leg });
    let question = world.got_one(BEN_AT, "OPTIONS");
    world.send(BEN_AT, &question.reply("200 OK", "", ""));
    assert_eq!(world.event(), asked(leg, Presence::Replied));
    world.order(SignalOrder::Ask { leg });
    world.wait(10.0);
    world.packets.clear();
    renews(&mut world, &mut ben);
    let silence = without_a_reply(&mut world, leg);
    assert_eq!(silence, (Presence::Outside, 22.0));
}

/// Signs Ben's phone in after it was switched off and on again.
fn starts_again(world: &mut World) {
    let mut ben = Phone::ben();
    ben.starts = 2;
    ben.register(world);
}

/// Ben's phone gets the next usual question and replies after so many seconds.
#[track_caller]
fn replies_after(world: &mut World, seconds: f64) {
    world.phones_say_yes = false;
    let (_, question) = next_question(world);
    world.wait(seconds);
    world.packets.clear();
    world.send(BEN_AT, &question.reply("200 OK", "ben", ""));
    world.phones_say_yes = true;
}

#[test]
fn a_phone_that_was_switched_off_has_forgotten_its_call() {
    #[derive(Debug, Clone, Copy)]
    enum Away {
        /// For so many seconds after a usual question.
        For(f64),
        /// It says nothing to a question in the call.
        InTheCall,
    }
    use Away::{For, InTheCall};
    for (starts_before, starts_during, away, phone) in [
        (false, true, For(8.0), Presence::Gone),
        (false, true, For(29.9), Presence::Gone),
        (false, true, InTheCall, Presence::Gone),
        // It was there all the time, and has a new name each time that it signs in.
        (false, true, For(0.0), Presence::Replied),
        // A few packets got lost.
        (false, true, For(7.0), Presence::Replied),
        // It knows this call. It says 481 for a reason of its own.
        (false, false, For(8.0), Presence::Replied),
        (true, false, For(8.0), Presence::Replied),
        (true, false, InTheCall, Presence::Replied),
    ] {
        let mut world = World::new();
        let contact = Phone::ben().register(&mut world);
        replies_after(&mut world, 0.0);
        if starts_before {
            // What was before the call does not count.
            replies_after(&mut world, 8.0);
            starts_again(&mut world);
        }
        let leg = leg(1);
        ben_answers(&mut world, leg, contact);
        match away {
            For(seconds) => replies_after(&mut world, seconds),
            InTheCall => _ = without_a_reply(&mut world, leg),
        }
        if starts_during {
            starts_again(&mut world);
        }
        for (status, phone) in [("200 OK", Presence::Replied), ("481 Unknown", phone)] {
            world.order(SignalOrder::Ask { leg });
            let question = world.got_one(BEN_AT, "OPTIONS");
            world.send(BEN_AT, &question.reply(status, "", ""));
            assert_eq!(world.event(), asked(leg, phone), "{status}, {away:?}");
        }
        assert_eq!(world.sip.open(), [leg]);
    }
}

/// It says nothing to the usual question, so that one does not show whether it is there.
#[test]
fn a_phone_that_replies_only_in_a_call_was_not_away() {
    let mut world = new_world();
    let contact = Phone::ben().register(&mut world);
    let leg = leg(1);
    ben_answers(&mut world, leg, contact);
    // It has a new name each time that it signs in.
    for starts in 2..10 {
        world.wait(200.0);
        world.packets.clear();
        let mut ben = Phone::ben();
        ben.starts = starts;
        ben.register(&mut world);
        world.order(SignalOrder::Ask { leg });
        let questions = world.got(BEN_AT);
        assert!(!questions[0].is_question());
        world.send(BEN_AT, &questions[0].reply("481 Unknown", "", ""));
        assert_eq!(world.event(), asked(leg, Presence::Replied));
    }
}

/// Another phone with the same password was away, and not the one that has this call.
#[test]
fn only_a_phone_at_the_address_of_the_call_can_have_been_away() {
    let mut world = World::new();
    let old = Phone::ben().register(&mut world);
    let leg = leg(1);
    ben_answers(&mut world, leg, old);
    let elsewhere = "192.168.1.99:5060";
    let mut other = Phone::new(BEN, "ben's", elsewhere);
    other.starts = 2;
    other.register(&mut world);
    world.wait(70.0);
    world.phones_say_yes = false;
    world.wait(70.0);
    world.packets.clear();
    world.events.clear();
    world.phones_say_yes = true;
    // It has begun anew, and that is not enough.
    let mut ben = Phone::ben();
    for starts in [3, 4] {
        ben.starts = starts;
        ben.register(&mut world);
    }
    does_not_know_the_call(&mut world, leg, Presence::Replied);
}

/// The one at another address has a name of its own.
#[test]
fn a_phone_has_begun_anew_only_with_a_new_name_at_the_same_address() {
    let (mut world, mut ben, leg) = (World::new(), Phone::ben(), leg(1));
    let contact = ben.register(&mut world);
    ben_answers(&mut world, leg, contact);
    replies_after(&mut world, 0.0);
    replies_after(&mut world, 8.0);
    let mut other = Phone::new(BEN, "ben's", "192.168.1.99:5060");
    for starts in [3, 4] {
        other.starts = starts;
        other.register(&mut world);
    }
    does_not_know_the_call(&mut world, leg, Presence::Replied);
    renews(&mut world, &mut ben);
    does_not_know_the_call(&mut world, leg, Presence::Replied);
    starts_again(&mut world);
    does_not_know_the_call(&mut world, leg, Presence::Gone);
}

/// Ben's phone says 481 to a question in the call, and the exchange hears this.
#[track_caller]
fn does_not_know_the_call(world: &mut World, leg: LegId, phone: Presence) {
    world.order(SignalOrder::Ask { leg });
    let question = world.got_one(BEN_AT, "OPTIONS");
    world.send(BEN_AT, &question.reply("481 Unknown", "", ""));
    assert_eq!(world.event(), asked(leg, phone));
}

/// After a restart of ours, nobody knows under which name the phone was signed in before.
#[test]
fn a_phone_that_signs_in_after_our_restart_still_knows_its_call() {
    let mut world = World::new();
    let contact = restore_ben(&mut world);
    let leg = leg(1);
    ben_answers(&mut world, leg, contact);
    replies_after(&mut world, 0.0);
    replies_after(&mut world, 8.0);
    assert_eq!(Phone::ben().register(&mut world), contact);
    does_not_know_the_call(&mut world, leg, Presence::Replied);
    starts_again(&mut world);
    does_not_know_the_call(&mut world, leg, Presence::Gone);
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

// Before somebody has answered a call for help.

/// Anna's phone calls for help, with its password or with a wrong one.
#[track_caller]
fn waits_for_help(world: &mut World, password: &'static str) -> Caller {
    Caller::calls_with(Phone::new(ANNA, password, ANNA_AT), world, "000")
}

const PASSWORDS: [&str; 2] = ["anna's", "not hers"];

/// When they go out to Anna's phone. Its 180 comes again beside them.
#[track_caller]
fn questions(world: &mut World, seconds: f64) -> Vec<(f64, String)> {
    let mut times = world.repeats(seconds, ANNA_AT);
    times.retain(|(_, what)| what != "180");
    times
}

/// Everything that a phone says to it is an answer. It says as little about the call as the
/// question, so 481 is one as well.
#[test]
fn whoever_calls_for_help_is_asked_before_the_answer() {
    for password in PASSWORDS {
        for status in ["200 OK", "405 Not Allowed", "481 Unknown", "500 Error"] {
            let mut world = new_world();
            let caller = waits_for_help(&mut world, password);
            let leg = caller.leg;
            let mut numbers = Vec::new();
            for rings in [false, true] {
                if rings {
                    world.order(SignalOrder::Progress { leg, early: None });
                    world.got_one(ANNA_AT, "180");
                }
                world.order(SignalOrder::Ask { leg });
                let question = world.got_one(ANNA_AT, "OPTIONS");
                let contact = format!("sip:{ANNA}@{ANNA_AT}");
                assert_eq!(question.start(), format!("OPTIONS {contact} SIP/2.0"));
                assert_eq!(question.header("To"), format!("<{contact}>"));
                assert_eq!(question.header("Accept"), "application/sdp");
                assert!(!caller.invite.contains(question.header("Call-ID")));
                let (number, _) = question.header("CSeq").split_once(' ').unwrap();
                numbers.push(number.parse::<u32>().unwrap());
                // One question is enough.
                world.order(SignalOrder::Ask { leg });
                world.nothing_went_out();
                world.no_event();
                assert_eq!(questions(&mut world, 1.0), each(&OFTEN[..1], "OPTIONS"));
                let reply = question.reply(status, "anna", "");
                world.send(ANNA_AT, &reply);
                assert_eq!(world.event(), asked(leg, Presence::Replied), "{status}");
                world.send(ANNA_AT, &reply);
                assert_eq!(questions(&mut world, 20.0), []);
                world.no_event();
            }
            assert!(numbers.is_sorted_by(|one, next| one < next), "{numbers:?}");

            // From then on it is asked in the call, which has numbers of its own.
            answer(&mut world, leg);
            let ok = world.got_one(ANNA_AT, "200");
            world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
            assert_eq!(world.event(), SignalEvent::Confirmed { leg });
            world.order(SignalOrder::Ask { leg });
            let question = world.got_one(ANNA_AT, "OPTIONS");
            assert_eq!(question.header("Call-ID"), ok.header("Call-ID"));
            assert_eq!(question.header("From"), ok.header("To"));
            assert_eq!(question.header("CSeq"), "1 OPTIONS");
        }
    }
}

/// Nothing else can speak for a phone then, because no sound comes from it before our yes.
#[test]
fn a_no_before_the_answer_is_a_sign_of_life_however_often_it_comes() {
    for password in PASSWORDS {
        let mut world = new_world();
        let leg = waits_for_help(&mut world, password).leg;
        world.order(SignalOrder::Progress { leg, early: None });
        world.got_one(ANNA_AT, "180");
        // For an hour.
        for _ in 0..120 {
            world.order(SignalOrder::Ask { leg });
            let question = world.got_one(ANNA_AT, "OPTIONS");
            world.send(ANNA_AT, &question.reply("481 Unknown", "anna", ""));
            assert_eq!(world.event(), asked(leg, Presence::Replied));
            world.wait(30.0);
            // The 180 comes again.
            assert!(world.got(ANNA_AT).iter().all(|got| got.what() == "180"));
            world.no_event();
        }
        assert_eq!(world.sip.open(), [leg]);
    }
}

/// It may have started again. Of a phone that has signed in, more than that has to show it.
#[test]
fn a_no_before_the_answer_from_a_phone_that_was_away() {
    for (password, phone) in PASSWORDS
        .into_iter()
        .zip([Presence::Replied, Presence::Gone])
    {
        let mut world = new_world();
        let leg = waits_for_help(&mut world, password).leg;
        for (status, phone) in [
            ("481 Unknown", Presence::Replied),
            ("", Presence::Gone),
            ("481 Unknown", phone),
            ("486 Busy Here", Presence::Replied),
        ] {
            if status.is_empty() {
                assert_eq!(without_a_reply(&mut world, leg), (phone, 4.0));
                continue;
            }
            world.order(SignalOrder::Ask { leg });
            let question = world.got_one(ANNA_AT, "OPTIONS");
            world.send(ANNA_AT, &question.reply(status, "anna", ""));
            assert_eq!(world.event(), asked(leg, phone), "{password} {status}");
        }
    }
}

#[test]
fn how_soon_a_missing_reply_counts_before_the_answer() {
    for password in PASSWORDS {
        let mut world = new_world();
        let caller = waits_for_help(&mut world, password);
        let leg = caller.leg;
        // It may never reply to such a question.
        assert_eq!(without_a_reply(&mut world, leg), (Presence::Mute, 4.0));

        world.order(SignalOrder::Ask { leg });
        let question = world.got_one(ANNA_AT, "OPTIONS");
        assert_eq!(world.repeats(3.9, ANNA_AT), each(&OFTEN[..3], "OPTIONS"));
        world.no_event();
        world.send(ANNA_AT, &question.reply("200 OK", "anna", ""));
        assert_eq!(world.event(), asked(leg, Presence::Replied));
        assert_eq!(without_a_reply(&mut world, leg), (Presence::Gone, 4.0));
        // What it means is not for us to say.
        assert_eq!(world.sip.open(), [leg]);

        // Whoever replies outside of a call may never do it in one.
        answer(&mut world, leg);
        let ok = world.got_one(ANNA_AT, "200");
        world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
        assert_eq!(world.event(), SignalEvent::Confirmed { leg });
        assert_eq!(without_a_reply(&mut world, leg), (Presence::Mute, 4.0));
    }
}

/// A phone can have another address for its calls than for its sign-in, and reply only at one.
#[test]
fn whoever_calls_for_help_and_replies_only_to_the_usual_question_can_be_reached() {
    let mut world = new_world();
    let mut phone = Phone::anna();
    phone.register(&mut world);
    world.wait(1.0);
    let leg = Caller::calls_with(phone, &mut world, "000").leg;
    world.wait(1.0);
    world.order(SignalOrder::Ask { leg });
    let questions = world.got_all(ANNA_AT, &["OPTIONS", "OPTIONS"]);
    // As it has signed in, and not as it has called.
    let is_usual = |got: &&Got| got.start().contains(";x=y");
    let usual: Vec<&Got> = questions.iter().filter(is_usual).collect();
    let [usual] = usual[..] else {
        panic!("{questions:?}");
    };
    world.send(ANNA_AT, &usual.reply("200 OK", "anna", ""));
    world.no_event();
    world.wait(4.0);
    assert_eq!(world.event(), asked(leg, Presence::Outside));
    world.packets.clear();
    assert_eq!(without_a_reply(&mut world, leg), (Presence::Gone, 4.0));
}

/// Nobody needs to know it of them.
#[test]
fn nobody_else_is_asked_before_the_answer() {
    let mut world = new_world();
    let ordinary = Caller::calls(&mut world, "102").leg;
    world.order(SignalOrder::Ask { leg: ordinary });
    // Emergency services call back.
    let contact = Phone::ben().register(&mut world);
    let back = LegId {
        lane: Lane::Emergency,
        ..leg(1)
    };
    call(&mut world, back, contact);
    world.got_one(BEN_AT, "INVITE");
    world.order(SignalOrder::Ask { leg: back });
    world.nothing_went_out();
    assert_eq!(world.repeats(10.0, BEN_AT), each(&SELDOM[..4], "INVITE"));
    world.no_event();
}

/// Whoever ends it: we do not wait for the reply.
#[test]
fn a_question_before_the_answer_ends_with_the_call() {
    for phone_hangs_up in [false, true] {
        let mut world = new_world();
        let caller = waits_for_help(&mut world, "anna's");
        let leg = caller.leg;
        world.order(SignalOrder::Ask { leg });
        let question = world.got_one(ANNA_AT, "OPTIONS");
        assert_eq!(world.repeats(1.0, ANNA_AT), each(&OFTEN[..1], "OPTIONS"));
        let no = if phone_hangs_up {
            world.send(
                ANNA_AT,
                &caller.about_invite("CANCEL", "<sip:000@192.168.1.2>"),
            );
            assert_eq!(world.event(), gone(leg, Gone::Cancelled));
            world.got_all(ANNA_AT, &["200", "487"]).remove(1)
        } else {
            world.end(leg, Cause::NoTrunk);
            world.got_one(ANNA_AT, "503")
        };
        world.send(ANNA_AT, &caller.about_invite("ACK", no.header("To")));
        world.send(ANNA_AT, &question.reply("200 OK", "anna", ""));
        world.order(SignalOrder::Ask { leg });
        assert_eq!(world.repeats(40.0, ANNA_AT), []);
        world.no_event();
        world.no_leg_is_left();
    }
}

#[test]
fn our_yes_does_not_wait_for_the_reply_to_a_question() {
    let mut world = new_world();
    let caller = waits_for_help(&mut world, "anna's");
    let leg = caller.leg;
    world.order(SignalOrder::Ask { leg });
    let question = world.got_one(ANNA_AT, "OPTIONS");
    assert_eq!(world.repeats(1.0, ANNA_AT), each(&OFTEN[..1], "OPTIONS"));
    answer(&mut world, leg);
    let ok = world.got_one(ANNA_AT, "200");
    world.order(SignalOrder::Ask { leg });
    world.nothing_went_out();
    // It still counts.
    world.send(ANNA_AT, &question.reply("481 Unknown", "anna", ""));
    assert_eq!(world.event(), asked(leg, Presence::Replied));

    // The next one waits until the phone knows of our yes.
    world.order(SignalOrder::Ask { leg });
    world.nothing_went_out();
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    let question = world.got_one(ANNA_AT, "OPTIONS");
    assert_eq!(question.header("Call-ID"), ok.header("Call-ID"));
    assert_eq!(world.event(), SignalEvent::Confirmed { leg });
}
