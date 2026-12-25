use link::{NumberFormat, ShownIn, Trunk};
use types::{
    ContactState, FullNumber, KeyHash, OfficeId, PhoneModel, Refusal, Registration, TrunkId,
};

use super::*;
use crate::{
    message::{Parsed, parse},
    registrar::Change,
};

const SERVER: &str = "sip:192.168.1.2";

fn to(id: &str) -> String {
    format!("<sip:{id}@192.168.1.2>")
}

/// Registers with these headers and gives the reply.
fn register(world: &mut World, phone: &mut Phone, headers: &str) -> Got {
    let id = to(phone.id);
    phone.signed(world, "REGISTER", SERVER, &id, headers);
    let mut got = world.got(&phone.at);
    assert_eq!(got.len(), 1);
    got.remove(0)
}

fn unregistered(id: &str) -> SignalEvent {
    let device = DeviceId::parse(id).unwrap();
    SignalEvent::Unregistered { device }
}

#[test]
fn a_phone_signs_in() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    let request = ben.request("REGISTER", SERVER, &to(BEN), "");
    world.send(BEN_AT, &request);
    let challenge = world.got_one(BEN_AT, "401");
    let header = challenge.header("WWW-Authenticate");
    assert!(header.starts_with("Digest realm=\"rusterisk\", nonce=\""));
    assert!(header.ends_with("\", algorithm=MD5, qop=\"auth\""));
    let via =
        format!("SIP/2.0/UDP {BEN_AT};branch=z9hG4bK{BEN}.1;received=192.168.1.12;rport=5060");
    assert_eq!(challenge.header("Via"), via);
    // Nothing is kept, and the same request gets the same tag.
    world.send(BEN_AT, &request);
    let again = world.got_one(BEN_AT, "401");
    assert_eq!(again.header("To"), challenge.header("To"));
    assert_ne!(again.header("WWW-Authenticate"), header);
    world.no_event();
    assert_eq!(world.sip.next_due(), None);
    // Someone could write another sender on a request, who then gets the reply.
    assert!(challenge.text.len() < 2 * request.len());

    let contact = "Contact: \"Ben\" <sip:ben@192.168.1.12:5060;line=1;x=\u{25}41>;q=0.5\r\n";
    let ok = register(&mut world, &mut ben, contact);
    assert_eq!(ok.what(), "200");
    let contact = "<sip:ben@192.168.1.12:5060;line=1;x=\u{25}41>;expires=300";
    assert_eq!(ok.header("Contact"), contact);
    assert!(matches!(world.event(), SignalEvent::Registered { .. }));
}

/// How much longer a phone is kept than it hears.
const LONGER: f64 = 32.0;

/// Some phones keep to the time that they wanted. They stay that long if they reply when they are
/// asked whether they are there.
#[test]
fn how_long_a_phone_stays() {
    for (headers, told, wanted) in [
        ("m: <sip:ben@a>", 300, 3600),
        ("m: <sip:ben@a>;expires=120", 120, 120),
        ("m: <sip:ben@a>;EXPIRES = 120\r\nExpires: 240", 120, 120),
        ("m: <sip:ben@a>\r\nExpires: 240", 240, 240),
        ("m: sip:ben@a;expires=120", 120, 120),
        ("m: <sip:ben@a>;expires=1", 60, 60),
        ("m: <sip:ben@a>;expires=61", 61, 61),
        ("m: <sip:ben@a>;expires=300", 300, 300),
        ("m: <sip:ben@a>;expires=301", 300, 301),
        ("m: <sip:ben@a>;expires=1800", 300, 1800),
        ("m: <sip:ben@a>;expires=3601", 300, 3600),
        ("m: <sip:ben@a>;expires=99999999999999999999", 300, 3600),
        ("m: <sip:ben@a>;expires=-1\r\nExpires: 120", 120, 120),
        ("m: <sip:ben@a>;expires=soon", 300, 3600),
        (
            "m: <sip:ben@a>\r\nExpires: Thu, 01 Dec 1994 16:00:00 GMT",
            300,
            3600,
        ),
        (
            "m: <sip:old@a>;expires=0, <sip:ben@a>;expires=120",
            120,
            120,
        ),
    ] {
        for (replies, seconds) in [(false, told), (true, wanted)] {
            let mut world = World::new();
            world.phones_say_yes = replies;
            let ok = register(&mut world, &mut Phone::ben(), &format!("{headers}\r\n"));
            let contact = format!("<sip:ben@a>;expires={told}");
            assert_eq!(ok.header("Contact"), contact, "{headers}");
            assert_eq!(ok.header("Expires"), told.to_string(), "{headers}");
            world.event();
            world.wait(f64::from(seconds) + LONGER - 0.1);
            world.no_event();
            world.wait(0.1);
            assert_eq!(world.event(), unregistered(BEN), "{headers}");
            assert_eq!(world.sip.next_due(), None);
        }
    }
}

/// Its request takes a moment, and may get lost once or twice. Until then its calls go on to it.
#[test]
fn a_phone_that_comes_back_a_little_late_has_not_been_away() {
    let mut world = World::new();
    world.phones_say_yes = false;
    let mut ben = Phone::ben();
    let contact = ben.register(&mut world);
    world.wait(331.0);
    world.packets.clear();
    for (n, lane) in [(1, Lane::Ordinary), (2, Lane::Emergency)] {
        let leg = LegId { lane, ..leg(n) };
        call(&mut world, leg, contact);
        world.got_one(BEN_AT, "INVITE");
        world.end(leg, Cause::HungUp);
    }
    ben.nonce.clear();
    assert_eq!(ben.register(&mut world), contact);
    world.wait(331.0);
    world.no_event();
}

#[test]
fn a_phone_that_keeps_to_its_own_hour_is_rung_all_the_time() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    let contact = ben.register(&mut world);
    // It is switched off and on, and then somebody changes a setting. That is not our time.
    for (seconds, starts) in [(100.0, 2), (10.0, 2)] {
        world.wait(seconds);
        ben.starts = starts;
        assert_eq!(ben.register(&mut world), contact);
    }
    let mut n = 0;
    for _ in 0..3 {
        for _ in 0..12 {
            world.wait(300.0);
            n += 1;
            call(&mut world, leg(n), contact);
            let invite = world.got_one(BEN_AT, "INVITE");
            world.send(BEN_AT, &invite.reply("486 Busy Here", "ben", ""));
            world.got_one(BEN_AT, "ACK");
            let (leg, code, why) = (leg(n), 486, Refusal::Busy);
            assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
        }
        world.wait(1.0);
        ben.nonce.clear();
        assert_eq!(ben.register(&mut world), contact);
    }
}

/// Then nobody knows any more whether it is still that phone that is there.
#[test]
fn a_phone_that_stops_replying_does_not_stay_longer_than_it_was_told() {
    let failed = |contact| {
        let state = ContactState::Failed;
        SignalEvent::Contact { contact, state }
    };
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    world.wait(1800.0);
    world.no_event();
    world.phones_say_yes = false;
    world.wait(60.0);
    world.events(&[failed(contact), unregistered(BEN)]);

    // An outage within its first minutes, and whatever is there afterwards replies.
    let mut world = World::new();
    let contact = Phone::ben().register(&mut world);
    world.wait(90.0);
    world.phones_say_yes = false;
    world.wait(60.0);
    assert_eq!(world.event(), failed(contact));
    world.phones_say_yes = true;
    world.wait(60.0);
    world.packets.clear();
    assert!(matches!(world.event(), SignalEvent::Contact { .. }));
    world.wait(121.9);
    world.no_event();
    world.wait(0.1);
    assert_eq!(world.event(), unregistered(BEN));
}

/// If one that always came back in time does not, then it is gone, whoever replies at its address.
#[test]
fn a_phone_that_keeps_to_our_time_is_held_to_it() {
    // Some renew half way, and others when the time is over.
    for after in [150.0, 301.0] {
        let mut world = World::new();
        let mut ben = Phone::ben();
        let contact = ben.register(&mut world);
        for _ in 0..3 {
            world.wait(after);
            ben.nonce.clear();
            assert_eq!(ben.register(&mut world), contact);
        }
        world.wait(331.9);
        world.no_event();
        world.wait(0.1);
        assert_eq!(world.event(), unregistered(BEN), "{after}");
    }
}

#[test]
fn a_renewal_keeps_the_contact_and_a_move_does_not() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    let first = ben.register(&mut world);
    world.wait(200.0);
    assert_eq!(ben.register(&mut world), first);
    world.wait(100.0);
    // The challenge is too old by now, so the phone gets a new one.
    let headers = format!("Contact: <sip:{BEN}@{BEN_AT}>\r\n");
    let stale = register(&mut world, &mut ben, &headers);
    assert_eq!(stale.what(), "401");
    assert!(stale.header("WWW-Authenticate").ends_with(", stale=true"));
    ben.take_challenge(&stale);
    assert_eq!(ben.register(&mut world), first);
    world.wait(299.0);
    world.no_event();
    let moved = "192.168.1.12:40001";
    let mut ben = Phone::new(BEN, "ben's", moved);
    let second = ben.register(&mut world);
    assert_ne!(second, first);
    world.wait(100.0);
    assert_eq!(ben.register(&mut world), second);
    // The time of the old place does not count for the new one.
    world.wait(299.0 + LONGER);
    world.no_event();
    world.wait(1.0);
    assert_eq!(world.event(), unregistered(BEN));
}

/// So that people see which phone is where.
#[test]
fn what_the_status_says_of_a_phone() {
    let mut world = World::new();
    assert_eq!(world.phones(), []);
    let at_second = |second| Timestamp::from_second(second).unwrap();
    let mut expected = PhoneStatus {
        device: DeviceId::parse(BEN).unwrap(),
        address: "192.168.1.12".parse().unwrap(),
        also_at: None,
        since: at_second(1000),
        encrypted: false,
        model: PhoneModel::of("Example T1 2.0"),
        replies: None,
    };
    let mut ben = Phone::ben();
    let here = format!("Contact: <sip:{BEN}@{BEN_AT}>\r\n");
    let says = |model| format!("{here}User-Agent: {model}\r\n");
    register(&mut world, &mut ben, &says("Example T1 2.0"));
    assert_eq!(world.phones(), [expected.clone()]);
    // It has got new software, and has replied to a question.
    world.wait(100.0);
    register(&mut world, &mut ben, &says("Example\u{a0}T1 \"2.1\""));
    expected.model = PhoneModel::of("ExampleT1 2.1");
    expected.replies = Some(true);
    assert_eq!(world.phones(), [expected.clone()]);

    // In another place it may be another phone.
    world.wait(50.0);
    let mut ben = Phone::new(BEN, "ben's", "192.168.1.99:5060");
    register(&mut world, &mut ben, &here);
    expected.address = "192.168.1.99".parse().unwrap();
    expected.since = at_second(1150);
    (expected.model, expected.replies) = (None, None);
    assert_eq!(world.phones(), [expected]);
    // Only now does somebody set the clock.
    let now = Now {
        wall: at_second(1_800_000_000),
        since_start: world.now + Duration::from_secs(60),
    };
    assert_eq!(world.sip.phones(now)[0].since, at_second(1_799_999_940));

    register(&mut world, &mut ben, "Contact: *\r\nExpires: 0\r\n");
    assert_eq!(world.phones(), []);
}

#[test]
fn a_repeated_register_gets_the_same_reply() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    let headers = format!("Contact: <sip:{BEN}@{BEN_AT}>\r\n");
    let id = to(BEN);
    let request = ben.signed(&mut world, "REGISTER", SERVER, &id, &headers);
    let ok = world.got_one(BEN_AT, "200");
    world.event();
    world.wait(31.0);
    world.send(BEN_AT, &request);
    assert_eq!(world.got_one(BEN_AT, "200"), ok);
    world.no_event();
    // Someone else who has seen it gets nothing for it, and nor does anyone later.
    world.send("192.168.1.66:5060", &request);
    world.got_one("192.168.1.66:5060", "401");
    world.wait(1.0);
    world.send(BEN_AT, &request);
    world.got_one(BEN_AT, "401");
    world.no_event();
}

#[test]
fn a_phone_asks_or_leaves() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    assert!(register(&mut world, &mut ben, "").all("Contact").is_empty());
    world.no_event();
    ben.register(&mut world);
    world.wait(100.0);
    let here = format!("<sip:{BEN}@{BEN_AT};x=y>;expires=200");
    assert_eq!(register(&mut world, &mut ben, "").header("Contact"), here);
    // It moved, and takes back where it was before.
    let old = "Contact: <sip:elsewhere@192.168.1.12>;expires=0\r\n";
    assert_eq!(register(&mut world, &mut ben, old).header("Contact"), here);
    world.no_event();
    for wrong in ["Contact: *\r\n", "Contact: *\r\nExpires: 60\r\n"] {
        assert_eq!(register(&mut world, &mut ben, wrong).what(), "400");
    }
    let both = "Contact: *, <sip:ben@a>\r\nExpires: 0\r\n";
    assert_eq!(register(&mut world, &mut ben, both).what(), "400");
    world.no_event();

    let same = format!("Contact: <sip:{BEN}@{BEN_AT}>\r\nExpires: 0\r\n");
    for leave in ["Contact: *\r\nExpires: 0\r\n", &same] {
        let ok = register(&mut world, &mut ben, leave);
        assert_eq!((ok.what(), ok.all("Contact").len()), ("200", 0));
        assert_eq!(world.event(), unregistered(BEN));
        assert_eq!(register(&mut world, &mut ben, leave).what(), "200");
        world.no_event();
        ben.register(&mut world);
    }
}

#[test]
fn a_late_register_does_not_undo_a_newer_one() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    ben.register(&mut world);
    // Both have to use a challenge that nobody has used, because they come in the wrong order.
    let challenges: Vec<Got> = (0..2)
        .map(|_| {
            let nonce = std::mem::take(&mut ben.nonce);
            let request = ben.request("REGISTER", SERVER, &to(BEN), "");
            ben.nonce = nonce;
            world.send(BEN_AT, &request);
            world.got_one(BEN_AT, "401")
        })
        .collect();
    ben.take_challenge(&challenges[0]);
    let leave = "Contact: *\r\nExpires: 0\r\n";
    let older = ben.request("REGISTER", SERVER, &to(BEN), leave);
    ben.take_challenge(&challenges[1]);
    let headers = format!("Contact: <sip:{BEN}@{BEN_AT}>\r\n");
    let newer = ben.request("REGISTER", SERVER, &to(BEN), &headers);
    world.send(BEN_AT, &newer);
    world.got_one(BEN_AT, "200");
    world.event();
    world.send(BEN_AT, &older);
    world.got_one(BEN_AT, "500");
    world.no_event();
}

#[test]
fn a_phone_registers_for_itself_only() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    for (to, code) in [
        (format!("<sip:{ANNA}@192.168.1.2>"), "403"),
        ("<sip:192.168.1.2>".into(), "403"),
        ("<tel:101>".into(), "400"),
        ("<name:ben>".into(), "400"),
    ] {
        ben.signed(
            &mut world,
            "REGISTER",
            SERVER,
            &to,
            "Contact: <sip:a@b>\r\n",
        );
        world.got_one(BEN_AT, code);
        world.no_event();
    }
    for contact in [
        "<tel:101>",
        "<name:ben>",
        "ben",
        "<sip:a b@c>",
        "<sip:a@b?Route=c>",
        "sip:a@b?c",
        "<sip:a@b",
        ",<sip:a@b>",
    ] {
        let headers = format!("Contact: {contact}\r\n");
        let refused = register(&mut world, &mut ben, &headers);
        assert_eq!(refused.what(), "400", "{contact}");
        world.no_event();
    }
}

/// It is kept, and it stands twice in every question to the phone.
#[test]
fn a_contact_has_512_bytes_at_most() {
    for (length, count) in [(512, 0), (513, 1)] {
        let start = format!("sip:{BEN}@{BEN_AT};x=");
        let rest = "y".repeat(length - start.len());
        let contact = format!("Contact: \"Ben\" <{start}{rest}>;expires=300\r\n");
        let is_long = count == 1;
        let lines = Lines::default();
        let said = || {
            let lines = std::mem::take(&mut *lines.lock().unwrap());
            let why = "its Contact is longer than 512 bytes";
            lines.iter().filter(|line| line.contains(why)).count()
        };

        let mut world = World::new();
        with_log(&lines, || {
            let reply = register(&mut world, &mut Phone::ben(), &contact);
            assert_eq!(reply.what(), if is_long { "400" } else { "200" });
        });
        assert_eq!((said(), world.events.len()), (count, 1 - count));

        let mut world = World::new();
        let more = format!("{contact}{}", with_body(OFFER));
        let invite = Phone::ben().request("INVITE", "sip:101@192.168.1.2", "<sip:a@b>", &more);
        with_log(&lines, || world.send(BEN_AT, &invite));
        world.got_one(BEN_AT, if is_long { "400" } else { "401" });
        assert_eq!(said(), count);
    }
}

#[test]
fn a_phone_that_was_switched_off_counts_again() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    for _ in 0..5 {
        ben.register(&mut world);
    }
    world.wait(60.0);
    // It uses the same name for its registrations, but its numbers begin at 1.
    let first = Phone::ben().register(&mut world);
    assert_eq!(ben.register(&mut world), first);
}

// Passwords.

#[test]
fn an_unknown_device_looks_like_a_wrong_password() {
    let mut world = World::new();
    let mut wrong = Phone::new(BEN, "anna's", BEN_AT);
    let mut unknown = Phone::new("d00000000000000ff", "anna's", BEN_AT);
    let mut nonsense = Phone::new("ben", "anna's", BEN_AT);
    let mut refuse = |phone: &mut Phone| {
        let got = register(&mut world, phone, "Contact: <sip:a@b>\r\n");
        world.no_event();
        let nonce = got.header("WWW-Authenticate").split('"').nth(3).unwrap();
        let text = got
            .text
            .replace(nonce, "nonce")
            .replace(got.tag("To"), "tag");
        text.replace(phone.id, "id")
    };
    let first = refuse(&mut wrong);
    assert!(first.starts_with("SIP/2.0 401 ") && !first.contains("stale"));
    assert_eq!(first, refuse(&mut unknown));
    assert_eq!(first, refuse(&mut nonsense));
}

#[test]
fn a_challenge_is_good_for_one_address_and_five_minutes() {
    let headers = format!("Contact: <sip:{BEN}@{BEN_AT}>\r\n");
    let is_stale = |got: &Got| got.header("WWW-Authenticate").contains("stale=true");

    let mut world = World::new();
    let mut ben = Phone::ben();
    ben.register(&mut world);
    let elsewhere = "192.168.1.66:5060";
    let request = ben.request("REGISTER", SERVER, &to(BEN), &headers);
    world.send(elsewhere, &request);
    assert!(is_stale(&world.got_one(elsewhere, "401")));
    // Another port is no other address.
    let port = "192.168.1.12:999";
    world.send(port, &request);
    world.got_one(port, "200");
    world.event();

    world.wait(299.0);
    let ok = register(&mut world, &mut ben, &headers);
    assert_eq!(ok.what(), "200");
    world.event();
    world.wait(1.0);
    assert!(is_stale(&register(&mut world, &mut ben, &headers)));

    // One that we never made, although everything else is right.
    ben.nonce = format!("500.1.{}", "0".repeat(32));
    assert!(is_stale(&register(&mut world, &mut ben, &headers)));
    ben.nonce = "é".into();
    assert!(is_stale(&register(&mut world, &mut ben, &headers)));
    world.no_event();
}

#[test]
fn a_signature_is_good_once() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    anna.invite(&mut world, "102");
    world.got_one(ANNA_AT, "100");
    world.event();
    anna.count -= 1;
    anna.invite(&mut world, "102");
    let refused = world.got_one(ANNA_AT, "401");
    assert!(refused.header("WWW-Authenticate").contains("stale=true"));
    world.no_event();
    // Nor is it after something has changed in the office.
    let same = site(&[(ANNA, "anna's"), (BEN, "ben's")]);
    world.act(|sip, now, out| sip.site(now, same, out));
    anna.count -= 1;
    anna.invite(&mut world, "102");
    world.got_one(ANNA_AT, "401");
    world.no_event();
}

#[test]
fn a_signature_is_good_for_one_number_and_one_method() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    anna.invite(&mut world, "102");
    world.got_one(ANNA_AT, "100");
    world.event();
    let more = format!("Contact: <sip:a@b>\r\n{}", with_body(OFFER));
    let uri = "sip:102@192.168.1.2";
    let invite = anna.request("INVITE", uri, "<sip:x@y>", &more);
    for (from, to) in [
        (
            "INVITE sip:102@192.168.1.2 ",
            "INVITE sip:0900@192.168.1.2 ",
        ),
        ("INVITE sip:102@192.168.1.2 ", "INVITE sip:102@192.168.1.3 "),
        ("INVITE sip:102@192.168.1.2 ", "INVITE tel:102 "),
        (
            "uri=\"sip:102@192.168.1.2\"",
            "uri=\"sip:0900@192.168.1.2\"",
        ),
        ("realm=\"rusterisk\"", "realm=\"other\""),
        ("algorithm=MD5", "algorithm=SHA-256"),
        ("qop=auth", "qop=auth-int"),
        ("nc=00000002", "nc=00000003"),
        ("cnonce=\"c0\"", "cnonce=\"c1\""),
        ("Digest", "NoOneKnowsThis"),
    ] {
        assert!(invite.contains(from), "{from}");
        world.send(ANNA_AT, &invite.replace(from, to));
        let refused = world.got_one(ANNA_AT, "401");
        assert!(
            !refused.header("WWW-Authenticate").contains("stale"),
            "{to}"
        );
        world.no_event();
    }
    // None of that has used it up. The same address can be written in several ways, and there can
    // be more than one signature.
    let invite = invite.replace(
        "INVITE sip:102@192.168.1.2 ",
        "INVITE SIP:102@192.168.1.2:5060;a=b ",
    );
    let other = "Authorization: NoOneKnowsThis a=b\r\nAuthorization: Digest";
    world.send(ANNA_AT, &invite.replace("Authorization: Digest", other));
    world.got_one(ANNA_AT, "100");
    world.event();
}

#[test]
fn a_removed_phone_is_signed_out() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    ben.register(&mut world);
    let mut anna = Phone::anna();
    anna.register(&mut world);
    let new_site = |world: &mut World, devices| {
        world.act(|sip, now, out| sip.site(now, site(devices), out));
    };
    new_site(&mut world, &[(ANNA, "anna's"), (BEN, "ben's")]);
    world.no_event();
    new_site(&mut world, &[(ANNA, "anna's")]);
    assert_eq!(world.event(), unregistered(BEN));
    let headers = format!("Contact: <sip:{BEN}@{BEN_AT}>\r\n");
    assert_eq!(register(&mut world, &mut ben, &headers).what(), "401");
    // Someone who stays does not notice anything.
    let headers = format!("Contact: <sip:{ANNA}@{ANNA_AT}>\r\n");
    assert_eq!(register(&mut world, &mut anna, &headers).what(), "200");
    world.event();
    new_site(&mut world, &[(ANNA, "a new one")]);
    assert_eq!(world.event(), unregistered(ANNA));
}

/// The exchange hears of each end once, also of a call that it does not know yet.
#[test]
fn a_phone_that_is_signed_out_loses_its_calls_except_those_for_help() {
    let mut world = World::new();
    let (mut anna, _) = Caller::talks(&mut world);
    let mut calls = |world: &mut World, number| {
        anna.phone.invite(world, number);
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Called { leg, .. } = world.event() else {
            panic!("no call");
        };
        leg
    };
    let begins = calls(&mut world, "102");
    let help = calls(&mut world, "000");
    let contact = Phone::ben().register(&mut world);
    call(&mut world, leg(1), contact);
    call(&mut world, leg(2), contact);
    let invites = world.got_all(BEN_AT, &["INVITE", "INVITE"]);
    world.send(BEN_AT, &invites[0].reply("200 OK", "ben", ANSWER));
    world.got_one(BEN_AT, "ACK");
    world.event();
    world.send(BEN_AT, &invites[1].reply("180 Ringing", "ben", ""));
    world.event();
    let new_site = |world: &mut World, devices| {
        world.act(|sip, now, out| sip.site(now, site(devices), out));
    };

    new_site(&mut world, &[(ANNA, "a new one"), (BEN, "ben's")]);
    let lost = [anna.leg, begins];
    world.events(&lost.map(|leg| gone(leg, Gone::Lost)));
    world.got_all(ANNA_AT, &["BYE", "403"]);
    // What the exchange says about those that it knows changes nothing any more.
    for leg in lost {
        world.end(leg, Cause::DeviceRemoved);
    }
    world.nothing_went_out();
    world.no_event();
    answer(&mut world, help);
    world.got_one(ANNA_AT, "200");

    // The calls of a phone that is not there any more, the one that rings as well.
    new_site(&mut world, &[(ANNA, "a new one")]);
    world.events(&[
        unregistered(BEN),
        gone(leg(1), Gone::Lost),
        gone(leg(2), Gone::Lost),
    ]);
    world.got_all(BEN_AT, &["BYE", "CANCEL"]);
}

/// A signed request with this password, and what came back.
fn try_password(world: &mut World, phone: &mut Phone, password: &'static str) -> Vec<Got> {
    phone.password = password;
    let contact = format!("Contact: <sip:{}@{}>\r\n", phone.id, phone.at);
    phone.signed(world, "REGISTER", SERVER, &to(phone.id), &contact);
    world.got(&phone.at)
}

#[test]
fn whoever_guesses_gets_one_answer_in_five_seconds() {
    // It makes no difference whether the device exists.
    for id in [BEN, "d00000000000000ff"] {
        let mut world = World::new();
        let mut guesser = Phone::new(id, "wrong", BEN_AT);
        let answers = |world: &mut World, guesser: &mut Phone, times: usize| {
            let tries = (0..times).map(|_| try_password(world, guesser, "wrong"));
            tries
                .filter(|got| got.iter().any(|got| got.what() == "401"))
                .count()
        };
        assert_eq!(answers(&mut world, &mut guesser, 30), 10);
        for _ in 0..20 {
            world.wait(4.9);
            assert_eq!(answers(&mut world, &mut guesser, 30), 0);
            world.wait(0.1);
            assert_eq!(answers(&mut world, &mut guesser, 30), 1);
        }
        // Not even the right password gets through any sooner.
        world.wait(4.9);
        assert_eq!(try_password(&mut world, &mut guesser, "ben's"), []);
        world.no_event();
        // Someone else is not held up, and nor is another device at the same address.
        Phone::new(BEN, "ben's", "192.168.1.66:5060").register(&mut world);
        Phone::new(ANNA, "anna's", BEN_AT).register(&mut world);
        // A minute later everything is as it was.
        world.wait(60.0);
        assert_eq!(answers(&mut world, &mut guesser, 30), 10);
        world.no_event();
    }
}

#[test]
fn phones_with_a_mistake_do_not_fill_the_log() {
    let lines = Lines::default();
    with_log(&lines, || {
        let mut world = World::new();
        let expect = |count: usize| assert_eq!(lines.lock().unwrap().len(), count);
        // Each address has tries of its own, so the brake does not stop these.
        let guess = |world: &mut World, from: u32| {
            for n in from..from + 100 {
                let at = format!("192.168.2.{n}:5060");
                try_password(world, &mut Phone::new(BEN, "wrong", &at), "wrong");
            }
        };
        guess(&mut world, 0);
        expect(1);
        world.wait(9.9);
        guess(&mut world, 100);
        expect(1);
        world.wait(0.1);
        guess(&mut world, 0);
        expect(2);
        // Another mistake has a line of its own.
        let mut ben = Phone::ben();
        let forbidden = |world: &mut World, ben: &mut Phone| {
            for _ in 0..15 {
                ben.signed(
                    world,
                    "REGISTER",
                    SERVER,
                    &to(ANNA),
                    "Contact: <sip:a@b>\r\n",
                );
                world.got_one(BEN_AT, "403");
            }
        };
        forbidden(&mut world, &mut ben);
        expect(3);
        world.wait(10.0);
        forbidden(&mut world, &mut ben);
        expect(4);
    });
}

#[test]
fn a_phone_that_gets_the_right_password_can_go_on() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    for _ in 0..3 {
        for _ in 0..9 {
            let [refused] = &try_password(&mut world, &mut ben, "wrong")[..] else {
                panic!("not one");
            };
            assert_eq!(refused.what(), "401");
        }
        let [ok] = &try_password(&mut world, &mut ben, "ben's")[..] else {
            panic!("not one");
        };
        assert_eq!(ok.what(), "200");
        world.event();
    }
}

#[test]
fn a_challenge_that_was_made_up_says_nothing_about_the_password() {
    let mut world = World::new();
    let mut guesser = Phone::new(BEN, "wrong", BEN_AT);
    let made_up = format!("3e8.1.{}", "0".repeat(32));
    let reply = |world: &mut World, guesser: &mut Phone, password: &'static str| {
        guesser.nonce.clone_from(&made_up);
        let [got] = &try_password(world, guesser, password)[..] else {
            panic!("not one");
        };
        let challenge = got.header("WWW-Authenticate");
        challenge.replace(challenge.split('"').nth(3).unwrap(), "")
    };
    let wrong = reply(&mut world, &mut guesser, "wrong");
    assert!(wrong.ends_with("stale=true"));
    assert_eq!(reply(&mut world, &mut guesser, "ben's"), wrong);
    // The sender may be made up as well, so none of this is held against that address.
    for _ in 0..50 {
        reply(&mut world, &mut guesser, "wrong");
    }
    Phone::ben().register(&mut world);
}

#[test]
fn an_emergency_call_is_not_held_up() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    for _ in 0..20 {
        try_password(&mut world, &mut anna, "wrong");
    }
    anna.password = "anna's";
    anna.invite(&mut world, "102");
    world.nothing_went_out();
    world.no_event();
    anna.invite(&mut world, "000");
    world.got_one(ANNA_AT, "100");
    let SignalEvent::Called { leg, .. } = world.event() else {
        panic!("no call");
    };
    assert_eq!(leg.lane, Lane::Emergency);
}

#[test]
fn a_call_without_a_password() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    let more = format!("Contact: <sip:a@b>\r\n{}", with_body(OFFER));
    for number in ["102", "000"] {
        let uri = format!("sip:{number}@192.168.1.2");
        let invite = anna.request("INVITE", &uri, "<sip:x@y>", &more);
        for _ in 0..3 {
            world.send(ANNA_AT, &invite);
            world.got_one(ANNA_AT, "401");
        }
        let ack = invite.replace("INVITE", "ACK");
        world.send(ANNA_AT, &ack);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
        assert_eq!(world.sip.next_due(), None);
    }
}

// Pages in a browser, which have no password.

const PEOPLE: &[(&str, &str)] = &[(ANNA, "anna's"), (BEN, "ben's")];
const PAGE: &str = "d00000000000000c3";
const PAGE_AT: Path = Path::App { connection: 9 };

/// Ben has one beside his phone.
fn with_a_page() -> Arc<Site> {
    let mut site = Site::clone(&site(PEOPLE));
    site.extensions[1].devices.push(Device {
        id: DeviceId::parse(PAGE).unwrap(),
        kind: DeviceKind::Browser,
        digest: None,
        connection_key: None,
        can_wake: false,
        office: None,
    });
    Arc::new(site)
}

/// No message gets in through a connection yet, so this goes past the gate, and so does the next.
fn page_is_here(world: &mut World) -> ContactId {
    let mut page = Phone::new(PAGE, "", "192.0.2.1:9");
    let headers = "Contact: <sip:page@192.0.2.1>\r\n";
    let request = page.request("REGISTER", SERVER, &to(PAGE), headers);
    let Ok(Parsed::Request(request)) = parse(request.as_bytes(), None) else {
        panic!("not a request");
    };
    let device = DeviceId::parse(PAGE).unwrap();
    let Sip {
        registrar, random, ..
    } = &mut world.sip;
    let change = registrar.register(world.now, &device, PAGE_AT, &request, &mut **random);
    let (was_at, anew) = (None, false);
    assert_eq!(change, Ok(Change::Here { was_at, anew }));
    registrar.find(&device).unwrap().id
}

fn page_says(world: &mut World, reply: &str) {
    let Ok(Parsed::Response(reply)) = parse(reply.as_bytes(), None) else {
        panic!("not a reply");
    };
    world.act(|sip, now, out| sip.response(now.since_start, PAGE_AT, &reply, out));
}

#[track_caller]
fn page_got(world: &mut World, what: &str) -> Got {
    let (at, got) = world.packets.pop_front().expect("a packet");
    assert_eq!((at, got.what()), (PAGE_AT, what));
    world.nothing_went_out();
    got
}

#[test]
fn a_page_that_is_removed_loses_its_connection_and_its_call() {
    let mut world = World::with(with_a_page());
    let contact = page_is_here(&mut world);
    let page = DeviceId::parse(PAGE).unwrap();
    let device = page.clone();
    world.order(SignalOrder::Call {
        leg: leg(1),
        record: record(),
        to: Destination::Contact { device, contact },
        shown: Shown {
            number: Some("101".into()),
            name: None,
        },
        call: None,
        sdp: sdp(OFFER),
    });
    let invite = page_got(&mut world, "INVITE");
    page_says(&mut world, &invite.reply("200 OK", "page", ANSWER));
    page_got(&mut world, "ACK");
    assert!(matches!(world.event(), SignalEvent::Answered { .. }));
    let (bens, _) = talk_to_ben(&mut world, 2);

    let now = Now {
        since_start: world.now,
        wall: Timestamp::UNIX_EPOCH,
    };
    let mut out = Out::default();
    world.sip.site(now, site(PEOPLE), &mut out);
    assert_eq!(out.close, [9]);
    let lost = gone(leg(1), Gone::Lost);
    assert_eq!(out.events, [unregistered(PAGE), lost]);
    let [(at, bye)] = &out.packets[..] else {
        panic!("{out:?}");
    };
    assert_eq!(*at, PAGE_AT);
    assert!(bye.starts_with(b"BYE "));
    assert!(world.sip.registrar.find(&page).is_none());

    // Ben's phone has not noticed anything.
    let ben = DeviceId::parse(BEN).unwrap();
    assert!(world.sip.registrar.find(&ben).is_some());
    world.end(bens, Cause::HungUp);
    world.got_one(BEN_AT, "BYE");
    world.no_event();
}

#[test]
fn a_device_of_another_kind_has_to_sign_in_again() {
    use DeviceKind::{App, Browser, Desk};
    let with = |kind| {
        let mut site = Site::clone(&site(PEOPLE));
        let device = &mut site.extensions[1].devices[0];
        device.kind = kind;
        if kind == Browser {
            device.digest = None;
        }
        Arc::new(site)
    };
    for (before, after) in [(Desk, App), (App, Desk), (Desk, Browser), (App, Browser)] {
        let mut world = World::with(with(before));
        let (leg, _) = talk_to_ben(&mut world, 1);
        world.act(|sip, now, out| sip.site(now, with(before), out));
        world.no_event();
        world.act(|sip, now, out| sip.site(now, with(after), out));
        world.events(&[unregistered(BEN), gone(leg, Gone::Lost)]);
        world.got_one(BEN_AT, "BYE");
    }
}

/// Whoever tries it cannot find out that there is such a page.
#[test]
fn nothing_can_be_signed_in_the_name_of_a_page() {
    let tries = |site: Arc<Site>, digest: Option<&'static str>| {
        let lines = Lines::default();
        let answers = with_log(&lines, || {
            let mut world = World::with(site);
            let mut page = Phone::new(PAGE, "", BEN_AT);
            page.digest = digest;
            let mut answers = Vec::new();
            for seconds in [0.0, 4.9, 0.1] {
                world.wait(seconds);
                for _ in 0..15 {
                    let contact = "Contact: <sip:a@b>\r\n";
                    page.signed(&mut world, "REGISTER", SERVER, &to(PAGE), contact);
                    answers.push(world.got(BEN_AT));
                }
            }
            for number in ["102", "000"] {
                page.invite(&mut world, number);
                answers.push(world.got(BEN_AT));
            }
            (answers, world.event())
        });
        let lines = lines.lock().unwrap().clone();
        (answers, lines)
    };
    // An empty password, an empty digest, and the digest of an empty text.
    for digest in [None, Some(""), Some("d41d8cd98f00b204e9800998ecf8427e")] {
        let ((answers, event), lines) = tries(with_a_page(), digest);
        let codes: Vec<&str> = answers.iter().flatten().map(Got::what).collect();
        // Ten before the brake, and one after it. The call for help is one of a stranger.
        assert_eq!(codes[..11], ["401"; 11]);
        assert_eq!(codes[11..], ["100"]);
        let SignalEvent::Called { from, .. } = &event else {
            panic!("{event:?}");
        };
        let nobody = types::Caller::Stranger(types::WayIn::LocalNetwork);
        assert_eq!(*from, nobody);
        assert_eq!(lines.len(), 1, "{lines:?}");
        let answers = (answers, event);
        // A device that does not exist gets the same, byte for byte, and the log calls it the same.
        assert_eq!(tries(site(PEOPLE), digest), (answers, lines));
    }
}

#[test]
fn only_a_new_password_or_kind_signs_a_phone_out() {
    for kind in [DeviceKind::Desk, DeviceKind::App] {
        let mut old = Site::clone(&site(PEOPLE));
        old.extensions[1].devices[0].kind = kind;
        let mut world = World::with(Arc::new(old.clone()));
        let (leg, _) = talk_to_ben(&mut world, 1);

        let mut new = old.clone();
        new.revision = 2;
        let extension = &mut new.extensions[1];
        extension.number = ExtensionNumber::parse("109").unwrap();
        extension.name = DisplayName::parse("Benjamin").unwrap();
        let device = &mut extension.devices[0];
        device.connection_key = Some(KeyHash::of("another key"));
        device.can_wake = true;
        device.office = Some(OfficeId(2));
        world.act(|sip, now, out| sip.site(now, Arc::new(new), out));
        world.no_event();
        world.nothing_went_out();

        let mut new = old;
        let device = &mut new.extensions[1].devices[0];
        let password = Secret::parse("a new one").unwrap();
        device.digest = Some(SipDigest::new(&device.id, &password));
        world.act(|sip, now, out| sip.site(now, Arc::new(new), out));
        world.events(&[unregistered(BEN), gone(leg, Gone::Lost)]);
        world.got_one(BEN_AT, "BYE");
    }
}

/// Its connection says by itself when it is over.
#[test]
fn a_page_is_not_asked_whether_it_is_there() {
    let mut world = World::with(with_a_page());
    world.phones_say_yes = false;
    page_is_here(&mut world);
    world.wait(299.0);
    world.nothing_went_out();
    world.no_event();
}

/// Its connection does not survive a restart.
#[test]
fn a_page_is_not_kept_for_a_restart() {
    let mut world = World::with(with_a_page());
    page_is_here(&mut world);
    world.act(|sip, now, _| assert_eq!(sip.registrations(now), []));
    assert_eq!(world.phones(), []);

    let was_here = |id: &str, signed_with| Registration {
        device: DeviceId::parse(id).unwrap(),
        contact: "sip:a@192.168.1.12".into(),
        address: BEN_AT.parse().unwrap(),
        seconds_left: 200,
        signed_with,
    };
    let bens = signed_with(BEN, "ben's");
    let kept = vec![
        was_here(PAGE, None),
        was_here(PAGE, bens),
        was_here(BEN, bens),
    ];
    let mut world = World::with(with_a_page());
    world.act(|sip, now, out| sip.restore(now, kept, out));
    let SignalEvent::Registered { device, .. } = world.event() else {
        panic!("not here");
    };
    assert_eq!(device.as_str(), BEN);
    let [ben] = &world.phones()[..] else {
        panic!("{:?}", world.phones());
    };
    assert_eq!(
        (&ben.device, &ben.model, ben.replies),
        (&device, &None, None)
    );
}

// Trunks on local networks.

/// The site of all these tests, with a trunk that names this network.
pub fn with_a_trunk(network: &str) -> Arc<Site> {
    let mut site = Site::clone(&site(PEOPLE));
    site.trunks.push(Trunk {
        id: TrunkId(1),
        name: DisplayName::parse("An adapter").unwrap(),
        office: OfficeId(1),
        server: "192.168.1.12".into(),
        port: None,
        networks: vec![network.parse().unwrap()],
        our_port: 5062,
        inside: true,
        sign_in: None,
        domain: None,
        from_user: None,
        shown_in: ShownIn::From,
        main_number: FullNumber::parse("+61733334444").unwrap(),
        sends: NumberFormat::National,
        calls: 4,
        minutes_a_day: 1000,
    });
    Arc::new(site)
}

/// Whether a phone that has not signed in may be where Ben's is, and where Anna's is.
fn may_be_phones(world: &World) -> [bool; 2] {
    let address = |at| path(at).remote().unwrap().ip();
    [BEN_AT, ANNA_AT].map(|at| world.sip.gate.may_be_a_phone(address(at)))
}

#[test]
fn a_phone_at_the_address_of_a_trunk_signs_in_like_any_other() {
    let mut world = World::with(with_a_trunk("192.168.1.12"));
    assert_eq!(may_be_phones(&world), [false, true]);
    let mut ben = Phone::ben();
    ben.register(&mut world);
    for number in ["102", "000"] {
        ben.invite(&mut world, number);
        world.got_one(BEN_AT, "100");
        assert!(matches!(world.event(), SignalEvent::Called { .. }));
    }
}

#[test]
fn a_new_site_says_where_the_trunks_are() {
    let mut world = World::new();
    assert_eq!(may_be_phones(&world), [true, true]);
    for (new, expected) in [
        (with_a_trunk("192.168.1.12"), [false, true]),
        // The whole office.
        (with_a_trunk("192.168.1.0/24"), [true, true]),
        (with_a_trunk("192.168.1.11"), [true, false]),
        (site(PEOPLE), [true, true]),
    ] {
        world.act(|sip, now, out| sip.site(now, new, out));
        assert_eq!(may_be_phones(&world), expected);
    }
}
