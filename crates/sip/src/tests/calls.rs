use types::Gone;

use super::*;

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
        from,
        address,
        dialled,
        sdp: offer,
    } = world.event()
    else {
        panic!("no call");
    };
    assert_eq!(from, types::Caller::Device(DeviceId::parse(ANNA).unwrap()));
    assert_eq!(address.to_string(), "192.168.1.11");
    assert_eq!(dialled.as_str(), "102");
    assert_eq!((a.maker, a.lane), (Maker::Signalling, Lane::Ordinary));
    assert_eq!(offer, Some(sdp(OFFER)));

    // Ben's phone rings.
    let b = leg(1);
    call(&mut world, b, contact);
    let invite = world.got_one(BEN_AT, "INVITE");
    assert_eq!(invite.body(), OFFER);
    world.send(BEN_AT, &invite.reply("100 Trying", "", ""));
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

    // They talk for an hour, and nothing is sent.
    world.wait(3000.0);
    world.nothing_went_out();
    world.no_event();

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
