//! An ordinary call that goes out on a line.

use link::{Budget, Spending, TrunkPassword, TrunkSignIn};
use types::{CountryCode, ToSend, TrunkState};

use super::{
    emergency::urgent,
    lines::{called, main_number, site_with_lines},
    *,
};

const ONE: TrunkId = TrunkId(1);
const TWO: TrunkId = TrunkId(2);
/// As somebody dials it, and as everybody else has it.
const DIALLED: &str = "0491570156";
const MOBILE: &str = "+61491570156";

/// One office with so many lines, and everybody can call numbers in Australia and New Zealand.
pub fn open_site(lines: u32) -> Site {
    Site {
        allowed: vec![
            NumberKind::Landline,
            NumberKind::Mobile,
            NumberKind::Shared,
            NumberKind::Free,
        ],
        spending: Some(Spending {
            minutes_a_day: 1000,
            extension_minutes_a_day: 500,
            overseas_minutes_a_day: 100,
            overseas: vec![CountryCode::parse("NZ").unwrap()],
        }),
        ..site_with_lines(lines)
    }
}

fn caller() -> Caller {
    Caller::Device(device("101", 1))
}

/// The end of a call that nobody outside has taken.
fn fails(why: Cause) -> [Output; 2] {
    [end(A, why), close(A)]
}

fn ring_back() -> [Output; 1] {
    [Output::Signal(SignalOrder::Progress {
        leg: A,
        early: None,
    })]
}

/// What is said about minutes.
fn spent(out: &[Output]) -> Vec<(Budget, u8)> {
    let spent = out.iter().filter_map(|output| match output {
        Output::Journal(Store::Lines, Entry::Spent { what, percent }) => {
            Some((what.clone(), *percent))
        }
        _ => None,
    });
    spent.collect()
}

impl Bench {
    pub fn for_calls_out(site: Site) -> Self {
        let mut bench = Self::new();
        bench.exchange.settings.most_minutes = 10_000;
        bench.exchange.settings.most_overseas_minutes = 10_000;
        bench.changes(site);
        bench
    }

    fn changes(&mut self, site: Site) {
        assert_eq!(self.handle(Input::Site(Arc::new(site))), []);
    }

    /// The leg on a line that this caller waits for.
    pub fn line_for(&self, caller: LegId) -> Option<LegId> {
        let call = self.exchange.legs.get(&caller)?.call;
        let mut legs = self.exchange.legs.iter();
        let line = legs.find(|(_, known)| known.call == call && known.line.is_some())?;
        Some(*line.0)
    }

    /// Our message for the line that is tried now goes out. Gives which line that is, and the
    /// number that it shows.
    pub fn is_sent(&mut self, caller: LegId) -> Option<(u32, String)> {
        let out = self.ours(self.line_for(caller)?, U0);
        let [Output::Signal(SignalOrder::Call { to, shown, .. })] = &out[..] else {
            panic!("{out:?}");
        };
        let Destination::Trunk { trunk, .. } = to else {
            panic!("{to:?}");
        };
        assert_eq!(shown.name, None);
        Some((trunk.0, shown.number.as_deref().unwrap().to_owned()))
    }

    /// 101 dials, and the first line is called.
    fn dials_out(&mut self, number: &str) -> (u32, String) {
        self.call(number);
        self.is_sent(A).unwrap()
    }

    pub fn refuses_with(&mut self, code: u16, why: Refusal) -> Vec<Output> {
        let leg = self.line_for(A).unwrap();
        self.signal(SignalEvent::Refused { leg, code, why })
    }

    pub fn used(&self, budget: &Budget) -> u32 {
        self.exchange.minutes.used(budget)
    }

    /// 101 talks with somebody outside.
    pub(super) fn talks_outside(&mut self, caller: LegId, number: &str) -> Vec<Output> {
        self.call_from(caller, self::caller(), number);
        self.is_sent(caller).unwrap();
        let line = self.line_for(caller).unwrap();
        let mut out = self.answer(line);
        assert_eq!(self.ours(caller, T0).len(), 2);
        out.retain(|output| matches!(output, Output::Journal(..)));
        out
    }
}

/// From the first message to the last.
#[test]
fn a_colleague_talks_to_somebody_outside() {
    let mut bench = Bench::for_calls_out(open_site(2));
    let out = bench.call(DIALLED);
    let began = Entry::Began {
        record: record_of(A),
        from: party("101", 1),
        dialled: Dialled::parse(MOBILE).unwrap(),
    };
    assert_eq!(out[0], Output::Journal(Store::Calls, began));
    let networks = open_site(1).trunks[0].networks.clone();
    let expected = [
        open(A, place("101", 1).address),
        Output::Sound(SoundOrder::TakeOffer {
            leg: A,
            id: T0,
            sdp: sdp("offer of the caller"),
        }),
        Output::Sound(SoundOrder::Open {
            leg: B,
            kind: SoundKind::Trunk {
                networks,
                emergency: false,
                inside: false,
            },
            wait: false,
        }),
        Output::Sound(SoundOrder::MakeOffer {
            leg: B,
            id: U0,
            like: Some(A),
        }),
    ];
    assert_eq!(orders(out), expected);

    let call = SignalOrder::Call {
        leg: B,
        record: record_of(A),
        to: Destination::Trunk {
            trunk: ONE,
            number: ToSend::Number(FullNumber::parse(MOBILE).unwrap()),
        },
        // Nobody outside is told what we call our people.
        shown: Shown {
            number: Some(main_number(1).as_str().into()),
            name: None,
        },
        call: None,
        may_be_help: false,
        sdp: sdp("ours"),
    };
    assert_eq!(bench.ours(B, U0), [Output::Signal(call)]);
    assert_eq!(bench.signal(SignalEvent::Trying { leg: B }), []);
    assert_eq!(bench.signal(rings(B)), ring_back());
    assert_eq!(bench.used(&Budget::Site), 0);

    bench.wait(10);
    let expected = [
        Output::Sound(SoundOrder::TakeAnswer {
            leg: B,
            id: U0,
            sdp: sdp("their answer"),
        }),
        Output::Sound(SoundOrder::MakeAnswer {
            leg: A,
            id: T0,
            like: Some(B),
        }),
    ];
    assert_eq!(bench.answer(B), expected);
    let expected = [
        Output::Sound(SoundOrder::Join { a: A, b: B }),
        Output::Signal(SignalOrder::Answer {
            leg: A,
            shown: None,
            sdp: sdp("ours"),
        }),
    ];
    assert_eq!(bench.ours(A, T0), expected);
    let by = link::Party::Line {
        trunk: ONE,
        number: Dialled::parse(MOBILE),
    };
    assert_eq!(bench.answered[&record_of(A)], by);

    assert_eq!(bench.wait(119), []);
    let budgets = [
        Budget::Site,
        Budget::Extension(id_of("101")),
        Budget::Line(ONE),
    ];
    for budget in &budgets {
        assert_eq!(bench.used(budget), 2, "{budget:?}");
    }
    assert_eq!(bench.wait(1), []);
    for budget in &budgets {
        assert_eq!(bench.used(budget), 3, "{budget:?}");
    }
    assert_eq!(bench.used(&Budget::Overseas), 0);

    let out = bench.gone(B, Gone::HungUp);
    assert_eq!(bench.record(&out), (Some(by), 10, 120, Cause::HungUp));
    let expected = [end(A, Cause::HungUp), close(A), close(B)];
    assert_eq!(orders(out), expected);
    assert!(bench.is_empty());
    bench.wait(3600);
    assert_eq!(bench.used(&Budget::Site), 3);
}

/// What the person shows, or else the main number of the first line of the office where they are,
/// or else of the site. On each other line, its own main number.
#[test]
fn which_line_comes_first_and_what_it_shows() {
    let direct = "+61733334499";
    let mut site = open_site(3);
    site.offices = (1..=3)
        .map(|n| office(n, &format!("192.168.{n}.0/24")))
        .collect();
    for (trunk, office) in site.trunks.iter_mut().zip([1, 2, 2]) {
        trunk.office = OfficeId(office);
    }
    site.numbers = vec![OutsideNumber {
        number: FullNumber::parse(direct).unwrap(),
        name: None,
        trunk: TrunkId(3),
        target: Target::Extension(id_of("102")),
        if_unreachable: None,
    }];
    let main = |n| main_number(n).as_str().to_owned();
    for (network, shows, expected) in [
        (1, None, [(1, main(1)), (2, main(2)), (3, main(3))]),
        (2, None, [(2, main(2)), (1, main(1)), (3, main(3))]),
        // It has no line.
        (3, None, [(1, main(1)), (2, main(2)), (3, main(3))]),
        (
            1,
            Some(direct),
            [(3, direct.to_owned()), (1, main(1)), (2, main(2))],
        ),
        // The site came apart.
        (
            2,
            Some("+61733334498"),
            [(2, main(2)), (1, main(1)), (3, main(3))],
        ),
    ] {
        let mut site = site.clone();
        site.extensions[0].shows = shows.map(|shows| FullNumber::parse(shows).unwrap());
        let mut bench = Bench::for_calls_out(site);
        bench.signal(SignalEvent::Called {
            leg: A,
            record: record_of(A),
            from: caller(),
            address: Where::Direct([192, 168, network, 1].into()),
            is_at_home: true,
            dialled: Dialled::parse(DIALLED).unwrap(),
            unknown: None,
            shown: None,
            sdp: Some(sdp("offer of the caller")),
        });
        let mut tried = Vec::new();
        while let Some(line) = bench.is_sent(A) {
            tried.push(line);
            bench.refuses_with(503, Refusal::Full);
        }
        assert_eq!(tried, expected, "{network} {shows:?}");
    }
}

/// What a line says about itself. The next one may take the call.
#[test]
fn the_next_line_is_called_if_one_cannot_take_the_call() {
    for (code, why) in [
        (0, Refusal::NoReply),
        (400, Refusal::Unavailable),
        (401, Refusal::NotAllowed),
        (402, Refusal::NotAllowed),
        (403, Refusal::NotAllowed),
        (407, Refusal::NotAllowed),
        (408, Refusal::NoReply),
        (484, Refusal::NotFound),
        (488, Refusal::NoCodec),
        (500, Refusal::Unavailable),
        (503, Refusal::Full),
        (599, Refusal::Unavailable),
    ] {
        for has_replied in [false, true] {
            let mut bench = Bench::for_calls_out(open_site(2));
            assert_eq!(bench.dials_out(DIALLED).0, 1);
            if has_replied {
                bench.signal(SignalEvent::Trying { leg: B });
            }
            let out = bench.refuses_with(code, why);
            assert_eq!(out[0], close(B), "{code}: {out:?}");
            assert_eq!(out.len(), 3, "{code}: {out:?}");
            assert_eq!(bench.is_sent(A).unwrap().0, 2, "{code}");
            // It has as much time as the first one.
            bench.wait(3);
            assert_eq!(bench.line_for(A), Some(C));
            bench.signal(rings(C));
            assert_eq!(bench.used(&Budget::Site), 0);
        }
    }
}

/// What a line says about whoever was called is the same on all of them.
#[test]
fn no_other_line_is_called_if_the_number_is_the_reason() {
    for (code, why, expected) in [
        (486, Refusal::Busy, Cause::Busy),
        (600, Refusal::Busy, Cause::Busy),
        (603, Refusal::Declined, Cause::Busy),
        (404, Refusal::NotFound, Cause::NotFound),
        (604, Refusal::NotFound, Cause::NotFound),
        (480, Refusal::Unavailable, Cause::Offline),
        (415, Refusal::NoCodec, Cause::NoCodec),
    ] {
        let mut bench = Bench::for_calls_out(open_site(2));
        bench.dials_out(DIALLED);
        let out = bench.refuses_with(code, why);
        assert_eq!(bench.record(&out), (None, 0, 0, expected), "{code}");
        let over = [close(B), end(A, expected), close(A)];
        assert_eq!(orders(out), over, "{code}");
        assert!(bench.is_empty());
    }
}

/// The caller hears what the last line has said, if that says as much as what came before.
#[test]
fn if_no_line_takes_the_call_the_caller_hears_why() {
    for (codes, expected) in [
        (vec![(503, Refusal::Full)], Cause::NoTrunk),
        (
            vec![(503, Refusal::Full), (404, Refusal::NotFound)],
            Cause::NotFound,
        ),
        (
            vec![(484, Refusal::NotFound), (484, Refusal::NotFound)],
            Cause::NotFound,
        ),
        (
            vec![(484, Refusal::NotFound), (503, Refusal::Full)],
            Cause::NoTrunk,
        ),
        (
            vec![(503, Refusal::Full), (486, Refusal::Busy)],
            Cause::Busy,
        ),
        (vec![(488, Refusal::NoCodec); 2], Cause::NoCodec),
    ] {
        let mut bench = Bench::for_calls_out(open_site(codes.len().try_into().unwrap()));
        bench.call(DIALLED);
        let mut out = Vec::new();
        for (code, why) in codes.clone() {
            bench.is_sent(A).unwrap();
            out = bench.refuses_with(code, why);
        }
        assert_eq!(bench.record(&out).3, expected, "{codes:?}");
        assert!(orders(out).ends_with(&fails(expected)), "{codes:?}");
    }
}

/// Four seconds for each, and three of them, so that whoever has dialled knows soon.
#[test]
fn a_line_without_any_reply_is_given_up() {
    let mut bench = Bench::for_calls_out(open_site(5));
    let mut line = bench.dials_out(DIALLED);
    for n in 1..=3 {
        assert_eq!(line.0, n);
        assert_eq!(bench.wait(3), []);
        let leg = bench.line_for(A).unwrap();
        let mut out = bench.wait(1);
        assert_eq!(out[..2], [end(leg, Cause::NoTrunk), close(leg)]);
        if n < 3 {
            assert_eq!(out.len(), 4, "{out:?}");
            line = bench.is_sent(A).unwrap();
        } else {
            assert_eq!(bench.record(&out), (None, 12, 0, Cause::NoTrunk));
            out.pop();
            assert_eq!(out[2..], fails(Cause::NoTrunk));
        }
    }
    assert!(bench.is_empty());
}

/// The provider has it and looks for the number. That can take long, but not for ever.
#[test]
fn a_line_that_has_replied_has_two_minutes() {
    let outside = limits::OUTSIDE_RINGS.as_secs();
    for has_rung in [false, true] {
        let mut bench = Bench::for_calls_out(open_site(2));
        bench.dials_out(DIALLED);
        bench.wait(3);
        assert_eq!(bench.signal(SignalEvent::Trying { leg: B }), []);
        if has_rung {
            bench.wait(30);
            assert_eq!(bench.signal(rings(B)), ring_back());
            // Some say it again and again.
            assert_eq!(bench.signal(rings(B)), []);
            bench.wait(outside - 30 - 1);
        } else {
            bench.wait(outside - 1);
        }
        assert_eq!(bench.line_for(A), Some(B));
        let out = bench.wait(1);
        let rang = u32::try_from(outside).unwrap() + 3;
        assert_eq!(bench.record(&out), (None, rang, 0, Cause::NoAnswer));
        let why = Cause::NoAnswer;
        let expected = [end(B, why), close(B), end(A, why), close(A)];
        assert_eq!(orders(out), expected);
    }
}

/// Somebody hears it ring by then, whatever the line says after that.
#[test]
fn a_line_that_has_rung_has_the_call() {
    for (code, why, expected) in [
        (503, Refusal::Full, Cause::NoTrunk),
        (0, Refusal::NoReply, Cause::NoTrunk),
        (486, Refusal::Busy, Cause::Busy),
        (480, Refusal::Unavailable, Cause::Offline),
    ] {
        let mut bench = Bench::for_calls_out(open_site(2));
        bench.dials_out(DIALLED);
        bench.signal(rings(B));
        let out = bench.refuses_with(code, why);
        assert_eq!(bench.record(&out).3, expected, "{code}");
    }
    // The same if it is over by itself, or if sound cannot go on with it.
    for is_sound in [false, true] {
        let mut bench = Bench::for_calls_out(open_site(2));
        bench.dials_out(DIALLED);
        bench.signal(rings(B));
        let out = match is_sound {
            true => bench.sound(SoundEvent::Failed { leg: B }),
            false => bench.gone(B, Gone::Lost),
        };
        assert_eq!(bench.record(&out).3, Cause::Broken);
    }
}

// What a line plays before anybody answers.

fn plays(what: &str) -> SignalEvent {
    let (leg, early) = (B, Some(sdp(what)));
    SignalEvent::Rings { leg, early }
}

fn looks_at(what: &str) -> [Output; 1] {
    let (leg, id, sdp) = (B, U0, sdp(what));
    [Output::Sound(SoundOrder::TakeAnswer { leg, id, sdp })]
}

fn makes_reply() -> [Output; 1] {
    let (leg, id, like) = (A, T0, Some(B));
    [Output::Sound(SoundOrder::MakeAnswer { leg, id, like })]
}

/// The caller hears the line, and has been told nothing else.
fn hears_the_line() -> [Output; 2] {
    let early = Some(sdp("ours"));
    [
        Output::Sound(SoundOrder::Join { a: A, b: B }),
        Output::Signal(SignalOrder::Progress { leg: A, early }),
    ]
}

impl Bench {
    /// The line says where its sound is, and sound can use it.
    fn is_heard(&mut self, what: &str) {
        assert_eq!(self.signal(plays(what)), looks_at(what));
        let (leg, id) = (B, U0);
        assert_eq!(self.sound(SoundEvent::Agreed { leg, id }), makes_reply());
        assert_eq!(self.ours(A, T0), hears_the_line());
    }

    fn is_useless(&mut self) -> Vec<Output> {
        let (leg, id, why) = (B, U0, Unusable::NoCommonCodec);
        self.sound(SoundEvent::Unusable { leg, id, why })
    }

    fn is_agreed(&mut self) -> Vec<Output> {
        self.sound(SoundEvent::Agreed { leg: B, id: U0 })
    }
}

/// Many providers say in words why nobody can be reached, and refuse only after that. Whoever has
/// heard it gets the same reason as without it, and no other line plays it again.
#[test]
fn the_caller_hears_what_a_line_says_before_it_refuses() {
    for rings_first in [false, true] {
        let mut bench = Bench::for_calls_out(open_site(2));
        bench.dials_out(DIALLED);
        if rings_first {
            assert_eq!(bench.signal(rings(B)), ring_back());
        }
        bench.is_heard("nobody has this number");
        assert_eq!(bench.wait(20), []);
        let out = bench.refuses_with(404, Refusal::NotFound);
        assert_eq!(bench.record(&out).3, Cause::NotFound);
        assert!(bench.is_empty());
        assert_eq!(bench.used(&Budget::Site), 0);
    }
}

/// With the answer, sound looks at everything once more, because the line can say something else in
/// it. The minutes only begin then.
#[test]
fn a_line_that_was_heard_before_it_answers_has_the_call() {
    for says_it_again in [false, true] {
        let mut bench = Bench::for_calls_out(open_site(2));
        bench.dials_out(DIALLED);
        bench.is_heard("their tone");
        assert_eq!(bench.used(&Budget::Site), 0);
        let answer = says_it_again.then(|| sdp("their tone"));
        let out = bench.signal(SignalEvent::Answered {
            leg: B,
            sdp: answer,
        });
        assert_eq!(
            orders(out),
            [looks_at("their tone"), makes_reply()].concat()
        );
        assert_eq!(bench.is_agreed(), []);
        let out = orders(bench.ours(A, T0));
        let (leg, shown, sdp) = (A, None, sdp("ours"));
        let expected = [
            Output::Sound(SoundOrder::Join { a: A, b: B }),
            Output::Signal(SignalOrder::Answer { leg, shown, sdp }),
        ];
        assert_eq!(out, expected);
        assert_eq!(bench.used(&Budget::Site), 2);
        let out = bench.gone(A, Gone::HungUp);
        assert_eq!(bench.record(&out).3, Cause::HungUp);
    }
}

/// Whatever sound has not looked at yet when the line answers.
#[test]
fn a_line_can_answer_before_the_caller_hears_it() {
    // Nothing yet.
    let mut bench = Bench::for_calls_out(open_site(2));
    bench.dials_out(DIALLED);
    bench.signal(plays("their tone"));
    bench.answer(B);
    assert_eq!(bench.is_agreed(), []);
    assert_eq!(bench.is_agreed(), []);
    assert_eq!(bench.ours(A, T0).len(), 2);
    assert!(bench.exchange.calls.values().all(Call::is_joined));

    // The first reply is made from what the line said before, so it does not count.
    let mut bench = Bench::for_calls_out(open_site(2));
    bench.dials_out(DIALLED);
    bench.signal(plays("their tone"));
    bench.is_agreed();
    bench.answer(B);
    assert_eq!(bench.ours(A, T0), []);
    assert_eq!(bench.is_agreed(), []);
    assert_eq!(bench.ours(A, T0).len(), 2);
    assert!(bench.exchange.calls.values().all(Call::is_joined));

    // What it said before was of no use, and the answer is.
    let mut bench = Bench::for_calls_out(open_site(2));
    bench.dials_out(DIALLED);
    bench.signal(plays("their tone"));
    bench.answer(B);
    assert_eq!(bench.is_useless(), []);
    assert_eq!(bench.is_agreed(), []);
    assert_eq!(bench.ours(A, T0).len(), 2);
    assert!(bench.exchange.calls.values().all(Call::is_joined));

    // And the other way round. Somebody was there, so no other line is called.
    let mut bench = Bench::for_calls_out(open_site(2));
    bench.dials_out(DIALLED);
    bench.signal(plays("their tone"));
    bench.answer(B);
    assert_eq!(bench.is_agreed(), []);
    let out = bench.is_useless();
    assert_eq!(bench.record(&out).3, Cause::NoCodec);
    assert!(bench.is_empty());
}

/// It may still answer with something that can be used, and until then it rings.
#[test]
fn a_line_that_plays_something_useless_rings() {
    let mut bench = Bench::for_calls_out(open_site(2));
    bench.dials_out(DIALLED);
    assert_eq!(bench.signal(plays("a film")), looks_at("a film"));
    assert_eq!(bench.is_useless(), ring_back());
    // It is said only once.
    assert_eq!(bench.signal(plays("a play")), looks_at("a play"));
    assert_eq!(bench.is_useless(), []);
    bench.is_heard("their tone");
    bench.answer(B);
    bench.is_agreed();
    assert_eq!(bench.ours(A, T0).len(), 2);
}

/// Then the phone makes the tone itself. If the line has more to say, that is heard again.
#[test]
fn a_line_that_was_heard_can_ring_without_sound() {
    let mut bench = Bench::for_calls_out(open_site(1));
    bench.dials_out(DIALLED);
    bench.is_heard("please wait");
    assert_eq!(bench.signal(rings(B)), ring_back());
    bench.is_heard("please wait");
    bench.is_heard("nobody answers");
}

/// The time is the one for a line that has replied.
#[test]
fn a_line_that_only_plays_something_is_given_up_in_the_end() {
    let mut bench = Bench::for_calls_out(open_site(2));
    bench.dials_out(DIALLED);
    bench.is_heard("their music");
    let most = limits::OUTSIDE_RINGS.as_secs();
    assert_eq!(bench.wait(most - 1), []);
    let out = bench.wait(1);
    assert_eq!(bench.record(&out).3, Cause::NoAnswer);
    assert!(bench.is_empty());
}

/// It gets our offer with the answer, so before that there is nothing to agree on.
#[test]
fn a_caller_without_an_offer_hears_only_that_it_rings() {
    let mut bench = Bench::for_calls_out(open_site(1));
    let (leg, from) = (A, caller());
    bench.signal(SignalEvent::Called {
        leg,
        record: record_of(leg),
        address: whence(&from, place("101", 1).address),
        from,
        is_at_home: true,
        dialled: Dialled::parse(DIALLED).unwrap(),
        unknown: None,
        shown: None,
        sdp: None,
    });
    bench.is_sent(A).unwrap();
    assert_eq!(bench.signal(plays("their tone")), ring_back());
    bench.signal(SignalEvent::Answered { leg: B, sdp: None });
    assert_eq!(bench.ours(A, T0).len(), 2);
}

/// Somebody was there and pays for it, so nobody else is called.
#[test]
fn after_an_answer_that_is_of_no_use_the_call_ends() {
    for says_nothing in [false, true] {
        let mut bench = Bench::for_calls_out(open_site(2));
        bench.dials_out(DIALLED);
        let out = if says_nothing {
            bench.signal(SignalEvent::Answered { leg: B, sdp: None })
        } else {
            bench.answer(B);
            bench.sound(SoundEvent::Unusable {
                leg: B,
                id: U0,
                why: Unusable::NoCommonCodec,
            })
        };
        assert_eq!(bench.record(&out).3, Cause::NoCodec);
        assert!(bench.is_empty());
        assert_eq!(bench.used(&Budget::Site), 2);
    }
}

#[test]
fn a_line_that_cannot_take_it_is_left_out() {
    type Change = fn(&mut Bench, &mut Site);
    let cases: [(&str, Change, Cause); 4] = [
        ("full", |_, site| site.trunks[0].calls = 0, Cause::NoTrunk),
        (
            "without its password",
            |_, site| {
                site.trunks[0].sign_in = Some(TrunkSignIn {
                    user: "office".into(),
                    password: TrunkPassword::Kept,
                    register: true,
                });
            },
            Cause::NoTrunk,
        ),
        (
            "without minutes",
            |_, site| site.trunks[0].minutes_a_day = 0,
            Cause::LimitReached,
        ),
        (
            "with one minute, and an earlier call",
            |bench, site| {
                site.trunks[0].minutes_a_day = 1;
                let now = bench.now;
                let line = [Budget::Line(ONE)];
                bench.exchange.minutes.begins(now, theirs(9), &line);
                bench.exchange.minutes.ends(theirs(9));
            },
            Cause::LimitReached,
        ),
    ];
    for (name, change, why) in cases {
        for lines in [1, 2] {
            let mut bench = Bench::for_calls_out(open_site(lines));
            let mut site = open_site(lines);
            change(&mut bench, &mut site);
            bench.changes(site);
            let out = bench.call(DIALLED);
            if lines == 1 {
                assert_eq!(bench.record(&out).3, why, "{name}");
                assert!(orders(out).ends_with(&fails(why)), "{name}");
            } else {
                assert_eq!(bench.is_sent(A).unwrap().0, 2, "{name}");
            }
        }
    }
}

/// What is known of it can be old, so it is tried if no other one is left.
#[test]
fn a_line_that_is_out_of_order_comes_last() {
    for state in [
        TrunkState::SignInFailed,
        TrunkState::NoReply,
        TrunkState::NoAddress,
    ] {
        let mut bench = Bench::for_calls_out(open_site(3));
        bench.signal(SignalEvent::Trunk { trunk: ONE, state });
        let mut tried = vec![bench.dials_out(DIALLED).0];
        // It can get worse in the middle of a call.
        bench.signal(SignalEvent::Trunk { trunk: TWO, state });
        while !bench.refuses_with(503, Refusal::Full).is_empty() {
            let Some((line, _)) = bench.is_sent(A) else {
                break;
            };
            tried.push(line);
        }
        assert_eq!(tried, [2, 3, 1], "{state:?}");

        let state = TrunkState::Ready;
        bench.signal(SignalEvent::Trunk { trunk: ONE, state });
        bench.call_from(theirs(2), caller(), DIALLED);
        assert_eq!(bench.is_sent(theirs(2)).unwrap().0, 1);
    }
    // One that is gone and comes back is another one.
    let mut bench = Bench::for_calls_out(open_site(2));
    let state = TrunkState::NoReply;
    bench.signal(SignalEvent::Trunk { trunk: ONE, state });
    let mut without = open_site(2);
    without.trunks.remove(0);
    bench.changes(without);
    bench.changes(open_site(2));
    assert_eq!(bench.dials_out(DIALLED).0, 1);
}

/// Each call has a place on its line, also while it is only being tried.
#[test]
fn a_full_line_sends_the_next_call_to_another_one() {
    let mut site = open_site(2);
    site.trunks[0].calls = 1;
    site.trunks[1].calls = 1;
    let mut bench = Bench::for_calls_out(site);
    let phones = [("101", 1), ("102", 1), ("103", 1)];
    let mut lines = Vec::new();
    for (n, (extension, phone)) in (1..).zip(phones) {
        let from = Caller::Device(device(extension, phone));
        bench.call_from(theirs(n), from, DIALLED);
        lines.push(bench.is_sent(theirs(n)).map(|(line, _)| line));
    }
    assert_eq!(lines, [Some(1), Some(2), None]);

    // Whoever calls for help comes first.
    let help = urgent(9);
    let out = bench.call_from(help, Caller::Device(device("103", 2)), "000");
    assert!(out.contains(&end(A, Cause::MadeRoom)), "{out:?}");
    assert_eq!(called(&bench.ours(bench.line_of(help), U0)), [1]);
}

/// Emergency services are asked first, and then our own people. After that comes the number as the
/// whole world has it.
#[test]
fn who_is_meant_by_a_number() {
    let direct = "+61733334499";
    let mut site = open_site(1);
    site.numbers = vec![OutsideNumber {
        number: FullNumber::parse(direct).unwrap(),
        name: None,
        trunk: ONE,
        target: Target::Extension(id_of("102")),
        if_unreachable: None,
    }];
    // Somebody in the office has a number that stands for a company outside as well.
    site.extensions[2].number = ExtensionNumber::parse("131234").unwrap();
    for (dialled, written, rings) in [
        ("131234", "131234", Err(3)),
        ("131235", "+61131235", Ok("+61131235")),
        ("0733334499", direct, Err(1)),
        ("33334499", direct, Err(1)),
        ("33334498", "+61733334498", Ok("+61733334498")),
        ("0061491570156", "0061491570156", Err(0)),
        ("0011 61 491 570 156", MOBILE, Ok(MOBILE)),
        ("+61491570156", MOBILE, Ok(MOBILE)),
        ("001164212345678", "+64212345678", Ok("+64212345678")),
        ("105", "105", Err(0)),
    ] {
        let mut bench = Bench::for_calls_out(site.clone());
        let out = bench.call(dialled);
        let began = out.iter().find_map(|output| match output {
            Output::Journal(Store::Calls, Entry::Began { dialled, .. }) => Some(dialled.as_str()),
            _ => None,
        });
        assert_eq!(began, Some(written), "{dialled}");
        let phones = bench.exchange.legs.len().saturating_sub(1);
        match rings {
            Ok(number) => {
                let out = bench.ours(B, U0);
                let number = ToSend::Number(FullNumber::parse(number).unwrap());
                let trunk = ONE;
                let expected = Destination::Trunk { trunk, number };
                assert!(
                    matches!(&out[..], [Output::Signal(SignalOrder::Call { to, .. })]
                        if *to == expected),
                    "{dialled}: {out:?}"
                );
            }
            Err(count) => {
                assert_eq!(phones, count, "{dialled}");
                assert_eq!(bench.line_for(A), None, "{dialled}");
                if count == 0 {
                    assert_eq!(bench.record(&out).3, Cause::NotFound, "{dialled}");
                }
            }
        }
    }
}

#[test]
fn only_what_the_site_opens_can_be_called() {
    type Change = fn(&mut Site);
    let nothing: Change = |_| {};
    let cases: [(&str, Change, Result<(), Cause>); 13] = [
        (DIALLED, nothing, Ok(())),
        ("0733334498", nothing, Ok(())),
        ("1800160401", nothing, Ok(())),
        (
            DIALLED,
            |site| site.allowed = vec![NumberKind::Landline],
            Err(Cause::NotAllowed),
        ),
        (
            "131235",
            |site| site.allowed.retain(|kind| *kind != NumberKind::Shared),
            Err(Cause::NotAllowed),
        ),
        // Nobody can open these.
        ("1900654321", nothing, Err(Cause::NotAllowed)),
        ("+64212345678", nothing, Ok(())),
        ("+442079460123", nothing, Err(Cause::NotAllowed)),
        (
            "+64212345678",
            |site| site.spending = None,
            Err(Cause::NotAllowed),
        ),
        // Without a limit there is nothing to use up.
        (
            DIALLED,
            |site| site.spending = None,
            Err(Cause::LimitReached),
        ),
        (
            DIALLED,
            |site| site.extensions[0].minutes_a_day = Some(0),
            Err(Cause::NotAllowed),
        ),
        (
            DIALLED,
            |site| site.extensions[0].minutes_a_day = Some(1),
            Ok(()),
        ),
        (DIALLED, |site| site.trunks.clear(), Err(Cause::NotFound)),
    ];
    for (n, (number, change, expected)) in cases.into_iter().enumerate() {
        let mut site = open_site(1);
        change(&mut site);
        let mut bench = Bench::for_calls_out(site);
        let out = bench.call(number);
        match expected {
            Ok(()) => assert_eq!(bench.is_sent(A).unwrap().0, 1, "{n}: {number}"),
            Err(why) => {
                assert_eq!(bench.record(&out), (None, 0, 0, why), "{n}: {number}");
                assert_eq!(bench.line_for(A), None);
            }
        }
    }
    // Whoever has not signed in calls nobody but emergency services.
    let mut bench = Bench::for_calls_out(open_site(1));
    let out = bench.call_from(A, STRANGER, DIALLED);
    assert_eq!(bench.record(&out).3, Cause::NotAllowed);
}

/// Without a word from whoever has set up the machine, no ordinary call goes out.
#[test]
fn the_engine_has_a_limit_of_its_own() {
    for (all, overseas, number, goes_out) in [
        (0, 0, DIALLED, false),
        (1, 0, DIALLED, true),
        (1, 0, "+64212345678", false),
        (0, 1, "+64212345678", false),
        (1, 1, "+64212345678", true),
    ] {
        let mut bench = Bench::for_calls_out(open_site(1));
        bench.exchange.settings.most_minutes = all;
        bench.exchange.settings.most_overseas_minutes = overseas;
        let out = bench.call(number);
        assert_eq!(bench.line_for(A).is_some(), goes_out, "{all} {overseas}");
        if !goes_out {
            assert_eq!(bench.record(&out).3, Cause::LimitReached);
        }
    }
    assert_eq!(Settings::default().most_minutes, 0);
    assert_eq!(Settings::default().most_overseas_minutes, 0);
}

/// The journal says which limit it was, and who had dialled.
#[test]
fn whoever_has_used_up_their_minutes_calls_nobody_outside() {
    let mut site = open_site(1);
    site.extensions[0].minutes_a_day = Some(3);
    let mut bench = Bench::for_calls_out(site);
    let anna = Budget::Extension(id_of("101"));
    assert_eq!(spent(&bench.talks_outside(A, DIALLED)), []);
    // The next minute begins, and this is the last one.
    assert_eq!(spent(&bench.wait(120)), [(anna, 100)]);
    // What is up goes on, and a second one begins no more.
    assert!(bench.line_for(A).is_some());
    let next = theirs(2);
    let out = bench.call_from(next, caller(), DIALLED);
    let limit = Entry::LimitReached {
        limit: "extension_minutes".into(),
        device: Some(device("101", 1)),
    };
    assert!(
        out.contains(&Output::Journal(Store::Calls, limit)),
        "{out:?}"
    );
    assert!(out.contains(&end(next, Cause::LimitReached)));
    // Colleagues can still be called, and so can emergency services.
    bench.call_from(theirs(3), caller(), "102");
    assert!(bench.exchange.legs.contains_key(&theirs(3)));
    let out = bench.call_from(urgent(4), caller(), "000");
    assert!(bench.is_tried(urgent(4)), "{out:?}");
    // Others have minutes of their own.
    let other = Caller::Device(device("103", 1));
    bench.call_from(theirs(5), other, DIALLED);
    assert!(bench.line_for(theirs(5)).is_some());

    // A day after they were used up, there are new ones.
    bench.gone(A, Gone::HungUp);
    bench.gone(theirs(3), Gone::Cancelled);
    bench.gone(urgent(4), Gone::Cancelled);
    bench.gone(theirs(5), Gone::Cancelled);
    bench.wait(limits::MINUTES_COUNT_FOR.as_secs());
    bench.wait(limits::MINUTES_TOGETHER.as_secs());
    bench.call_from(theirs(6), caller(), DIALLED);
    assert!(bench.line_for(theirs(6)).is_some());
}

/// Nobody begins them anew with a start of the engine.
#[test]
fn minutes_from_before_the_start_count() {
    let mut bench = Bench::for_calls_out(open_site(2));
    let _ = bench.talks_outside(A, DIALLED);
    let now = bench.now;
    let kept = bench.exchange.used_up(now).unwrap();
    assert_eq!(bench.exchange.used_up(now), None);
    let seen = bench.exchange.on_lines(now);
    let line = |trunk, calls, minutes| OnLine {
        trunk,
        calls,
        minutes,
        unknown: Vec::new(),
        unlisted: Vec::new(),
    };
    let expected = OnLines {
        minutes: 2,
        overseas_minutes: 0,
        lines: vec![line(ONE, 1, 2), line(TWO, 0, 0)],
    };
    assert_eq!(seen, expected);

    let mut next = Bench::for_calls_out(open_site(2));
    assert_eq!(next.handle(Input::UsedUp(kept.clone())), []);
    let expected = OnLines {
        lines: vec![line(ONE, 0, 2), line(TWO, 0, 0)],
        ..expected
    };
    assert_eq!(next.exchange.on_lines(now), expected);
    assert_eq!(next.exchange.used_up(now), Some(kept));
    // Somebody hears of what is used up after each start.
    let much = UsedUp {
        left: Duration::from_secs(60),
        minutes: vec![(Budget::Site, 998)],
    };
    let out = next.handle(Input::UsedUp(vec![much]));
    assert_eq!(spent(&out), [(Budget::Site, 100)]);
    assert!(next.call(DIALLED).contains(&end(A, Cause::LimitReached)));
}

#[test]
fn a_call_overseas_ends_when_too_much_is_used_up() {
    let mut site = open_site(1);
    site.spending.as_mut().unwrap().overseas_minutes_a_day = 5;
    let mut bench = Bench::for_calls_out(site);
    let zealand = theirs(2);
    bench.talks_outside(A, DIALLED);
    bench.talks_outside(zealand, "+64212345678");
    let mut told = Vec::new();
    let out = loop {
        let out = bench.wait(60);
        told.extend(spent(&out));
        if bench.line_for(zealand).is_none() {
            break out;
        }
    };
    let steps = [80, 100, 120].map(|percent| (Budget::Overseas, percent));
    assert_eq!(told, steps);
    assert!(out.contains(&end(zealand, Cause::LimitReached)), "{out:?}");
    let ended = out.iter().any(|output| {
        matches!(output, Output::Journal(Store::Calls, Entry::Ended { why, talked, .. })
            if (*why, *talked) == (Cause::LimitReached, 300))
    });
    assert!(ended, "{out:?}");
    // The other one is in Australia.
    assert!(bench.line_for(A).is_some());
}

#[test]
fn a_phone_has_two_calls_to_the_outside() {
    let mut bench = Bench::for_calls_out(open_site(1));
    for n in 1..=2 {
        bench.call_from(theirs(n), caller(), DIALLED);
        assert!(bench.line_for(theirs(n)).is_some());
    }
    let third = theirs(3);
    let out = bench.call_from(third, caller(), DIALLED);
    assert!(out.contains(&end(third, Cause::DeviceFull)), "{out:?}");
    // It can still call two colleagues, and somebody else can call outside.
    for n in 4..=5 {
        bench.call_from(theirs(n), caller(), "102");
        assert!(bench.exchange.legs.contains_key(&theirs(n)));
    }
    let fifth = theirs(6);
    let out = bench.call_from(fifth, caller(), "102");
    assert!(out.contains(&end(fifth, Cause::DeviceFull)), "{out:?}");
    let other = Caller::Device(device("103", 1));
    bench.call_from(theirs(7), other, DIALLED);
    assert!(bench.line_for(theirs(7)).is_some());

    bench.gone(theirs(1), Gone::Cancelled);
    bench.gone(theirs(4), Gone::Cancelled);
    bench.call_from(third, caller(), DIALLED);
    assert!(bench.line_for(third).is_some());
}

/// Its call is on its way there, or is talked in already.
#[test]
fn a_line_leaves_the_site_in_the_middle_of_a_call() {
    let mut without = open_site(2);
    without.trunks.remove(0);
    for stage in 0..3 {
        let mut bench = Bench::for_calls_out(open_site(2));
        bench.dials_out(DIALLED);
        if stage > 0 {
            bench.signal(rings(B));
        }
        if stage > 1 {
            bench.answer(B);
            bench.ours(A, T0);
        }
        let out = bench.handle(Input::Site(Arc::new(without.clone())));
        assert!(out.contains(&end(B, Cause::NoTrunk)), "{stage}: {out:?}");
        if stage == 0 {
            assert_eq!(bench.is_sent(A).unwrap().0, 2);
        } else {
            assert_eq!(bench.record(&out).3, Cause::NoTrunk, "{stage}");
            assert!(bench.is_empty(), "{stage}");
        }
    }
}

/// The line hears of it, whatever it is doing, and does not go on counting.
#[test]
fn the_caller_hangs_up() {
    for stage in 0..4 {
        let mut bench = Bench::for_calls_out(open_site(2));
        bench.call(DIALLED);
        if stage > 0 {
            bench.is_sent(A);
        }
        if stage > 1 {
            bench.signal(rings(B));
        }
        if stage > 2 {
            bench.answer(B);
            bench.ours(A, T0);
        }
        let out = orders(bench.gone(A, Gone::HungUp));
        assert_eq!(out.contains(&end(B, Cause::HungUp)), stage > 0, "{stage}");
        assert!(out.contains(&close(B)), "{stage}");
        assert!(bench.is_empty(), "{stage}");
        assert_eq!(bench.exchange.minutes.next_due(), None, "{stage}");
    }
}

/// Wherever it breaks, no other call ends, nothing goes on counting, and the phone can dial again.
#[test]
fn whatever_breaks_only_this_call_ends() {
    type Act = fn(&mut Bench);
    let acts: [Act; 5] = [
        |bench| {
            bench.call(DIALLED);
        },
        |bench| {
            bench.ours(bench.line_for(A).unwrap(), U0);
        },
        |bench| {
            bench.refuses_with(503, Refusal::Full);
        },
        |bench| {
            let line = bench.line_for(A).unwrap();
            bench.ours(line, U0);
            bench.signal(rings(line));
        },
        |bench| {
            bench.answer(bench.line_for(A).unwrap());
            bench.ours(A, T0);
        },
    ];
    for broken in 0..acts.len() {
        for fuse in 0.. {
            let mut bench = Bench::for_calls_out(open_site(2));
            let other = theirs(9);
            bench.call_from(other, Caller::Device(device("103", 1)), "102");
            for act in &acts[..broken] {
                act(&mut bench);
            }
            bench.exchange.fuse = Some(fuse);
            let caught = bench.exchange.caught();
            acts[broken](&mut bench);
            let is_left = bench.exchange.fuse.take().is_some();
            assert!(bench.exchange.legs.contains_key(&other), "{broken} {fuse}");
            assert_eq!(
                bench.exchange.caught() > caught,
                !is_left,
                "{broken} {fuse}"
            );
            if is_left {
                break;
            }
            bench.gone(A, Gone::HungUp);
            assert_eq!(bench.exchange.calls.len(), 1, "{broken} {fuse}");
            assert_eq!(bench.exchange.minutes.next_due(), None);
            bench.call_from(theirs(3), caller(), DIALLED);
            assert!(bench.line_for(theirs(3)).is_some(), "{broken} {fuse}");
        }
    }
}
