//! Phones that listen on another port than they send from, as the older ones of Cisco do.

use types::{OfferId, Side};

use super::*;

/// Where Ben's phone listens. It sends from a new port every time.
const LISTENS: &str = "192.168.1.12:5062";

fn sends_from(port: u16) -> String {
    format!("192.168.1.12:{port}")
}

fn old_phone() -> Phone {
    let mut ben = Phone::new(BEN, "ben's", LISTENS);
    ben.sends_from = Some(sends_from(49_152));
    ben
}

/// Ben calls 101.
fn calls(world: &mut World) -> Caller {
    let mut phone = old_phone();
    let invite = phone.invite(world, "101");
    let trying = world.got_one(LISTENS, "100");
    let via = trying.header("Via");
    assert!(via.ends_with(";received=192.168.1.12"), "{via}");
    let SignalEvent::Called { leg, .. } = world.event() else {
        panic!("no call");
    };
    Caller { phone, invite, leg }
}

/// A request of Ben in his call. `Caller` writes them for Anna's phone, which asks for `rport`.
fn within(ben: &Caller, method: &str, ok: &Got) -> String {
    let text = ben.within(method, ok, "");
    let via = format!("{ANNA_AT};rport");
    assert!(text.contains(&via));
    text.replace(&via, LISTENS)
}

#[test]
fn a_phone_is_reached_where_it_listens() {
    let mut world = World::new();
    let mut ben = old_phone();
    let contact = ben.register(&mut world);
    // From wherever it sends the next time, it is the same phone at the same place.
    ben.sends_from = Some(sends_from(49_153));
    assert_eq!(ben.register(&mut world), contact);
    world.act(|sip, now, _| {
        let kept = sip.registrations(now);
        assert_eq!(kept[0].address, LISTENS.parse().unwrap());
    });

    call(&mut world, leg(1), contact);
    let invite = world.got_one(LISTENS, "INVITE");
    let ok = invite.reply("200 OK", "ben", ANSWER);
    world.send(&sends_from(49_154), &ok);
    world.got_one(LISTENS, "ACK");
    let answered = SignalEvent::Answered {
        leg: leg(1),
        sdp: Some(sdp(ANSWER)),
    };
    assert_eq!(world.event(), answered);
    world.end(leg(1), Cause::HungUp);
    let bye = world.got_one(LISTENS, "BYE");
    world.send(&sends_from(49_155), &bye.reply("200 OK", "", ""));
    assert_eq!(world.repeats(40.0, LISTENS), []);
    world.no_event();
}

#[test]
fn a_call_from_such_a_phone() {
    let mut world = World::new();
    let ben = calls(&mut world);
    let leg = ben.leg;
    answer(&mut world, leg);
    let ok = world.got_one(LISTENS, "200");
    // The answer is repeated to where the phone listens until it says that it has it.
    assert_eq!(world.repeats(2.0, LISTENS), each(&OFTEN[..2], "200"));
    world.send(&sends_from(49_160), &within(&ben, "ACK", &ok));
    assert_eq!(world.event(), SignalEvent::Confirmed { leg });
    assert_eq!(world.repeats(40.0, LISTENS), []);
    // What we send later goes there as well.
    let id = OfferId { by: Side::Us, n: 0 };
    let offer = sdp(OFFER);
    world.order(SignalOrder::Offer {
        leg,
        id,
        sdp: offer,
    });
    let offer = world.got_one(LISTENS, "INVITE");
    let yes = offer.reply("200 OK", "", ANSWER);
    world.send(&sends_from(49_161), &yes);
    world.got_one(LISTENS, "ACK");
    let answer = sdp(ANSWER);
    let accepted = SignalEvent::Accepted {
        leg,
        id,
        sdp: answer,
    };
    assert_eq!(world.event(), accepted);
    world.send(&sends_from(49_162), &within(&ben, "BYE", &ok));
    world.got_one(LISTENS, "200");
    assert_eq!(world.event(), gone(leg, Gone::HungUp));
}

#[test]
fn a_call_that_such_a_phone_takes_back() {
    let mut world = World::new();
    let ben = calls(&mut world);
    world.send(&sends_from(49_170), &ben.cancel());
    let got = world.got_all(LISTENS, &["200", "487"]);
    assert_eq!(world.event(), gone(ben.leg, Gone::Cancelled));
    let ack = ben.about_invite("ACK", got[1].header("To"));
    world.send(&sends_from(49_171), &ack);
    assert_eq!(world.repeats(40.0, LISTENS), []);
    world.no_leg_is_left();
}

/// It believes to have another address than we see, and does not ask for `rport`.
#[test]
fn a_phone_behind_a_router_is_reached_through_it() {
    let router = "192.168.1.12:40001";
    let mut world = World::new();
    let mut ben = Phone::new(BEN, "ben's", "10.11.12.7:5060");
    ben.sends_from = Some(router.into());
    let to = format!("<sip:{BEN}@192.168.1.2>");
    let here = "Contact: <sip:ben@10.11.12.7:5060>\r\n";
    for code in ["401", "200"] {
        let request = ben.request("REGISTER", "sip:192.168.1.2", &to, here);
        world.send(router, &request);
        let reply = world.got_one(router, code);
        if code == "401" {
            ben.take_challenge(&reply);
        }
    }
    let SignalEvent::Registered { contact, .. } = world.event() else {
        panic!("not here");
    };
    call(&mut world, leg(1), contact);
    let invite = world.got_one(router, "INVITE");
    assert_eq!(invite.start(), "INVITE sip:ben@10.11.12.7:5060 SIP/2.0");
}

/// Section 18.2.2 of RFC 3261, and RFC 3581 for `rport`.
#[test]
fn the_port_of_a_reply() {
    let from = sends_from(49_152);
    for (via, port) in [
        ("192.168.1.12:5062", 5062),
        ("192.168.1.12", 5060),
        ("phone.example : 7000 ", 7000),
        // A router has changed the address, so nobody knows the port there. That goes beyond the
        // RFC.
        ("203.0.113.9:5070", 49_152),
        ("203.0.113.9", 49_152),
        ("[2001:db8::1]:5070", 49_152),
        ("[::ffff:192.168.1.12]:5070", 5070),
        ("[::ffff:192.168.1.13]:5070", 49_152),
        ("192.168.1.12:5062;maddr=203.0.113.9", 5062),
        ("192.168.1.12:5062;received=203.0.113.9", 5062),
        ("192.168.1.12:5062;rport", 49_152),
        ("192.168.1.12:5062;RPort=1234", 49_152),
        ("192.168.1.12;rport", 49_152),
    ] {
        // One that is good, one with a mistake, and one in a call that we do not know.
        for (what, to, code) in [
            ("OPTIONS sip:a", "<sip:b>", "200"),
            ("OPTIONS name:a", "<sip:b>", "416"),
            ("BYE sip:a", "<sip:b>;tag=c", "481"),
        ] {
            let (method, _) = what.split_once(' ').unwrap();
            let mut world = World::new();
            let request = format!(
                "{what} SIP/2.0\r\n\
                 Via: SIP/2.0/UDP {via};branch=z9hG4bKx\r\n\
                 Max-Forwards: 70\r\n\
                 From: <sip:a>;tag=a\r\nTo: {to}\r\n\
                 Call-ID: a\r\nCSeq: 1 {method}\r\n\r\n"
            );
            world.send(&from, &request);
            world.got_one(&sends_from(port), code);
        }
    }
}
