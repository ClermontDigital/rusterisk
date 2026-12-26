//! Nobody answers, and whoever calls leaves a message.

use types::MessageId;

use super::*;

const LONGEST: u64 = limits::LONGEST_MESSAGE.as_secs();
const REPLY_WITHIN: u64 = limits::MESSAGES_REPLY_WITHIN.as_secs();

fn messages(number: &str) -> Target {
    Target::Messages(id_of(number))
}

/// 102 takes messages, and somebody keeps them.
fn with(change: impl FnOnce(&mut Site)) -> Bench {
    let mut bench = Bench::new();
    bench.exchange.takes_messages = true;
    let mut site = site();
    let extension = find(&mut site, "102");
    (extension.takes_messages, extension.then) = (true, Some(messages("102")));
    change(&mut site);
    assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
    bench
}

fn find<'a>(site: &'a mut Site, number: &str) -> &'a mut Extension {
    let mut extensions = site.extensions.iter_mut();
    extensions.find(|it| it.number.as_str() == number).unwrap()
}

fn begin() -> Output {
    Output::Message(MessageOrder::Begin {
        leg: A,
        record: record_of(A),
        extension: id_of("102"),
        number: Some("101".into()),
        device: Some(device("101", 1)),
    })
}

fn is_over() -> Output {
    Output::Message(MessageOrder::End { leg: A })
}

fn makes_answer(like: Option<LegId>) -> Output {
    let (leg, id) = (A, T0);
    Output::Sound(SoundOrder::MakeAnswer { leg, id, like })
}

fn answers() -> Output {
    Output::Signal(SignalOrder::Answer {
        leg: A,
        shown: None,
        sdp: sdp("ours"),
    })
}

fn takes() -> Output {
    Output::Sound(SoundOrder::TakeMessage { leg: A })
}

/// All who have the caller hear that it is over.
fn all_end(why: Cause) -> [Output; 3] {
    [end(A, why), close(A), is_over()]
}

impl Bench {
    fn says(&mut self, may: bool) -> Vec<Output> {
        let leg = A;
        self.handle(Input::Message(match may {
            true => MessageEvent::Go { leg },
            false => MessageEvent::No { leg },
        }))
    }

    /// The greeting begins when the caller has our answer, or they could miss the tone.
    #[track_caller]
    fn is_answered(&mut self) {
        assert_eq!(self.ours(A, T0), [answers()]);
        assert_eq!(self.signal(SignalEvent::Confirmed { leg: A }), [takes()]);
    }

    /// 102 has refused, and the caller hears the greeting.
    fn greets() -> Self {
        let mut bench = with(|_| {});
        bench.call("102");
        bench.ours(B, U0);
        assert!(bench.refuse(B, Refusal::Busy).contains(&begin()));
        assert_eq!(bench.says(true), [makes_answer(None)]);
        bench.is_answered();
        bench
    }

    /// The same after the tone.
    fn listens() -> Self {
        let mut bench = Self::greets();
        assert_eq!(bench.wait(8), []);
        assert_eq!(bench.sound(SoundEvent::Played { leg: A }), []);
        bench
    }

    /// The call is over, and this says how.
    #[track_caller]
    fn has_ended(&self, out: &[Output], why: Cause, rang: u32, reason: Cause) {
        assert!(self.is_empty());
        assert_eq!(orders(out.to_vec()), all_end(why));
        // Nobody has talked to whoever has called.
        assert_eq!(self.record(out), (None, rang, 0, reason));
    }
}

#[test]
fn whoever_calls_leaves_a_message() {
    let mut bench = with(|_| {});
    bench.call("102");
    bench.ours(B, U0);
    bench.signal(rings(B));
    assert_eq!(bench.wait(29), []);
    let out = bench.wait(1);
    assert_eq!(out, [end(B, Cause::NoAnswer), close(B), begin()]);
    assert_eq!(bench.says(true), [makes_answer(None)]);
    bench.is_answered();
    // Keys count only after the tone.
    let key = |digit| SoundEvent::Digit { leg: A, digit };
    assert_eq!(bench.sound(key(b'#')), []);
    assert_eq!(bench.wait(9), []);
    assert_eq!(bench.sound(SoundEvent::Played { leg: A }), []);
    for digit in *b"0123456789*ABCD" {
        assert_eq!(bench.sound(key(digit)), []);
    }
    assert_eq!(bench.wait(20), []);
    let out = bench.sound(key(b'#'));
    bench.has_ended(&out, Cause::NoAnswer, 30, Cause::NoAnswer);

    let message = MessageId::generate(&mut Repeatable::new(7));
    let (record, extension) = (record_of(A), id_of("102"));
    let out = bench.handle(Input::Message(MessageEvent::Left {
        record,
        extension,
        message,
        seconds: 20,
    }));
    let entry = Entry::MessageLeft {
        record,
        extension,
        message,
        seconds: 20,
    };
    assert_eq!(out, [Output::Journal(Store::Calls, entry)]);
}

#[test]
fn what_ends_a_message() {
    type Happens = fn(&mut Bench) -> Vec<Output>;
    let ends: [(&str, Happens); 5] = [
        ("time is up", |bench| {
            assert_eq!(bench.wait(LONGEST - 1), []);
            bench.wait(1)
        }),
        ("nothing comes any more", |bench| {
            let since = bench.now;
            bench.sound(SoundEvent::Quiet { leg: A, since })
        }),
        ("the extension is gone", |bench| bench.says(false)),
        ("sound breaks", |bench| {
            bench.sound(SoundEvent::Failed { leg: A })
        }),
        ("the phone does not reply any more", |bench| {
            let why = Gone::Broken;
            let mut out = bench.signal(SignalEvent::Gone { leg: A, why });
            // Signalling knows it already.
            out.insert(0, end(A, Cause::Busy));
            out
        }),
    ];
    for (what, happens) in ends {
        println!("{what}");
        let mut bench = Bench::listens();
        let out = happens(&mut bench);
        bench.has_ended(&out, Cause::Busy, 0, Cause::Busy);
    }

    // Whoever hangs up does that at any time.
    for mut bench in [Bench::greets(), Bench::listens()] {
        let out = bench.gone(A, Gone::HungUp);
        assert_eq!(orders(out.clone()), [close(A), is_over()]);
        assert_eq!(bench.record(&out), (None, 0, 0, Cause::Busy));
        assert!(bench.is_empty());
    }
}

/// The network has lost what the phone says after our answer, or the answer itself.
#[test]
fn the_greeting_waits_until_somebody_can_hear_it() {
    let asks = || {
        let mut bench = with(|_| {});
        bench.call("102");
        bench.ours(B, U0);
        bench.refuse(B, Refusal::Busy);
        bench.says(true);
        bench
    };
    let sounds = || SoundEvent::FirstSound { leg: A };
    let confirmed = || SignalEvent::Confirmed { leg: A };

    let mut bench = asks();
    assert_eq!(bench.ours(A, T0), [answers()]);
    assert_eq!(bench.wait(3), []);
    assert_eq!(bench.sound(sounds()), [takes()]);
    assert_eq!(bench.signal(confirmed()), []);
    assert_eq!(bench.sound(SoundEvent::Played { leg: A }), []);

    // It has sent sound before there was an answer, so that says nothing.
    let mut bench = asks();
    assert_eq!(bench.sound(sounds()), []);
    assert_eq!(bench.ours(A, T0), [answers()]);
    assert_eq!(bench.wait(3), []);
    assert_eq!(bench.signal(confirmed()), [takes()]);

    // Signalling gives up long before that.
    let mut bench = asks();
    assert_eq!(bench.ours(A, T0), [answers()]);
    assert_eq!(bench.wait(99), []);
    let out = bench.wait(1);
    bench.has_ended(&out, Cause::Busy, 0, Cause::Busy);
}

/// A greeting that never ends, and a phone that is not there before it begins.
#[test]
fn before_the_tone() {
    let mut bench = Bench::greets();
    let since = bench.now;
    assert_eq!(bench.sound(SoundEvent::Quiet { leg: A, since }), []);
    assert_eq!(bench.wait(99), []);
    let out = bench.wait(1);
    bench.has_ended(&out, Cause::Busy, 0, Cause::Busy);
}

/// The disk is slow or full, or the mailbox is.
#[test]
fn without_a_yes_it_is_as_if_nobody_took_messages() {
    let asks = || {
        let mut bench = with(|_| {});
        bench.call("102");
        bench.ours(B, U0);
        bench.refuse(B, Refusal::Busy);
        bench
    };
    let mut bench = asks();
    let out = bench.says(false);
    assert_eq!(orders(out.clone()), [end(A, Cause::Busy), close(A)]);
    assert_eq!(bench.record(&out).3, Cause::Busy);
    assert!(bench.is_empty());

    let mut bench = asks();
    assert_eq!(bench.wait(REPLY_WITHIN - 1), []);
    let out = bench.wait(1);
    let expected = [is_over(), end(A, Cause::Busy), close(A)];
    assert_eq!(orders(out), expected);
    assert!(bench.is_empty());
    // It comes too late.
    assert_eq!(bench.says(true), []);
    assert_eq!(bench.says(false), []);

    // Whoever has hung up needs no place any more.
    let mut bench = asks();
    let out = bench.gone(A, Gone::Cancelled);
    assert_eq!(orders(out.clone()), [close(A), is_over()]);
    assert_eq!(bench.record(&out).3, Cause::HungUp);

    // Nobody keeps any.
    let mut bench = with(|_| {});
    bench.exchange.takes_messages = false;
    bench.call("102");
    bench.ours(B, U0);
    let out = bench.refuse(B, Refusal::Busy);
    assert_eq!(out[..2], [close(B), end(A, Cause::Busy)]);
    assert!(bench.is_empty());
}

/// Nobody is rung before: the phone is away, has not signed in, or the number leads there at once.
#[test]
fn a_message_without_ringing() {
    let away = with(|site| find(site, "102").away = true);
    let mut gone = with(|_| {});
    let unregistered = SignalEvent::Unregistered {
        device: device("102", 1),
    };
    assert_eq!(gone.signal(unregistered), []);
    for (mut bench, why) in [(away, Cause::NoAnswer), (gone, Cause::Offline)] {
        let out = bench.call("102");
        assert_eq!(out.last(), Some(&begin()));
        assert_eq!(bench.says(true), [makes_answer(None)]);
        bench.is_answered();
        assert_eq!(bench.sound(SoundEvent::Played { leg: A }), []);
        let out = bench.gone(A, Gone::HungUp);
        assert_eq!(bench.record(&out).3, why);
        assert!(bench.is_empty());
    }
}

/// Sound still makes an answer for a phone that has gone. It is good for that one only.
#[test]
fn an_answer_that_was_meant_for_a_phone() {
    let mut bench = with(|_| {});
    bench.call("102");
    bench.ours(B, U0);
    assert!(bench.answer(B).contains(&makes_answer(Some(B))));
    let out = bench.gone(B, Gone::HungUp);
    assert_eq!(out, [close(B), begin()]);
    assert_eq!(bench.says(true), []);
    assert_eq!(bench.ours(A, T0), [makes_answer(None)]);
    bench.is_answered();

    // The same if sound was faster than whoever keeps the messages.
    let mut bench = with(|_| {});
    bench.call("102");
    bench.ours(B, U0);
    bench.answer(B);
    bench.gone(B, Gone::HungUp);
    assert_eq!(bench.ours(A, T0), []);
    assert_eq!(bench.says(true), [makes_answer(None)]);
    bench.is_answered();
}

/// The caller has made no offer, so it gets ours with the answer.
#[test]
fn a_phone_that_wants_our_offer() {
    let makes_offer = |like| {
        let (leg, id) = (A, T0);
        Output::Sound(SoundOrder::MakeOffer { leg, id, like })
    };
    let begins = |bench: &mut Bench| {
        bench.signal(SignalEvent::Called {
            leg: A,
            record: record_of(A),
            from: Caller::Device(device("101", 1)),
            address: Where::Direct(place("101", 1).address),
            is_at_home: true,
            dialled: Dialled::parse("102").unwrap(),
            unknown: None,
            shown: None,
            sdp: None,
        });
        bench.ours(B, U0);
    };
    let they_answer = |bench: &mut Bench| {
        let (leg, id, sdp) = (A, T0, sdp("their answer"));
        let out = bench.signal(SignalEvent::Accepted {
            leg,
            id,
            sdp: sdp.clone(),
        });
        assert_eq!(
            out,
            [Output::Sound(SoundOrder::TakeAnswer { leg, id, sdp })]
        );
        assert_eq!(bench.sound(SoundEvent::Played { leg: A }), []);
        let out = bench.wait(LONGEST);
        bench.has_ended(&out, Cause::Busy, 0, Cause::Busy);
    };
    let mut bench = with(|_| {});
    begins(&mut bench);
    bench.refuse(B, Refusal::Busy);
    assert_eq!(bench.says(true), [makes_offer(None)]);
    bench.is_answered();
    they_answer(&mut bench);

    // Sound makes only one offer, whoever it was made for.
    for is_early in [true, false] {
        let mut bench = with(|_| {});
        begins(&mut bench);
        assert!(bench.answer(B).contains(&makes_offer(Some(B))));
        bench.refuse(B, Refusal::Busy);
        if is_early {
            assert_eq!(bench.ours(A, T0), []);
            assert_eq!(bench.says(true), [answers()]);
            assert_eq!(bench.signal(SignalEvent::Confirmed { leg: A }), [takes()]);
        } else {
            assert_eq!(bench.says(true), []);
            bench.is_answered();
        }
        they_answer(&mut bench);
    }
}

/// Whoever leaves a message can hold the call and take it back. Nobody else has to agree.
#[test]
fn rounds_during_a_message() {
    let mut bench = Bench::listens();
    let id = OfferId { n: 1, ..T0 };
    let (leg, offer) = (A, sdp("on hold"));
    let out = bench.signal(SignalEvent::Offered {
        leg,
        id,
        sdp: Some(offer.clone()),
    });
    let expected = [
        Output::Sound(SoundOrder::TakeOffer {
            leg,
            id,
            sdp: offer,
        }),
        Output::Sound(SoundOrder::MakeAnswer {
            leg,
            id,
            like: None,
        }),
    ];
    assert_eq!(out, expected);
    let accept = Output::Signal(SignalOrder::Accept {
        leg,
        id,
        sdp: sdp("ours"),
    });
    assert_eq!(bench.ours(A, id), [accept]);
    // There is nobody who could hear music.
    assert_eq!(bench.turns(A, true, false), []);
    assert_eq!(bench.wait(10), []);

    // One that is of no use changes nothing.
    let id = OfferId { n: 2, ..T0 };
    let sdp = Some(sdp("nonsense"));
    assert_eq!(bench.signal(SignalEvent::Offered { leg, id, sdp }).len(), 2);
    let why = Unusable::NoCommonCodec;
    let out = bench.sound(SoundEvent::Unusable { leg, id, why });
    let why = Rejection::NotAcceptable;
    assert_eq!(out, [Output::Signal(SignalOrder::Reject { leg, id, why })]);
    let out = bench.sound(SoundEvent::Digit { leg, digit: b'#' });
    bench.has_ended(&out, Cause::Busy, 0, Cause::Busy);
}

/// Whoever is asked for a message while the program ends, or whose phone is removed.
#[test]
fn a_message_ends_with_everything_else() {
    let mut bench = Bench::listens();
    let out = bench.handle(Input::Stop);
    assert!(orders(out).starts_with(&all_end(Cause::HungUp)));

    let mut bench = Bench::listens();
    let mut site = Site::clone(&bench.exchange.site);
    find(&mut site, "101").devices.clear();
    let out = bench.handle(Input::Site(Arc::new(site)));
    assert_eq!(orders(out), all_end(Cause::DeviceRemoved));
    assert!(bench.is_empty());
}

/// Whatever step breaks, whoever keeps the messages hears that this one is over.
#[test]
fn a_fault_ends_the_message_as_well() {
    let steps: [fn(&mut Bench) -> Vec<Output>; 4] = [
        |bench| bench.says(true),
        |bench| bench.ours(A, T0),
        |bench| bench.signal(SignalEvent::Confirmed { leg: A }),
        |bench| {
            bench.sound(SoundEvent::Digit {
                leg: A,
                digit: b'#',
            })
        },
    ];
    for broken in 0..steps.len() {
        for fuse in 0.. {
            let mut bench = with(|_| {});
            bench.call("102");
            bench.ours(B, U0);
            bench.refuse(B, Refusal::Busy);
            for (n, step) in steps.iter().enumerate() {
                if n == 3 {
                    bench.sound(SoundEvent::Played { leg: A });
                }
                if n < broken {
                    step(&mut bench);
                }
            }
            bench.exchange.fuse = Some(fuse);
            let out = steps[broken](&mut bench);
            if bench.exchange.fuse.take().is_some() {
                assert!(fuse > 1, "nothing has broken");
                break;
            }
            assert!(bench.is_empty(), "{broken} {fuse}: {out:?}");
            let ends = out.iter().filter(|output| **output == is_over());
            assert_eq!(ends.count(), 1, "{broken} {fuse}: {out:?}");
        }
    }
}

/// Emergency services never get to a machine, whatever the site says.
#[test]
fn a_call_for_help_leaves_no_message() {
    let mut bench = with(|_| {});
    let leg = LegId {
        lane: Lane::Emergency,
        ..A
    };
    let out = bench.call_from(leg, Caller::Device(device("101", 1)), "000");
    assert!(
        !out.iter()
            .any(|output| matches!(output, Output::Message(_)))
    );
}
