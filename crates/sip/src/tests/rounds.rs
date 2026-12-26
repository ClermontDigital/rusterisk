//! New rounds of offer and answer in a call. Most tests run twice: with a phone that called, and
//! with one that was called.

use types::{OfferId, Rejection, Side, limits};

use super::*;
use crate::auth::Wish;

pub const HOLD: &str = "v=0\r\no=x 1 2 IN IP4 192.168.1.11\r\na=sendonly\r\n";
pub const HELD: &str = "v=0\r\no=y 1 2 IN IP4 192.168.1.12\r\na=recvonly\r\n";

/// A phone in a call, and what it writes into its requests.
pub struct Talker {
    pub at: &'static str,
    pub leg: LegId,
    pub from: String,
    pub to: String,
    pub call: String,
    pub contact: String,
    /// The number of its last request.
    pub n: u32,
    /// How many rounds it has begun.
    pub rounds: u32,
}

impl Talker {
    fn anna(world: &mut World) -> Self {
        let (caller, ok) = Caller::talks(world);
        Self::who_called(caller.leg, &ok)
    }

    pub fn who_called(leg: LegId, ok: &Got) -> Self {
        let (number, _) = ok.header("CSeq").split_once(' ').unwrap();
        Self {
            at: ANNA_AT,
            leg,
            from: ok.header("From").into(),
            to: ok.header("To").into(),
            call: ok.header("Call-ID").into(),
            contact: format!("<sip:{ANNA}@{ANNA_AT}>"),
            n: number.parse().unwrap(),
            rounds: 1,
        }
    }

    pub fn ben(world: &mut World) -> Self {
        let (leg, ack) = talk_to_ben(world, 1);
        Self {
            at: BEN_AT,
            leg,
            from: ack.header("To").into(),
            to: ack.header("From").into(),
            call: ack.header("Call-ID").into(),
            contact: format!("<sip:ben@{BEN_AT}>"),
            n: 0,
            rounds: 0,
        }
    }

    pub fn says(&self, method: &str, branch: &str, body: &str) -> String {
        let Self {
            at,
            from,
            to,
            call,
            contact,
            n,
            ..
        } = self;
        format!(
            "{method} sip:rusterisk@{OFFICE} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {at};rport;branch=z9hG4bK{branch}\r\n\
             From: {from}\r\nTo: {to}\r\nCall-ID: {call}\r\nCSeq: {n} {method}\r\n\
             Contact: {contact}\r\n{}",
            with_body(body)
        )
    }

    fn about_round(&self, method: &str, body: &str) -> String {
        self.says(method, &format!("round{}", self.n), body)
    }

    fn invite(&self, body: &str) -> String {
        self.about_round("INVITE", body)
    }

    /// Of a yes. It has a branch of its own.
    pub fn ack(&self, body: &str) -> String {
        self.says("ACK", &format!("ack{}", self.n), body)
    }

    fn ack_of_no(&self) -> String {
        self.about_round("ACK", "")
    }

    pub fn bye(&mut self) -> String {
        self.n += 1;
        self.says("BYE", "bye", "")
    }

    /// The exchange hears of a new offer, or of the wish for one.
    #[track_caller]
    pub fn offers(&mut self, world: &mut World, body: &str) -> OfferId {
        self.n += 1;
        world.send(self.at, &self.invite(body));
        world.got_one(self.at, "100");
        let (offered, id) = self.offered(body);
        assert_eq!(world.event(), offered);
        id
    }

    fn offered(&mut self, body: &str) -> (SignalEvent, OfferId) {
        let (leg, by, n) = (self.leg, Side::Them, self.rounds);
        self.rounds += 1;
        let id = OfferId { by, n };
        let sdp = (!body.is_empty()).then(|| sdp(body));
        (SignalEvent::Offered { leg, id, sdp }, id)
    }

    /// Our offer goes out.
    #[track_caller]
    fn is_offered(&self, world: &mut World, n: u32, body: &str) -> Got {
        offer(world, self.leg, n, body);
        let invite = world.got_one(self.at, "INVITE");
        assert_eq!(invite.body(), body);
        invite
    }

    fn replies(&self, world: &mut World, invite: &Got, status: &str, body: &str) {
        world.send(self.at, &invite.reply(status, "", body));
    }

    /// A whole round, to show that the call is still as it should be.
    #[track_caller]
    pub fn still_talks(&mut self, world: &mut World) {
        let id = self.offers(world, HOLD);
        accept(world, self.leg, id, HELD);
        assert_eq!(world.got_one(self.at, "200").body(), HELD);
        world.send(self.at, &self.ack(""));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
    }

    /// Hangs up, and nothing is left.
    #[track_caller]
    pub fn leaves(mut self, world: &mut World) {
        world.send(self.at, &self.bye());
        world.got_one(self.at, "200");
        assert_eq!(world.event(), gone(self.leg, Gone::HungUp));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_leg_is_left();
    }
}

fn both() -> [(World, Talker); 2] {
    [Talker::anna, Talker::ben].map(|begin| {
        let mut world = World::new();
        let talker = begin(&mut world);
        (world, talker)
    })
}

#[test]
fn each_round_names_the_call() {
    for (mut world, mut talker) in both() {
        let invite = talker.is_offered(&mut world, 1, HOLD);
        let name = invite.header("X-Rusterisk-Call");
        assert_eq!(name.len(), 32);
        talker.replies(&mut world, &invite, "200 OK", HELD);
        world.got_one(talker.at, "ACK");
        assert_eq!(world.event(), accepted(talker.leg, ours(1), HELD));
        let id = talker.offers(&mut world, HOLD);
        accept(&mut world, talker.leg, id, HELD);
        let ok = world.got_one(talker.at, "200");
        assert_eq!(ok.header("X-Rusterisk-Call"), name);
    }
}

fn ours(n: u32) -> OfferId {
    let by = Side::Us;
    OfferId { by, n }
}

fn offer(world: &mut World, leg: LegId, n: u32, body: &str) {
    let (id, sdp) = (ours(n), sdp(body));
    world.order(SignalOrder::Offer { leg, id, sdp });
}

pub fn accept(world: &mut World, leg: LegId, id: OfferId, body: &str) {
    let sdp = sdp(body);
    world.order(SignalOrder::Accept { leg, id, sdp });
}

fn reject(world: &mut World, leg: LegId, id: OfferId) {
    let why = Rejection::NotAcceptable;
    world.order(SignalOrder::Reject { leg, id, why });
}

fn accepted(leg: LegId, id: OfferId, body: &str) -> SignalEvent {
    let sdp = sdp(body);
    SignalEvent::Accepted { leg, id, sdp }
}

fn rejected(leg: LegId, id: OfferId, why: Rejection) -> SignalEvent {
    SignalEvent::Rejected { leg, id, why }
}

/// How long to wait, if that is all that happened to this offer.
#[track_caller]
fn crossed(event: SignalEvent, leg: LegId, id: OfferId) -> Duration {
    let SignalEvent::Rejected { why, .. } = event else {
        panic!("{event:?}");
    };
    assert_eq!(event, rejected(leg, id, why));
    let Rejection::Crossed { wait } = why else {
        panic!("{why:?}");
    };
    wait
}

// Offers from a phone.

#[test]
fn a_phone_changes_the_call() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let id = phone.offers(&mut world, HOLD);
        let invite = phone.invite(HOLD);
        world.send(at, &invite);
        world.got_one(at, "100");
        world.no_event();
        accept(&mut world, leg, id, HELD);
        let ok = world.got_one(at, "200");
        assert_eq!(ok.body(), HELD);
        assert_eq!(
            (ok.header("From"), ok.header("To")),
            (&*phone.from, &*phone.to)
        );
        assert_eq!(ok.header("Contact"), format!("<sip:rusterisk@{OFFICE}>"));
        world.send(at, &invite);
        assert_eq!(world.got_one(at, "200"), ok);
        // The exchange says it twice. Once is enough.
        accept(&mut world, leg, id, OFFER);
        reject(&mut world, leg, id);
        world.nothing_went_out();
        assert_eq!(world.repeats(2.0, at), each(&OFTEN[..2], "200"));
        world.send(at, &phone.ack(""));
        // Late copies.
        world.send(at, &phone.ack(""));
        world.send(at, &invite);
        world.nothing_went_out();
        world.no_event();
        phone.still_talks(&mut world);
        phone.leaves(&mut world);
    }
}

#[test]
fn every_reply_goes_back_the_whole_way() {
    let others = [
        "SIP/2.0/TCP b;branch=z9hG4bK2",
        "\u{10}?_s12",
        "f(\u{12}#nch=z9hG4bK1010",
    ];
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let (ip, port) = at.split_once(':').unwrap();
        for is_yes in [true, false] {
            phone.n += 1;
            let [a, b, c] = others;
            let way = format!(",{a}\r\nVia: {b} , {c}\r\nFrom:");
            let invite = phone.invite(HOLD).replacen("\r\nFrom:", &way, 1);
            world.send(at, &invite);
            let trying = world.got_one(at, "100");
            let (offered, id) = phone.offered(HOLD);
            assert_eq!(world.event(), offered);
            match is_yes {
                true => accept(&mut world, leg, id, HELD),
                false => reject(&mut world, leg, id),
            }
            let last = world.got_one(at, if is_yes { "200" } else { "488" });
            let branch = format!("z9hG4bKround{}", phone.n);
            let first = format!("SIP/2.0/UDP {at};branch={branch};received={ip};rport={port}");
            for reply in [trying, last] {
                let vias = reply.all("Via");
                assert_eq!((vias[0], &vias[1..]), (&*first, &others[..]));
            }
            let ack = match is_yes {
                true => phone.ack(""),
                false => phone.ack_of_no(),
            };
            world.send(at, &ack);
        }
        phone.still_talks(&mut world);
    }
}

#[test]
fn every_no_to_an_offer_has_a_code() {
    let wait = Duration::ZERO;
    for (why, code) in [
        (Rejection::NotAcceptable, "488"),
        (Rejection::Crossed { wait }, "491"),
        (Rejection::NoReply, "500"),
        (Rejection::TooOften, "500"),
    ] {
        for (mut world, mut phone) in both() {
            let (leg, at) = (phone.leg, phone.at);
            let id = phone.offers(&mut world, HOLD);
            world.order(SignalOrder::Reject { leg, id, why });
            let no = world.got_one(at, code);
            assert_eq!(no.all("Retry-After").len(), usize::from(code == "500"));
            assert_eq!(no.header("To"), phone.to);
            world.send(at, &phone.invite(HOLD));
            assert_eq!(world.got_one(at, code), no);
            assert_eq!(world.repeats(1.0, at), each(&[0.5], code));
            world.send(at, &phone.ack_of_no());
            world.wait(60.0);
            world.nothing_went_out();
            world.no_event();
            phone.still_talks(&mut world);
            phone.leaves(&mut world);
        }
    }
}

#[test]
fn only_a_reply_to_this_round_counts() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let id = phone.offers(&mut world, HOLD);
        let next = OfferId { n: id.n + 1, ..id };
        for other in [ours(id.n), next] {
            accept(&mut world, leg, other, HELD);
            reject(&mut world, leg, other);
        }
        // These belong to the beginning of a call.
        for early in [None, Some(sdp(ANSWER))] {
            world.order(SignalOrder::Progress { leg, early });
        }
        answer(&mut world, leg);
        world.nothing_went_out();
        world.no_event();

        accept(&mut world, leg, id, HELD);
        assert_eq!(world.got_one(at, "200").body(), HELD);
        world.send(at, &phone.ack(""));
        phone.still_talks(&mut world);
    }
}

#[test]
fn an_offer_that_is_no_sdp() {
    for (mut world, mut phone) in both() {
        phone.n += 1;
        let invite = phone.invite(HOLD);
        let invite = invite.replace("application/sdp", "text/plain");
        world.send(phone.at, &invite);
        let no = world.got_one(phone.at, "415");
        assert_eq!(no.header("Accept"), "application/sdp");
        world.no_event();
        phone.still_talks(&mut world);
    }
}

#[test]
fn a_phone_that_says_anew_where_it_is() {
    for (mut world, mut phone) in both() {
        phone.contact = "<sip:me@192.168.7.7:7777;line=2>".into();
        phone.still_talks(&mut world);
        // The text is new. It is still sent to where the phone has signed in.
        let invite = phone.is_offered(&mut world, 1, HOLD);
        let place = "sip:me@192.168.7.7:7777;line=2";
        assert_eq!(invite.start(), format!("INVITE {place} SIP/2.0"));
        // An answer can say it, too.
        phone.replies(&mut world, &invite, "200 OK", HELD);
        world.event();
        let ack = world.got_one(phone.at, "ACK");
        assert_eq!(ack.start(), format!("ACK sip:ben@{BEN_AT} SIP/2.0"));
        world.end(phone.leg, Cause::HungUp);
        let bye = world.got_one(phone.at, "BYE");
        assert_eq!(bye.start(), format!("BYE sip:ben@{BEN_AT} SIP/2.0"));
    }
}

#[test]
fn a_phone_that_wants_our_offer() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let id = phone.offers(&mut world, "");
        accept(&mut world, leg, id, OFFER);
        assert_eq!(world.got_one(at, "200").body(), OFFER);
        world.send(at, &phone.ack(HELD));
        assert_eq!(world.event(), accepted(leg, id, HELD));
        world.send(at, &phone.ack(HELD));
        world.no_event();
        phone.still_talks(&mut world);

        // It does not answer after all.
        let id = phone.offers(&mut world, "");
        accept(&mut world, leg, id, OFFER);
        world.got_one(at, "200");
        world.send(at, &phone.ack(""));
        let why = Rejection::NotAcceptable;
        assert_eq!(world.event(), rejected(leg, id, why));

        // The exchange has nothing to offer.
        let id = phone.offers(&mut world, "");
        reject(&mut world, leg, id);
        world.got_one(at, "488");
        world.send(at, &phone.ack_of_no());
        phone.still_talks(&mut world);
        phone.leaves(&mut world);
    }
}

/// Anna's phone calls and wants our offer.
fn a_late_call() -> (World, Talker) {
    let mut world = World::new();
    let uri = "sip:102@192.168.1.2";
    let contact = format!("Contact: <sip:{ANNA}@{ANNA_AT}>\r\n");
    Phone::anna().signed(&mut world, "INVITE", uri, &format!("<{uri}>"), &contact);
    world.got_one(ANNA_AT, "100");
    let SignalEvent::Called { leg, sdp: None, .. } = world.event() else {
        panic!("no call");
    };
    let sdp = sdp(OFFER);
    world.order(SignalOrder::Answer {
        leg,
        shown: None,
        sdp,
    });
    let ok = world.got_one(ANNA_AT, "200");
    assert_eq!(ok.body(), OFFER);
    (world, Talker::who_called(leg, &ok))
}

#[test]
fn a_caller_who_wants_our_offer() {
    let first = OfferId {
        by: Side::Them,
        n: 0,
    };
    let (mut world, mut phone) = a_late_call();
    let leg = phone.leg;
    world.send(ANNA_AT, &phone.ack(ANSWER));
    let confirmed = SignalEvent::Confirmed { leg };
    world.events(&[confirmed.clone(), accepted(leg, first, ANSWER)]);
    world.send(ANNA_AT, &phone.ack(ANSWER));
    world.no_event();
    phone.still_talks(&mut world);

    let (mut world, phone) = a_late_call();
    world.send(ANNA_AT, &phone.ack(""));
    let why = Rejection::NotAcceptable;
    world.events(&[confirmed, rejected(leg, first, why)]);
    phone.leaves(&mut world);
}

#[test]
fn an_offer_while_the_last_one_has_no_answer() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let id = phone.offers(&mut world, HOLD);
        phone.n += 1;
        let next = phone.invite(OFFER);
        for _ in 0..2 {
            world.send(at, &next);
            assert_eq!(world.got_one(at, "500").header("Retry-After"), "2");
        }
        world.send(at, &phone.ack_of_no());
        world.no_event();
        phone.n -= 1;
        accept(&mut world, leg, id, HELD);
        world.got_one(at, "200");
        world.send(at, &phone.ack(""));
        // Now it could be taken. But the phone has got its no already.
        world.send(at, &next);
        world.got_one(at, "500");
        world.no_event();
        phone.n += 1;
        phone.still_talks(&mut world);
    }
}

#[test]
fn an_offer_with_an_old_number() {
    for (mut world, mut phone) in both() {
        phone.still_talks(&mut world);
        phone.n -= 1;
        world.send(phone.at, &phone.invite(HOLD));
        world.got_one(phone.at, "500");
        // The number is the last one, and still it is another request.
        phone.n += 1;
        world.send(phone.at, &phone.says("INVITE", "another", HOLD));
        world.got_one(phone.at, "500");
        world.no_event();
    }
}

#[test]
fn a_new_offer_shows_that_our_last_answer_arrived() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let id = phone.offers(&mut world, HOLD);
        accept(&mut world, leg, id, HELD);
        world.got_one(at, "200");
        let late_ack = phone.ack("");
        let id = phone.offers(&mut world, OFFER);
        assert_eq!(world.repeats(5.0, at), []);
        world.send(at, &late_ack);
        world.no_event();
        accept(&mut world, leg, id, ANSWER);
        assert_eq!(world.got_one(at, "200").body(), ANSWER);
        world.send(at, &phone.ack(""));
        phone.still_talks(&mut world);
    }
    // The same with the answer that began the call.
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    answer(&mut world, leg);
    let ok = world.got_one(ANNA_AT, "200");
    let mut phone = Talker::who_called(leg, &ok);
    phone.n += 1;
    world.send(ANNA_AT, &phone.invite(HOLD));
    world.got_one(ANNA_AT, "100");
    let (offered, _) = phone.offered(HOLD);
    world.events(&[SignalEvent::Confirmed { leg }, offered]);
}

#[test]
fn an_offer_while_we_wait_for_an_answer_in_the_ack() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let id = phone.offers(&mut world, "");
        accept(&mut world, leg, id, OFFER);
        world.got_one(at, "200");
        phone.n += 1;
        world.send(at, &phone.invite(HOLD));
        world.got_one(at, "500");
        world.no_event();
        phone.n -= 1;
        world.send(at, &phone.ack(HELD));
        assert_eq!(world.event(), accepted(leg, id, HELD));
        phone.n += 1;
        phone.still_talks(&mut world);
    }
}

#[test]
fn a_phone_takes_its_offer_back() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let id = phone.offers(&mut world, HOLD);
        world.send(at, &phone.about_round("CANCEL", ""));
        world.got_all(at, &["200", "487"]);
        let why = Rejection::NoReply;
        assert_eq!(world.event(), rejected(leg, id, why));
        // The exchange has not heard yet.
        accept(&mut world, leg, id, HELD);
        world.nothing_went_out();
        world.send(at, &phone.ack_of_no());
        phone.still_talks(&mut world);

        // Too late, it has the answer.
        let id = phone.offers(&mut world, HOLD);
        accept(&mut world, leg, id, HELD);
        world.got_one(at, "200");
        world.send(at, &phone.about_round("CANCEL", ""));
        world.got_one(at, "200");
        world.send(at, &phone.ack(""));
        world.no_event();
        phone.still_talks(&mut world);
        phone.leaves(&mut world);
    }
}

#[test]
fn a_phone_that_never_confirms_a_round() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let id = phone.offers(&mut world, HOLD);
        accept(&mut world, leg, id, HELD);
        world.got_one(at, "200");
        assert_eq!(world.repeats(31.9, at), each(&OFTEN, "200"));
        world.no_event();
        world.wait(0.1);
        assert_eq!(world.event(), gone(leg, Gone::Lost));
        world.got_one(at, "BYE");
    }
}

#[test]
fn nobody_else_can_change_a_call() {
    for (mut world, mut phone) in both() {
        let elsewhere = "192.168.1.66:5060";
        phone.n += 1;
        world.send(elsewhere, &phone.invite(HOLD));
        world.got_one(elsewhere, "481");
        let invite = phone.is_offered(&mut world, 1, HOLD);
        world.send(elsewhere, &invite.reply("200 OK", "", HELD));
        world.send(
            phone.at,
            &invite.reply("200 OK", "", HELD).replace(";tag=", ";tag=x"),
        );
        world.nothing_went_out();
        world.no_event();
        phone.replies(&mut world, &invite, "200 OK", HELD);
        world.got_one(phone.at, "ACK");
        assert_eq!(world.event(), accepted(phone.leg, ours(1), HELD));
    }
}

// Offers to a phone.

#[test]
fn we_change_the_call() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let invite = phone.is_offered(&mut world, 1, HOLD);
        assert_eq!(invite.header("From"), phone.to);
        assert_eq!(invite.header("To"), phone.from);
        assert_eq!(invite.header("Call-ID"), phone.call);
        let contact = format!("<sip:rusterisk@{OFFICE}>");
        assert_eq!(invite.header("Contact"), contact);
        assert!(invite.all("Expires").is_empty());
        assert_eq!(world.repeats(2.0, at), each(&SELDOM[..2], "INVITE"));
        // Nobody has to come to the phone for this, so it is no news that it "rings".
        phone.replies(&mut world, &invite, "100 Trying", "");
        phone.replies(&mut world, &invite, "180 Ringing", "");
        assert_eq!(world.repeats(5.0, at), []);
        world.no_event();
        phone.replies(&mut world, &invite, "200 OK", HELD);
        assert_eq!(world.event(), accepted(leg, ours(1), HELD));
        let ack = world.got_one(at, "ACK");
        let number = |got: &Got| -> u32 {
            let (number, _) = got.header("CSeq").split_once(' ').unwrap();
            number.parse().unwrap()
        };
        assert_eq!(number(&ack), number(&invite));
        assert_ne!(ack.header("Via"), invite.header("Via"));
        phone.replies(&mut world, &invite, "200 OK", HELD);
        assert_eq!(world.got_one(at, "ACK"), ack);

        // The phone repeats its answer because our ACK was lost, and we are further already.
        let second = phone.is_offered(&mut world, 2, OFFER);
        assert_eq!(number(&second), number(&invite) + 1);
        assert_ne!(second.header("Via"), invite.header("Via"));
        phone.replies(&mut world, &invite, "200 OK", HELD);
        assert_eq!(world.got_one(at, "ACK"), ack);
        world.no_event();
        phone.replies(&mut world, &second, "200 OK", ANSWER);
        world.got_one(at, "ACK");
        assert_eq!(world.event(), accepted(leg, ours(2), ANSWER));

        phone.still_talks(&mut world);
        phone.leaves(&mut world);
    }
}

#[test]
fn a_phone_that_does_not_take_our_offer() {
    for (status, why) in [
        ("488 No", Rejection::NotAcceptable),
        ("415 No", Rejection::NotAcceptable),
        ("302 Elsewhere", Rejection::NotAcceptable),
        ("408 No", Rejection::NoReply),
        // It takes it, and does not say how.
        ("200 OK", Rejection::NotAcceptable),
    ] {
        for (mut world, mut phone) in both() {
            let (leg, at) = (phone.leg, phone.at);
            let invite = phone.is_offered(&mut world, 1, HOLD);
            phone.replies(&mut world, &invite, status, "");
            assert_eq!(world.event(), rejected(leg, ours(1), why));
            let ack = world.got_one(at, "ACK");
            let is_same = ack.header("Via") == invite.header("Via");
            assert_eq!(is_same, status != "200 OK");
            phone.replies(&mut world, &invite, status, "");
            assert_eq!(world.got_one(at, "ACK"), ack);
            // Again when the next round is under way.
            let next = phone.is_offered(&mut world, 2, HOLD);
            phone.replies(&mut world, &invite, status, "");
            assert_eq!(world.got_one(at, "ACK"), ack);
            world.no_event();
            phone.replies(&mut world, &next, "200 OK", HELD);
            world.got_one(at, "ACK");
            assert_eq!(world.event(), accepted(leg, ours(2), HELD));
            phone.still_talks(&mut world);
            phone.leaves(&mut world);
        }
    }
}

#[test]
fn a_phone_that_has_forgotten_the_call() {
    for (mut world, phone) in both() {
        let invite = phone.is_offered(&mut world, 1, HOLD);
        offer(&mut world, phone.leg, 2, HOLD);
        phone.replies(&mut world, &invite, "481 Gone", "");
        assert_eq!(world.event(), gone(phone.leg, Gone::Lost));
        let got = world.got_all(phone.at, &["ACK", "BYE"]);
        phone.replies(&mut world, &got[1], "481 Gone", "");
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

#[test]
fn a_phone_that_does_not_reply_to_our_offer() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let invite = phone.is_offered(&mut world, 1, HOLD);
        offer(&mut world, leg, 2, OFFER);
        assert_eq!(world.repeats(31.9, at), each(&SELDOM, "INVITE"));
        world.no_event();
        world.wait(0.1);
        let why = Rejection::NoReply;
        world.events(&[rejected(leg, ours(1), why), rejected(leg, ours(2), why)]);
        world.nothing_went_out();
        // It wakes up. That must not end the call, and the exchange has decided already.
        phone.replies(&mut world, &invite, "200 OK", HELD);
        world.got_one(at, "ACK");
        world.no_event();
        phone.still_talks(&mut world);
        phone.leaves(&mut world);
    }
}

#[test]
fn a_phone_that_does_not_come_to_an_end_with_our_offer() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let invite = phone.is_offered(&mut world, 1, HOLD);
        phone.replies(&mut world, &invite, "100 Trying", "");
        world.wait(31.9);
        phone.replies(&mut world, &invite, "180 Ringing", "");
        world.no_event();
        world.nothing_went_out();
        world.wait(0.1);
        let why = Rejection::NoReply;
        assert_eq!(world.event(), rejected(leg, ours(1), why));
        let cancel = world.got_one(at, "CANCEL");
        assert_eq!(cancel.header("Via"), invite.header("Via"));
        phone.replies(&mut world, &cancel, "200 OK", "");
        phone.replies(&mut world, &invite, "487 Ended", "");
        world.got_one(at, "ACK");
        world.no_event();
        let next = phone.is_offered(&mut world, 2, HOLD);
        phone.replies(&mut world, &next, "200 OK", HELD);
        world.got_one(at, "ACK");
        assert_eq!(world.event(), accepted(leg, ours(2), HELD));
        phone.still_talks(&mut world);
        phone.leaves(&mut world);
    }
}

#[test]
fn our_offer_waits_until_the_call_has_begun() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    offer(&mut world, leg, 1, HOLD);
    world.nothing_went_out();
    answer(&mut world, leg);
    let ok = world.got_one(ANNA_AT, "200");
    offer(&mut world, leg, 2, OFFER);
    world.nothing_went_out();
    world.no_event();
    world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
    assert_eq!(world.event(), SignalEvent::Confirmed { leg });
    assert_eq!(world.got_one(ANNA_AT, "INVITE").body(), HOLD);
}

#[test]
fn offers_wait_in_order_and_not_too_many() {
    for (mut world, phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let most = u32::try_from(limits::ROUNDS_WAITING).unwrap();
        let body = |n: u32| format!("{HOLD}a=n:{n}\r\n");
        let mut invite = phone.is_offered(&mut world, 0, &body(0));
        for n in 1..=most {
            offer(&mut world, leg, n, &body(n));
        }
        world.no_event();
        offer(&mut world, leg, 99, HOLD);
        let why = Rejection::TooOften;
        assert_eq!(world.event(), rejected(leg, ours(99), why));
        world.nothing_went_out();
        for n in 0..most {
            phone.replies(&mut world, &invite, "200 OK", HELD);
            assert_eq!(world.event(), accepted(leg, ours(n), HELD));
            invite = world.got_all(at, &["ACK", "INVITE"]).remove(1);
            assert_eq!(invite.body(), body(n + 1));
        }
        phone.replies(&mut world, &invite, "200 OK", HELD);
        world.got_one(at, "ACK");
    }
}

#[test]
fn a_hundred_rounds_of_ours_leave_nothing() {
    for (mut world, phone) in both() {
        let mut sizes = Vec::new();
        for n in 0..100 {
            let invite = phone.is_offered(&mut world, n, HOLD);
            phone.replies(&mut world, &invite, "200 OK", HELD);
            world.got_one(phone.at, "ACK");
            assert_eq!(world.event(), accepted(phone.leg, ours(n), HELD));
            sizes.push(size(&world));
        }
        // The last 16 of our ACKs are kept. Some numbers in them have a digit more by now.
        assert!(sizes[99] < sizes[15] + 100, "{sizes:?}");
        // After 32 seconds, the phone does not repeat its answer any more.
        world.wait(32.0);
        let invite = phone.is_offered(&mut world, 100, HOLD);
        phone.replies(&mut world, &invite, "200 OK", HELD);
        assert!(size(&world) < sizes[0] + 100, "{sizes:?}");
    }
}

#[test]
fn an_ack_that_was_lost_some_rounds_ago() {
    for (mut world, phone) in both() {
        let mut rounds = Vec::new();
        for n in 0..4 {
            let invite = phone.is_offered(&mut world, n, HOLD);
            phone.replies(&mut world, &invite, "200 OK", HELD);
            rounds.push((invite, world.got_one(phone.at, "ACK")));
            assert_eq!(world.event(), accepted(phone.leg, ours(n), HELD));
            world.wait(7.9);
        }
        for (invite, ack) in &rounds {
            phone.replies(&mut world, invite, "200 OK", HELD);
            assert_eq!(world.got_one(phone.at, "ACK"), *ack);
        }
        world.no_event();
    }
}

#[test]
fn the_time_of_an_offer_begins_with_the_order() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let first = phone.is_offered(&mut world, 1, HOLD);
        phone.replies(&mut world, &first, "100 Trying", "");
        offer(&mut world, leg, 2, HOLD);
        offer(&mut world, leg, 3, HOLD);
        world.wait(20.0);
        offer(&mut world, leg, 4, OFFER);
        world.wait(10.0);
        phone.replies(&mut world, &first, "200 OK", HELD);
        assert_eq!(world.event(), accepted(leg, ours(1), HELD));
        let second = world.got_all(at, &["ACK", "INVITE"]).remove(1);
        assert_eq!(world.repeats(3.0, at), each(&SELDOM[..2], "INVITE"));
        phone.replies(&mut world, &second, "200 OK", HELD);
        // The time of the third one is over before its turn, and the fourth has 19 seconds left.
        let why = Rejection::NoReply;
        world.events(&[accepted(leg, ours(2), HELD), rejected(leg, ours(3), why)]);
        let fourth = world.got_all(at, &["ACK", "INVITE"]).remove(1);
        assert_eq!(fourth.body(), OFFER);
        assert_eq!(world.repeats(18.9, at), each(&SELDOM[..5], "INVITE"));
        world.no_event();
        world.wait(0.1);
        assert_eq!(world.event(), rejected(leg, ours(4), why));
        phone.still_talks(&mut world);
    }
}

#[test]
fn an_offer_whose_turn_comes_late_has_four_seconds() {
    for rings in [false, true] {
        for (mut world, mut phone) in both() {
            let (leg, at) = (phone.leg, phone.at);
            let first = phone.is_offered(&mut world, 1, HOLD);
            phone.replies(&mut world, &first, "100 Trying", "");
            offer(&mut world, leg, 2, OFFER);
            world.wait(31.0);
            phone.replies(&mut world, &first, "200 OK", HELD);
            assert_eq!(world.event(), accepted(leg, ours(1), HELD));
            let second = world.got_all(at, &["ACK", "INVITE"]).remove(1);
            if rings {
                phone.replies(&mut world, &second, "100 Trying", "");
            }
            let repeats: &[f64] = if rings { &[] } else { &SELDOM[..3] };
            assert_eq!(world.repeats(3.9, at), each(repeats, "INVITE"));
            world.no_event();
            world.wait(0.1);
            let why = Rejection::NoReply;
            assert_eq!(world.event(), rejected(leg, ours(2), why));
            if rings {
                let cancel = world.got_one(at, "CANCEL");
                phone.replies(&mut world, &cancel, "200 OK", "");
            }
            phone.still_talks(&mut world);
        }
    }
}

// Both at once.

#[test]
fn both_sides_offer_at_once() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let invite = phone.is_offered(&mut world, 1, HOLD);
        phone.n += 1;
        let theirs = phone.invite(OFFER);
        for _ in 0..2 {
            world.send(at, &theirs);
            world.got_one(at, "491");
        }
        world.send(at, &phone.ack_of_no());
        world.nothing_went_out();
        world.no_event();
        phone.replies(&mut world, &invite, "491 Pending", "");
        world.got_one(at, "ACK");
        let event = world.event();
        crossed(event, leg, ours(1));
        // Ours is over. The copy of theirs has been late, and the phone has its no.
        world.send(at, &theirs);
        world.got_one(at, "491");
        world.no_event();
        phone.still_talks(&mut world);
        phone.leaves(&mut world);
    }
}

#[test]
fn our_offer_meets_one_that_the_exchange_has_not_seen() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let id = phone.offers(&mut world, HOLD);
        offer(&mut world, leg, 1, OFFER);
        let event = world.event();
        crossed(event, leg, ours(1));
        world.nothing_went_out();
        accept(&mut world, leg, id, HELD);
        world.got_one(at, "200");
        // From here on it can wait. It goes out as soon as the phone has its answer.
        offer(&mut world, leg, 2, OFFER);
        world.nothing_went_out();
        world.no_event();
        world.send(at, &phone.ack(""));
        world.got_one(at, "INVITE");
        world.no_event();
    }
}

#[test]
fn offers_that_wait_for_a_lost_ack_meet_one_of_the_phone() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        let id = phone.offers(&mut world, HOLD);
        accept(&mut world, leg, id, HELD);
        world.got_one(at, "200");
        offer(&mut world, leg, 1, OFFER);
        offer(&mut world, leg, 2, OFFER);
        world.nothing_went_out();
        world.no_event();
        // The phone has its answer, but its ACK is lost, and now it wants something else.
        phone.n += 1;
        world.send(at, &phone.invite(ANSWER));
        world.got_one(at, "100");
        let (offered, id) = phone.offered(ANSWER);
        assert_eq!(world.events.pop_front(), Some(offered));
        let first = world.events.pop_front().unwrap();
        let wait = crossed(first, leg, ours(1));
        let why = Rejection::Crossed { wait };
        assert_eq!(world.event(), rejected(leg, ours(2), why));
        accept(&mut world, leg, id, HELD);
        assert_eq!(world.got_one(at, "200").body(), HELD);
        world.send(at, &phone.ack(""));
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        let invite = phone.is_offered(&mut world, 3, OFFER);
        phone.replies(&mut world, &invite, "200 OK", HELD);
        world.got_one(at, "ACK");
        assert_eq!(world.event(), accepted(leg, ours(3), HELD));
        phone.still_talks(&mut world);
        phone.leaves(&mut world);
    }
    // The same with the answer that began the call.
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "102");
    let leg = caller.leg;
    answer(&mut world, leg);
    let ok = world.got_one(ANNA_AT, "200");
    offer(&mut world, leg, 1, OFFER);
    let mut phone = Talker::who_called(leg, &ok);
    phone.n += 1;
    world.send(ANNA_AT, &phone.invite(HOLD));
    world.got_one(ANNA_AT, "100");
    let last = world.events.pop_back().unwrap();
    crossed(last, leg, ours(1));
    let (offered, _) = phone.offered(HOLD);
    world.events(&[SignalEvent::Confirmed { leg }, offered]);
}

#[test]
fn a_call_that_nobody_has_answered_cannot_change() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    world.event();
    let phone = Talker {
        at: BEN_AT,
        leg,
        from: format!("{};tag=ben", invite.header("To")),
        to: invite.header("From").into(),
        call: invite.header("Call-ID").into(),
        contact: format!("<sip:ben@{BEN_AT}>"),
        n: 1,
        rounds: 0,
    };
    world.send(BEN_AT, &phone.invite(HOLD));
    world.got_one(BEN_AT, "491");
    offer(&mut world, leg, 1, OFFER);
    world.nothing_went_out();
    world.no_event();
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    let sdp = Some(sdp(ANSWER));
    assert_eq!(world.event(), SignalEvent::Answered { leg, sdp });
    world.got_all(BEN_AT, &["ACK", "INVITE"]);
}

#[test]
fn who_named_the_call_waits_longer() {
    // The last two are no "no" to what we offer, so it is worth trying them again as well.
    let codes = ["491 Pending", "500 Trouble", "503 Busy"];
    for ((mut world, phone), (least, most)) in both().into_iter().zip([(0, 2000), (2100, 4000)]) {
        let (leg, at) = (phone.leg, phone.at);
        let mut waits = Vec::new();
        for n in 0..200 {
            let invite = phone.is_offered(&mut world, 3 * n, HOLD);
            // Those behind it would only cross as well.
            offer(&mut world, leg, 3 * n + 1, HOLD);
            offer(&mut world, leg, 3 * n + 2, HOLD);
            phone.replies(&mut world, &invite, codes[n as usize % 3], "");
            world.got_one(at, "ACK");
            let events: Vec<SignalEvent> = world.events.drain(..).collect();
            let wait = crossed(events[0].clone(), leg, ours(3 * n));
            let why = Rejection::Crossed { wait };
            let others = [1, 2].map(|more| rejected(leg, ours(3 * n + more), why));
            assert_eq!(events[1..], others);
            waits.push(wait.as_millis());
        }
        let (shortest, longest) = (waits.iter().min().unwrap(), waits.iter().max().unwrap());
        assert!((least..least + 100).contains(shortest), "{shortest}");
        assert!((most - 100..=most).contains(longest), "{longest}");
    }
}

// The end during a round.

#[test]
fn the_end_while_our_offer_is_out() {
    for status in ["487 Ended", "200 OK"] {
        for (mut world, phone) in both() {
            let (leg, at) = (phone.leg, phone.at);
            let invite = phone.is_offered(&mut world, 1, HOLD);
            offer(&mut world, leg, 2, HOLD);
            world.end(leg, Cause::HungUp);
            let bye = world.got_one(at, "BYE");
            assert_eq!(world.repeats(1.0, at), each(&[0.5], "BYE"));
            phone.replies(&mut world, &invite, status, HELD);
            world.got_one(at, "ACK");
            phone.replies(&mut world, &bye, "200 OK", "");
            world.wait(60.0);
            world.nothing_went_out();
            world.no_event();
            world.no_leg_is_left();
        }
    }
}

#[test]
fn the_end_while_the_offer_of_the_phone_waits() {
    for (mut world, mut phone) in both() {
        let (leg, at) = (phone.leg, phone.at);
        phone.offers(&mut world, HOLD);
        world.end(leg, Cause::Busy);
        let got = world.got_all(at, &["487", "BYE"]);
        world.send(at, &phone.ack_of_no());
        phone.replies(&mut world, &got[1], "200 OK", "");
        phone.n += 1;
        world.send(at, &phone.invite(HOLD));
        world.got_one(at, "481");
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
}

#[test]
fn the_end_before_the_phone_confirms_a_round() {
    // Also when the ACK would bring an answer.
    for (body, answer) in [(HOLD, ""), ("", HELD), ("", "")] {
        for (mut world, mut phone) in both() {
            let (leg, at) = (phone.leg, phone.at);
            let id = phone.offers(&mut world, body);
            accept(&mut world, leg, id, HELD);
            world.got_one(at, "200");
            offer(&mut world, leg, 1, HOLD);
            world.end(leg, Cause::HungUp);
            world.nothing_went_out();
            world.send(at, &phone.ack(answer));
            let bye = world.got_one(at, "BYE");
            phone.replies(&mut world, &bye, "200 OK", "");
            world.wait(60.0);
            world.nothing_went_out();
            world.no_event();
            world.no_leg_is_left();
        }
    }
}

#[test]
fn a_phone_hangs_up_during_a_round() {
    for (mut world, mut phone) in both() {
        let invite = phone.is_offered(&mut world, 1, HOLD);
        offer(&mut world, phone.leg, 2, HOLD);
        world.send(phone.at, &phone.bye());
        world.got_one(phone.at, "200");
        assert_eq!(world.event(), gone(phone.leg, Gone::HungUp));
        assert_eq!(world.repeats(5.0, phone.at), []);
        phone.replies(&mut world, &invite, "487 Ended", "");
        world.got_one(phone.at, "ACK");
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
    for (mut world, mut phone) in both() {
        phone.offers(&mut world, HOLD);
        let ack = phone.ack_of_no();
        world.send(phone.at, &phone.bye());
        world.got_all(phone.at, &["200", "487"]);
        assert_eq!(world.event(), gone(phone.leg, Gone::HungUp));
        world.send(phone.at, &ack);
        world.wait(60.0);
        world.nothing_went_out();
        world.no_leg_is_left();
    }
    // It needs our yes to come to an end with its INVITE, and has hung up already. So there is no BYE.
    for body in [HOLD, ""] {
        for is_lost in [false, true] {
            for (mut world, mut phone) in both() {
                let (leg, at) = (phone.leg, phone.at);
                let id = phone.offers(&mut world, body);
                accept(&mut world, leg, id, OFFER);
                let ok = world.got_one(at, "200");
                let ack = phone.ack(if body.is_empty() { HELD } else { "" });
                world.send(at, &phone.bye());
                world.got_one(at, "200");
                assert_eq!(world.event(), gone(leg, Gone::HungUp));
                if is_lost {
                    assert_eq!(world.repeats(60.0, at), each(&OFTEN, "200"));
                } else {
                    world.wait(0.5);
                    assert_eq!(world.got_one(at, "200"), ok);
                    world.send(at, &ack);
                    world.wait(60.0);
                    world.nothing_went_out();
                }
                world.no_event();
                world.no_leg_is_left();
            }
        }
    }
}

// Limits.

#[test]
fn ten_thousand_refused_offers_leave_nothing() {
    for (mut world, mut phone) in both() {
        let mut before = None;
        for _ in 0..10_000 {
            let id = phone.offers(&mut world, HOLD);
            reject(&mut world, phone.leg, id);
            world.got_one(phone.at, "488");
            world.send(phone.at, &phone.ack_of_no());
            world.wait(0.06);
            // The phone does not sign in again. For its call, that makes no difference.
            let is_other = |event: &SignalEvent| !matches!(event, SignalEvent::Unregistered { .. });
            world.events.retain(is_other);
            let size = size(&world);
            assert_eq!(*before.get_or_insert(size), size);
        }
        world.no_event();
        phone.leaves(&mut world);
    }
}

#[test]
fn a_device_can_ask_twenty_times_a_second() {
    let mut world = World::new();
    let mut talker = Talker::ben(&mut world);
    // The same phone, some requests later.
    let mut ben = Phone::ben();
    ben.n = 100;
    world.wait(1.0);
    for _ in 0..3 {
        // Only what we have let in counts, and for one second.
        world.wait(0.2);
        for n in 0..30 {
            talker.n += 1;
            let request = talker.says("OPTIONS", &format!("o{}", talker.n), "");
            world.send(BEN_AT, &request);
            let is_too_much = n >= limits::REQUESTS_PER_SECOND;
            world.got_one(BEN_AT, if is_too_much { "500" } else { "200" });
        }
        world.wait(0.9);
        talker.n += 1;
        world.send(BEN_AT, &talker.invite(HOLD));
        world.got_one(BEN_AT, "500");
        let to = format!("<sip:{BEN}@192.168.1.2>");
        ben.signed(&mut world, "REGISTER", "sip:192.168.1.2", &to, "");
        world.got_one(BEN_AT, "500");
        ben.invite(&mut world, "102");
        world.got_one(BEN_AT, "500");
        world.no_event();
    }
    // Help can be called at any time, and nobody else has to wait.
    ben.invite(&mut world, "000");
    world.got_one(BEN_AT, "100");
    let SignalEvent::Called { leg: help, .. } = world.event() else {
        panic!("no call");
    };
    assert_eq!(help.lane, Lane::Emergency);
    Caller::calls(&mut world, "102");
    // Nor does it have to wait to hang up.
    world.send(BEN_AT, &talker.bye());
    world.got_one(BEN_AT, "200");
    assert_eq!(world.event(), gone(talker.leg, Gone::HungUp));
}

#[test]
fn ordinary_requests_take_no_room_from_a_call_for_help() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    let mut calls = Vec::new();
    for number in ["102", "000"] {
        anna.invite(&mut world, number);
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Called { leg, .. } = world.event() else {
            panic!("no call");
        };
        answer(&mut world, leg);
        let ok = world.got_one(ANNA_AT, "200");
        let talker = Talker::who_called(leg, &ok);
        world.send(ANNA_AT, &talker.ack(""));
        assert_eq!(world.event(), SignalEvent::Confirmed { leg });
        calls.push(talker);
    }
    let mut help = calls.remove(1);
    let mut ordinary = calls.remove(0);
    assert_eq!(help.leg.lane, Lane::Emergency);
    world.wait(1.0);
    let ask = |world: &mut World, talker: &mut Talker, code: &str| {
        talker.n += 1;
        let branch = format!("{:?}{}", talker.leg.lane, talker.n);
        world.send(ANNA_AT, &talker.says("OPTIONS", &branch, ""));
        world.got_one(ANNA_AT, code);
    };
    for _ in 0..limits::REQUESTS_PER_SECOND {
        ask(&mut world, &mut ordinary, "200");
    }
    ask(&mut world, &mut ordinary, "500");
    // It holds the call for help, and that gets its answer.
    let id = help.offers(&mut world, HOLD);
    accept(&mut world, help.leg, id, HELD);
    assert_eq!(world.got_one(ANNA_AT, "200").body(), HELD);
    world.send(ANNA_AT, &help.ack(""));
    world.no_event();
    // That has a limit, too, and its own.
    for _ in 1..limits::REQUESTS_PER_SECOND {
        ask(&mut world, &mut help, "200");
    }
    ask(&mut world, &mut help, "500");
    world.wait(1.0);
    ask(&mut world, &mut help, "200");
    ask(&mut world, &mut ordinary, "200");
}

#[test]
fn a_device_can_call_for_help_twenty_times_a_second() {
    let mut world = World::new();
    let (caller, ok) = Caller::talks_to(&mut world, "000");
    let mut talker = Talker::who_called(caller.leg, &ok);
    let mut anna = caller.phone;
    world.wait(1.0);
    for n in 0..30 {
        anna.invite(&mut world, "000");
        if n < limits::EMERGENCY_DIALS_PER_SECOND {
            world.got_one(ANNA_AT, "100");
            let SignalEvent::Called { leg, .. } = world.event() else {
                panic!("no call");
            };
            // Only a few have room at once.
            world.end(leg, Cause::NoTrunk);
            world.got_one(ANNA_AT, "503");
        } else {
            let no = world.got_one(ANNA_AT, "503");
            assert!(no.all("Retry-After").is_empty());
        }
    }
    let in_vain = |world: &mut World| match world.event() {
        SignalEvent::InVain { count, .. } => count,
        other => panic!("{other:?}"),
    };
    assert_eq!(in_vain(&mut world), 1);
    // That takes no room from the call that she has, from her other calls, or from anybody else.
    let id = talker.offers(&mut world, HOLD);
    accept(&mut world, talker.leg, id, HELD);
    world.got_one(ANNA_AT, "200");
    world.send(ANNA_AT, &talker.ack(""));
    anna.invite(&mut world, "102");
    world.got_one(ANNA_AT, "100");
    world.event();
    Phone::ben().invite(&mut world, "000");
    world.got_one(BEN_AT, "100");
    world.event();
    world.wait(1.0);
    // The others of the thirty.
    assert_eq!(in_vain(&mut world), 9);
    // Her phone has not said that it got those.
    world.packets.clear();
    anna.invite(&mut world, "000");
    world.got_one(ANNA_AT, "100");
    world.event();
}

/// Whoever is removed during a call for help goes on with it, and cannot do anything else.
#[test]
fn a_removed_device_keeps_its_call_for_help_and_its_limits() {
    let mut world = World::new();
    let (caller, ok) = Caller::talks_to(&mut world, "000");
    let mut help = Talker::who_called(caller.leg, &ok);
    let new_site = |world: &mut World, devices: &[(&str, &str)]| {
        world.act(|sip, now, out| sip.site(now, site(devices), out));
        world.no_event();
        world.nothing_went_out();
    };
    let holds = |world: &mut World, help: &mut Talker| {
        let id = help.offers(world, HOLD);
        accept(world, help.leg, id, HELD);
        assert_eq!(world.got_one(ANNA_AT, "200").body(), HELD);
        world.send(ANNA_AT, &help.ack(""));
        world.no_event();
    };
    let asks = |world: &mut World, help: &mut Talker, code: &str| {
        help.n += 1;
        world.send(ANNA_AT, &help.says("OPTIONS", &format!("o{}", help.n), ""));
        world.got_one(ANNA_AT, code);
    };
    world.wait(1.0);
    new_site(&mut world, &[(BEN, "ben's")]);
    holds(&mut world, &mut help);
    for _ in 1..limits::REQUESTS_PER_SECOND {
        asks(&mut world, &mut help, "200");
    }
    for _ in 0..1000 {
        asks(&mut world, &mut help, "500");
    }
    // To come back gives it no new room, and nor does leaving again.
    new_site(&mut world, &[(ANNA, "a new one"), (BEN, "ben's")]);
    asks(&mut world, &mut help, "500");
    new_site(&mut world, &[(BEN, "ben's")]);
    asks(&mut world, &mut help, "500");
    world.wait(1.0);
    holds(&mut world, &mut help);

    world.send(ANNA_AT, &help.bye());
    world.got_one(ANNA_AT, "200");
    assert_eq!(world.event(), gone(help.leg, Gone::HungUp));
    world.wait(limits::ENDED_TIME.as_secs_f64() + 1.0);
    world.no_leg_is_left();
    // Now nothing is known of it any more.
    let anna = DeviceId::parse(ANNA).unwrap();
    for wish in [Wish::Ordinary, Wish::InCallForHelp] {
        assert!(!world.sip.auth.may_ask(world.now, &anna, wish));
    }
}

#[test]
fn a_leg_with_everything_that_can_wait_keeps_to_its_budget() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    for n in 0..10 {
        let ok = invite.reply("200 OK", &n.to_string(), ANSWER);
        let ok = ok.replacen("Contact", &format!("{}Contact", long_routes()), 1);
        world.send(BEN_AT, &ok);
    }
    world.packets.clear();
    for n in 100..120 {
        offer(&mut world, leg, n, HOLD);
        let invite = world.got_one(BEN_AT, "INVITE");
        world.send(BEN_AT, &invite.reply("200 OK", "", HELD));
        world.got_one(BEN_AT, "ACK");
    }
    let long = "x".repeat(limits::SDP_BYTES);
    for n in 0..=limits::ROUNDS_WAITING {
        offer(&mut world, leg, n.try_into().unwrap(), &long);
    }
    let size = size(&world);
    let expected = limits::ROUNDS_WAITING * limits::SDP_BYTES..=limits::LEG_BYTES;
    assert!(expected.contains(&size), "{size}");
}

#[test]
fn what_is_left_of_a_call_with_rounds_is_small() {
    let long = "x".repeat(limits::SDP_BYTES);
    for (mut world, phone) in both() {
        for n in 0..=limits::ROUNDS_WAITING {
            offer(&mut world, phone.leg, n.try_into().unwrap(), &long);
        }
        world.end(phone.leg, Cause::HungUp);
        assert!(size(&world) <= limits::ENDED_BYTES);
    }
    for (mut world, mut phone) in both() {
        phone.offers(&mut world, &long[..4000]);
        world.end(phone.leg, Cause::HungUp);
        assert!(size(&world) <= limits::ENDED_BYTES);
    }
}
