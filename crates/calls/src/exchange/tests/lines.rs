//! A call for help at a site that has lines.

use link::{EmergencyRoute, Tried};
use types::{Clip, ToSend};

use super::{
    emergency::{HELP, play, urgent},
    places::{One, stranger},
    *,
};

/// The legs of the lines that are tried, in their order.
const ONE: LegId = line(1);
const TWO: LegId = line(2);
const THREE: LegId = line(3);
const U1: OfferId = OfferId { n: 1, ..U0 };

pub const fn line(n: u64) -> LegId {
    LegId {
        lane: Lane::Emergency,
        ..ours(n)
    }
}

pub fn main_number(trunk: u32) -> FullNumber {
    FullNumber::parse(&format!("+617333344{trunk:02}")).unwrap()
}

/// One office with so many lines, each of them set up for calls for help.
pub fn site_with_lines(count: u32) -> Site {
    let trunk = &site_with_a_trunk().trunks[0];
    let trunks = (1..=count).map(|id| Trunk {
        id: TrunkId(id),
        office: OfficeId(1),
        main_number: main_number(id),
        ..trunk.clone()
    });
    let trunks: Vec<_> = trunks.collect();
    let routes = trunks.iter().map(|trunk| EmergencyRoute {
        trunk: trunk.id,
        callback: id_of("101"),
    });
    Site {
        emergency: routes.collect(),
        trunks,
        ..site()
    }
}

fn caller() -> Caller {
    Caller::Device(device("101", 1))
}

fn opens(leg: LegId) -> Output {
    let networks = site_with_a_trunk().trunks[0].networks.clone();
    Output::Sound(SoundOrder::Open {
        leg,
        kind: SoundKind::Trunk {
            networks,
            emergency: true,
            inside: false,
        },
        wait: false,
    })
}

/// What sound hears when this line is tried for that caller.
pub fn tries(leg: LegId, caller: LegId) -> [Output; 2] {
    let (id, like) = (U0, Some(caller));
    [
        opens(leg),
        Output::Sound(SoundOrder::MakeOffer { leg, id, like }),
    ]
}

fn makes_answer(like: Option<LegId>) -> Output {
    let (leg, id) = (HELP, T0);
    Output::Sound(SoundOrder::MakeAnswer { leg, id, like })
}

fn joins(line: LegId) -> Output {
    Output::Sound(SoundOrder::Join { a: HELP, b: line })
}

fn answers() -> Output {
    Output::Signal(SignalOrder::Answer {
        leg: HELP,
        shown: None,
        sdp: sdp("ours"),
    })
}

fn progress() -> Output {
    Output::Signal(SignalOrder::Progress {
        leg: HELP,
        early: None,
    })
}

fn rings_for_caller() -> Output {
    Output::Sound(SoundOrder::Play {
        leg: HELP,
        clips: vec![Clip::Ringing],
        repeat: true,
    })
}

/// Which line each entry names, and whether somebody has answered there.
fn entries(out: &[Output]) -> Vec<(Option<u32>, bool)> {
    let entries = out.iter().filter_map(|output| match output {
        Output::Journal(
            Store::Emergency,
            Entry::Emergency {
                tried, connected, ..
            },
        ) => {
            let line = tried.as_ref().map(|Tried { trunk, shown }| {
                assert_eq!(*shown, main_number(trunk.0));
                trunk.0
            });
            Some((line, *connected))
        }
        Output::Journal(..) => panic!("{output:?}"),
        _ => None,
    });
    entries.collect()
}

/// The lines that begin to be called.
pub fn called(out: &[Output]) -> Vec<u32> {
    let called = out.iter().filter_map(|output| match output {
        Output::Signal(SignalOrder::Call {
            to: Destination::Trunk { trunk, .. },
            ..
        }) => Some(trunk.0),
        _ => None,
    });
    called.collect()
}

impl Bench {
    pub fn with_lines(count: u32) -> Self {
        Self::at(site_with_lines(count))
    }

    fn at(site: Site) -> Self {
        let mut bench = Self::new();
        assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
        bench
    }

    /// 101 dials 000.
    fn help(&mut self) -> Vec<Output> {
        self.call_from(HELP, caller(), "000")
    }

    /// Somebody dials 000 at an address of their own, away from home.
    pub fn help_from(&mut self, n: u8, from: Caller) -> Vec<Output> {
        let leg = urgent(n.into());
        self.signal(SignalEvent::Called {
            leg,
            record: record_of(leg),
            from,
            address: Where::Direct([10, 0, 0, n].into()),
            is_at_home: false,
            dialled: Dialled::parse("000").unwrap(),
            unknown: None,
            shown: None,
            sdp: Some(sdp("offer of the caller")),
        })
    }

    /// The first one of so many lines is called and does not reply.
    pub fn one_tried(count: u32) -> Self {
        let mut bench = Self::with_lines(count);
        bench.help();
        assert_eq!(called(&bench.ours(ONE, U0)), [1]);
        bench
    }

    /// Two lines are called, and none of them has replied.
    fn two_tried(count: u32) -> Self {
        let mut bench = Self::one_tried(count);
        assert_eq!(bench.wait(2), tries(TWO, HELP));
        assert_eq!(called(&bench.ours(TWO, U0)), [2]);
        bench
    }

    pub fn agreed(&mut self, leg: LegId) -> Vec<Output> {
        self.sound(SoundEvent::Agreed { leg, id: U0 })
    }

    fn fails(&mut self, leg: LegId) -> Vec<Output> {
        self.sound(SoundEvent::Failed { leg })
    }

    pub fn refuses(&mut self, leg: LegId, code: u16) -> Vec<Output> {
        let why = Refusal::Unavailable;
        self.signal(SignalEvent::Refused { leg, code, why })
    }

    /// Somebody answers on this line with good sound, and the caller can be told.
    pub fn takes(&mut self, leg: LegId) -> Vec<Output> {
        let mut out = self.answer(leg);
        out.extend(self.agreed(leg));
        out.extend(self.ours(HELP, T0));
        out
    }

    /// The sentence has been ordered, and begins.
    fn hears_sentence(&mut self) -> Vec<Output> {
        let mut out = self.ours(HELP, T0);
        out.extend(self.ready(HELP));
        out
    }

    /// Whether the caller talks to this line, and nothing else is there.
    fn is_connected_with(&self, line: LegId) -> bool {
        let legs: Vec<_> = self.exchange.legs.keys().copied().collect();
        let is_joined = self.exchange.help.values().all(Help::is_joined);
        is_joined && legs == [HELP, line]
    }

    /// 000 hangs up, and that is all.
    #[track_caller]
    pub fn ends_with(&mut self, line: LegId) {
        assert!(self.is_connected_with(line), "{:?}", self.exchange.help);
        let expected = [end(HELP, Cause::HungUp), close(HELP), close(line)];
        assert_eq!(self.gone(line, Gone::HungUp), expected);
        assert!(self.is_empty());
    }
}

/// From the first message to the last.
#[test]
fn somebody_answers_on_a_line() {
    let mut bench = Bench::with_lines(2);
    let (leg, id, offer) = (HELP, T0, sdp("offer of the caller"));
    let [open_line, make_offer] = tries(ONE, HELP);
    let expected = [
        open(HELP, place("101", 1).address),
        Output::Sound(SoundOrder::TakeOffer {
            leg,
            id,
            sdp: offer,
        }),
        open_line,
        make_offer,
    ];
    assert_eq!(bench.help(), expected);

    // Emergency services see the number that has an address, and no name.
    let call = Output::Signal(SignalOrder::Call {
        leg: ONE,
        record: record_of(HELP),
        to: Destination::Trunk {
            trunk: TrunkId(1),
            number: ToSend::Emergency(Dialled::parse("000").unwrap().emergency().unwrap()),
        },
        shown: Shown {
            number: Some(main_number(1).as_str().into()),
            name: None,
        },
        call: None,
        may_be_help: false,
        sdp: sdp("ours"),
    });
    let out = bench.ours(ONE, U0);
    assert_eq!(out[0], call);
    assert_eq!(entries(&out), [(Some(1), false)]);
    assert_eq!(out.len(), 2);

    assert_eq!(bench.signal(SignalEvent::Trying { leg: ONE }), []);
    assert_eq!(bench.signal(rings(ONE)), [progress()]);
    let (leg, id, sdp) = (ONE, U0, sdp("their answer"));
    let take = Output::Sound(SoundOrder::TakeAnswer { leg, id, sdp });
    assert_eq!(bench.answer(ONE), [take]);
    assert_eq!(bench.agreed(ONE), [makes_answer(Some(ONE))]);
    let out = bench.ours(HELP, T0);
    assert_eq!(out[..2], [joins(ONE), answers()]);
    assert_eq!(entries(&out), [(Some(1), true)]);
    assert_eq!(out.len(), 3);

    let expected = [close(HELP), end(ONE, Cause::HungUp), close(ONE)];
    assert_eq!(bench.gone(HELP, Gone::HungUp), expected);
    assert!(bench.is_empty());
}

/// Whatever the order is in which two lines answer, one of them has the caller, the other one is
/// over at once, and the record has one answer.
#[test]
fn the_first_answer_wins_and_the_other_line_is_over() {
    type Act = fn(&mut Bench) -> Vec<Output>;
    let ends_late = |line| [end(line, Cause::AnsweredElsewhere), close(line)];
    let answers_one: Act = |bench| bench.answer(ONE);
    let answers_two: Act = |bench| bench.answer(TWO);
    let agrees_one: Act = |bench| bench.agreed(ONE);
    let agrees_two: Act = |bench| bench.agreed(TWO);
    let told: Act = |bench| bench.ours(HELP, T0);
    let cases: [(&[Act], LegId, LegId); 6] = [
        (&[answers_one, agrees_one, told], ONE, TWO),
        (&[answers_two, agrees_two, told], TWO, ONE),
        // Both in the same moment.
        (
            &[answers_one, answers_two, agrees_one, agrees_two, told],
            ONE,
            TWO,
        ),
        (
            &[answers_two, answers_one, agrees_two, agrees_one, told],
            TWO,
            ONE,
        ),
        // The one that can be used first is the first.
        (
            &[answers_one, answers_two, agrees_two, agrees_one, told],
            TWO,
            ONE,
        ),
        (
            &[answers_one, agrees_one, answers_two, agrees_two, told],
            ONE,
            TWO,
        ),
    ];
    for (n, (steps, first, other)) in cases.into_iter().enumerate() {
        let mut bench = Bench::two_tried(2);
        let mut out = Vec::new();
        for step in steps {
            out.extend(step(&mut bench));
        }
        let answered = [(Some(u32::try_from(first.n).unwrap()), true)];
        assert_eq!(entries(&out), answered, "case {n}");
        let end = &out[out.len() - 5..];
        assert_eq!(end[..2], [joins(first), answers()], "case {n}: {out:?}");
        assert_eq!(end[2..4], ends_late(other), "case {n}: {out:?}");
        let made = out.iter().filter(|it| **it == makes_answer(Some(first)));
        assert_eq!(made.count(), 1, "case {n}");

        // What the other one says now was on its way.
        assert_eq!(bench.answer(other), []);
        assert_eq!(bench.agreed(other), []);
        assert_eq!(bench.gone(other, Gone::HungUp), []);
        bench.ends_with(first);
    }
}

/// Then both are over, and nobody can believe that the call has reached anybody.
#[test]
fn whoever_hangs_up_while_two_lines_are_tried_ends_both() {
    type Act = fn(&mut Bench) -> Vec<Output>;
    let steps: [Act; 5] = [
        |bench| bench.signal(rings(ONE)),
        |bench| bench.answer(ONE),
        |bench| bench.agreed(ONE),
        |bench| bench.answer(TWO),
        |bench| bench.agreed(TWO),
    ];
    for count in 0..=steps.len() {
        let mut bench = Bench::two_tried(2);
        for step in &steps[..count] {
            assert_eq!(entries(&step(&mut bench)), []);
        }
        let why = Cause::HungUp;
        let expected = [
            close(HELP),
            end(ONE, why),
            close(ONE),
            end(TWO, why),
            close(TWO),
        ];
        assert_eq!(bench.gone(HELP, Gone::Cancelled), expected);
        assert!(bench.is_empty());
        assert_eq!(bench.ours(HELP, T0), []);
    }
}

/// What was agreed before the answer still counts, so the two can talk.
#[test]
fn a_line_that_has_said_something_good_before_a_useless_answer_is_connected() {
    let early = |bench: &mut Bench, text: &str| {
        let (leg, early) = (ONE, Some(sdp(text)));
        bench.signal(SignalEvent::Rings { leg, early })
    };
    for is_useless_first in [false, true] {
        let mut bench = Bench::one_tried(2);
        assert_eq!(early(&mut bench, "good").len(), 2);
        // The same words again are no news.
        assert_eq!(early(&mut bench, "good"), []);
        assert_eq!(bench.agreed(ONE), [makes_answer(Some(ONE))]);
        assert_eq!(bench.answer(ONE).len(), 1);
        if is_useless_first {
            assert_eq!(bench.unusable(ONE, U0), []);
        }
        assert!(bench.ours(HELP, T0).contains(&joins(ONE)));
        if !is_useless_first {
            assert_eq!(bench.unusable(ONE, U0), []);
        }
        assert_eq!(bench.wait(5 * 3600), []);
        bench.ends_with(ONE);
    }

    // An answer without a word means what was said before, also if that was not looked at yet.
    let mut bench = Bench::one_tried(2);
    early(&mut bench, "good");
    let (leg, sdp) = (ONE, None);
    assert_eq!(bench.signal(SignalEvent::Answered { leg, sdp }), []);
    assert_eq!(bench.agreed(ONE), [makes_answer(Some(ONE))]);
    bench.ours(HELP, T0);
    bench.ends_with(ONE);
}

/// Nobody can talk there, so the next line has its turn at once.
#[test]
fn a_line_whose_sound_is_of_no_use_leaves_its_place_to_the_next_one() {
    type Act = fn(&mut Bench) -> Vec<Output>;
    let silent: Act = |bench| {
        let (leg, sdp) = (ONE, None);
        bench.signal(SignalEvent::Answered { leg, sdp })
    };
    let useless: Act = |bench| {
        bench.answer(ONE);
        bench.unusable(ONE, U0)
    };
    let fails: Act = |bench| {
        bench.answer(ONE);
        bench.fails(ONE)
    };
    // Sound never says whether it can be used.
    let late: Act = |bench| {
        bench.answer(ONE);
        assert_eq!(bench.wait(3), []);
        bench.wait(1)
    };
    let caller_waits: Act = |bench| {
        bench.answer(ONE);
        bench.agreed(ONE);
        bench.wait(4)
    };
    for (n, step) in [silent, useless, fails, late, caller_waits]
        .into_iter()
        .enumerate()
    {
        let mut bench = Bench::one_tried(2);
        let out = step(&mut bench);
        let over = [end(ONE, Cause::NoCodec), close(ONE)];
        let expected = [over, tries(TWO, HELP)].concat();
        assert!(out.ends_with(&expected), "case {n}: {out:?}");
        assert_eq!(called(&bench.ours(TWO, U0)), [2]);
        // What sound makes for the first one can still come.
        let has_made = n == 4;
        if has_made {
            assert_eq!(bench.ours(HELP, T0), []);
        }
        let out = bench.takes(TWO);
        assert!(out.contains(&joins(TWO)), "case {n}: {out:?}");
        assert!(out.contains(&makes_answer(Some(TWO))), "case {n}: {out:?}");
        bench.ends_with(TWO);
    }

    // As long as our lines have no sound at all, that is so for each of them, and nobody is called.
    let mut bench = Bench::with_lines(2);
    bench.help();
    assert_eq!(
        bench.fails(ONE),
        [&[close(ONE)][..], &tries(TWO, HELP)].concat()
    );
    let out = bench.fails(TWO);
    assert_eq!(orders(out.clone())[1..], [makes_answer(None), play(HELP)]);
    assert_eq!(entries(&out), [(None, false)]);
}

/// It can say something of no use while it rings, and then the answer counts.
#[test]
fn a_line_is_judged_by_its_answer_and_not_by_what_it_has_said_before() {
    let begun = || {
        let mut bench = Bench::one_tried(2);
        let (leg, early) = (ONE, Some(sdp("useless")));
        bench.signal(SignalEvent::Rings { leg, early });
        assert_eq!(bench.unusable(ONE, U0), []);
        assert_eq!(bench.wait(20), []);
        bench
    };
    let mut bench = begun();
    bench.answer(ONE);
    assert_eq!(bench.agreed(ONE), [makes_answer(Some(ONE))]);
    assert_eq!(bench.ours(HELP, T0)[..2], [joins(ONE), answers()]);
    bench.ends_with(ONE);

    let over = [end(ONE, Cause::NoCodec), close(ONE)];
    let next = [over, tries(TWO, HELP)].concat();
    let mut bench = begun();
    bench.answer(ONE);
    assert_eq!(bench.unusable(ONE, U0), next);
    // With the same words again, or without any, there is nothing left to look at.
    for again in [None, Some(sdp("useless"))] {
        let mut bench = begun();
        let (leg, sdp) = (ONE, again);
        assert_eq!(bench.signal(SignalEvent::Answered { leg, sdp }), next);
    }
}

/// Somebody has answered, and hangs up before the caller could be told. The other line goes on all
/// the time, so nothing is lost.
#[test]
fn an_answer_that_is_taken_back_costs_nothing() {
    for has_made in [false, true] {
        let mut bench = Bench::two_tried(3);
        bench.signal(rings(TWO));
        bench.answer(ONE);
        bench.agreed(ONE);
        assert_eq!(bench.gone(ONE, Gone::HungUp), [close(ONE)]);
        if has_made {
            assert_eq!(bench.ours(HELP, T0), []);
        }
        let mut out = bench.answer(TWO);
        out.extend(bench.agreed(TWO));
        if !has_made {
            // This was made for the first line, and is made again.
            out.extend(bench.ours(HELP, T0));
        }
        assert_eq!(out.last(), Some(&makes_answer(Some(TWO))), "{out:?}");
        let out = bench.ours(HELP, T0);
        assert_eq!(out[..2], [joins(TWO), answers()]);
        assert_eq!(entries(&out), [(Some(2), true)]);
        bench.ends_with(TWO);
    }
}

#[test]
fn a_refusal_gives_the_next_line_its_turn_at_once() {
    let mut bench = Bench::one_tried(2);
    bench.signal(rings(ONE));
    let expected = [&[close(ONE)][..], &tries(TWO, HELP)].concat();
    assert_eq!(bench.refuses(ONE, 486), expected);
    bench.ours(TWO, U0);
    bench.takes(TWO);
    bench.ends_with(TWO);
}

/// The voice says that nobody can be reached, so it has to stop as soon as that is not true, and to
/// come back when it is true again.
#[test]
fn the_sentence_stops_when_a_line_rings_and_begins_again_when_that_is_over() {
    let mut bench = Bench::one_tried(1);
    assert_eq!(bench.wait(3), []);
    // The only line has not replied for 4 seconds, and is still called.
    assert_eq!(bench.wait(1), [makes_answer(None), play(HELP)]);
    assert_eq!(bench.hears_sentence(), [answers()]);
    assert_eq!(bench.signal(rings(ONE)), [rings_for_caller()]);
    // The tone is ready, and that is no sentence.
    let heard = bench.exchange.help.values().next().unwrap();
    let before = heard.listener.heard_since;
    bench.now += Duration::from_secs(1);
    assert_eq!(bench.ready(HELP), []);
    let heard = bench.exchange.help.values().next().unwrap();
    assert_eq!(heard.listener.heard_since, before);
    assert_eq!(bench.refuses(ONE, 486), [close(ONE), play(HELP)]);
    let heard = bench.exchange.help.values().next().unwrap();
    assert_eq!(heard.listener.heard_since, None);

    // The next round, and somebody answers there.
    let mut out = Vec::new();
    while out.is_empty() {
        out = bench.wait(1);
    }
    assert_eq!(out, tries(TWO, HELP));
    let out = bench.ours(TWO, U0);
    assert_eq!((called(&out), entries(&out)), (vec![1], vec![]));
    let out = bench.answer(TWO);
    assert_eq!(out.last(), Some(&rings_for_caller()));
    // The phone has its answer already. So it is joined, and the two agree again.
    let out = bench.agreed(TWO);
    assert_eq!(out[0], joins(TWO));
    let (leg, id, like) = (HELP, U0, Some(TWO));
    let again = Output::Sound(SoundOrder::MakeOffer { leg, id, like });
    assert_eq!(out[1], again);
    assert_eq!(entries(&out), [(Some(1), true)]);
    assert_eq!(out.len(), 3);
    bench.ends_with(TWO);
}

/// Before the phone has our answer, it can still hear that it rings.
#[test]
fn a_line_that_rings_before_the_sentence_begins_is_what_the_caller_hears() {
    let mut bench = Bench::one_tried(1);
    assert_eq!(bench.wait(4), [makes_answer(None), play(HELP)]);
    let silence = Output::Sound(SoundOrder::Silence { leg: HELP });
    assert_eq!(bench.signal(rings(ONE)), [silence, progress()]);
    // What sound has made for the sentence is not used, and the time for it is over.
    assert_eq!(bench.hears_sentence(), []);
    assert_eq!(bench.wait(10), []);
    bench.answer(ONE);
    assert_eq!(bench.agreed(ONE), [makes_answer(Some(ONE))]);
    assert_eq!(bench.ours(HELP, T0)[..2], [joins(ONE), answers()]);
    bench.ends_with(ONE);
}

/// It says where it listens when it has our offer, and only then the line can be told.
#[test]
fn a_phone_that_wants_our_offer_gets_it_with_the_answer() {
    let mut bench = Bench::with_lines(1);
    let out = bench.signal(SignalEvent::Called {
        leg: HELP,
        record: record_of(HELP),
        from: caller(),
        address: Where::Direct(place("101", 1).address),
        is_at_home: true,
        dialled: Dialled::parse("000").unwrap(),
        unknown: None,
        shown: None,
        sdp: None,
    });
    let expected = [open(HELP, place("101", 1).address)];
    assert_eq!(out, [&expected[..], &tries(ONE, HELP)].concat());
    bench.ours(ONE, U0);
    bench.answer(ONE);
    let (leg, id, like) = (HELP, T0, Some(ONE));
    let make = Output::Sound(SoundOrder::MakeOffer { leg, id, like });
    assert_eq!(bench.agreed(ONE), [make]);
    assert_eq!(bench.ours(HELP, T0)[..2], [joins(ONE), answers()]);
    let their_answer = sdp("their answer");
    let out = bench.signal(SignalEvent::Accepted {
        leg,
        id,
        sdp: their_answer.clone(),
    });
    let take = Output::Sound(SoundOrder::TakeAnswer {
        leg,
        id,
        sdp: their_answer,
    });
    let (leg, id, like) = (ONE, U1, Some(HELP));
    let tell = Output::Sound(SoundOrder::MakeOffer { leg, id, like });
    assert_eq!(out, [take, tell]);
    // Even if nobody could use what it has said, the call stays.
    let (leg, id, why) = (HELP, T0, Unusable::NoCommonCodec);
    bench.sound(SoundEvent::Unusable { leg, id, why });
    bench.ends_with(ONE);
}

/// An app then dials with the mobile phone that it is on, and nobody can use a voice on a text
/// phone. As long as a line can still take the call, they wait like everybody else.
#[test]
fn whoever_cannot_hear_the_sentence_is_told_no_when_it_would_begin() {
    let mut with_an_app = site_with_lines(1);
    with_an_app.extensions[0].devices[0].kind = DeviceKind::App;
    for (site, number) in [(with_an_app, "000"), (site_with_lines(1), "106")] {
        let begun = || {
            let mut bench = Bench::at(site.clone());
            bench.call_from(HELP, caller(), number);
            let out = bench.ours(ONE, U0);
            let Output::Signal(SignalOrder::Call { to, .. }) = &out[0] else {
                panic!("{out:?}");
            };
            let to_send = Dialled::parse(number).unwrap().emergency().unwrap();
            let expected = Destination::Trunk {
                trunk: TrunkId(1),
                number: ToSend::Emergency(to_send),
            };
            assert_eq!(*to, expected);
            bench
        };
        let over = [end(HELP, Cause::NoTrunk), close(HELP)];
        let mut bench = begun();
        assert_eq!(bench.refuses(ONE, 404), [&[close(ONE)][..], &over].concat());
        assert!(bench.is_empty());

        // The line has not said a word.
        let mut bench = begun();
        assert_eq!(bench.wait(3), []);
        let out = bench.wait(1);
        assert_eq!(out[..2], [end(ONE, Cause::NoAnswer), close(ONE)]);
        assert_eq!(out[2..], over);
        assert!(bench.is_empty());

        let mut bench = begun();
        assert_eq!(bench.signal(rings(ONE)), [progress()]);
        assert_eq!(bench.wait(300), []);
        bench.takes(ONE);
        bench.ends_with(ONE);

        // With an answer from us, an app would take this for a call that somebody has ended.
        let mut bench = begun();
        bench.hears_line(ONE);
        assert_eq!(bench.wait(300), []);
        assert_eq!(bench.refuses(ONE, 503), [&[close(ONE)][..], &over].concat());
        assert!(bench.is_empty());
    }
}

/// Six more rounds, and two minutes after the last of them. However often a line is called, it has
/// one entry.
#[test]
fn whoever_waits_is_called_for_again_and_each_line_has_one_entry() {
    let mut bench = Bench::with_lines(2);
    let mut out = bench.help();
    let (mut calls, mut written) = (Vec::new(), Vec::new());
    let mut seconds = 0;
    let mut next = 1;
    loop {
        // Every line that begins refuses at once.
        while out.contains(&opens(line(next))) {
            let made = bench.ours(line(next), U0);
            calls.extend(called(&made));
            written.extend(entries(&made));
            out = bench.refuses(line(next), 404);
            next += 1;
        }
        if seconds == 0 {
            assert_eq!(bench.hears_sentence(), [answers()]);
        }
        if bench.is_empty() {
            break;
        }
        seconds += 1;
        out = bench.wait(1);
    }
    let rounds = 1 + limits::MORE_ROUNDS;
    assert_eq!(calls, [1, 2].repeat(rounds));
    assert_eq!(written, [(Some(1), false), (Some(2), false)]);
    let rounds = limits::MORE_ROUNDS_EVERY * u32::try_from(limits::MORE_ROUNDS).unwrap();
    assert_eq!(seconds, (rounds + limits::SENTENCE_TIME).as_secs());
}

/// Two minutes after the last attempt has ended. That can be one without any reply, or one that
/// never comes further than its first.
#[test]
fn a_call_has_an_end_however_long_each_attempt_takes() {
    let cases = [
        (false, [0, 34, 74, 114, 154, 194, 234], 386),
        (true, [0, 45, 95, 145, 195, 245, 295], 456),
    ];
    for (replies, expected, over) in cases {
        let mut bench = Bench::with_lines(1);
        let mut out = bench.help();
        let (mut calls, mut seconds) = (Vec::new(), 0);
        while !bench.is_empty() {
            let next = line(calls.len() as u64 + 1);
            if out.contains(&opens(next)) {
                assert_eq!(called(&bench.ours(next, U0)), [1]);
                calls.push(seconds);
            }
            let (leg, began) = (line(calls.len() as u64), calls[calls.len() - 1]);
            if replies && seconds == began + 1 {
                assert_eq!(bench.signal(SignalEvent::Trying { leg }), []);
            } else if !replies && seconds == began + 32 {
                assert_eq!(bench.refuses(leg, 0), [close(leg)]);
            }
            if out.contains(&play(HELP)) {
                assert_eq!(bench.hears_sentence(), [answers()]);
            }
            seconds += 1;
            out = bench.wait(1);
        }
        assert_eq!(calls, expected);
        assert_eq!(seconds, over);
    }

    // One that rings at last is what the caller hears, for as long as it rings.
    let mut bench = Bench::one_tried(1);
    bench.signal(SignalEvent::Trying { leg: ONE });
    assert!(bench.wait(15).contains(&play(HELP)));
    bench.hears_sentence();
    for second in 16..=45 {
        let out = bench.wait(1);
        match second {
            40 => assert_eq!(out, [end(ONE, Cause::NoAnswer), close(ONE)]),
            45 => assert_eq!(out, tries(TWO, HELP)),
            _ => assert_eq!(out, []),
        }
    }
    bench.ours(TWO, U0);
    bench.signal(SignalEvent::Trying { leg: TWO });
    bench.wait(39);
    assert_eq!(bench.signal(rings(TWO)), [rings_for_caller()]);
    assert_eq!(bench.wait(3600), []);
    bench.answer(TWO);
    bench.agreed(TWO);
    bench.ends_with(TWO);
}

/// A line that rings is not ended by the time after which the sentence ends.
#[test]
fn a_line_can_ring_for_ever() {
    let mut bench = Bench::one_tried(1);
    bench.wait(4);
    bench.hears_sentence();
    bench.signal(rings(ONE));
    assert_eq!(bench.wait(3600), []);
    bench.answer(ONE);
    bench.agreed(ONE);
    bench.ends_with(ONE);
}

// A line that is heard before anybody answers there.

fn takes_answer(line: LegId, what: &str) -> Output {
    let (leg, id, sdp) = (line, U0, sdp(what));
    Output::Sound(SoundOrder::TakeAnswer { leg, id, sdp })
}

fn listens() -> Output {
    let early = Some(sdp("ours"));
    Output::Signal(SignalOrder::Progress { leg: HELP, early })
}

impl Bench {
    fn plays(&mut self, leg: LegId) -> Vec<Output> {
        let early = Some(sdp("a voice"));
        self.signal(SignalEvent::Rings { leg, early })
    }

    /// The phone has no answer yet, and this line is the first one that it hears.
    fn hears_line(&mut self, line: LegId) {
        assert!(self.plays(line).contains(&takes_answer(line, "a voice")));
        assert_eq!(self.agreed(line), [makes_answer(Some(line))]);
        assert_eq!(self.ours(HELP, T0), [joins(line), listens()]);
    }

    fn speaks(&mut self) -> Vec<Output> {
        self.sound(SoundEvent::FirstSound { leg: HELP })
    }
}

/// Most services only play their tone, and then somebody answers. The phone gets that answer.
#[test]
fn whoever_calls_hears_a_line_before_anybody_answers() {
    let mut bench = Bench::one_tried(2);
    bench.hears_line(ONE);
    assert_eq!(bench.speaks(), []);
    assert_eq!(bench.wait(20), []);
    let out = bench.answer(ONE);
    let take = takes_answer(ONE, "their answer");
    assert_eq!(out[..3], [take, joins(ONE), answers()]);
    assert_eq!(entries(&out), [(Some(1), true)]);
    assert_eq!(out.len(), 4);
    bench.ends_with(ONE);
}

/// Some never send an answer. For the record, nobody has answered.
#[test]
fn a_service_that_never_answers_is_heard_all_the_same() {
    let mut bench = Bench::one_tried(1);
    bench.hears_line(ONE);
    assert_eq!(bench.speaks(), []);
    assert_eq!(bench.wait(3600), []);
    let expected = [close(HELP), end(ONE, Cause::HungUp), close(ONE)];
    assert_eq!(bench.gone(HELP, Gone::HungUp), expected);
    assert!(bench.is_empty());
}

/// Otherwise somebody would ask what has happened, and hear nothing.
#[test]
fn a_phone_that_sends_no_sound_before_an_answer_gets_one() {
    let mut bench = Bench::one_tried(1);
    bench.hears_line(ONE);
    assert_eq!(bench.wait(1), [answers()]);
    assert_eq!(bench.wait(180), []);
    // Now it is one that has an answer, and hears from us what the line has said.
    let out = bench.answer(ONE);
    let (leg, id, like) = (HELP, U0, Some(ONE));
    let tell = Output::Sound(SoundOrder::MakeOffer { leg, id, like });
    let take = takes_answer(ONE, "their answer");
    assert_eq!(out[..3], [take, joins(ONE), tell]);
    assert_eq!(entries(&out), [(Some(1), true)]);
    bench.ends_with(ONE);

    // If the line has gone before that, nobody waits for sound any more.
    let mut bench = Bench::one_tried(1);
    bench.hears_line(ONE);
    let out = bench.refuses(ONE, 503);
    assert_eq!(out, [close(ONE), play(HELP), makes_answer(None)]);
    assert_eq!(bench.wait(1), fails(Cause::NoTrunk));
}

fn fails(why: Cause) -> [Output; 2] {
    [end(HELP, why), close(HELP)]
}

/// It hears nobody before it has our offer, and that only comes with an answer.
#[test]
fn a_phone_that_wants_our_offer_gets_it_as_soon_as_there_is_something_to_hear() {
    let mut bench = Bench::with_lines(1);
    bench.signal(SignalEvent::Called {
        leg: HELP,
        record: record_of(HELP),
        from: caller(),
        address: Where::Direct(place("101", 1).address),
        is_at_home: true,
        dialled: Dialled::parse("000").unwrap(),
        unknown: None,
        shown: None,
        sdp: None,
    });
    bench.ours(ONE, U0);
    let take = takes_answer(ONE, "a voice");
    assert_eq!(bench.plays(ONE), [take, progress()]);
    let (leg, id, like) = (HELP, T0, Some(ONE));
    let make = Output::Sound(SoundOrder::MakeOffer { leg, id, like });
    assert_eq!(bench.agreed(ONE), [make]);
    assert_eq!(bench.ours(HELP, T0), [joins(ONE), answers()]);
    let sdp = sdp("their answer");
    bench.signal(SignalEvent::Accepted { leg, id, sdp });
    assert_eq!(bench.wait(300), []);
    let out = bench.answer(ONE);
    assert_eq!(entries(&out), [(Some(1), true)]);
    bench.ends_with(ONE);
}

/// The tone comes from us then, because the phone makes none as long as it plays what it gets.
#[test]
fn after_a_line_that_was_heard_the_caller_hears_the_next_thing() {
    // Another line that plays something.
    let mut bench = Bench::two_tried(2);
    bench.hears_line(ONE);
    bench.speaks();
    assert_eq!(bench.plays(TWO), [takes_answer(TWO, "a voice")]);
    assert_eq!(bench.agreed(TWO), []);
    // The other line is heard once there is an answer that was made for it, and until then the
    // tone, so that the caller never hears nothing.
    let out = bench.refuses(ONE, 503);
    let expected = [close(ONE), rings_for_caller(), makes_answer(Some(TWO))];
    assert_eq!(out, expected);
    assert_eq!(bench.ours(HELP, T0), [joins(TWO), listens()]);
    // Nobody is left.
    let out = bench.refuses(TWO, 503);
    assert_eq!(out, [close(TWO), play(HELP), makes_answer(None)]);
    assert_eq!(bench.hears_sentence(), [answers()]);

    // One that only rings.
    let mut bench = Bench::two_tried(2);
    bench.hears_line(ONE);
    bench.speaks();
    assert_eq!(bench.signal(rings(TWO)), []);
    let out = bench.refuses(ONE, 503);
    assert_eq!(out, [close(ONE), rings_for_caller()]);
    bench.answer(TWO);
    assert_eq!(bench.agreed(TWO), [makes_answer(Some(TWO))]);
    assert_eq!(bench.ours(HELP, T0)[..2], [joins(TWO), answers()]);
    bench.ends_with(TWO);

    // And one that is called only now.
    let mut bench = Bench::one_tried(2);
    bench.hears_line(ONE);
    let out = bench.refuses(ONE, 503);
    let next = tries(TWO, HELP);
    assert_eq!(
        out,
        [&[close(ONE)][..], &next, &[rings_for_caller()]].concat()
    );
}

/// It makes the tone itself, and has nothing from us with which it could hear another one.
#[test]
fn a_phone_that_waits_for_our_offer_gets_no_tone_from_us() {
    let mut bench = Bench::with_lines(2);
    bench.exchange.has_sentence = false;
    bench.call_without_offer(HELP);
    bench.ours(ONE, U0);
    bench.wait(2);
    bench.ours(TWO, U0);
    bench.plays(ONE);
    bench.agreed(ONE);
    assert!(bench.ours(HELP, T0).contains(&joins(ONE)));
    assert_eq!(bench.refuses(ONE, 503), [close(ONE)]);
    assert_eq!(bench.signal(rings(TWO)), [progress()]);
    // Whoever answers there is heard all the same.
    bench.answer(TWO);
    let out = bench.agreed(TWO);
    assert_eq!(out[..2], [joins(TWO), answers()]);
    assert!(bench.is_connected_with(TWO));
}

/// The phone has its answer from us already.
#[test]
fn whoever_hears_the_sentence_hears_a_line_as_soon_as_there_is_sound() {
    let mut bench = Bench::one_tried(1);
    bench.wait(4);
    bench.hears_sentence();
    let take = takes_answer(ONE, "a voice");
    assert_eq!(bench.plays(ONE), [take, rings_for_caller()]);
    assert_eq!(bench.agreed(ONE), [joins(ONE)]);
    assert_eq!(bench.wait(60), []);
    // After so long, the line has another turn.
    let out = bench.refuses(ONE, 503);
    let next = tries(TWO, HELP);
    assert_eq!(out, [&[close(ONE), play(HELP)][..], &next].concat());
}

/// At three addresses with one password, so the last one of them has no place, and only listens.
#[test]
fn a_line_that_is_new_is_tried_for_whoever_waits() {
    let mut bench = Bench::new();
    for n in 1..=3 {
        let leg = urgent(n.into());
        assert!(bench.help_from(n, caller()).contains(&play(leg)));
        bench.ours(leg, T0);
        assert_eq!(bench.ready(leg).len(), 1);
    }
    assert_eq!(bench.wait(70), []);
    let out = bench.handle(Input::Site(Arc::new(site_with_lines(1))));
    let expected = [tries(ONE, urgent(1)), tries(TWO, urgent(2))];
    assert_eq!(out, expected.concat());
    for n in 2..=3 {
        bench.gone(urgent(n), Gone::HungUp);
    }
    // It can go again before anybody is called there.
    assert_eq!(bench.handle(Input::Site(Arc::new(site()))), []);
    assert_eq!(called(&bench.ours(ONE, U0)), [1]);
    bench.answer(ONE);
    bench.agreed(ONE);
    bench.ends_with(ONE);
}

/// Neither time nor a site without anything, and not even a phone that dials again.
#[test]
fn nothing_ends_a_call_in_which_somebody_has_answered() {
    let mut bench = Bench::one_tried(1);
    bench.takes(ONE);
    let mut empty = site();
    empty.extensions.clear();
    assert_eq!(bench.handle(Input::Site(Arc::new(empty))), []);
    assert_eq!(bench.wait(5 * 3600), []);
    let since = bench.now;
    assert_eq!(bench.sound(SoundEvent::Quiet { leg: HELP, since }), []);
    assert_eq!(bench.sound(SoundEvent::Quiet { leg: ONE, since }), []);
    for n in 2..100 {
        let out = bench.call_from(urgent(n), caller(), "000");
        assert!(!out.contains(&end(HELP, Cause::MadeRoom)), "{n}");
        bench.now += Duration::from_secs(1);
    }
    for n in 2..100 {
        bench.gone(urgent(n), Gone::HungUp);
    }
    bench.ends_with(ONE);

    // When something breaks in it, the two talk on without us.
    let mut bench = Bench::one_tried(1);
    bench.takes(ONE);
    bench.exchange.fuse = Some(0);
    assert_eq!(bench.signal(rings(ONE)), []);
    assert_eq!(bench.exchange.caught(), 1);
    assert_eq!(bench.wait(5 * 3600), []);
    let expected = [end(HELP, Cause::HungUp), close(HELP), close(ONE)];
    assert_eq!(bench.gone(ONE, Gone::HungUp), expected);
    assert!(bench.is_empty());
}

/// Such a phone says where it listens only when it has our answer. If something breaks before that,
/// the two would never hear each other, and nobody would say so.
#[test]
fn two_that_do_not_hear_each_other_yet_do_not_go_on_after_a_fault() {
    for has_replied in [false, true] {
        let mut bench = Bench::with_lines(1);
        bench.call_without_offer(HELP);
        bench.ours(ONE, U0);
        assert_eq!(entries(&bench.takes(ONE)), [(Some(1), true)]);
        assert!(bench.is_connected_with(ONE));
        if has_replied {
            let (leg, id, sdp) = (HELP, T0, sdp("their answer"));
            bench.signal(SignalEvent::Accepted { leg, id, sdp });
        }
        bench.exchange.fuse = Some(0);
        let out = bench.signal(rings(ONE));
        assert_eq!(bench.exchange.caught(), 1);
        if has_replied {
            assert_eq!(bench.exchange.pairs.len(), 1);
            continue;
        }
        let why = Cause::NoTrunk;
        let expected = [end(HELP, why), close(HELP), end(ONE, why), close(ONE)];
        assert_eq!(out, expected);
        assert!(bench.is_empty());
    }
}

/// To hold the call, or to use another codec, as with any other phone.
#[test]
fn both_ends_can_agree_again() {
    let mut bench = Bench::one_tried(1);
    bench.takes(ONE);
    for (from, other, by) in [(HELP, ONE, U1), (ONE, HELP, U0)] {
        let (leg, id) = (from, OfferId { n: 1, ..T0 });
        let offer = sdp("hold");
        let out = bench.signal(SignalEvent::Offered {
            leg,
            id,
            sdp: Some(offer.clone()),
        });
        let take = Output::Sound(SoundOrder::TakeOffer {
            leg,
            id,
            sdp: offer,
        });
        let (leg, id, like) = (other, by, Some(from));
        let tell = Output::Sound(SoundOrder::MakeOffer { leg, id, like });
        assert_eq!(out, [take, tell]);
        let (leg, id) = (other, by);
        let out = bench.sound(SoundEvent::NoNews { leg, id });
        assert_eq!(out.len(), 1);
        assert_eq!(bench.ours(from, OfferId { n: 1, ..T0 }).len(), 1);
        // In a call for help nobody hears music in place of the other one.
        assert_eq!(bench.turns(from, false, false), []);
    }
    bench.ends_with(ONE);
}

/// Another call is on the first line already.
/// Signalling has not heard from it for a while, although it did before.
#[test]
fn a_line_that_has_fallen_silent_comes_after_another_one() {
    use TrunkState::{NoReply, Ready, SignInFailed};
    let first = |states: &[TrunkState]| {
        let mut bench = Bench::with_lines(2);
        for state in states {
            let (trunk, state) = (TrunkId(1), *state);
            bench.signal(SignalEvent::Trunk { trunk, state });
        }
        bench.help();
        called(&bench.ours(ONE, U0))
    };
    for (states, expected) in [
        (&[Ready, NoReply][..], 2),
        (&[Ready, SignInFailed, NoReply], 2),
        // Some never reply to a question.
        (&[NoReply], 1),
        (&[Ready, NoReply, Ready], 1),
        (&[Ready, SignInFailed], 1),
    ] {
        assert_eq!(first(states), [expected], "{states:?}");
    }
}

#[test]
fn a_line_with_room_comes_before_a_full_one() {
    let mut site = site_with_lines(2);
    site.trunks[0].calls = 1;
    let mut bench = Bench::at(site);
    bench.help();
    assert_eq!(called(&bench.ours(ONE, U0)), [1]);
    bench.signal(rings(ONE));
    let other = Caller::Device(device("102", 1));
    let out = bench.call_from(urgent(2), other.clone(), "000");
    assert!(out.ends_with(&tries(TWO, urgent(2))), "{out:?}");
    assert_eq!(called(&bench.ours(TWO, U0)), [2]);
    bench.gone(urgent(2), Gone::Cancelled);
    // As soon as it has room, it is the first one again.
    bench.gone(HELP, Gone::Cancelled);
    bench.call_from(urgent(3), other, "000");
    assert_eq!(called(&bench.ours(THREE, U0)), [1]);
}

/// Of the calls of one phone, the one that hears the sentence goes first, then one that nobody has
/// answered, and never one with somebody on the line.
#[test]
fn which_own_call_gives_way() {
    let dial = |bench: &mut Bench, n| bench.call_from(urgent(n), caller(), "000");
    let ends = |out: &[Output]| {
        let ends = out.iter().filter_map(|output| match output {
            Output::Signal(SignalOrder::End { leg, why }) if leg.maker == Maker::Signalling => {
                Some((leg.n, *why))
            }
            _ => None,
        });
        ends.collect::<Vec<_>>()
    };
    let mut bench = Bench::with_lines(1);
    dial(&mut bench, 1);
    bench.ours(line(1), U0);
    bench.signal(rings(line(1)));
    dial(&mut bench, 2);
    bench.refuses(line(2), 404);
    // The first one rings, and the second one hears that nobody can be reached.
    let out = dial(&mut bench, 3);
    assert_eq!(ends(&out), [(2, Cause::MadeRoom)]);
    // Two are tried, so it is the older one.
    let out = dial(&mut bench, 4);
    assert_eq!(ends(&out), [(1, Cause::MadeRoom)]);
    for n in [3, 4] {
        bench.ours(line(n), U0);
        bench.answer(line(n));
        bench.agreed(line(n));
        assert_eq!(bench.ours(urgent(n), T0).len(), 3);
    }
    // Both talk. Whoever dials now hears the sentence, without a try.
    let out = dial(&mut bench, 5);
    assert_eq!(ends(&out), []);
    assert!(out.contains(&play(urgent(5))), "{out:?}");
    assert_eq!(entries(&out), [(None, false)]);
    let out = dial(&mut bench, 6);
    assert_eq!(ends(&out), [(5, Cause::MadeRoom)]);
    assert_eq!(bench.exchange.help.len(), 3);
}

/// Somebody else cannot take the place of a call as long as a line is tried for it.
#[test]
fn only_whoever_hears_the_sentence_gives_way_to_others() {
    let mut site = site_with_lines(1);
    site.trunks[0].calls = 1;
    let mut bench = Bench::at(site);
    for n in 1..=4 {
        bench.help_from(n, STRANGER);
        bench.ours(line(n.into()), U0);
        bench.signal(rings(line(n.into())));
    }
    assert_eq!(bench.wait(3600), []);
    let out = bench.help_from(5, STRANGER);
    assert_eq!(out[0], end(urgent(5), Cause::Full));
    assert_eq!(entries(&out), [(None, false)]);

    bench.refuses(line(3), 486);
    bench.ours(urgent(3), T0);
    bench.ready(urgent(3));
    // The line is tried again later, and this caller has some time left for that.
    bench.wait(limits::SENTENCE_PROTECTED.as_secs() - 1);
    bench.refuses(line(5), 486);
    assert_eq!(bench.help_from(6, STRANGER)[0], end(urgent(6), Cause::Full));
    bench.wait(1);
    let out = bench.help_from(7, STRANGER);
    assert_eq!(out[0], end(urgent(3), Cause::MadeRoom));
}

/// A line needs a leg as well. Whoever only listens, and has no place, gives way for that.
#[test]
fn a_line_is_tried_only_with_a_leg_that_is_free() {
    let mut bench = Bench::with_lines(1);
    bench.exchange.most_legs = 1;
    let out = bench.help();
    assert_eq!(orders(out.clone())[2..], [makes_answer(None), play(HELP)]);
    assert_eq!(entries(&out), [(None, false)]);

    // At three addresses with one password, so that the last one has no place.
    let mut bench = Bench::with_lines(1);
    for n in 1..=3 {
        let out = bench.help_from(n, caller());
        assert_eq!(out.contains(&play(urgent(n.into()))), n == 3);
    }
    assert_eq!(bench.exchange.legs.len(), 5);
    bench.exchange.most_legs = 5;
    let other = Caller::Device(device("102", 1));
    let out = bench.help_from(4, other.clone());
    assert_eq!(out[0], end(urgent(3), Cause::MadeRoom));
    // The caller has that leg now, and nobody else gives way for a line.
    assert!(out.contains(&play(urgent(4))), "{out:?}");
    assert_eq!(bench.exchange.legs.len(), 5);
    let out = bench.help_from(5, other.clone());
    assert_eq!(out[0], end(urgent(5), Cause::Full));

    // With room for the caller, but not for two lines.
    let mut bench = Bench::with_lines(1);
    for n in 1..=3 {
        bench.help_from(n, caller());
    }
    bench.exchange.most_legs = 7;
    let out = bench.help_from(4, other);
    assert_eq!(out[0], end(urgent(3), Cause::MadeRoom));
    assert!(out.ends_with(&tries(THREE, urgent(4))), "{out:?}");
}

/// It gets no answer, because the leg is that of another call. But nobody calls for help without an
/// entry.
#[test]
fn a_second_call_with_the_same_leg_has_an_entry() {
    let mut bench = Bench::one_tried(1);
    let out = bench.signal(SignalEvent::Called {
        leg: HELP,
        record: record_of(urgent(9)),
        from: STRANGER,
        address: Where::Direct([192, 168, 9, 9].into()),
        is_at_home: false,
        dialled: Dialled::parse("000").unwrap(),
        unknown: None,
        shown: None,
        sdp: None,
    });
    let [Output::Journal(Store::Emergency, Entry::Emergency { record, tried, .. })] = &out[..]
    else {
        panic!("{out:?}");
    };
    assert_eq!((*record, tried), (record_of(urgent(9)), &None));
    bench.takes(ONE);
    bench.ends_with(ONE);
}

/// Wherever something breaks: the phone is told no, or hears the sentence, or its line can still
/// take the call. No leg is left over, and each call has one entry for each thing that was done.
#[test]
fn whatever_breaks_nobody_waits_in_silence() {
    type Act = fn(&mut Bench) -> Vec<Output>;
    let steps: [Act; 7] = [
        |bench| bench.help(),
        |bench| bench.ours(ONE, U0),
        |bench| bench.wait(2),
        |bench| bench.ours(TWO, U0),
        |bench| bench.signal(rings(ONE)),
        |bench| bench.refuses(TWO, 486),
        |bench| bench.answer(ONE),
    ];
    let (mut told_no, mut connected, mut listening) = (0, 0, 0);
    for (n, step) in steps.iter().enumerate() {
        for fuse in 0.. {
            let mut bench = Bench::with_lines(2);
            let mut out = Vec::new();
            for before in &steps[..n] {
                out.extend(before(&mut bench));
            }
            bench.exchange.fuse = Some(fuse);
            let now = step(&mut bench);
            if bench.exchange.fuse.take().is_some() {
                break;
            }
            assert_eq!(bench.exchange.caught(), 1);
            out.extend(now.iter().cloned());
            let has_ended = now.contains(&end(HELP, Cause::NoTrunk));
            assert_eq!(bench.is_empty(), has_ended, "{n} {fuse}: {now:?}");
            if has_ended {
                told_no += 1;
            } else if out.contains(&play(HELP)) {
                listening += 1;
                assert_eq!(bench.hears_sentence().first(), Some(&answers()));
            }
            // Whatever goes on can still be answered.
            let legs: Vec<_> = bench.exchange.legs.keys().copied().collect();
            if let Some(line) = legs.into_iter().find(|leg| leg.maker == Maker::Exchange) {
                out.extend(bench.ours(line, U0));
                let taken = bench.takes(line);
                assert!(taken.contains(&joins(line)), "{n} {fuse}: {taken:?}");
                out.extend(taken);
                connected += 1;
            }
            if !has_ended {
                out.extend(bench.gone(HELP, Gone::HungUp));
            }
            assert!(bench.is_empty(), "{n} {fuse}");
            let entries = entries(&out);
            let single: BTreeSet<_> = entries.iter().collect();
            assert_eq!(single.len(), entries.len(), "{n} {fuse}: {entries:?}");
            assert!(!entries.is_empty(), "{n} {fuse}");
        }
    }
    assert!(told_no > 0 && connected > 0 && listening > 0);
}

/// Somebody dials this number at this site, and what looks for a line breaks at once. That can be
/// before it has begun or after that. With what comes out.
fn broken_at_the_beginning(site: &Site, number: &str) -> [(Bench, Vec<Output>); 2] {
    let mut all = Vec::new();
    for fuse in 0.. {
        let mut bench = Bench::at(site.clone());
        bench.exchange.fuse = Some(fuse);
        let out = bench.call_from(HELP, caller(), number);
        if bench.exchange.fuse.take().is_some() {
            break;
        }
        // Otherwise the second one begins later.
        if out.contains(&opens(TWO)) {
            all.push((bench, orders(out)));
        }
    }
    all.try_into().ok().expect("two places where it breaks")
}

/// Nobody can say then which line is next. So the caller hears the sentence, and two lines can still
/// take the call.
#[test]
fn if_the_search_breaks_at_the_beginning_two_lines_are_called() {
    let site = site_with_lines(3);
    for (mut bench, out) in broken_at_the_beginning(&site, "000") {
        let both = [tries(ONE, HELP), tries(TWO, HELP)].concat();
        let sentence = [makes_answer(None), play(HELP)];
        assert_eq!(out[2..], [both, sentence.to_vec()].concat());
        assert_eq!(called(&bench.ours(ONE, U0)), [1]);
        assert_eq!(called(&bench.ours(TWO, U0)), [2]);
        assert_eq!(bench.hears_sentence(), [answers()]);
        assert_eq!(bench.signal(rings(TWO)), [rings_for_caller()]);
        assert_eq!(bench.refuses(ONE, 486), [close(ONE)]);
        bench.answer(TWO);
        assert_eq!(bench.agreed(TWO)[0], joins(TWO));
        bench.ends_with(TWO);
    }

    // Of the office of the caller, and with room. If there is none, it can have some all the same.
    let mut site = site_with_lines(4);
    site.trunks[0].office = OfficeId(2);
    site.trunks[2].calls = 0;
    site.emergency.retain(|route| route.trunk != TrunkId(2));
    let mut full = site_with_lines(2);
    full.trunks.iter_mut().for_each(|trunk| trunk.calls = 0);
    for (site, expected) in [(site, [4, 2]), (full, [1, 2])] {
        for (mut bench, _) in broken_at_the_beginning(&site, "000") {
            let lines = [ONE, TWO].map(|leg| called(&bench.ours(leg, U0))[0]);
            assert_eq!(lines, expected);
        }
    }
}

/// From then on nobody ends what is tried, so the call must have an end. A line that rings is never
/// cut off by that.
#[test]
fn a_call_whose_search_has_broken_does_not_go_on_for_ever() {
    let says_100 = |bench: &mut Bench| {
        for leg in [ONE, TWO] {
            bench.ours(leg, U0);
            assert_eq!(bench.signal(SignalEvent::Trying { leg }), []);
        }
    };
    let is_over = |out: &[Output], cause| {
        assert_eq!(out[..2], [end(HELP, cause), close(HELP)], "{out:?}");
    };
    let site = site_with_lines(2);
    let sentence = limits::SENTENCE_TIME.as_secs();
    for (mut bench, _) in broken_at_the_beginning(&site, "000") {
        says_100(&mut bench);
        bench.hears_sentence();
        assert_eq!(bench.wait(sentence - 1), []);
        is_over(&bench.wait(1), Cause::NoTrunk);
        assert!(bench.is_empty());
    }
    for (mut bench, _) in broken_at_the_beginning(&site, "000") {
        says_100(&mut bench);
        bench.hears_sentence();
        bench.wait(100);
        bench.signal(rings(ONE));
        assert_eq!(bench.wait(3600), []);
        assert_eq!(bench.refuses(ONE, 480), [close(ONE), play(HELP)]);
        assert_eq!(bench.wait(sentence - 1), []);
        is_over(&bench.wait(1), Cause::NoTrunk);
    }

    // The same if there is no sentence for the caller, only sooner.
    let silent = limits::SENTENCE_AFTER.as_secs();
    for (mut bench, out) in broken_at_the_beginning(&site, "106") {
        assert!(!out.contains(&play(HELP)));
        says_100(&mut bench);
        assert_eq!(bench.wait(silent - 1), []);
        is_over(&bench.wait(1), Cause::NoTrunk);
        assert!(bench.is_empty());
    }
    for (mut bench, _) in broken_at_the_beginning(&site, "106") {
        says_100(&mut bench);
        bench.refuses(ONE, 486);
        assert_eq!(bench.signal(rings(TWO)), [progress()]);
        assert_eq!(bench.wait(300), []);
        bench.takes(TWO);
        bench.ends_with(TWO);
    }
    for (mut bench, _) in broken_at_the_beginning(&site, "106") {
        says_100(&mut bench);
        assert_eq!(bench.refuses(ONE, 486), [close(ONE)]);
        is_over(&bench.refuses(TWO, 486)[1..], Cause::NoTrunk);
    }

    // It can also break later.
    let mut count = 0;
    for fuse in 0.. {
        let mut bench = Bench::one_tried(1);
        bench.wait(1);
        bench.exchange.fuse = Some(fuse);
        let out = bench.signal(SignalEvent::Trying { leg: ONE });
        if bench.exchange.fuse.take().is_some() {
            break;
        }
        if out.contains(&play(HELP)) {
            count += 1;
            bench.hears_sentence();
            assert_eq!(bench.wait(sentence - 1), []);
            is_over(&bench.wait(1), Cause::NoTrunk);
        }
    }
    assert_eq!(count, 2);
}

/// An operator can see why which line was tried, once for each call and not for each round. Nothing
/// there says who has called.
#[test]
fn the_log_says_once_for_each_call_which_lines_were_tried() {
    let lines = log_of(|| {
        let mut bench = Bench::with_lines(2);
        let mut out = bench.call_from(HELP, caller(), "112");
        let mut next = 1;
        // No line has any sound, in no round.
        while !bench.is_empty() {
            while out.contains(&opens(line(next))) {
                out = bench.fails(line(next));
                next += 1;
            }
            if next == 3 {
                bench.hears_sentence();
            }
            out = bench.wait(1);
        }
        assert_eq!(next, 15);
    });
    let [line] = &lines[..] else {
        panic!("{lines:?}");
    };
    for says in [
        "line 1 is tried: the first line",
        "line 1 is over: without usable sound",
        "line 2 is tried: without usable sound",
        "the caller hears the sentence: no line is left",
        "left_out=0 ",
    ] {
        assert!(line.contains(says), "{says}: {line}");
    }
    let phone = device("101", 1);
    for private in [phone.as_str(), "192.168.", "112", "+61"] {
        assert!(!line.contains(private), "{private}: {line}");
    }

    // If somebody answers after that, it is said as well.
    let lines = log_of(|| {
        let mut bench = Bench::one_tried(1);
        bench.wait(4);
        bench.hears_sentence();
        bench.answer(ONE);
        bench.agreed(ONE);
        bench.ends_with(ONE);
    });
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].contains("the caller talks on line 1"), "{lines:?}");

    // However many call in vain, whoever is helped is not left out.
    let lines = log_of(|| {
        let mut bench = Bench::with_lines(1);
        for n in 100..200_u8 {
            bench.dial_only(n.into(), &stranger(n));
            bench.gone(urgent(n.into()), Gone::Cancelled);
        }
        bench.help();
        let last = self::line(101);
        bench.ours(last, U0);
        bench.takes(last);
        bench.ends_with(last);
    });
    assert_eq!(lines.len(), limits::EMERGENCY_CALLS + 1, "{lines:?}");
    let last = lines.last().unwrap();
    assert!(last.contains("the caller talks on line 1"), "{last}");

    // Many at once do not push out what else is in the log.
    let lines = log_of(|| {
        let mut bench = Bench::with_lines(1);
        // Each of them at an address of its own.
        for n in 1..=1001_u16 {
            if n == 1001 {
                bench.now += Duration::from_secs(10);
            }
            let [high, low] = n.to_be_bytes();
            let one = One {
                address: [10, 0, high, low],
                ..stranger(1)
            };
            bench.dial_only(n.into(), &one);
            bench.gone(urgent(n.into()), Gone::Cancelled);
            bench.now += Duration::from_millis(10);
        }
    });
    let most = limits::EMERGENCY_CALLS;
    assert_eq!(lines.len(), most + 1, "{lines:?}");
    let left_out = format!("left_out={} ", 1000 - most);
    assert!(lines[most].contains(&left_out), "{}", lines[most]);
}
