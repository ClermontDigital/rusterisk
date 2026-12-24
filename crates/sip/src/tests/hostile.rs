//! Chance plays a phone, and the exchange, too.

use std::collections::BTreeSet;

use proptest::prelude::*;

use super::*;

/// Calls in every state, and every message that a phone has said or could say next.
struct Office {
    world: World,
    anna: Phone,
    ben: ContactId,
    said: Vec<(&'static str, String)>,
    /// Those that nobody has ended yet.
    open: BTreeSet<LegId>,
    dead: BTreeSet<LegId>,
    made: u64,
}

impl Office {
    fn new() -> Self {
        let mut world = World::new();
        let ben = Phone::ben().register(&mut world);
        let mut anna = Phone::anna();
        anna.register(&mut world);
        Self {
            world,
            anna,
            ben,
            said: Vec::new(),
            open: BTreeSet::new(),
            dead: BTreeSet::new(),
            made: 0,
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
        call(&mut self.world, leg, self.ben);
        self.look();
    }

    /// Only the newest ones, or the old ones would hide them.
    fn say(&mut self, from: &'static str, message: String) {
        self.said.push((from, message));
        if self.said.len() > 60 {
            self.said.remove(0);
        }
    }

    /// Checks everything that has come out, and thinks of what phones could say to it.
    fn look(&mut self) {
        for event in std::mem::take(&mut self.world.events) {
            match event {
                SignalEvent::Called { leg, .. } => assert!(self.open.insert(leg)),
                SignalEvent::Gone { leg, .. } | SignalEvent::Refused { leg, .. } => {
                    assert!(self.open.remove(&leg), "{leg:?} ended twice");
                    self.dead.insert(leg);
                }
                SignalEvent::Rings { leg, .. }
                | SignalEvent::Answered { leg, .. }
                | SignalEvent::Confirmed { leg } => assert!(self.open.contains(&leg)),
                SignalEvent::Registered { .. } | SignalEvent::Unregistered { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        for (to, got) in std::mem::take(&mut self.world.packets) {
            got.body();
            let at = [ANNA_AT, BEN_AT].into_iter().find(|at| path(at) == to);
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
                    ] {
                        self.say(at, got.reply(status, tag, ANSWER));
                    }
                }
                "CANCEL" | "BYE" => self.say(at, got.reply("200 OK", "", "")),
                "ACK" => {
                    let text = got.text.replace("ACK", "BYE").replace(OFFICE, at);
                    let text = text.replace("From: ", "Swap: ").replace("To: ", "From: ");
                    self.say(at, text.replace("Swap: ", "To: "));
                }
                "180" | "200" | "486" | "480" if got.header("CSeq").ends_with("INVITE") => {
                    let number = got.header("CSeq").split(' ').next().unwrap();
                    for method in ["ACK", "BYE", "INVITE", "CANCEL"] {
                        let (via, from, to) =
                            (got.header("Via"), got.header("From"), got.header("To"));
                        let call = got.header("Call-ID");
                        self.say(
                            at,
                            format!(
                                "{method} sip:a@b SIP/2.0\r\nVia: {via}\r\nFrom: {from}\r\n\
                                 To: {to}\r\nCall-ID: {call}\r\nCSeq: {number} {method}\r\n\r\n"
                            ),
                        );
                    }
                }
                _ => {}
            }
        }
        for leg in &self.dead {
            assert!(!self.open.contains(leg));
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
                self.world.order(SignalOrder::Answer { leg, sdp });
            }
            (8, Some(leg)) => {
                self.world.end(leg, Cause::HungUp);
                if self.open.remove(&leg) {
                    self.dead.insert(leg);
                }
                // It must not say anything about its own end.
                assert!(self.world.events.is_empty());
            }
            (_, _) => self.wait([0.1, 0.5, 5.0, 33.0][which % 4]),
        }
        self.look();
    }

    fn wait(&mut self, seconds: f64) {
        self.world.wait(seconds);
        self.look();
    }

    /// After the end of all calls, nothing is left of them.
    fn close(mut self) {
        for leg in std::mem::take(&mut self.open) {
            self.world.end(leg, Cause::HungUp);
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
        steps in proptest::collection::vec((0..10u8, any::<usize>()), 1..120),
    ) {
        let mut office = Office::new();
        for (what, which) in steps {
            office.do_something(what, which);
        }
        office.close();
    }

    #[test]
    fn damaged_messages_in_the_middle_of_calls(
        steps in proptest::collection::vec((0..8u8, any::<usize>(), damage()), 1..60),
    ) {
        let mut office = Office::new();
        office.anna_dials();
        office.ben_is_called();
        for (what, which, (place, length, instead)) in steps {
            let (from, message) = office.said[which % office.said.len()].clone();
            let mut bytes = message.into_bytes();
            let start = place % bytes.len();
            let end = (start + length).min(bytes.len());
            bytes.splice(start..end, instead);
            office.world.act(|sip, now, out| sip.received(now, path(from), &bytes, out));
            // A reply repeats what the phone said, with the damage in it.
            let is_reply = |got: &Got| got.text.starts_with("SIP/2.0 ");
            office.world.packets.retain(|(_, got)| !is_reply(got));
            office.look();
            office.do_something(what, which);
        }
        office.close();
    }
}
