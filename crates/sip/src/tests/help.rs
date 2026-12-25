//! Calls to 000 whose messages are odd. Nobody who calls for help is refused because of that. An
//! ordinary call with the same oddity is.

use types::{OfferId, Presence, Rejection, Side};

use super::*;

const NUMBER: &str = "sip:000@192.168.1.2";
const TO: &str = "<sip:000@192.168.1.2>";
const CONTACT: &str = "Contact: <sip:a@b>\r\n";

fn body_of(kind: &str, text: &str) -> String {
    let length = text.len();
    format!("Content-Type: {kind}\r\nContent-Length: {length}\r\n\r\n{text}")
}

/// Longer than any that we keep.
fn long_contact() -> String {
    format!("Contact: <sip:a@b;x={}>\r\n", "y".repeat(512))
}

/// The sound, and where the caller is.
fn with_place(sdp: &str) -> String {
    let text = format!(
        "--x y\r\nContent-Type: application/sdp\r\n\r\n{sdp}\r\n\
         --x y\r\nContent-Type: application/pidf+xml\r\nContent-ID: <a@b>\r\n\r\n<presence/>\r\n\
         --x y--\r\n"
    );
    body_of("multipart/mixed; boundary=\"x y\"", &text)
}

/// Calls for help, and gives what the exchange hears of the sound.
#[track_caller]
fn calls(uri: &str, more: &str) -> (World, Caller, Option<Sdp>) {
    let mut world = World::new();
    let mut phone = Phone::anna();
    let invite = phone.signed(&mut world, "INVITE", uri, TO, more);
    world.got_one(ANNA_AT, "100");
    let event = world.event();
    let SignalEvent::Called {
        leg, dialled, sdp, ..
    } = event
    else {
        panic!("{event:?}");
    };
    assert_eq!(leg.lane, Lane::Emergency);
    assert!(dialled.emergency().is_some(), "{dialled:?}");
    (world, Caller { phone, invite, leg }, sdp)
}

/// Answers the call, and gives that answer.
fn talks(world: &mut World, caller: &Caller) -> Got {
    answer(world, caller.leg);
    let ok = world.got_one(ANNA_AT, "200");
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    assert!(matches!(world.event(), SignalEvent::Confirmed { .. }));
    ok
}

#[test]
fn every_address_of_emergency_services() {
    let more = format!("{CONTACT}{}", with_body(OFFER));
    for uri in [
        NUMBER,
        "tel:000",
        "sip:000#@192.168.1.2",
        "sip:%2B61000%23@192.168.1.2;user=phone",
        "urn:service:sos",
        "URN:Service:SOS.fire",
        // With headers, which mean nothing here.
        "sip:000@192.168.1.2?Subject=fire",
        "sip:000#@192.168.1.2:5060;user=phone?x=y&z",
        "sips:000@192.168.1.2?",
        "tel:000?x=y",
        "tel:+61000;phone-context=a?x=y",
        "urn:service:sos?x=y",
        "urn:service:sos.fire?x=y",
    ] {
        assert_eq!(calls(uri, &more).2, Some(sdp(OFFER)), "{uri}");
    }
    for (uri, code) in [
        ("urn:service:counseling", "416"),
        ("urn:service:sosx", "416"),
        ("urn:sos", "416"),
        ("urn:sos?service:sos", "416"),
        ("sip:102@192.168.1.2?x=y", "400"),
        ("sip:102@192.168.1.2?x=000", "400"),
        ("sip:0001@192.168.1.2?x=y", "400"),
        ("tel:102?x=y", "400"),
    ] {
        let mut world = World::new();
        let invite = Phone::anna().request("INVITE", uri, TO, &more);
        world.send(ANNA_AT, &invite);
        world.got_one(ANNA_AT, code);
        world.no_event();
    }
}

/// A phone can dial one form of the number and sign another one.
#[test]
fn a_phone_is_signed_in_with_every_address_of_emergency_services() {
    let more = format!("{CONTACT}{}", with_body(OFFER));
    let other = "sip:102@192.168.1.2";
    for (dialled, signed, is_signed_in) in [
        (NUMBER, "sip:000@192.168.1.2:5060;user=phone", true),
        (NUMBER, "sip:000#@pbx.example.org;user=phone", true),
        (NUMBER, "tel:000", true),
        ("tel:000", NUMBER, true),
        ("urn:service:sos", NUMBER, true),
        ("sip:+61000@192.168.1.2?x=y", "urn:service:sos.fire", true),
        (NUMBER, other, false),
        (NUMBER, "000", false),
        // For every other number it has to be the same address.
        (other, "sip:102@192.168.1.2:5060;user=phone", true),
        (other, "sip:102@pbx.example.org", false),
        (other, "tel:102", false),
        (other, NUMBER, false),
    ] {
        let (mut world, mut anna) = (World::new(), Phone::anna());
        let write = |anna: &mut Phone| {
            let invite = anna.request("INVITE", signed, TO, &more);
            invite.replacen(signed, dialled, 1)
        };
        world.send(ANNA_AT, &write(&mut anna));
        anna.take_challenge(&world.got_one(ANNA_AT, "401"));
        let invite = write(&mut anna);
        world.send(ANNA_AT, &invite);
        if !is_signed_in && dialled == other {
            world.got_one(ANNA_AT, "401");
            world.no_event();
            continue;
        }
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Called { from, .. } = world.event() else {
            panic!("no call");
        };
        // Anybody can call for help, but not as Anna.
        let expected = match is_signed_in {
            true => types::Caller::Device(DeviceId::parse(ANNA).unwrap()),
            false => types::Caller::Stranger(types::WayIn::LocalNetwork),
        };
        assert_eq!(from, expected);
        // One answer is good for one call.
        let again = invite.replacen("branch=z9hG4bK", "branch=z9hG4bKother", 1);
        world.send(ANNA_AT, &again);
        let no = world.got_one(ANNA_AT, "401");
        assert!(no.header("WWW-Authenticate").contains("stale=true"));
        world.no_event();
    }
}

/// `CANCEL` and the `ACK` of a refusal have the address of the `INVITE`.
#[test]
fn a_call_for_help_whose_address_has_headers_can_end() {
    let more = format!("{CONTACT}{}", with_body(OFFER));
    let uri = "sip:000@192.168.1.2?x=y";
    let (mut world, caller, _) = calls(uri, &more);
    let cancel = caller.cancel();
    assert!(cancel.starts_with(&format!("CANCEL {uri} SIP/2.0\r\n")));
    world.send(ANNA_AT, &cancel);
    let got = world.got_all(ANNA_AT, &["200", "487"]);
    assert_eq!(world.event(), gone(caller.leg, Gone::Cancelled));
    let ack = caller.about_invite("ACK", got[1].header("To"));
    world.send(ANNA_AT, &ack);
    assert_eq!(world.repeats(40.0, ANNA_AT), []);
    world.no_leg_is_left();
}

/// A change of an old call, which we do not know any more, must not become a new one.
#[test]
fn a_change_of_a_call_for_help_that_we_do_not_know_calls_nobody() {
    let more = format!("{CONTACT}{}", with_body(OFFER));
    let mut world = World::new();
    let to = format!("{TO};tag=old");
    let change = Phone::anna().request("INVITE", NUMBER, &to, &more);
    world.send(ANNA_AT, &change);
    world.got_one(ANNA_AT, "481");
    world.no_event();
}

#[test]
fn what_else_is_in_the_message_does_not_matter() {
    let parts = with_place(OFFER);
    let short = OFFER.trim_end();
    let place_first = format!(
        "Nobody reads this.\r\n--b1  \r\n\r\nNor this.\r\n--b1\r\nC: Application/SDP;a=b\r\n\r\n\
         {short}\r\n--b1--"
    );
    let place_first = body_of("Multipart/Related;boundary=b1", &place_first);
    let none = body_of("multipart/mixed;boundary=b1", "--b1\r\n\r\nv=0\r\n--b1--");
    let sound = with_body(OFFER);
    for (more, is_heard, code) in [
        (format!("{CONTACT}Require: 100rel\r\n{sound}"), true, "420"),
        (format!("{CONTACT}Require: ,\r\n{sound}"), true, "400"),
        (format!("{CONTACT}{CONTACT}{sound}"), true, "400"),
        (format!("{}{sound}", long_contact()), true, "400"),
        (sound.clone(), true, "400"),
        (format!("{CONTACT}{parts}"), true, "415"),
        (format!("{CONTACT}{place_first}"), true, "415"),
        (format!("{CONTACT}{none}"), false, "415"),
        (
            format!("{CONTACT}{}", body_of("text/plain", OFFER)),
            false,
            "415",
        ),
        (
            format!("{CONTACT}{}", body_of("multipart/mixed", "a")),
            false,
            "415",
        ),
    ] {
        let (_, _, heard) = calls(NUMBER, &more);
        assert_eq!(heard, is_heard.then(|| sdp(OFFER)), "{more}");

        let mut world = World::new();
        let mut anna = Phone::anna();
        let uri = "sip:102@192.168.1.2";
        let mut no = Vec::new();
        for _ in 0..2 {
            let invite = anna.request("INVITE", uri, "<sip:102@a>", &more);
            world.send(ANNA_AT, &invite);
            no = world.got(ANNA_AT);
            if no[0].what() != "401" {
                break;
            }
            anna.take_challenge(&no[0]);
        }
        assert_eq!(no[0].what(), code, "{more}");
        world.no_event();
    }
}

#[test]
fn there_is_always_a_place_for_what_comes_later() {
    for (contact, place) in [
        ("Contact: <tel:1>, <sip:a@b;x>, <sip:c@d>\r\n", "sip:a@b;x"),
        ("Contact: \"a\r\nm: <sip:e@f>\r\n", "sip:e@f"),
        ("Contact: *\r\n", "sip:192.168.1.11:5060"),
        (&*long_contact(), "sip:192.168.1.11:5060"),
        ("", "sip:192.168.1.11:5060"),
    ] {
        let more = format!("{contact}{}", with_body(OFFER));
        let (mut world, caller, _) = calls(NUMBER, &more);
        talks(&mut world, &caller);
        world.end(caller.leg, Cause::HungUp);
        let bye = world.got_one(ANNA_AT, "BYE");
        assert_eq!(bye.start(), format!("BYE {place} SIP/2.0"));
    }
}

#[test]
fn a_change_during_a_call_for_help() {
    let more = format!("{CONTACT}{}", with_body(OFFER));
    for (body, wanted) in [
        (with_place(ANSWER), Some(sdp(ANSWER))),
        (body_of("text/plain", ANSWER), None),
    ] {
        let (mut world, caller, _) = calls(NUMBER, &more);
        let ok = talks(&mut world, &caller);
        world.send(ANNA_AT, &caller.within("INVITE", &ok, &body));
        world.got_one(ANNA_AT, "100");
        let event = world.event();
        let SignalEvent::Offered { sdp, .. } = event else {
            panic!("{event:?}");
        };
        assert_eq!(sdp, wanted);
    }
}

/// The phone wants our offer, and its answer comes with something else.
#[test]
fn an_answer_among_other_parts() {
    let (mut world, caller, heard) = calls(NUMBER, CONTACT);
    assert_eq!(heard, None);
    let leg = caller.leg;
    answer(&mut world, leg);
    let ok = world.got_one(ANNA_AT, "200");
    let ack = caller.within("ACK", &ok, &with_place(OFFER));
    world.send(ANNA_AT, &ack);
    let (by, n) = (Side::Them, 0);
    let (id, sdp) = (OfferId { by, n }, sdp(OFFER));
    world.events(&[
        SignalEvent::Confirmed { leg },
        SignalEvent::Accepted { leg, id, sdp },
    ]);
}

/// Some phones show what stands behind the code.
#[test]
fn whoever_calls_for_help_can_read_that_nobody_is_there() {
    let more = format!("{CONTACT}{}", with_body(OFFER));
    let (mut world, caller, _) = calls(NUMBER, &more);
    world.end(caller.leg, Cause::NoTrunk);
    let no = world.got_one(ANNA_AT, "503");
    assert_eq!(no.start(), "SIP/2.0 503 Not Connected");
}

/// What a phone is to show, and the two headers that say so.
fn shows(number: &str, name: &str) -> Shown {
    Shown {
        number: Some(number.into()),
        name: Some(name.into()),
    }
}

/// The value of both headers.
#[track_caller]
fn shown(got: &Got) -> String {
    let who = got.header("P-Asserted-Identity");
    let more = ";party=called;id-type=subscriber;privacy=off;screen=yes";
    assert_eq!(got.header("Remote-Party-ID"), format!("{who}{more}"));
    who.to_owned()
}

/// Calls for help and is answered like that. Gives what the phone hears.
fn answered(uri: &str, shown: Option<Shown>, codes: &[&str]) -> (World, Caller, Vec<Got>) {
    let more = format!("{CONTACT}{}", with_body(OFFER));
    let (mut world, caller, _) = calls(uri, &more);
    answer_with(&mut world, caller.leg, shown);
    let got = world.got_all(ANNA_AT, codes);
    (world, caller, got)
}

/// Some phones look for it only while it rings.
#[test]
fn a_phone_shows_that_nobody_is_there_although_it_is_answered() {
    for uri in [NUMBER, "urn:service:sos"] {
        let not_connected = Some(shows("000", "NOT CONNECTED"));
        let (mut world, caller, got) = answered(uri, not_connected, &["180", "200"]);
        for got in &got {
            assert_eq!(shown(got), "\"NOT CONNECTED\" <sip:000@192.168.1.2>");
            assert!(got.all("Privacy").is_empty());
            assert_eq!(got.header("Contact"), format!("<sip:rusterisk@{OFFICE}>"));
        }
        let [ringing, ok] = &got[..] else {
            panic!("not two");
        };
        assert_eq!([ringing.body(), ok.body()], ["", ANSWER]);

        // Without that, there is nothing but the answer, and it is the same one.
        let (_, _, without) = answered(uri, None, &["200"]);
        let is_other = |line: &&str| {
            !line.starts_with("P-Asserted-Identity: ") && !line.starts_with("Remote-Party-ID: ")
        };
        let rest: Vec<&str> = ok.text.split("\r\n").filter(is_other).collect();
        assert_eq!(rest.join("\r\n"), without[0].text);

        // Only the answer goes out again, as it is.
        world.send(ANNA_AT, &caller.invite);
        assert_eq!(world.got_one(ANNA_AT, "200").text, ok.text);
        assert_eq!(world.repeats(8.0, ANNA_AT), each(&OFTEN[..4], "200"));
        world.send(ANNA_AT, &caller.within("ACK", ok, ""));
        assert!(matches!(world.event(), SignalEvent::Confirmed { .. }));
        assert_eq!(world.repeats(60.0, ANNA_AT), []);
    }
}

#[test]
fn what_a_phone_is_to_show_stays_in_its_place() {
    let odd = shows("1>;a=b@c\r\n", "a\"b\\c\r\nPrivacy: id\u{7}\u{e9}");
    let (_, _, got) = answered(NUMBER, Some(odd), &["180", "200"]);
    for got in &got {
        let name = "\"a\\\"b\\\\cPrivacy: id\u{e9}\"";
        let number = "sip:1%3E%3Ba%3Db%40c%0D%0A@192.168.1.2";
        assert_eq!(shown(got), format!("{name} <{number}>"));
        assert!(got.all("Privacy").is_empty());
    }
}

#[test]
fn a_call_that_is_over_shows_nothing_more() {
    let more = format!("{CONTACT}{}", with_body(OFFER));
    let (mut world, caller, _) = calls(NUMBER, &more);
    world.send(ANNA_AT, &caller.about_invite("CANCEL", TO));
    world.got_all(ANNA_AT, &["200", "487"]);
    let not_connected = Some(shows("000", "NOT CONNECTED"));
    answer_with(&mut world, caller.leg, not_connected);
    world.nothing_went_out();
}

// A call that is connected goes on, whatever a phone leaves undone.

/// For five minutes nothing is said, and then the phone hangs up.
#[track_caller]
fn goes_on(world: &mut World, caller: &Caller, ok: &Got) {
    world.wait(300.0);
    world.nothing_went_out();
    world.no_event();
    assert_eq!(world.sip.open(), [caller.leg]);
    let (number, _) = ok.header("CSeq").split_once(' ').unwrap();
    let last: u32 = number.parse().unwrap();
    let bye = caller.within("BYE", ok, "");
    let numbers = [last + 1, last + 2].map(|n| format!("CSeq: {n} BYE"));
    world.send(ANNA_AT, &bye.replace(&numbers[0], &numbers[1]));
    world.got_one(ANNA_AT, "200");
    assert_eq!(world.event(), gone(caller.leg, Gone::HungUp));
}

#[test]
fn a_call_for_help_goes_on_although_the_phone_never_confirms_it() {
    let with_offer = format!("{CONTACT}{}", with_body(OFFER));
    for more in [&*with_offer, CONTACT] {
        let (mut world, caller, _) = calls(NUMBER, more);
        let leg = caller.leg;
        answer(&mut world, leg);
        let ok = world.got_one(ANNA_AT, "200");
        assert_eq!(world.repeats(31.9, ANNA_AT), each(&OFTEN, "200"));
        // A question waits until it is clear that nothing comes.
        world.order(SignalOrder::Ask { leg });
        world.nothing_went_out();
        world.no_event();
        world.wait(0.1);
        if more == CONTACT {
            let (by, n, why) = (Side::Them, 0, Rejection::NoReply);
            let id = OfferId { by, n };
            assert_eq!(world.event(), SignalEvent::Rejected { leg, id, why });
        }
        let question = world.got_one(ANNA_AT, "OPTIONS");
        world.send(ANNA_AT, &question.reply("200 OK", "", ""));
        let phone = Presence::Replied;
        assert_eq!(world.event(), SignalEvent::Asked { leg, phone });
        goes_on(&mut world, &caller, &ok);
    }
}

#[test]
fn a_change_that_is_never_confirmed_ends_no_call_for_help() {
    let more = format!("{CONTACT}{}", with_body(OFFER));
    for body in [OFFER, ""] {
        let (mut world, caller, _) = calls(NUMBER, &more);
        let leg = caller.leg;
        let ok = talks(&mut world, &caller);
        world.send(ANNA_AT, &caller.within("INVITE", &ok, &with_body(body)));
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Offered { id, .. } = world.event() else {
            panic!("no offer");
        };
        let sdp = sdp(ANSWER);
        world.order(SignalOrder::Accept { leg, id, sdp });
        world.got_one(ANNA_AT, "200");
        assert_eq!(world.repeats(32.0, ANNA_AT), each(&OFTEN, "200"));
        if body.is_empty() {
            let why = Rejection::NoReply;
            assert_eq!(world.event(), SignalEvent::Rejected { leg, id, why });
        }
        goes_on(&mut world, &caller, &ok);
    }
}

#[test]
fn a_call_for_help_goes_on_although_the_phone_does_not_know_it() {
    let more = format!("{CONTACT}{}", with_body(OFFER));
    let (mut world, caller, _) = calls(NUMBER, &more);
    let leg = caller.leg;
    let ok = talks(&mut world, &caller);
    let ours = [1, 2].map(|n| OfferId { by: Side::Us, n });
    for id in ours {
        let sdp = sdp(OFFER);
        world.order(SignalOrder::Offer { leg, id, sdp });
    }
    let invite = world.got_one(ANNA_AT, "INVITE");
    world.send(ANNA_AT, &invite.reply("481 Gone", "", ""));
    world.got_one(ANNA_AT, "ACK");
    let why = Rejection::NoReply;
    world.events(&ours.map(|id| SignalEvent::Rejected { leg, id, why }));
    goes_on(&mut world, &caller, &ok);
}
