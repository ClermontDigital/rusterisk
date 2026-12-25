//! Chance plays a phone, a provider, and the exchange, too.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use types::{OfferId, Rejection, Side, limits};

use super::{
    lines::{PROVIDER, call_out, changes, help, line, mobile, urgent},
    *,
};

/// Calls in every state, and every message that a phone has said or could say next.
struct Office {
    world: World,
    anna: Phone,
    ben: Phone,
    bens_contact: ContactId,
    /// When the two have signed in for the last time.
    signed_in: Duration,
    said: Vec<(&'static str, String)>,
    /// Those that nobody has ended yet.
    open: BTreeSet<LegId>,
    dead: BTreeSet<LegId>,
    /// The rounds of which nobody knows yet how they end.
    rounds: BTreeMap<(LegId, OfferId), Next>,
    /// The calls that a phone wants to give away, and since when.
    transfers: BTreeMap<LegId, Duration>,
    made: u64,
    /// The number of the last new request of a phone in a call.
    number: u32,
    /// How a phone names the last call that it has said something about: its name, our tag, and its
    /// own.
    other: Option<(String, Option<String>, Option<String>)>,
    has_line: bool,
}

/// What has to happen in a round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// The exchange says yes or no to a phone. With `is_late`, its yes is an offer of its own.
    Decision { is_late: bool },
    /// The phone says what it answers to our offer.
    Answer,
}

impl Office {
    fn new() -> Self {
        let mut world = World::with(lines::with(vec![line()]));
        let mut ben = Phone::ben();
        let bens_contact = ben.register(&mut world);
        let mut anna = Phone::anna();
        anna.register(&mut world);
        Self {
            signed_in: world.now,
            world,
            anna,
            ben,
            bens_contact,
            said: Vec::new(),
            open: BTreeSet::new(),
            dead: BTreeSet::new(),
            rounds: BTreeMap::new(),
            transfers: BTreeMap::new(),
            made: 0,
            number: 1000,
            other: None,
            has_line: true,
        }
    }

    fn anna_dials(&mut self) {
        let invite = self.anna.invite(&mut self.world, "102");
        self.say(ANNA_AT, invite);
        self.look();
    }

    fn ben_is_called(&mut self) {
        self.made += 1;
        let leg = leg(self.made);
        self.open.insert(leg);
        call(&mut self.world, leg, self.bens_contact);
        self.look();
    }

    fn a_line_is_called(&mut self, is_for_help: bool) {
        self.made += 1;
        let (leg, number) = match is_for_help {
            true => (urgent(self.made), help("000")),
            false => (leg(self.made), mobile()),
        };
        self.open.insert(leg);
        call_out(&mut self.world, leg, 1, number);
        self.look();
    }

    /// The line goes from the site, or comes back.
    fn the_site_changes(&mut self) {
        self.has_line = !self.has_line;
        let lines = self.has_line.then(line).into_iter().collect();
        changes(&mut self.world, lines);
        self.look();
    }

    /// Only the newest ones, or the old ones would hide them.
    fn say(&mut self, from: &'static str, message: String) {
        self.said.push((from, message));
        if self.said.len() > 100 {
            self.said.remove(0);
        }
    }

    /// Checks everything that has come out, and thinks of what phones could say to it.
    fn look(&mut self) {
        for event in std::mem::take(&mut self.world.events) {
            match event {
                SignalEvent::Called { leg, sdp, .. } => {
                    assert!(self.open.insert(leg));
                    if sdp.is_none() {
                        let (by, n) = (Side::Them, 0);
                        self.rounds.insert((leg, OfferId { by, n }), Next::Answer);
                    }
                }
                SignalEvent::Gone { leg, .. } | SignalEvent::Refused { leg, .. } => {
                    assert!(self.open.contains(&leg), "{leg:?} ended twice");
                    self.is_dead(leg);
                }
                SignalEvent::Offered { leg, id, sdp } => {
                    assert!(self.open.contains(&leg));
                    let is_late = sdp.is_none();
                    let next = Next::Decision { is_late };
                    let known = self.rounds.insert((leg, id), next);
                    assert_eq!(known, None, "{id:?} began twice");
                }
                SignalEvent::Accepted { leg, id, .. } | SignalEvent::Rejected { leg, id, .. } => {
                    let known = self.rounds.remove(&(leg, id));
                    assert!(known.is_some(), "{id:?} of {leg:?} ended twice");
                }
                SignalEvent::Rings { leg, .. }
                | SignalEvent::Answered { leg, .. }
                | SignalEvent::Confirmed { leg } => assert!(self.open.contains(&leg)),
                SignalEvent::Transfer { leg, joining, .. } => {
                    assert!(self.open.contains(&leg) && leg.lane == Lane::Ordinary);
                    assert!(joining.is_none_or(|other| other != leg && self.open.contains(&other)));
                    // One at a time, but nobody waits for us for ever.
                    let last = self.transfers.insert(leg, self.world.now);
                    let time = limits::TRANSFER_REPLY_WITHIN;
                    assert!(last.is_none_or(|last| self.world.now >= last + time));
                }
                SignalEvent::Registered { .. } | SignalEvent::Unregistered { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        for (to, got) in std::mem::take(&mut self.world.packets) {
            got.body();
            // Damage to `Via` can make it another port of the same phone.
            let mut phones = [ANNA_AT, BEN_AT, PROVIDER].into_iter();
            let at = phones.find(|at| path(at).sender() == to.sender());
            let at = at.unwrap_or_else(|| panic!("sent to a stranger: {}", got.text));
            assert!(got.all("Evil").is_empty());
            match got.what() {
                "INVITE" => {
                    for (status, tag) in [
                        ("180 Ringing", "ben"),
                        ("183 Progress", "eva"),
                        ("200 OK", "ben"),
                        ("200 OK", "eva"),
                        ("486 Busy", "ben"),
                        ("487 Ended", "ben"),
                        ("491 Pending", "ben"),
                        ("481 Gone", "ben"),
                    ] {
                        self.say(at, got.reply(status, tag, ANSWER));
                    }
                }
                "CANCEL" | "BYE" => self.say(at, got.reply("200 OK", "", "")),
                "NOTIFY" => {
                    self.say(at, got.reply("200 OK", "", ""));
                    self.say(at, got.reply("481 Gone", "", ""));
                }
                "ACK" => {
                    let text = got.text.replace("ACK", "BYE").replace(OFFICE, at);
                    let text = text.replace("From: ", "Swap: ").replace("To: ", "From: ");
                    self.say(at, text.replace("Swap: ", "To: "));
                    let (from, to) = (got.header("To"), got.header("From"));
                    self.say_something_new(at, &got, from, to);
                }
                "180" | "200" | "486" | "480" | "488" | "491"
                    if got.header("CSeq").ends_with("INVITE") =>
                {
                    let number = got.header("CSeq").split(' ').next().unwrap();
                    let (from, to) = (got.header("From"), got.header("To"));
                    // Damage can have made several of one.
                    let (via, call) = (got.all("Via").join(","), got.header("Call-ID"));
                    for (method, body) in [
                        ("ACK", ""),
                        ("ACK", ANSWER),
                        ("BYE", ""),
                        ("INVITE", ""),
                        ("CANCEL", ""),
                    ] {
                        let rest = with_body(body);
                        self.say(
                            at,
                            format!(
                                "{method} sip:a@b SIP/2.0\r\nVia: {via}\r\nFrom: {from}\r\n\
                                 To: {to}\r\nCall-ID: {call}\r\nCSeq: {number} {method}\r\n{rest}"
                            ),
                        );
                    }
                    self.say_something_new(at, &got, from, to);
                }
                _ => {}
            }
        }
        for leg in &self.dead {
            assert!(!self.open.contains(leg));
        }
    }

    /// A new offer, or the wish for one, in the call that `got` belongs to.
    fn say_something_new(&mut self, at: &'static str, got: &Got, from: &str, to: &str) {
        let call = got.header("Call-ID");
        let via = at.rsplit('/').next().unwrap();
        for body in [OFFER, ""] {
            self.number += 1;
            let (number, rest) = (self.number, with_body(body));
            self.say(
                at,
                format!(
                    "INVITE sip:a@b SIP/2.0\r\nVia: SIP/2.0/UDP {via};branch=z9hG4bK{number}\r\n\
                     From: {from}\r\nTo: {to}\r\nCall-ID: {call}\r\nCSeq: {number} INVITE\r\n\
                     {rest}"
                ),
            );
        }
        self.say_that_somebody_else_takes_it(at, got, from, to);
    }

    /// To give this call away, or to join it with one that somebody has said something about.
    fn say_that_somebody_else_takes_it(
        &mut self,
        at: &'static str,
        got: &Got,
        from: &str,
        to: &str,
    ) {
        let phone = match at {
            ANNA_AT => &mut self.anna,
            _ => &mut self.ben,
        };
        let call = got.header("Call-ID");
        let tag = |of: &str| of.split_once(";tag=").map(|(_, tag)| tag.to_owned());
        let own = (call.to_owned(), tag(to), tag(from));
        let mut joins = vec![String::new()];
        if let Some((call, Some(ours), Some(theirs))) = self.other.replace(own) {
            let call = call.replace('@', "%40");
            joins.push(format!("?Replaces={call};to-tag={ours};from-tag={theirs}"));
        }
        let mut said = Vec::new();
        for other in joins {
            self.number += 1;
            let number = self.number;
            let signed = phone.authorization("REFER", "sip:a@b");
            said.push(format!(
                "REFER sip:a@b SIP/2.0\r\nVia: SIP/2.0/UDP {at};branch=z9hG4bK{number}\r\n\
                 From: {from}\r\nTo: {to}\r\nCall-ID: {call}\r\nCSeq: {number} REFER\r\n\
                 Refer-To: <sip:103@b{other}>\r\n{signed}Content-Length: 0\r\n\r\n",
                at = at.rsplit('/').next().unwrap(),
            ));
        }
        for refer in said {
            self.say(at, refer);
        }
    }

    /// The exchange says yes or no to one of those. After a yes, the leg ends.
    fn give_away(&mut self, which: usize) {
        let mut legs = self.transfers.keys().copied();
        let Some(leg) = legs.nth(which / 2 % self.transfers.len().max(1)) else {
            return;
        };
        self.transfers.remove(&leg);
        let is_yes = which.is_multiple_of(2);
        let result = is_yes.then_some(()).ok_or(Cause::NotFound);
        self.world
            .order(SignalOrder::TransferResult { leg, result });
        self.look();
        if is_yes && self.open.contains(&leg) {
            self.world.end(leg, Cause::HungUp);
            self.is_dead(leg);
        }
    }

    fn is_dead(&mut self, leg: LegId) {
        self.open.remove(&leg);
        self.dead.insert(leg);
        self.rounds.retain(|(of, _), _| *of != leg);
        self.transfers.remove(&leg);
    }

    /// The exchange says something about one of the rounds that the phones have begun.
    fn decide(&mut self, which: usize, is_yes: bool) {
        let mut open = Vec::new();
        for (round, next) in &self.rounds {
            if let Next::Decision { is_late } = *next {
                open.push((*round, is_late));
            }
        }
        let Some(&((leg, id), is_late)) = open.get(which % open.len().max(1)) else {
            return;
        };
        self.rounds.remove(&(leg, id));
        if is_yes {
            let sdp = sdp(ANSWER);
            self.world.order(SignalOrder::Accept { leg, id, sdp });
        } else {
            let why = Rejection::NotAcceptable;
            self.world.order(SignalOrder::Reject { leg, id, why });
        }
        if is_yes && is_late {
            self.rounds.insert((leg, id), Next::Answer);
        }
    }

    fn some_leg(&self, which: usize) -> Option<LegId> {
        let mut legs = self.open.iter().chain(&self.dead);
        legs.nth(which % (self.open.len() + self.dead.len()).max(1))
            .copied()
    }

    fn do_something(&mut self, what: u8, which: usize) {
        let said = self.said.get(which % self.said.len().max(1)).cloned();
        match (what, self.some_leg(which)) {
            (0, _) => self.anna_dials(),
            (1, _) => self.ben_is_called(),
            (2..6, _) => {
                if let Some((from, message)) = said {
                    self.world.send(from, &message);
                }
            }
            (6, Some(leg)) => self.world.order(SignalOrder::Progress { leg, early: None }),
            (7, Some(leg)) => {
                let sdp = sdp(ANSWER);
                self.world.order(SignalOrder::Answer {
                    leg,
                    shown: None,
                    sdp,
                });
            }
            (8, Some(leg)) => {
                self.made += 1;
                let (by, n) = (Side::Us, u32::try_from(self.made).unwrap());
                let (id, sdp) = (OfferId { by, n }, sdp(OFFER));
                if self.open.contains(&leg) {
                    self.rounds.insert((leg, id), Next::Answer);
                }
                self.world.order(SignalOrder::Offer { leg, id, sdp });
            }
            (9, _) => self.decide(which, true),
            (10, _) => self.decide(which, false),
            (11, Some(leg)) => {
                self.world.end(leg, Cause::HungUp);
                self.is_dead(leg);
                // It must not say anything about its own end.
                assert!(self.world.events.is_empty());
            }
            (13, _) => self.a_line_is_called(which.is_multiple_of(2)),
            (14, _) => self.the_site_changes(),
            (15 | 16, _) => self.give_away(which),
            (_, _) => self.wait([0.1, 0.5, 5.0, 33.0][which % 4]),
        }
        self.look();
    }

    fn wait(&mut self, seconds: f64) {
        self.world.wait(seconds);
        self.look();
        if self.world.now > self.signed_in + Duration::from_secs(200) {
            self.sign_in_again();
        }
    }

    fn sign_in_again(&mut self) {
        self.signed_in = self.world.now;
        for phone in [&mut self.anna, &mut self.ben] {
            // The old challenge will soon be too old.
            phone.nonce.clear();
            phone.register(&mut self.world);
        }
    }

    /// After the end of all calls, nothing is left of them.
    fn close(mut self) {
        for leg in self.open.clone() {
            self.world.end(leg, Cause::HungUp);
            self.is_dead(leg);
        }
        self.wait(200.0);
        self.world.no_leg_is_left();
        self.world.wait(1000.0);
        self.world.nothing_went_out();
    }
}

/// Damage to a message: where, how much of it goes, and what comes there instead.
fn damage() -> impl Strategy<Value = (usize, usize, Vec<u8>)> {
    let instead = prop_oneof![
        Just(b"\r\n".to_vec()),
        Just(b"\r\nEvil: yes\r\n".to_vec()),
        Just(b"\"".to_vec()),
        Just(b"<".to_vec()),
        Just(b";tag=ben".to_vec()),
        Just(b"99999999999999999999".to_vec()),
        proptest::collection::vec(any::<u8>(), 0..6),
    ];
    (any::<usize>(), 0..12usize, instead)
}

#[test]
fn a_short_request_gets_no_long_reply() {
    let mut world = World::new();
    let request = "OPTIONS sip:a SIP/2.0\r\nv:SIP/2.0/UDP a\r\nf:<sip:a>\r\nt:<sip:a>\r\ni:1\r\n\
                   CSeq:1 OPTIONS\r\n";
    world.send(ANNA_AT, &format!("{request}\r\n"));
    world.nothing_went_out();
    world.send(ANNA_AT, &format!("{request}x:{}\r\n\r\n", "y".repeat(200)));
    world.got_one(ANNA_AT, "200");
}

/// Only the first `Via` is ours to judge. The others go back as they came, and stay in their line.
#[test]
fn whatever_is_in_the_other_vias_goes_back() {
    let options = |via: &str| {
        let mut world = World::new();
        let request = format!(
            "OPTIONS sip:a SIP/2.0\r\nv:SIP/2.0/UDP a\r\nv:{via}\r\nf:<sip:a>\r\nt:<sip:a>\r\n\
             i:1\r\nCSeq:1 OPTIONS\r\nx:{}\r\n\r\n",
            "y".repeat(200)
        );
        world.send(ANNA_AT, &request);
        let got = world.got_one(ANNA_AT, "200");
        assert!(got.text.len() <= 2 * request.len(), "{}", got.text);
        got
    };
    let names = |got: &Got| {
        let lines = got.text.split("\r\n");
        let names = lines.map(|line| line.split(": ").next().unwrap().to_owned());
        names.collect::<Vec<_>>()
    };
    let usual = names(&options("SIP/2.0/UDP b;branch=z9hG4bK2"));
    for via in [
        "\u{10}?_s12",
        "f(\u{12}#nch=z9hG4bK1010",
        "\0\u{b}\u{c}\u{1b}[2J\u{7f}",
        // Ends of lines, but not in SIP.
        "a\u{85}Evil: yes\u{2028}Evil: yes",
        "Evil: yes",
        "a\r\n Evil: yes",
    ] {
        let got = options(via);
        assert_eq!(got.all("Via")[1..], [via.replace("\r\n", "")]);
        assert_eq!(names(&got), usual, "{via:?}");
    }
}

proptest! {
    #[test]
    fn a_stranger_gets_at_most_twice_what_they_sent(
        method in prop_oneof![
            Just("REGISTER"), Just("INVITE"), Just("OPTIONS"), Just("BYE"), Just("SUBSCRIBE"),
        ],
        vias in 1..14usize,
        name in proptest::collection::vec(any::<u8>(), 0..200),
        more in 0..40usize,
        damages in proptest::collection::vec(damage(), 0..3),
    ) {
        let vias = vec!["SIP/2.0/UDP a"; vias].join(",");
        let mut request = format!("{method} sip:a SIP/2.0\r\nv:{vias}\r\nf:").into_bytes();
        request.extend(name);
        let more = "x:y\r\n".repeat(more);
        let rest = format!("<sip:a>\r\nt:<sip:a>\r\ni:1\r\nCSeq:1 {method}\r\n{more}\r\n");
        request.extend(rest.into_bytes());
        for (place, length, instead) in damages {
            let start = place % request.len();
            let end = (start + length).min(request.len());
            request.splice(start..end, instead);
        }
        let mut world = World::new();
        world.act(|sip, now, out| sip.received(now, path(ANNA_AT), &request, out));
        let replies = world.packets.iter().map(|(_, got)| got.text.len());
        prop_assert!(replies.sum::<usize>() <= 2 * request.len());
        prop_assert!(world.packets.len() <= 1);
    }

    #[test]
    fn anything_in_any_order(
        steps in proptest::collection::vec((0..17u8, any::<usize>()), 1..120),
    ) {
        let mut office = Office::new();
        for (what, which) in steps {
            office.do_something(what, which);
        }
        office.close();
    }

    #[test]
    fn damaged_messages_in_the_middle_of_calls(
        steps in proptest::collection::vec((0..11u8, any::<usize>(), damage()), 1..60),
    ) {
        let mut office = Office::new();
        office.anna_dials();
        office.ben_is_called();
        office.a_line_is_called(true);
        for (what, which, (place, length, instead)) in steps {
            let (from, message) = office.said[which % office.said.len()].clone();
            let mut bytes = message.into_bytes();
            let start = place % bytes.len();
            let end = (start + length).min(bytes.len());
            bytes.splice(start..end, instead);
            office.world.act(|sip, now, out| sip.received(now, path(from), &bytes, out));
            // A reply repeats what the phone said, with the damage in it.
            let is_reply = |got: &Got| got.text.starts_with("SIP/2.0 ");
            office.world.packets.retain(|(_, got)| {
                assert!(got.all("Evil").is_empty(), "{}", got.text);
                !is_reply(got)
            });
            office.look();
            office.do_something(what, which);
        }
        office.close();
    }
}
