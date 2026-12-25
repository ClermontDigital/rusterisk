//! A phone gives its call to somebody else, or joins two of its calls.

use types::{Dialled, limits};

use super::{
    rounds::{HELD, HOLD, Talker, accept},
    *,
};

/// What each request in a call is addressed to.
const US: &str = "sip:rusterisk@192.168.1.2:5060";

/// A phone in a call, and what it signs with.
struct Giver {
    phone: Phone,
    call: Talker,
}

impl Giver {
    /// She has called.
    fn anna(world: &mut World) -> Self {
        let (caller, ok) = Caller::talks(world);
        let call = Talker::who_called(caller.leg, &ok);
        Self {
            phone: caller.phone,
            call,
        }
    }

    /// He was called.
    fn ben(world: &mut World) -> Self {
        Self {
            phone: Phone::ben(),
            call: Talker::ben(world),
        }
    }

    /// The next `REFER`, signed if the phone has a challenge.
    fn writes(&mut self, more: &str) -> String {
        self.call.n += 1;
        let signed = self.phone.authorization("REFER", US);
        let refer = self.call.says("REFER", &format!("r{}", self.call.n), "");
        refer.replacen("Contact: ", &format!("{more}{signed}Contact: "), 1)
    }

    /// Gives the one that was let in. So far it has no reply.
    #[track_caller]
    fn refers(&mut self, world: &mut World, more: &str) -> String {
        if self.phone.nonce.is_empty() {
            world.send(self.call.at, &self.writes(more));
            let challenge = world.got_one(self.call.at, "401");
            self.phone.take_challenge(&challenge);
        }
        let refer = self.writes(more);
        world.send(self.call.at, &refer);
        refer
    }

    /// The exchange hears that it wants to give its call to this number.
    #[track_caller]
    fn gives(&mut self, world: &mut World, number: &str, more: &str) -> String {
        let refer = self.refers(world, &format!("{}{more}", to(number)));
        world.nothing_went_out();
        assert_eq!(world.event(), transfer(self.call.leg, number, None));
        refer
    }

    #[track_caller]
    fn is_refused(&mut self, world: &mut World, more: &str, code: &str) -> Got {
        let refer = self.refers(world, more);
        let no = world.got_one(self.call.at, code);
        // A copy gets the same reply, and nobody hears of either.
        world.send(self.call.at, &refer);
        assert_eq!(world.got_one(self.call.at, code), no);
        world.no_event();
        no
    }
}

fn both() -> [(World, Giver); 2] {
    [Giver::anna, Giver::ben].map(|begin| {
        let mut world = World::new();
        let giver = begin(&mut world);
        (world, giver)
    })
}

fn to(number: &str) -> String {
    format!("Refer-To: <sip:{number}@192.168.1.2>\r\n")
}

fn transfer(leg: LegId, number: &str, joining: Option<LegId>) -> SignalEvent {
    let to = Dialled::parse(number).unwrap();
    SignalEvent::Transfer { leg, to, joining }
}

fn says(world: &mut World, leg: LegId, result: Result<(), Cause>) {
    world.order(SignalOrder::TransferResult { leg, result });
}

#[test]
fn a_phone_gives_its_call_away() {
    for (mut world, mut giver) in both() {
        let (leg, at) = (giver.call.leg, giver.call.at);
        let refer = giver.gives(&mut world, "103", "");
        // The exchange decides, and a copy has to wait as well.
        world.send(at, &refer);
        world.nothing_went_out();
        world.no_event();

        says(&mut world, leg, Ok(()));
        let got = world.got_all(at, &["202", "NOTIFY"]);
        let [yes, news] = &got[..] else { panic!() };
        assert_eq!(yes.start(), "SIP/2.0 202 Accepted");
        let (n, us) = (giver.call.n, format!("<{US}>"));
        assert_eq!(yes.header("CSeq"), format!("{n} REFER"));
        assert_eq!(yes.header("Contact"), us);
        assert_eq!(yes.body(), "");
        assert!(yes.all("Refer-Sub").is_empty());

        assert_eq!(news.header("Event"), format!("refer;id={n}"));
        let state = "terminated;reason=noresource";
        assert_eq!(news.header("Subscription-State"), state);
        let kind = "message/sipfrag;version=2.0";
        assert_eq!(news.header("Content-Type"), kind);
        assert_eq!(news.body(), "SIP/2.0 200 OK\r\n");
        assert_eq!(news.header("Contact"), us);
        let (from, to) = (news.header("From"), news.header("To"));
        assert_eq!((from, to), (&*giver.call.to, &*giver.call.from));
        assert_eq!(news.header("Call-ID"), giver.call.call);

        world.send(at, &refer);
        assert_eq!(world.got_one(at, "202"), *yes);

        // Its part of the call ends, but not before it knows why.
        world.end(leg, Cause::HungUp);
        world.nothing_went_out();
        world.send(at, &news.reply("200 OK", "", ""));
        let bye = world.got_one(at, "BYE");
        let number = |got: &Got| -> u32 {
            let (number, _) = got.header("CSeq").split_once(' ').unwrap();
            number.parse().unwrap()
        };
        assert_eq!(number(&bye), number(news) + 1);
        // Also after the end.
        world.send(at, &refer);
        assert_eq!(world.got_one(at, "202"), *yes);
        world.send(at, &bye.reply("200 OK", "", ""));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

#[test]
fn a_phone_that_says_nothing_to_the_news() {
    for (mut world, mut giver) in both() {
        let (leg, at) = (giver.call.leg, giver.call.at);
        giver.gives(&mut world, "103", "");
        says(&mut world, leg, Ok(()));
        let news = world.got_all(at, &["202", "NOTIFY"]).remove(1);
        world.end(leg, Cause::HungUp);
        let mut expected = each(&[0.5], "NOTIFY");
        expected.extend(each(&[1.0, 1.5, 2.5], "BYE"));
        assert_eq!(world.repeats(3.0, at), expected);
        // Too late to change anything.
        world.send(at, &news.reply("200 OK", "", ""));
        world.nothing_went_out();
        world.no_event();
    }
}

/// Some do not know what it is about, and say so.
#[test]
fn whatever_a_phone_says_to_the_news_is_enough() {
    for status in ["200 OK", "401 Unauthorized", "481 Unknown", "501 What"] {
        for (mut world, mut giver) in both() {
            let (leg, at) = (giver.call.leg, giver.call.at);
            giver.gives(&mut world, "103", "");
            says(&mut world, leg, Ok(()));
            let news = world.got_all(at, &["202", "NOTIFY"]).remove(1);
            // Before the exchange has ended the call, and it goes on until then.
            world.send(at, &news.reply(status, "", ""));
            world.nothing_went_out();
            world.wait(3.0);
            world.nothing_went_out();
            world.end(leg, Cause::HungUp);
            world.got_one(at, "BYE");
            world.no_event();
        }
    }
}

/// Most of them do so as soon as they hear that the transfer is done.
#[test]
fn a_phone_that_hangs_up_by_itself() {
    for has_ended in [false, true] {
        for (mut world, mut giver) in both() {
            let (leg, at) = (giver.call.leg, giver.call.at);
            giver.gives(&mut world, "103", "");
            says(&mut world, leg, Ok(()));
            world.got_all(at, &["202", "NOTIFY"]);
            if has_ended {
                world.end(leg, Cause::HungUp);
            }
            world.send(at, &giver.call.bye());
            world.got_one(at, "200");
            if has_ended {
                world.no_event();
            } else {
                assert_eq!(world.event(), gone(leg, Gone::HungUp));
            }
            world.wait(60.0);
            world.nothing_went_out();
            world.no_event();
            world.no_leg_is_left();
        }
    }
}

#[test]
fn a_transfer_without_news() {
    for (mut world, mut giver) in both() {
        for (more, wants_none) in [
            ("Refer-Sub: true\r\n", false),
            ("Refer-Sub: false\r\n", true),
            ("refer-sub: FALSE ;x=y\r\n", true),
        ] {
            let (leg, at) = (giver.call.leg, giver.call.at);
            giver.gives(&mut world, "103", more);
            if !wants_none {
                says(&mut world, leg, Err(Cause::Busy));
                assert!(world.got_one(at, "403").all("Refer-Sub").is_empty());
                continue;
            }
            says(&mut world, leg, Ok(()));
            assert_eq!(world.got_one(at, "202").header("Refer-Sub"), "false");
        }
        // Nothing has to wait.
        world.end(giver.call.leg, Cause::HungUp);
        world.got_one(giver.call.at, "BYE");
    }
}

#[test]
fn a_transfer_that_is_refused_changes_nothing() {
    for (mut world, mut giver) in both() {
        let (leg, at) = (giver.call.leg, giver.call.at);
        for why in [Cause::NotFound, Cause::NotAllowed, Cause::Busy, Cause::Full] {
            let refer = giver.gives(&mut world, "999", "");
            says(&mut world, leg, Err(why));
            let no = world.got_one(at, "403");
            world.send(at, &refer);
            assert_eq!(world.got_one(at, "403"), no);
            // It has said so already.
            says(&mut world, leg, Ok(()));
            world.nothing_went_out();
            world.no_event();
        }
        giver.call.still_talks(&mut world);
        giver.call.leaves(&mut world);
    }
}

#[test]
fn a_transfer_has_to_be_signed() {
    let mut world = World::new();
    let mut giver = Giver::anna(&mut world);
    let at = giver.call.at;
    let nonce = std::mem::take(&mut giver.phone.nonce);
    let unsigned = giver.writes(&to("103"));
    world.send(at, &unsigned);
    let challenge = world.got_one(at, "401");
    assert_eq!(challenge.header("To"), giver.call.to);
    world.no_event();

    // With the name or the password of somebody else.
    for (id, password, code) in [
        (BEN, "ben's", "403"),
        (ANNA, "ben's", "401"),
        ("d00000000000000c3", "anna's", "401"),
    ] {
        let own = std::mem::replace(&mut giver.phone, Phone::new(id, password, at));
        giver.phone.take_challenge(&challenge);
        let refer = giver.writes(&to("103"));
        world.send(at, &refer);
        let no = world.got_one(at, code);
        world.no_event();
        giver.phone = own;
        if code == "403" {
            world.send(at, &refer);
            assert_eq!(world.got_one(at, code), no);
        }
    }

    // A signature is good once.
    giver.phone.nonce = nonce;
    let refer = giver.gives(&mut world, "103", "");
    says(&mut world, giver.call.leg, Err(Cause::Busy));
    world.got_one(at, "403");
    let n = giver.call.n;
    let copied = refer.replace(&format!("r{n}\r\n"), &format!("s{n}\r\n"));
    assert_ne!(copied, refer);
    world.send(at, &copied);
    let challenge = world.got_one(at, "401");
    let stale = challenge.header("WWW-Authenticate").contains("stale=true");
    assert!(stale, "{}", challenge.text);
    world.no_event();
    giver.call.still_talks(&mut world);
    giver.call.leaves(&mut world);
}

#[test]
fn a_transfer_that_makes_no_sense() {
    for (mut world, mut giver) in both() {
        for (more, code) in [
            ("", "400"),
            ("Refer-To: \r\n", "400"),
            ("Refer-To: 103\r\n", "400"),
            ("Refer-To: <http://example.com/>\r\n", "400"),
            ("Refer-To: <sip:103@a>\r\nRefer-To: <sip:104@a>\r\n", "400"),
            ("Refer-To: <sip:103@a?Replaces=1>\r\n", "400"),
            ("Refer-To: <sip:anna@a>\r\n", "403"),
            ("Refer-To: <sip:a>\r\n", "403"),
            ("Require: magic\r\nRefer-To: <sip:103@a>\r\n", "420"),
        ] {
            // The last one is not even looked at.
            if code == "420" {
                giver.refers(&mut world, more);
                world.got_one(giver.call.at, code);
                world.no_event();
            } else {
                giver.is_refused(&mut world, more, code);
            }
        }
        giver.call.still_talks(&mut world);
        giver.call.leaves(&mut world);
    }
}

#[test]
fn one_transfer_at_a_time() {
    for (mut world, mut giver) in both() {
        let (leg, at) = (giver.call.leg, giver.call.at);
        let first = giver.gives(&mut world, "103", "");
        giver.refers(&mut world, &to("104"));
        world.got_one(at, "500");
        world.no_event();
        world.send(at, &first);
        world.nothing_went_out();
        says(&mut world, leg, Err(Cause::Busy));
        let no = world.got_one(at, "403");
        assert_eq!(no.header("CSeq"), format!("{} REFER", giver.call.n - 1));
        giver.gives(&mut world, "104", "");
    }
}

#[test]
fn the_exchange_does_not_say_anything() {
    let time = limits::TRANSFER_REPLY_WITHIN.as_secs_f64();
    for (mut world, mut giver) in both() {
        let (leg, at) = (giver.call.leg, giver.call.at);
        let refer = giver.gives(&mut world, "103", "");
        assert_eq!(world.repeats(time - 0.1, at), []);
        assert_eq!(world.repeats(1.0, at), each(&[0.1], "500").as_slice());
        world.send(at, &refer);
        world.got_one(at, "500");
        says(&mut world, leg, Ok(()));
        world.nothing_went_out();
        world.no_event();
        giver.call.still_talks(&mut world);
        giver.call.leaves(&mut world);
    }
}

#[test]
fn the_call_ends_while_the_exchange_decides() {
    for (mut world, mut giver) in both() {
        let (leg, at) = (giver.call.leg, giver.call.at);
        giver.gives(&mut world, "103", "");
        world.end(leg, Cause::HungUp);
        let bye = world.got_all(at, &["487", "BYE"]).remove(1);
        says(&mut world, leg, Ok(()));
        world.nothing_went_out();
        world.send(at, &bye.reply("200 OK", "", ""));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
    for (mut world, mut giver) in both() {
        let (leg, at) = (giver.call.leg, giver.call.at);
        giver.gives(&mut world, "103", "");
        world.send(at, &giver.call.bye());
        world.got_all(at, &["200", "487"]);
        assert_eq!(world.event(), gone(leg, Gone::HungUp));
        says(&mut world, leg, Ok(()));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

/// It would not go on with the call if it did not know that.
#[test]
fn a_phone_whose_ack_was_lost_gives_its_call_away() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    answer(&mut world, caller.leg);
    let ok = world.got_one(ANNA_AT, "200");
    let call = Talker::who_called(caller.leg, &ok);
    let phone = caller.phone;
    let mut giver = Giver { phone, call };
    giver.refers(&mut world, &to("103"));
    let (leg, yes) = (caller.leg, SignalEvent::Confirmed { leg: caller.leg });
    world.events(&[yes, transfer(leg, "103", None)]);
    // And in the middle of a new round.
    says(&mut world, leg, Err(Cause::Busy));
    world.got_one(ANNA_AT, "403");
    let id = giver.call.offers(&mut world, HOLD);
    accept(&mut world, leg, id, HELD);
    world.got_one(ANNA_AT, "200");
    giver.gives(&mut world, "103", "");
    says(&mut world, leg, Ok(()));
    world.got_all(ANNA_AT, &["202", "NOTIFY"]);
    // Nothing of the round goes out again.
    world.end(leg, Cause::HungUp);
    let expected = [each(&[0.5], "NOTIFY"), each(&[1.0], "BYE")].concat();
    assert_eq!(world.repeats(1.2, ANNA_AT), expected);
}

/// Then nobody knows what the phone has answered, so nobody can go on with it either.
#[test]
fn a_transfer_while_an_answer_is_missing() {
    let mut world = World::new();
    let mut giver = Giver::anna(&mut world);
    let (leg, at) = (giver.call.leg, giver.call.at);
    let id = giver.call.offers(&mut world, "");
    accept(&mut world, leg, id, HOLD);
    world.got_one(at, "200");
    let ack = giver.call.ack(HELD);
    giver.is_refused(&mut world, &to("103"), "500");
    world.send(at, &ack);
    let agreed = SignalEvent::Accepted {
        leg,
        id,
        sdp: sdp(HELD),
    };
    assert_eq!(world.event(), agreed);
    giver.gives(&mut world, "103", "");
}

#[test]
fn before_anybody_has_answered_there_is_nothing_to_give_away() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    world.order(SignalOrder::Progress { leg, early: None });
    let rings = world.got_one(ANNA_AT, "180");
    let call = Talker::who_called(leg, &rings);
    let phone = caller.phone;
    let mut giver = Giver { phone, call };
    giver.is_refused(&mut world, &to("103"), "500");
    world.end(leg, Cause::Busy);
    world.got_one(ANNA_AT, "486");
    giver.refers(&mut world, &to("103"));
    world.got_one(ANNA_AT, "481");
    world.no_event();
}

#[test]
fn a_call_that_is_over_cannot_be_given_away() {
    for (mut world, mut giver) in both() {
        let (leg, at) = (giver.call.leg, giver.call.at);
        world.end(leg, Cause::HungUp);
        world.got_one(at, "BYE");
        for _ in 0..2 {
            world.send(at, &giver.writes(&to("103")));
            world.got_one(at, "481");
        }
        world.no_event();
    }
}

#[test]
fn who_can_transfer_and_who_cannot() {
    // Somebody without a call.
    let mut world = World::new();
    let mut anna = Phone::anna();
    let refer = anna.request("REFER", US, "<sip:102@192.168.1.2>", &to("103"));
    world.send(ANNA_AT, &refer);
    world.got_one(ANNA_AT, "403");
    // What a phone is told that it can ask for.
    let (_, invite) = ring_ben(&mut world, 1);
    let phones = "INVITE, ACK, CANCEL, BYE, OPTIONS, REGISTER, REFER";
    assert_eq!(invite.header("Allow"), phones);
    world.packets.clear();

    // A call for help stays where it is.
    let mut world = World::new();
    let (caller, ok) = Caller::talks_to(&mut world, "000");
    assert!(!ok.header("Allow").contains("REFER"));
    let call = Talker::who_called(caller.leg, &ok);
    let phone = caller.phone;
    let mut giver = Giver { phone, call };
    let no = giver.is_refused(&mut world, &to("103"), "403");
    assert!(!no.header("Allow").contains("REFER"));
    world.wait(3.0);
    assert_eq!(world.sip.open(), [caller.leg]);
}

/// Two calls of Anna's phone. Of the second one, `Got` has what she needs to name it.
fn two_calls(world: &mut World, is_answered: bool) -> (Giver, LegId, Got) {
    let (first, ok) = Caller::talks(world);
    let call = Talker::who_called(first.leg, &ok);
    let second = Caller::calls_with(first.phone, world, "103");
    let leg = second.leg;
    if is_answered {
        answer(world, leg);
    } else {
        world.order(SignalOrder::Progress { leg, early: None });
    }
    let what = if is_answered { "200" } else { "180" };
    let got = world.got_one(ANNA_AT, what);
    if is_answered {
        world.send(ANNA_AT, &second.within("ACK", &got, ""));
        assert_eq!(world.event(), SignalEvent::Confirmed { leg });
    }
    let phone = second.phone;
    (Giver { phone, call }, leg, got)
}

/// `[a, b]` are the tags, the one of whoever is asked first.
fn replaces(call: &str, [a, b]: [&str; 2]) -> String {
    let call = call.replace('@', "%40").replace(':', "%3a");
    format!(
        "Refer-To: \"Ben\" <sip:103@192.168.1.2?Replaces={call}%3Bto-tag%3D{a}%3Bfrom-tag%3D{b}>\r\n"
    )
}

#[test]
fn a_phone_joins_its_two_calls() {
    for is_answered in [true, false] {
        for are_mixed_up in [false, true] {
            let mut world = World::new();
            let (mut giver, other, got) = two_calls(&mut world, is_answered);
            let mut tags = [got.tag("To"), got.tag("From")];
            if are_mixed_up {
                tags.reverse();
            }
            let more = replaces(got.header("Call-ID"), tags);
            giver.refers(&mut world, &more);
            world.nothing_went_out();
            let leg = giver.call.leg;
            assert_eq!(world.event(), transfer(leg, "103", Some(other)));
            says(&mut world, leg, Ok(()));
            world.got_all(ANNA_AT, &["202", "NOTIFY"]);
            // The other one gets no word about it.
            world.end(other, Cause::HungUp);
            world.got_one(ANNA_AT, if is_answered { "BYE" } else { "480" });
        }
    }
}

/// Whoever knows of a call that somebody has answered has seen our 200.
#[test]
fn a_phone_joins_a_call_whose_ack_was_lost() {
    let mut world = World::new();
    let (first, ok) = Caller::talks(&mut world);
    let call = Talker::who_called(first.leg, &ok);
    let second = Caller::calls_with(first.phone, &mut world, "103");
    answer(&mut world, second.leg);
    let got = world.got_one(ANNA_AT, "200");
    let more = replaces(got.header("Call-ID"), [got.tag("To"), got.tag("From")]);
    let phone = second.phone;
    let mut giver = Giver { phone, call };
    giver.refers(&mut world, &more);
    let (leg, other) = (giver.call.leg, second.leg);
    world.events(&[
        SignalEvent::Confirmed { leg: other },
        transfer(leg, "103", Some(other)),
    ]);
}

#[test]
fn a_phone_names_only_calls_of_its_own() {
    let mut world = World::new();
    let (mut giver, other, got) = two_calls(&mut world, true);
    let (bens, invite) = talk_to_ben(&mut world, 1);
    let (call, tags) = (got.header("Call-ID"), [got.tag("To"), got.tag("From")]);
    let own = giver.call.to.split_once(";tag=").unwrap().1.to_owned();
    let hers = giver.call.from.split_once(";tag=").unwrap().1.to_owned();
    let first = giver.call.call.clone();
    for more in [
        replaces("another", tags),
        replaces(call, ["another", tags[1]]),
        replaces(call, [tags[0], "another"]),
        replaces(call, [tags[0], tags[0]]),
        // One with somebody else.
        replaces(
            invite.header("Call-ID"),
            [invite.tag("From"), invite.tag("To")],
        ),
        // The same one twice.
        replaces(&first, [&own, &hers]),
    ] {
        giver.is_refused(&mut world, &more, "403");
    }
    world.end(other, Cause::HungUp);
    world.got_one(ANNA_AT, "BYE");
    giver.is_refused(&mut world, &replaces(call, tags), "403");
    assert_eq!(world.sip.open().len(), 2, "{bens:?}");
}

/// If all of it cannot be kept until the phone knows of the transfer, at least its call ends.
#[test]
fn a_phone_far_away_that_gives_its_call_to_somebody_else() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    let ok = invite.reply("200 OK", "ben", ANSWER);
    let ok = ok.replacen("Contact", &format!("{}Contact", long_routes()), 1);
    world.send(BEN_AT, &ok);
    let ack = world.got_one(BEN_AT, "ACK");
    world.event();
    let call = Talker {
        at: BEN_AT,
        leg,
        from: ack.header("To").into(),
        to: ack.header("From").into(),
        call: ack.header("Call-ID").into(),
        contact: format!("<sip:ben@{BEN_AT}>"),
        n: 0,
        rounds: 0,
    };
    let phone = Phone::ben();
    let mut giver = Giver { phone, call };
    giver.gives(&mut world, "103", "");
    says(&mut world, leg, Ok(()));
    world.got_all(BEN_AT, &["202", "NOTIFY"]);
    world.end(leg, Cause::HungUp);
    world.got_one(BEN_AT, "BYE");
    world.no_leg_is_left();
}

#[test]
fn what_is_left_of_a_call_that_was_given_away_is_small() {
    for (mut world, mut giver) in both() {
        giver.gives(&mut world, "103", "");
        let before = size(&world);
        assert!(before <= limits::LEG_BYTES);
        says(&mut world, giver.call.leg, Ok(()));
        world.end(giver.call.leg, Cause::HungUp);
        assert!(size(&world) <= limits::ENDED_BYTES);
    }
}
