//! Calls on a line whose provider wants to have our requests signed.

use std::collections::BTreeMap;

use link::{Trunk, TrunkPassword, TrunkSignIn};
use types::{OfferId, Presence, Refusal, Rejection, Side, ToSend, TrunkState, limits};

use super::{
    lines::{
        PROVIDER, call_out, changes, help, is_refused_at_once, line, mobile, says, urgent, world,
    },
    *,
};

const USER: &str = "0733334444";
const PASSWORD: &str = "a word of ours";
/// The two ways to ask for a signature, and what we have to answer to them.
const KINDS: [(&str, &str, &str); 2] = [
    ("401 Unauthorized", "WWW-Authenticate", "Authorization"),
    (
        "407 Proxy Authentication Required",
        "Proxy-Authenticate",
        "Proxy-Authorization",
    ),
];

/// A line with a name and a password that does not sign in to get calls.
pub fn account() -> Trunk {
    with_password(TrunkPassword::This(Secret::parse(PASSWORD).unwrap()))
}

fn with_password(password: TrunkPassword) -> Trunk {
    Trunk {
        sign_in: Some(TrunkSignIn {
            user: USER.into(),
            password,
            register: false,
        }),
        ..line()
    }
}

/// An ordinary call and one for help.
fn both() -> [(LegId, ToSend); 2] {
    [(leg(1), mobile()), (urgent(1), help("000"))]
}

/// What the provider says to a request that it wants to have signed.
pub fn asks(got: &Got, kind: usize, realm: &str, nonce: &str) -> String {
    let (status, name, _) = KINDS[kind];
    let challenge = format!("Digest realm=\"{realm}\", nonce=\"{nonce}\", qop=\"auth\"");
    let reply = got.reply(status, "edge", "");
    reply.replacen("\r\n", &format!("\r\n{name}: {challenge}\r\n"), 1)
}

fn parts(value: &str) -> BTreeMap<&str, &str> {
    let parts = value.strip_prefix("Digest ").unwrap().split(", ");
    let parts = parts.map(|part| part.split_once('=').unwrap());
    parts
        .map(|(name, value)| (name, value.trim_matches('"')))
        .collect()
}

fn md5(text: String) -> String {
    let sum = Md5::digest(text);
    sum.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The signatures in this request, each one as realm, nonce and counter. All of them have to be
/// right, by our own arithmetic.
#[track_caller]
fn signatures(got: &Got) -> Vec<(String, String, String)> {
    let mut all = Vec::new();
    for (_, _, name) in KINDS {
        for value in got.all(name) {
            let parts = parts(value);
            let uri = got.start().split(' ').nth(1).unwrap();
            assert_eq!((parts["username"], parts["uri"]), (USER, uri));
            let who = md5(format!("{USER}:{}:{PASSWORD}", parts["realm"]));
            let what = md5(format!("{}:{uri}", got.what()));
            let [nonce, nc, own] = ["nonce", "nc", "cnonce"].map(|name| parts[name]);
            let expected = md5(format!("{who}:{nonce}:{nc}:{own}:auth:{what}"));
            assert_eq!(parts["response"], expected, "{}", got.text);
            let known = [parts["realm"], nonce, nc].map(str::to_owned);
            all.push(known.into());
        }
    }
    all
}

/// The one signature in this request.
#[track_caller]
pub fn signature(got: &Got) -> (String, String, String) {
    let mut all = signatures(got);
    assert_eq!(all.len(), 1, "{}", got.text);
    all.remove(0)
}

fn branch(got: &Got) -> &str {
    got.header("Via").split_once("branch=").unwrap().1
}

/// The provider wants to have this `INVITE` signed, and gets an `ACK` and the next one.
#[track_caller]
fn signed_after(world: &mut World, invite: &Got, kind: usize, realm: &str, nonce: &str) -> Got {
    world.send(PROVIDER, &asks(invite, kind, realm, nonce));
    let mut got = world.got_all(PROVIDER, &["ACK", "INVITE"]);
    let ack = got.remove(0);
    assert_eq!(branch(&ack), branch(invite));
    assert_eq!(
        ack.header("To"),
        format!("{};tag=edge", invite.header("To"))
    );
    // What the `INVITE` had, and no more.
    assert_eq!(signed_with_the_same(&ack), signed_with_the_same(invite));
    got.remove(0)
}

fn signed_with_the_same(got: &Got) -> Vec<Vec<&str>> {
    KINDS.map(|(_, _, name)| got.all(name)).into()
}

/// A call that was signed and answered, and the `ACK` for that.
fn talks(world: &mut World, leg: LegId, called: ToSend) -> Got {
    call_out(world, leg, 1, called);
    let first = world.got_one(PROVIDER, "INVITE");
    let invite = signed_after(world, &first, 1, "provider", "n1");
    world.send(PROVIDER, &invite.reply("200 OK", "p", ANSWER));
    assert!(matches!(world.event(), SignalEvent::Answered { .. }));
    world.got_one(PROVIDER, "ACK")
}

// A call.

#[test]
fn a_call_goes_out_again_with_a_signature() {
    for (leg, called) in both() {
        for (kind, (_, _, ours)) in KINDS.into_iter().enumerate() {
            for says_first in [None, Some("100 Trying")] {
                let mut world = world(vec![account()]);
                call_out(&mut world, leg, 1, called.clone());
                let first = world.got_one(PROVIDER, "INVITE");
                // We never sign before we are asked.
                assert_eq!(signatures(&first), []);
                if let Some(status) = says_first {
                    world.send(PROVIDER, &first.reply(status, "", ""));
                    world.nothing_went_out();
                }
                let invite = signed_after(&mut world, &first, kind, "provider", "n1");
                assert_eq!(world.tried, [leg]);
                world.no_event();
                let known = ["provider", "n1", "00000001"].map(str::to_owned);
                assert_eq!(signature(&invite), known.into());
                assert_eq!(first.header("CSeq"), "1 INVITE");
                assert_eq!(invite.header("CSeq"), "2 INVITE");
                assert_ne!(branch(&first), branch(&invite));
                // Nothing else is new in it.
                let value = invite.header(ours);
                let without = invite.text.replace(&format!("{ours}: {value}\r\n"), "");
                let without = without.replace(branch(&invite), branch(&first));
                assert_eq!(without.replace("CSeq: 2 ", "CSeq: 1 "), first.text);

                world.send(PROVIDER, &invite.reply("180 Ringing", "p", ""));
                assert!(matches!(world.event(), SignalEvent::Rings { .. }));
                world.send(PROVIDER, &invite.reply("200 OK", "p", ANSWER));
                assert!(matches!(world.event(), SignalEvent::Answered { .. }));
                let ack = world.got_one(PROVIDER, "ACK");
                assert_eq!(ack.header("CSeq"), "2 ACK");
                assert_eq!(ack.header(ours), value);
                world.end(leg, Cause::HungUp);
                let bye = world.got_one(PROVIDER, "BYE");
                assert_eq!(bye.header("CSeq"), "3 BYE");
                assert_eq!(signatures(&bye), []);
                world.send(PROVIDER, &bye.reply("200 OK", "", ""));
                world.wait(60.0);
                world.no_leg_is_left();
            }
        }
    }
}

/// The machine at the edge wants one, and the one behind it another.
#[test]
fn a_call_can_need_two_signatures() {
    let mut world = world(vec![account()]);
    call_out(&mut world, leg(1), 1, mobile());
    let first = world.got_one(PROVIDER, "INVITE");
    let second = signed_after(&mut world, &first, 1, "edge", "e1");
    let third = signed_after(&mut world, &second, 0, "inner", "i1");
    let known: Vec<String> = signatures(&third).into_iter().map(|it| it.1).collect();
    assert_eq!(known, ["i1", "e1"]);
    // Three times is all that any request gets.
    world.send(PROVIDER, &asks(&third, 1, "another", "a1"));
    world.got_one(PROVIDER, "ACK");
    let (leg, code, why) = (leg(1), 407, Refusal::NotAllowed);
    assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
    world.wait(60.0);
    world.nothing_went_out();
    world.no_leg_is_left();
}

#[test]
fn a_signature_that_is_refused_is_not_tried_again() {
    for (leg, called) in both() {
        let mut world = world(vec![account()]);
        call_out(&mut world, leg, 1, called);
        let first = world.got_one(PROVIDER, "INVITE");
        let invite = signed_after(&mut world, &first, 0, "provider", "n1");
        world.send(PROVIDER, &asks(&invite, 0, "provider", "n2"));
        let ack = world.got_one(PROVIDER, "ACK");
        assert_eq!(signature(&ack_as_invite(&ack)).1, "n1");
        let (code, why) = (401, Refusal::NotAllowed);
        assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
        // The first no comes again, because its `ACK` was lost.
        world.send(PROVIDER, &asks(&first, 0, "provider", "n1"));
        world.got_one(PROVIDER, "ACK");
        world.wait(60.0);
        world.nothing_went_out();
        world.no_leg_is_left();
    }
}

/// An `ACK` has the signature of its `INVITE`, which is about that word.
fn ack_as_invite(ack: &Got) -> Got {
    let text = ack.text.replacen("ACK", "INVITE", 1);
    Got { text }
}

/// The exchange has begun to wait at the first one.
#[test]
fn the_time_of_a_call_runs_on_when_it_is_signed() {
    for (leg, called, times) in [
        (urgent(1), help("000"), &OFTEN[..9]),
        (leg(1), mobile(), &SELDOM[..5]),
    ] {
        let mut world = world(vec![account()]);
        call_out(&mut world, leg, 1, called);
        let first = world.got_one(PROVIDER, "INVITE");
        world.wait(0.6);
        world.got_one(PROVIDER, "INVITE");
        let invite = signed_after(&mut world, &first, 0, "provider", "n1");
        let began = world.now;
        assert_eq!(world.repeats(31.4, PROVIDER), each(times, "INVITE"));
        world.no_event();
        world.wait(0.1);
        let (code, why) = (0, Refusal::NoReply);
        assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
        assert_eq!((world.now - began).as_secs_f64(), 31.5);
        // Whoever rings now is told to stop, and that names the last one.
        world.send(PROVIDER, &invite.reply("180 Ringing", "p", ""));
        let cancel = world.got_one(PROVIDER, "CANCEL");
        assert_eq!(branch(&cancel), branch(&invite));
    }
}

#[test]
fn a_call_for_help_is_repeated_with_its_signature_after_a_100() {
    let mut world = world(vec![account()]);
    call_out(&mut world, urgent(1), 1, help("000"));
    let first = world.got_one(PROVIDER, "INVITE");
    world.send(PROVIDER, &first.reply("100 Trying", "", ""));
    let invite = signed_after(&mut world, &first, 0, "provider", "n1");
    world.send(PROVIDER, &invite.reply("100 Trying", "", ""));
    world.wait(12.0);
    let copies = world.got_all(PROVIDER, &["INVITE"; 4]);
    assert!(copies.iter().all(|copy| *copy == invite));
}

// Somebody hangs up at a bad moment.

#[test]
fn a_call_that_nobody_wants_any_more_is_not_signed() {
    for (leg, called) in both() {
        for says_first in [None, Some("100 Trying")] {
            let mut world = world(vec![account()]);
            call_out(&mut world, leg, 1, called.clone());
            let invite = world.got_one(PROVIDER, "INVITE");
            if let Some(status) = says_first {
                world.send(PROVIDER, &invite.reply(status, "", ""));
            }
            world.end(leg, Cause::HungUp);
            world.got(PROVIDER);
            world.send(PROVIDER, &asks(&invite, 0, "provider", "n1"));
            world.got_one(PROVIDER, "ACK");
            world.wait(60.0);
            assert!(world.got(PROVIDER).iter().all(|got| got.what() == "CANCEL"));
            world.no_leg_is_left();
        }
    }
}

#[test]
fn what_takes_a_call_back_names_the_signed_one() {
    for (leg, called) in both() {
        let mut world = world(vec![account()]);
        call_out(&mut world, leg, 1, called);
        let first = world.got_one(PROVIDER, "INVITE");
        let invite = signed_after(&mut world, &first, 1, "provider", "n1");
        world.end(leg, Cause::HungUp);
        // Not before the first reply to that one.
        world.nothing_went_out();
        world.send(PROVIDER, &invite.reply("100 Trying", "", ""));
        let cancel = world.got_one(PROVIDER, "CANCEL");
        assert_eq!(branch(&cancel), branch(&invite));
        assert_eq!(cancel.header("CSeq"), "2 CANCEL");
        assert_eq!(signatures(&cancel), []);
        // Nobody may ask for the signature of this one, so the reply is the last word about it.
        world.send(PROVIDER, &asks(&cancel, 1, "provider", "n2"));
        world.nothing_went_out();
        world.send(PROVIDER, &invite.reply("487 Request Terminated", "p", ""));
        world.got_one(PROVIDER, "ACK");
        world.wait(60.0);
        world.nothing_went_out();
        world.no_leg_is_left();
    }
}

/// A provider with two ways to somebody can turn one away and answer on the other. Nobody talks on
/// that one, and it would cost money.
#[test]
fn a_late_yes_to_the_unsigned_call_is_hung_up() {
    let mut world = world(vec![account()]);
    call_out(&mut world, leg(1), 1, mobile());
    let first = world.got_one(PROVIDER, "INVITE");
    let invite = signed_after(&mut world, &first, 1, "provider", "n1");
    let late = first.reply("200 OK", "late", ANSWER);
    world.send(PROVIDER, &late);
    let [ack, bye] = &world.got_all(PROVIDER, &["ACK", "BYE"])[..] else {
        unreachable!()
    };
    assert_eq!(ack.header("CSeq"), "1 ACK");
    assert_eq!(signatures(&ack_as_invite(ack)), []);
    for got in [ack, bye] {
        assert_eq!(got.tag("To"), "late");
    }
    world.no_event();
    // It has not heard us.
    world.send(PROVIDER, &late);
    world.got_one(PROVIDER, "ACK");
    // That one is signed as well.
    world.send(PROVIDER, &asks(bye, 1, "provider", "n2"));
    let bye = world.got_one(PROVIDER, "BYE");
    assert_eq!((bye.tag("To"), signature(&bye).1), ("late", "n2".into()));
    world.send(PROVIDER, &bye.reply("200 OK", "", ""));

    world.send(PROVIDER, &invite.reply("200 OK", "p", ANSWER));
    assert!(matches!(world.event(), SignalEvent::Answered { .. }));
    world.got_one(PROVIDER, "ACK");
    // The one that we talk to is never hung up like that.
    world.send(PROVIDER, &first.reply("200 OK", "p", ANSWER));
    world.got_one(PROVIDER, "ACK");
    world.end(leg(1), Cause::HungUp);
    let bye = world.got_one(PROVIDER, "BYE");
    assert_eq!(bye.tag("To"), "p");
}

// Within a call.

#[test]
fn whatever_we_want_in_a_call_can_be_signed() {
    for (leg, called) in both() {
        let mut world = world(vec![account()]);
        talks(&mut world, leg, called);

        // The other end hears us in another way from now on.
        let id = OfferId { by: Side::Us, n: 1 };
        let sdp = sdp(OFFER);
        world.order(SignalOrder::Offer { leg, id, sdp });
        let first = world.got_one(PROVIDER, "INVITE");
        world.send(PROVIDER, &first.reply("100 Trying", "", ""));
        world.send(PROVIDER, &asks(&first, 1, "provider", "n1"));
        let got = world.got_all(PROVIDER, &["ACK", "INVITE"]);
        let invite = &got[1];
        // The same word again, so it is counted.
        assert_eq!(signature(invite).2, "00000002");
        assert_eq!(invite.tag("To"), "p");
        world.no_event();
        world.send(PROVIDER, &invite.reply("200 OK", "", ANSWER));
        let ack = world.got_one(PROVIDER, "ACK");
        assert_eq!(signature(&ack_as_invite(&ack)).2, "00000002");
        assert!(matches!(world.event(), SignalEvent::Accepted { .. }));

        // A question means nothing before it has a signature.
        for (says, phone) in [
            ("200 OK", Presence::Replied),
            ("404 Not Found", Presence::Mute),
        ] {
            world.order(SignalOrder::Ask { leg });
            let question = world.got_one(PROVIDER, "OPTIONS");
            world.send(PROVIDER, &asks(&question, 1, "provider", "n2"));
            world.no_event();
            let question = world.got_one(PROVIDER, "OPTIONS");
            signature(&question);
            world.send(PROVIDER, &question.reply(says, "", ""));
            assert_eq!(world.event(), SignalEvent::Asked { leg, phone });
        }

        world.end(leg, Cause::HungUp);
        let first = world.got_one(PROVIDER, "BYE");
        world.send(PROVIDER, &asks(&first, 1, "provider", "n3"));
        let bye = world.got_one(PROVIDER, "BYE");
        assert_eq!(signature(&bye).1, "n3");
        assert_ne!(branch(&bye), branch(&first));
        let number = |got: &Got| got.header("CSeq").split_once(' ').unwrap().0.parse::<u32>();
        assert_eq!(number(&bye).unwrap(), number(&first).unwrap() + 1);
        // It can get lost, like any other.
        world.wait(1.6);
        world.got_all(PROVIDER, &["BYE", "BYE"]);
        world.send(PROVIDER, &bye.reply("200 OK", "", ""));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_leg_is_left();
    }
}

#[test]
fn a_provider_that_wants_a_signature_for_ever_gets_two() {
    let mut world = world(vec![account()]);
    talks(&mut world, leg(1), mobile());
    let id = OfferId { by: Side::Us, n: 1 };
    let (leg, sdp) = (leg(1), sdp(OFFER));
    world.order(SignalOrder::Offer { leg, id, sdp });
    let first = world.got_one(PROVIDER, "INVITE");
    world.send(PROVIDER, &asks(&first, 1, "provider", "n2"));
    let got = world.got_all(PROVIDER, &["ACK", "INVITE"]);
    world.send(PROVIDER, &asks(&got[1], 1, "provider", "n3"));
    world.got_one(PROVIDER, "ACK");
    let why = Rejection::NotAcceptable;
    assert_eq!(world.event(), SignalEvent::Rejected { leg, id, why });

    world.end(leg, Cause::HungUp);
    let first = world.got_one(PROVIDER, "BYE");
    world.send(PROVIDER, &asks(&first, 1, "provider", "n4"));
    let bye = world.got_one(PROVIDER, "BYE");
    world.send(PROVIDER, &asks(&bye, 1, "provider", "n5"));
    world.wait(60.0);
    world.nothing_went_out();
    world.no_leg_is_left();
}

/// Its provider still has the call, and goes on to count what it costs.
#[test]
fn a_call_is_signed_as_its_line_was_when_it_began() {
    let another = |line: Trunk| {
        let password = TrunkPassword::This(Secret::parse("another word").unwrap());
        Trunk {
            sign_in: with_password(password).sign_in,
            ..line
        }
    };
    let elsewhere = Trunk {
        server: "198.51.100.9".into(),
        networks: vec!["198.51.100.0/28".parse().unwrap()],
        ..account()
    };
    for (leg, called) in both() {
        for lines in [
            Vec::new(),
            vec![another(account())],
            vec![another(elsewhere.clone())],
        ] {
            let mut world = world(vec![account()]);
            talks(&mut world, leg, called.clone());
            changes(&mut world, lines);
            world.end(leg, Cause::HungUp);
            let bye = world.got_one(PROVIDER, "BYE");
            world.send(PROVIDER, &asks(&bye, 0, "provider", "n2"));
            // By the word from before, and to where the call is.
            signature(&world.got_one(PROVIDER, "BYE"));
        }
    }
}

/// Otherwise the last message of a call would go out once, and never again.
#[test]
fn what_is_left_of_a_signed_call_is_small() {
    let mut world = world(vec![account()]);
    let leg = urgent(1);
    call_out(&mut world, leg, 1, help("000"));
    let first = world.got_one(PROVIDER, "INVITE");
    let long = "n".repeat(900);
    let invite = signed_after(&mut world, &first, 1, "provider", &long);
    let routes: String = (0..3)
        .map(|n| {
            format!(
                "Record-Route: <sip:203.0.113.1{n};lr;{}>\r\n",
                "r".repeat(100)
            )
        })
        .collect();
    let ok = invite.reply("200 OK", "p", ANSWER);
    world.send(PROVIDER, &ok.replacen("\r\n", &format!("\r\n{routes}"), 1));
    world.got_one(PROVIDER, "ACK");
    world.events.clear();
    world.end(leg, Cause::HungUp);
    let bye = world.got_one(PROVIDER, "BYE");
    assert!(size(&world) <= limits::ENDED_BYTES, "{}", size(&world));
    let long = "m".repeat(900);
    world.send(PROVIDER, &asks(&bye, 1, "provider", &long));
    let bye = world.got_one(PROVIDER, "BYE");
    assert_eq!(bye.all("Route").len(), 3);
    assert!(size(&world) <= limits::ENDED_BYTES, "{}", size(&world));
    world.wait(0.6);
    assert_eq!(world.got_one(PROVIDER, "BYE"), bye);
}

// What the line learns from it.

#[test]
fn without_its_password_a_line_takes_only_calls_for_help() {
    let mut world = world(vec![with_password(TrunkPassword::Kept)]);
    call_out(&mut world, leg(1), 1, mobile());
    is_refused_at_once(&mut world, leg(1));
    let leg = urgent(1);
    call_out(&mut world, leg, 1, help("000"));
    let invite = world.got_one(PROVIDER, "INVITE");
    world.send(PROVIDER, &asks(&invite, 0, "provider", "n1"));
    world.got_one(PROVIDER, "ACK");
    let (code, why) = (401, Refusal::NotAllowed);
    assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
    world.wait(60.0);
    world.nothing_went_out();
}

/// In two pieces it may not arrive.
#[test]
fn only_a_call_for_help_goes_out_with_a_very_long_signature() {
    let long = "n".repeat(900);
    for (leg, called) in both() {
        let mut world = world(vec![account()]);
        call_out(&mut world, leg, 1, called);
        let first = world.got_one(PROVIDER, "INVITE");
        if leg.lane == Lane::Emergency {
            let invite = signed_after(&mut world, &first, 0, "provider", &long);
            assert_eq!(signature(&invite).1, long);
            assert!(invite.text.len() > limits::OWN_REQUEST_BYTES);
            continue;
        }
        world.send(PROVIDER, &asks(&first, 0, "provider", &long));
        world.got_one(PROVIDER, "ACK");
        let (code, why) = (401, Refusal::NotAllowed);
        assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
        let line = world.sip.lines().remove(0);
        assert_eq!(line.state, TrunkState::SignInFailed);
        let why = "its calls cannot be signed: that would be too long";
        assert_eq!(line.why_failed.as_deref(), Some(why));
        // A reply to a question does not make that good, and a call that works does.
        world.wait(60.0);
        assert_eq!(world.states.last().unwrap().2, TrunkState::SignInFailed);
        world.packets.clear();
        let leg = self::leg(2);
        call_out(&mut world, leg, 1, mobile());
        let first = world.got_one(PROVIDER, "INVITE");
        let invite = signed_after(&mut world, &first, 0, "provider", "n1");
        world.send(PROVIDER, &invite.reply("180 Ringing", "p", ""));
        assert_eq!(world.states.last().unwrap().2, TrunkState::Ready);
        assert_eq!(world.sip.lines().remove(0).why_failed, None);
    }
}

/// Calls somebody once, and the provider wants a signature and refuses it with this. Whether the
/// call went out, and was signed.
pub fn is_signed(world: &mut World, leg: LegId, called: ToSend, says: &str) -> bool {
    call_out(world, leg, 1, called);
    let got = world.got(PROVIDER);
    let is_signed = match &got[..] {
        [] => false,
        [first] => {
            let invite = signed_after(world, first, 0, "provider", "n1");
            let no = match says {
                "401" => asks(&invite, 0, "provider", "n2"),
                _ => invite.reply(says, "p", ""),
            };
            world.send(PROVIDER, &no);
            world.got_one(PROVIDER, "ACK");
            true
        }
        _ => panic!("too many: {got:?}"),
    };
    assert!(matches!(world.event(), SignalEvent::Refused { .. }));
    is_signed
}

/// Nothing with a signature leaves the networks of the line, also not in a call for help: whoever
/// answers at an address that only a name or the site has named gets nothing to try passwords on.
#[test]
fn a_call_for_help_outside_of_the_networks_of_its_line_is_never_signed() {
    const OUTSIDE: &str = "1/192.0.2.10:5060";
    let outside = Trunk {
        server: "192.0.2.10".into(),
        ..account()
    };
    for kind in 0..KINDS.len() {
        let mut world = world(vec![outside.clone()]);
        call_out(&mut world, urgent(1), 1, help("000"));
        let invite = world.got_one(OUTSIDE, "INVITE");
        world.send(OUTSIDE, &asks(&invite, kind, "provider", "n1"));
        // It counts as a no, and the next line has its turn.
        let ack = world.got_one(OUTSIDE, "ACK");
        let unsigned = [Vec::<&str>::new(), Vec::new()];
        assert_eq!(signed_with_the_same(&invite), unsigned);
        assert_eq!(signed_with_the_same(&ack), unsigned);
        assert!(matches!(world.event(), SignalEvent::Refused { .. }));
        world.wait(60.0);
        world.nothing_went_out();
    }
    // Inside of them, the same call is signed.
    let mut world = world(vec![account()]);
    assert!(is_signed(
        &mut world,
        urgent(1),
        help("000"),
        "403 Forbidden"
    ));
}

/// Each one is another wrong password, and some providers shut an address out for that.
#[test]
fn ordinary_calls_wait_while_a_provider_refuses_our_password() {
    let mut world = world(vec![account()]);
    let mut signed = 0;
    for n in 0..60 {
        signed += u32::from(is_signed(&mut world, leg(n), mobile(), "401"));
        if n == 30 {
            // One for help never waits.
            assert!(is_signed(&mut world, urgent(n), help("000"), "401"));
        }
        world.wait(60.0);
    }
    assert!((7..=9).contains(&signed), "{signed}");
    let look = |world: &World| world.sip.lines().remove(0);
    let why = "it said 401 to our name and password";
    assert_eq!(look(&world).why_failed.as_deref(), Some(why));
    assert_eq!(look(&world).state, TrunkState::SignInFailed);

    // Somebody has corrected it.
    let password = TrunkPassword::This(Secret::parse("another word").unwrap());
    changes(&mut world, vec![with_password(password)]);
    call_out(&mut world, leg(100), 1, mobile());
    world.got_one(PROVIDER, "INVITE");
}

#[test]
fn one_call_that_works_ends_the_wait() {
    let mut world = world(vec![account()]);
    assert!(is_signed(&mut world, leg(1), mobile(), "401"));
    assert!(!is_signed(&mut world, leg(2), mobile(), "401"));
    // The provider has corrected something, and a call for help shows it.
    talks(&mut world, urgent(1), help("000"));
    assert!(is_signed(&mut world, leg(3), mobile(), "404 Not Found"));
    assert!(is_signed(&mut world, leg(4), mobile(), "404 Not Found"));
}

/// Nobody may call that number, and that says nothing about the password.
#[test]
fn a_403_is_about_the_number_as_long_as_the_password_is_good() {
    let mut world = world(vec![account()]);
    // The provider replies to our first question.
    world.wait(1.0);
    for n in 1..5 {
        assert!(
            is_signed(&mut world, leg(n), mobile(), "403 Forbidden"),
            "{n}"
        );
    }
    let line = world.sip.lines().remove(0);
    assert_eq!((line.state, line.why_failed), (TrunkState::Ready, None));
}

/// The other end hangs up, and nothing of that is ever signed.
#[test]
fn what_we_reply_is_never_signed() {
    let mut world = world(vec![account()]);
    let ack = talks(&mut world, leg(1), mobile());
    world.send(PROVIDER, &says(&ack, 1, "BYE", ""));
    let ok = world.got_one(PROVIDER, "200");
    assert_eq!(signatures(&ok), []);
    assert_eq!(world.event(), gone(leg(1), Gone::HungUp));
}
