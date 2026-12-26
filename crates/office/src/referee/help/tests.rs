use link::Tried;
use types::{
    Destination, DeviceId, FullNumber, Lane, Maker, OfferId, Refusal, Rejection, Repeatable, Sdp,
    Shown, Side, ToSend, TrunkId,
};

use super::*;

const MILLISECOND: Duration = Duration::from_millis(1);
const SECOND: Duration = Duration::from_secs(1);

fn leg(n: u64) -> LegId {
    LegId {
        maker: Maker::Signalling,
        lane: Lane::Emergency,
        n,
    }
}

fn on_a_line(n: u64) -> LegId {
    let maker = Maker::Exchange;
    LegId { maker, ..leg(n) }
}

fn record(n: u64) -> RecordId {
    RecordId::generate(&mut Repeatable::new(n))
}

fn phone(n: u64) -> Caller {
    Caller::Device(DeviceId::parse(&format!("d{n:016x}")).unwrap())
}

fn stranger() -> Caller {
    Caller::Stranger(WayIn::LocalNetwork)
}

/// The parts as they should be, unless a test leaves something out or says something else.
#[derive(Default)]
struct World {
    help: Help,
    now: Duration,
    /// Where the next call comes from: the last part of the address.
    place: u8,
    /// What was dialled last.
    number: &'static str,
    fouls: Vec<String>,
}

impl World {
    fn wait(&mut self, time: Duration) {
        self.look();
        self.now += time;
        self.look();
    }

    fn look(&mut self) {
        self.fouls.append(&mut self.help.look(self.now));
    }

    fn hears(&mut self, event: &SignalEvent) {
        self.help.calls_hear(self.now, event);
    }

    fn address(&self) -> Where {
        Where::Direct([192, 168, 1, self.place].into())
    }

    fn comes(&mut self, n: u64, from: &Caller, number: &'static str, sdp: Option<Sdp>) {
        self.number = number;
        self.hears(&SignalEvent::Called {
            leg: leg(n),
            record: record(n),
            from: from.clone(),
            address: self.address(),
            is_at_home: is_device(from),
            dialled: Dialled::parse(number).unwrap(),
            unknown: None,
            shown: None,
            sdp,
        });
    }

    fn is_written(&mut self, n: u64, by: &Caller, more: u32) {
        self.writes(n, by, more, None, false);
    }

    /// This line is called for the first phone, and refuses.
    fn is_written_with(&mut self, n: u64, line: u32) {
        self.writes(n, &phone(1), 0, Some(TrunkId(line)), false);
    }

    fn writes(&mut self, n: u64, by: &Caller, more: u32, line: Option<TrunkId>, connected: bool) {
        let tried = line.map(|trunk| Tried {
            trunk,
            shown: FullNumber::parse("+61733334444").unwrap(),
        });
        self.help.written(&Entry::Emergency {
            record: record(n),
            by: by.clone(),
            address: self.address(),
            dialled: Dialled::parse(self.number).unwrap(),
            office: None,
            connected,
            tried,
            more,
            more_tried: 0,
            more_connected: 0,
            waited: 0,
        });
    }

    fn plays(&mut self, n: u64) {
        self.help.calls_order_sound(
            self.now,
            &SoundOrder::Play {
                leg: leg(n),
                clips: vec![Clip::NoEmergency],
                repeat: true,
            },
        );
    }

    /// The leg on a line is for this caller.
    fn tries(&mut self, n: u64, line: u64) {
        self.help.calls_order_sound(
            self.now,
            &SoundOrder::MakeOffer {
                leg: on_a_line(line),
                id: OfferId { by: Side::Us, n: 0 },
                like: Some(leg(n)),
            },
        );
    }

    /// Signalling gets this order.
    fn calls(&mut self, n: u64, line: u32) {
        let number = Dialled::parse("000").unwrap().emergency().unwrap();
        let call = SignalOrder::Call {
            leg: on_a_line(line.into()),
            record: record(n),
            to: Destination::Trunk {
                trunk: TrunkId(line),
                number: ToSend::Emergency(number),
            },
            shown: Shown {
                number: None,
                name: None,
            },
            call: None,
            may_be_help: false,
            sdp: sdp(),
        };
        self.help.calls_order(self.now, &call);
    }

    fn gives_up(&mut self, line: u64) {
        let leg = on_a_line(line);
        self.help
            .calls_order_sound(self.now, &SoundOrder::Close { leg });
    }

    fn is_refused(&mut self, line: u64, code: u16) {
        let (leg, why) = (on_a_line(line), Refusal::Busy);
        self.hears(&SignalEvent::Refused { leg, code, why });
    }

    fn is_ready(&mut self, n: u64) {
        let ready = SoundEvent::Ready { leg: leg(n) };
        self.help.calls_hear_sound(self.now, &ready);
    }

    fn answers(&mut self, n: u64) {
        self.help.calls_order(
            self.now,
            &SignalOrder::Answer {
                leg: leg(n),
                shown: None,
                sdp: sdp(),
            },
        );
    }

    fn ends(&mut self, n: u64, why: Cause) {
        let end = SignalOrder::End { leg: leg(n), why };
        self.help.calls_order(self.now, &end);
    }

    fn is_gone(&mut self, n: u64, why: Gone) {
        self.hears(&SignalEvent::Gone { leg: leg(n), why });
    }

    /// Everything until the caller hears the sentence.
    fn listens(&mut self, n: u64, from: &Caller) {
        self.comes(n, from, "000", Some(sdp()));
        self.plays(n);
        self.is_written(n, from, 0);
        self.wait(6 * MILLISECOND);
        self.is_ready(n);
        self.answers(n);
        self.hears(&SignalEvent::Confirmed { leg: leg(n) });
        self.look();
    }

    /// The first phone calls, and no line replies. The second one is still tried when the sentence
    /// is ordered.
    fn is_silent_until_the_sentence(&mut self) {
        let call = message("INVITE sip:000@192.168.1.2 SIP/2.0", 1);
        self.help.engine_gets(self.now, &call);
        self.comes(1, &phone(1), "000", Some(sdp()));
        for line in [1, 2] {
            self.tries(1, line.into());
            self.calls(1, line);
            self.is_written_with(1, line);
            self.wait(6 * SECOND);
            if line == 1 {
                self.gives_up(1);
            }
        }
        self.plays(1);
        self.look();
    }

    /// Signalling has refused so many calls of the first phone. The name of one of them is 99.
    fn refuses(&mut self, count: u32) {
        self.number = "000";
        self.hears(&SignalEvent::InVain {
            record: record(99),
            from: phone(1),
            address: self.address(),
            is_at_home: true,
            dialled: Dialled::parse(self.number).unwrap(),
            count,
        });
    }

    /// One phone calls from three addresses and has a place at two of them. Then it calls once more
    /// from the third.
    fn dials_again_without_a_place(&mut self) {
        for n in 1..=3 {
            self.place += 1;
            self.listens(n, &phone(1));
        }
        self.comes(4, &phone(1), "000", Some(sdp()));
        self.plays(4);
        self.is_written(4, &phone(1), 0);
    }

    fn all(mut self) -> Vec<String> {
        self.look();
        self.fouls.extend(self.help.left());
        self.fouls
    }
}

fn sdp() -> Sdp {
    Sdp::new("v=0").unwrap()
}

fn message(start: &str, number: u32) -> Message {
    let head = "Via: SIP/2.0/UDP 192.168.1.2;branch=z9hG4bK1\r\nMax-Forwards: 70\r\n\
                From: <sip:101@192.168.1.2>;tag=a\r\nTo: <sip:000@192.168.1.2>\r\n\
                Contact: <sip:192.168.1.2>\r\nCall-ID: 1\r\nContent-Length: 0\r\n";
    Message::read_any(format!("{start}\r\n{head}CSeq: {number} INVITE\r\n\r\n").as_bytes()).unwrap()
}

/// What it is about, and what happens.
type Case = (&'static str, fn(&mut World));

/// Nobody is to blame for any of this.
#[test]
fn what_may_happen_to_a_call_for_help() {
    let good: [Case; 17] = [
        (
            "silent lines, and one of them still while the sentence is heard",
            |world| {
                world.is_silent_until_the_sentence();
                world.is_ready(1);
                world.answers(1);
                world.help.engine_sends(&message("SIP/2.0 200 OK", 1));
                world.wait(SENTENCE_TIME + SECOND);
                world.gives_up(2);
                world.wait(SENTENCE_TIME);
                world.ends(1, Cause::NoTrunk);
            },
        ),
        ("two lines are tried first", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            for line in [1, 2] {
                world.tries(1, line.into());
                world.calls(1, line);
                world.is_written_with(1, line);
                world.wait(SECOND);
                world.gives_up(line.into());
            }
            world.plays(1);
            world.wait(6 * MILLISECOND);
            world.is_ready(1);
            world.answers(1);
            world.wait(SENTENCE_TIME - 6 * MILLISECOND);
            world.ends(1, Cause::NoTrunk);
        }),
        ("a line without room is tried again", |world| {
            let call = message("INVITE sip:000@192.168.1.2 SIP/2.0", 1);
            world.help.engine_gets(world.now, &call);
            world.comes(1, &phone(1), "000", Some(sdp()));
            for line in 1..=3 {
                world.tries(1, line);
                world.calls(1, 1);
                world.look();
                world.is_refused(line, 486);
                world.gives_up(line);
                world.wait(ROOM_TRIES_APART);
            }
            world.is_written_with(1, 1);
            world.plays(1);
            world.wait(6 * MILLISECOND);
            world.is_ready(1);
            world.answers(1);
            world.help.engine_sends(&message("SIP/2.0 200 OK", 1));
            world.wait(SECOND);
            world.is_gone(1, Gone::HungUp);
        }),
        ("somebody hangs up", |world| {
            world.listens(1, &phone(1));
            world.wait(20 * SECOND);
            world.is_gone(1, Gone::HungUp);
        }),
        ("two minutes", |world| {
            world.listens(1, &phone(1));
            world.wait(SENTENCE_TIME - 6 * MILLISECOND);
            world.ends(1, Cause::NoTrunk);
        }),
        ("the engine ends", |world| {
            world.listens(1, &phone(1));
            world.help.stops();
            world.ends(1, Cause::NoTrunk);
            world.comes(2, &phone(1), "000", Some(sdp()));
            world.ends(2, Cause::NoTrunk);
            world.is_written(2, &phone(1), 0);
        }),
        ("a text phone", |world| {
            world.comes(1, &phone(1), "106", Some(sdp()));
            world.ends(1, Cause::NoTrunk);
            world.is_written(1, &phone(1), 0);
        }),
        ("it wants our offer", |world| {
            world.comes(1, &phone(1), "000", None);
            world.plays(1);
            world.is_written(1, &phone(1), 0);
            world.answers(1);
            // The phone takes its time with the `ACK`.
            world.wait(5 * SECOND);
            let (leg, id, sdp) = (leg(1), FIRST, sdp());
            world.hears(&SignalEvent::Accepted { leg, id, sdp });
            world.wait(SENTENCE_READY_WITHIN);
            world.is_ready(1);
            world.wait(SECOND);
            world.is_gone(1, Gone::HungUp);
        }),
        ("it does not want our offer", |world| {
            world.comes(1, &phone(1), "000", None);
            world.plays(1);
            world.is_written(1, &phone(1), 0);
            world.answers(1);
            world.wait(SECOND);
            let (leg, id, why) = (leg(1), FIRST, Rejection::NotAcceptable);
            world.hears(&SignalEvent::Rejected { leg, id, why });
            world.ends(1, Cause::NoTrunk);
        }),
        ("sound has no port", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.plays(1);
            world.is_written(1, &phone(1), 0);
            world.wait(MILLISECOND);
            let failed = SoundEvent::Failed { leg: leg(1) };
            world.help.calls_hear_sound(world.now, &failed);
            world.ends(1, Cause::NoTrunk);
        }),
        ("a phone that never says that it got our answer", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.plays(1);
            world.is_written(1, &phone(1), 0);
            world.is_ready(1);
            world.answers(1);
            world.wait(32 * SECOND);
            world.is_gone(1, Gone::Lost);
        }),
        ("the oldest of three", |world| {
            for n in 1..=2 {
                world.listens(n, &phone(1));
            }
            world.comes(3, &phone(1), "000", Some(sdp()));
            world.ends(1, Cause::MadeRoom);
            world.plays(3);
            world.is_written(3, &phone(1), 0);
        }),
        (
            "a call without a place, once its phone dials again",
            |world| {
                world.dials_again_without_a_place();
                world.ends(3, Cause::MadeRoom);
            },
        ),
        ("somebody else after the sentence was heard", |world| {
            for n in 1..=20 {
                world.listens(n, &phone(n / 2));
            }
            world.wait(SENTENCE_HEARD_AFTER);
            world.comes(21, &phone(77), "000", Some(sdp()));
            world.ends(4, Cause::MadeRoom);
            world.plays(21);
            world.is_written(21, &phone(77), 0);
        }),
        ("everybody has a place", |world| {
            for n in 1..=20 {
                world.listens(n, &phone(n));
            }
            world.comes(21, &phone(77), "000", Some(sdp()));
            world.ends(21, Cause::Full);
            world.is_written(21, &phone(77), 0);
        }),
        ("a number of calls in one entry", |world| {
            world.listens(1, &phone(1));
            world.refuses(7);
            world.is_written(99, &phone(1), 6);
        }),
        ("the phone signs its call and hears of it", |world| {
            let call = "INVITE sip:000@192.168.1.2 SIP/2.0";
            for (number, answer) in [(1, "SIP/2.0 401 Unauthorized"), (2, "SIP/2.0 200 OK")] {
                world.help.engine_gets(world.now, &message(call, number));
                world.wait(ANSWER_WITHIN);
                let answer = message(answer, number);
                world.help.engine_sends(&answer);
                world.help.engine_gets(world.now, &message(call, number));
                world.help.engine_sends(&answer);
                world.wait(SECOND);
            }
            world.listens(1, &phone(1));
        }),
    ];
    for (what, happens) in good {
        let mut world = World::default();
        happens(&mut world);
        assert_eq!(world.all(), [""; 0], "{what}");
    }
}

/// Each part of the rule, broken once.
#[test]
fn names_whoever_breaks_a_part_of_the_rule() {
    let bad: [Case; 39] = [
        // It could have been tried again, and was not.
        ("calls: neither the sentence nor a 503", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.tries(1, 1);
            world.calls(1, 1);
            world.is_written_with(1, 1);
            world.is_refused(1, 486);
            world.gives_up(1);
            world.wait(TRIED_AGAIN_WITHIN);
            world.wait(MILLISECOND);
        }),
        // Room would not help.
        ("calls: neither the sentence nor a 503", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.tries(1, 1);
            world.calls(1, 1);
            world.is_written_with(1, 1);
            world.is_refused(1, 404);
            world.gives_up(1);
            world.look();
        }),
        // Again and again, and nobody hears a thing.
        ("calls: the sentence waits too long for a line", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.is_written(1, &phone(1), 0);
            for line in 1.. {
                world.tries(1, line);
                world.look();
                if world.now > SENTENCE_AFTER {
                    break;
                }
                world.is_refused(line, 486);
                world.gives_up(line);
                world.wait(ROOM_TRIES_APART);
            }
        }),
        ("calls: the sentence waits too long for a line", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.tries(1, 1);
            world.calls(1, 1);
            world.is_written_with(1, 1);
            world.wait(SENTENCE_AFTER);
            world.wait(MILLISECOND);
        }),
        ("calls: the sentence has not begun in time", |world| {
            world.is_silent_until_the_sentence();
            world.help.engine_sends(&message("SIP/2.0 200 OK", 1));
            world.wait(SENTENCE_READY_WITHIN + MILLISECOND);
        }),
        ("sip: a call for help without an answer", |world| {
            world.is_silent_until_the_sentence();
            world.is_ready(1);
            world.answers(1);
            world.wait(ANSWER_WITHIN + MILLISECOND);
        }),
        ("calls: neither the sentence nor a 503", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.tries(1, 1);
            world.wait(SECOND);
            world.is_written(1, &phone(1), 0);
            world.gives_up(1);
        }),
        ("calls: the first call has no entry", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.tries(1, 1);
            world.wait(SECOND);
            world.gives_up(1);
            world.plays(1);
            world.look();
            world.is_written(1, &phone(1), 0);
        }),
        ("calls: neither the sentence nor a 503", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.is_written(1, &phone(1), 0);
        }),
        ("calls: this is not the sentence", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.is_written(1, &phone(1), 0);
            world.help.calls_order_sound(
                world.now,
                &SoundOrder::Play {
                    leg: leg(1),
                    clips: vec![Clip::NoEmergency],
                    repeat: false,
                },
            );
        }),
        ("calls: neither the sentence nor a 503", |world| {
            world.listens(1, &phone(1));
            let silence = SoundOrder::Silence { leg: leg(1) };
            world.help.calls_order_sound(world.now, &silence);
        }),
        ("calls: the sentence has not begun in time", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.plays(1);
            world.is_written(1, &phone(1), 0);
            world.wait(SENTENCE_READY_WITHIN + MILLISECOND);
        }),
        ("calls: the sentence has not begun in time", |world| {
            world.comes(1, &phone(1), "000", None);
            world.plays(1);
            world.is_written(1, &phone(1), 0);
            world.answers(1);
            let (leg, id, sdp) = (leg(1), FIRST, sdp());
            world.hears(&SignalEvent::Accepted { leg, id, sdp });
            world.wait(SENTENCE_READY_WITHIN + MILLISECOND);
        }),
        ("calls: an answer without the sentence", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.plays(1);
            world.is_written(1, &phone(1), 0);
            world.answers(1);
        }),
        ("calls: no reason to end this call", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.is_written(1, &phone(1), 0);
            world.ends(1, Cause::NoTrunk);
        }),
        ("calls: no reason to end this call", |world| {
            world.listens(1, &phone(1));
            world.wait(SENTENCE_TIME - 7 * MILLISECOND);
            world.ends(1, Cause::NoTrunk);
        }),
        ("calls: no reason to end this call", |world| {
            world.listens(1, &phone(1));
            let failed = SoundEvent::Failed { leg: leg(1) };
            world.help.calls_hear_sound(world.now, &failed);
            world.ends(1, Cause::NoTrunk);
        }),
        ("calls: no reason to end this call", |world| {
            world.listens(1, &phone(1));
            world.wait(60 * SECOND);
            world.ends(1, Cause::Broken);
        }),
        (
            "calls: the sentence goes on for more than two minutes",
            |world| {
                world.listens(1, &phone(1));
                world.wait(SENTENCE_TIME);
            },
        ),
        ("sip: nobody has hung up", |world| {
            world.listens(1, &phone(1));
            world.is_gone(1, Gone::Lost);
        }),
        ("sip: nobody has hung up", |world| {
            world.listens(1, &phone(1));
            world.is_gone(1, Gone::Broken);
        }),
        // The second one, and not the oldest.
        ("calls: no reason to end this call", |world| {
            for n in 1..=2 {
                world.listens(n, &phone(1));
            }
            world.comes(3, &phone(1), "000", Some(sdp()));
            world.ends(2, Cause::MadeRoom);
            world.plays(3);
            world.is_written(3, &phone(1), 0);
        }),
        ("calls: nobody has given way", |world| {
            for n in 1..=3 {
                world.listens(n, &phone(1));
            }
        }),
        ("calls: a call that was given up goes on", |world| {
            world.dials_again_without_a_place();
        }),
        // That one has a place at another address.
        ("calls: no reason to end this call", |world| {
            world.dials_again_without_a_place();
            world.ends(3, Cause::MadeRoom);
            world.ends(1, Cause::MadeRoom);
        }),
        // Both, for one call.
        ("calls: no reason to end this call", |world| {
            for n in 1..=2 {
                world.listens(n, &phone(1));
            }
            world.comes(3, &phone(1), "000", Some(sdp()));
            world.ends(1, Cause::MadeRoom);
            world.ends(2, Cause::MadeRoom);
            world.plays(3);
            world.is_written(3, &phone(1), 0);
        }),
        // There is a place.
        ("calls: no reason to end this call", |world| {
            for n in 1..=19 {
                world.listens(n, &phone(n));
            }
            world.wait(SENTENCE_HEARD_AFTER);
            world.comes(20, &phone(20), "000", Some(sdp()));
            world.ends(1, Cause::MadeRoom);
            world.plays(20);
            world.is_written(20, &phone(20), 0);
        }),
        // It has not heard the sentence yet.
        ("calls: no reason to end this call", |world| {
            for n in 1..=20 {
                world.listens(n, &phone(n));
            }
            world.comes(21, &phone(21), "000", Some(sdp()));
            world.ends(20, Cause::MadeRoom);
            world.plays(21);
            world.is_written(21, &phone(21), 0);
        }),
        ("calls: no reason to end this call", |world| {
            for n in 1..=19 {
                world.listens(n, &phone(n));
            }
            world.comes(20, &phone(20), "000", Some(sdp()));
            world.is_written(20, &phone(20), 0);
            world.ends(20, Cause::Full);
        }),
        // It has heard the sentence, but it is signed in, and the new one is not.
        ("calls: no reason to end this call", |world| {
            world.listens(1, &phone(1));
            for n in 2..=5 {
                world.place += 1;
                world.listens(n, &stranger());
            }
            world.wait(SENTENCE_HEARD_AFTER);
            world.place += 1;
            world.comes(6, &stranger(), "000", Some(sdp()));
            world.ends(1, Cause::MadeRoom);
            world.plays(6);
            world.is_written(6, &stranger(), 0);
        }),
        ("calls: the first call has no entry", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.plays(1);
            world.look();
            world.is_written(1, &phone(1), 0);
        }),
        (
            "2 calls for help, and 1 of them are in the journal",
            |world| {
                world.listens(1, &phone(1));
                world.comes(2, &phone(1), "000", Some(sdp()));
                world.plays(2);
            },
        ),
        ("calls: nobody has called for help like this", |world| {
            world.listens(1, &phone(1));
            world.comes(2, &phone(1), "000", Some(sdp()));
            world.plays(2);
            world.is_written(2, &phone(1), 0);
            world.is_written(1, &phone(1), 0);
        }),
        ("calls: nobody has called for help like this", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.plays(1);
            world.calls(1, 1);
            // The same line twice.
            world.is_written_with(1, 1);
            world.is_written_with(1, 1);
        }),
        ("calls: this line was not called", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.plays(1);
            world.calls(1, 1);
            world.is_written_with(1, 2);
        }),
        ("calls: nobody has answered", |world| {
            world.comes(1, &phone(1), "000", Some(sdp()));
            world.plays(1);
            world.calls(1, 1);
            world.writes(1, &phone(1), 0, Some(TrunkId(1)), true);
        }),
        ("calls: nobody waits for this call", |world| {
            world.refuses(1);
            world.is_written(99, &phone(1), 0);
            world.calls(99, 1);
        }),
        ("sip: a call for help without an answer", |world| {
            let call = message("INVITE sip:000@192.168.1.2 SIP/2.0", 1);
            world.help.engine_gets(world.now, &call);
            world.wait(ANSWER_WITHIN + MILLISECOND);
        }),
        ("sip: no answer for a call for help", |world| {
            let call = message("INVITE sip:%2b61000@192.168.1.2 SIP/2.0", 1);
            world.help.engine_gets(world.now, &call);
            world.help.engine_sends(&message("SIP/2.0 100 Trying", 1));
            world
                .help
                .engine_sends(&message("SIP/2.0 404 Not Found", 1));
        }),
    ];
    for (n, (what, happens)) in bad.into_iter().enumerate() {
        let mut world = World::default();
        happens(&mut world);
        let fouls = world.all();
        assert_eq!(fouls.len(), 1, "{n}: {what}: {fouls:?}");
        assert!(fouls[0].starts_with(what), "{n}: {what}: {fouls:?}");
    }
}

/// Signalling refuses a call and says nothing.
#[test]
fn a_503_that_the_exchange_does_not_know_of() {
    let mut world = World::default();
    let call = message("INVITE urn:service:sos SIP/2.0", 1);
    world.help.engine_gets(world.now, &call);
    let answer = message("SIP/2.0 503 Service Unavailable", 1);
    world.help.engine_sends(&answer);
    let left = world.all();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].starts_with("1 calls for help were answered"));
}

/// Its counts are those of one engine. Whose first call it was is in the journal of all.
#[test]
fn a_new_start() {
    let mut world = World::default();
    world.listens(1, &phone(1));
    world.help.begin_anew();
    world.comes(1, &phone(1), "000", Some(sdp()));
    world.plays(1);
    world.look();
    world.is_written(1, &phone(1), 0);
    assert_eq!(world.all(), [""; 0]);
}
