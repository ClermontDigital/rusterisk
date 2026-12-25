//! What a phone hears that calls for help at a site without a line.

use types::Clip;

use super::*;

pub(super) const HELP: LegId = urgent(1);
const T1: OfferId = OfferId { n: 1, ..T0 };
/// How long somebody hears it if nothing else happens.
const SENTENCE: u64 = limits::SENTENCE_TIME.as_secs();

pub(super) const fn urgent(n: u64) -> LegId {
    LegId {
        lane: Lane::Emergency,
        ..theirs(n)
    }
}

pub(super) fn play(leg: LegId) -> Output {
    Output::Sound(SoundOrder::Play {
        leg,
        clips: vec![Clip::NoEmergency],
        repeat: true,
    })
}

/// What sound is told when 101 has dialled with an offer.
pub(super) fn speaks(leg: LegId) -> [Output; 4] {
    let (id, like) = (T0, None);
    let sdp = sdp("offer of the caller");
    [
        open(leg, place("101", 1).address),
        Output::Sound(SoundOrder::TakeOffer { leg, id, sdp }),
        Output::Sound(SoundOrder::MakeAnswer { leg, id, like }),
        play(leg),
    ]
}

/// Somebody has dialled 000 at a site without a line.
fn answered(leg: LegId) -> Output {
    answered_with(leg, Some("000"))
}

/// With what the phone shows, if it shows that nobody is connected.
fn answered_with(leg: LegId, number: Option<&str>) -> Output {
    let shown = number.map(|number| Shown {
        number: Some(number.into()),
        name: Some("NOT CONNECTED".into()),
    });
    let sdp = sdp("ours");
    Output::Signal(SignalOrder::Answer { leg, shown, sdp })
}

fn caller() -> Caller {
    Caller::Device(device("101", 1))
}

impl Bench {
    /// The sentence can begin.
    pub(super) fn ready(&mut self, leg: LegId) -> Vec<Output> {
        self.sound(SoundEvent::Ready { leg })
    }

    /// 101 has dialled 000 and hears that there is no line.
    fn listening() -> Self {
        let mut bench = Self::new();
        let out = bench.call_from(HELP, caller(), "000");
        assert_eq!(orders(out), speaks(HELP));
        assert_eq!(bench.ours(HELP, T0), []);
        assert_eq!(bench.ready(HELP), [answered(HELP)]);
        bench
    }

    /// The same for a phone that wants our offer. It has that, and has not replied yet.
    fn offered() -> Self {
        let mut bench = Self::new();
        let out = bench.call_without_offer(HELP);
        let (leg, id, like) = (HELP, T0, None);
        let expected = [
            open(HELP, place("101", 1).address),
            Output::Sound(SoundOrder::MakeOffer { leg, id, like }),
            play(HELP),
        ];
        assert_eq!(orders(out), expected);
        assert_eq!(bench.ours(HELP, T0), [answered(HELP)]);
        bench
    }

    pub(super) fn call_without_offer(&mut self, leg: LegId) -> Vec<Output> {
        self.signal(SignalEvent::Called {
            leg,
            record: record_of(leg),
            from: caller(),
            address: Where::Direct(place("101", 1).address),
            is_at_home: true,
            dialled: Dialled::parse("000").unwrap(),
            unknown: None,
            shown: None,
            sdp: None,
        })
    }

    fn accepts_help(&mut self, id: OfferId) -> Vec<Output> {
        let (leg, sdp) = (HELP, sdp("their answer"));
        self.signal(SignalEvent::Accepted { leg, id, sdp })
    }

    fn wait_for(&mut self, time: Duration) -> Vec<Output> {
        self.now += time;
        self.wait(0)
    }
}

/// What the phone and sound hear at the end.
fn over() -> [Output; 2] {
    [end(HELP, Cause::NoTrunk), close(HELP)]
}

#[test]
fn a_desk_phone_hears_for_two_minutes_that_there_is_no_line() {
    // In whatever order sound has the two things that this needs.
    for is_ready_first in [false, true] {
        let mut bench = Bench::new();
        bench.call_from(HELP, caller(), "000");
        let mut steps: [fn(&mut Bench) -> Vec<Output>; 2] =
            [|bench| bench.ours(HELP, T0), |bench| bench.ready(HELP)];
        if is_ready_first {
            steps.reverse();
        }
        assert_eq!(steps[0](&mut bench), []);
        assert_eq!(steps[1](&mut bench), [answered(HELP)]);
        bench.signal(SignalEvent::Confirmed { leg: HELP });
        assert_eq!(bench.wait(SENTENCE - 1), []);
        // The journal had all of it at the beginning.
        assert_eq!(bench.wait(1), over());
        assert!(bench.is_empty());
    }
}

/// Such a phone says where it listens when it replies to our offer, and not before.
#[test]
fn a_phone_without_an_offer_hears_it_too() {
    let mut bench = Bench::offered();
    assert_eq!(bench.wait(1), []);
    let (leg, id, sdp) = (HELP, T0, sdp("their answer"));
    let expected = Output::Sound(SoundOrder::TakeAnswer { leg, id, sdp });
    assert_eq!(bench.accepts_help(T0), [expected]);
    assert_eq!(bench.ready(HELP), []);
    assert_eq!(bench.wait(SENTENCE - 2), []);
    assert_eq!(bench.wait(1), over());
    assert!(bench.is_empty());
}

impl Bench {
    /// What the phone gets when the sentence can begin.
    fn answer_to(&mut self, from: Caller, number: &str) -> Vec<Output> {
        self.call_from(HELP, from, number);
        assert_eq!(self.ours(HELP, T0), []);
        self.ready(HELP)
    }
}

/// Somebody else in the room could believe that help is on its way. The number stays, because the
/// phone takes it from there when somebody dials again.
#[test]
fn a_phone_shows_that_nobody_is_connected() {
    for (dialled, number) in [
        ("000", "000"),
        ("112", "112"),
        ("0000", "0000"),
        ("+61000", "000"),
        ("000#", "000"),
    ] {
        for from in [caller(), STRANGER, over_tls("101", 1)] {
            let out = Bench::new().answer_to(from, dialled);
            assert_eq!(out, [answered_with(HELP, Some(number))], "{dialled}");
        }
    }
    // What is left of a site on the disk has no revision.
    let mut bench = Bench::new();
    let site = site().for_emergency();
    assert_eq!(site.revision, 0);
    bench.handle(Input::Site(Arc::new(site)));
    assert_eq!(bench.answer_to(caller(), "000"), [answered(HELP)]);
}

/// Nobody knows whether the words would go away when the line answers.
#[test]
fn with_a_line_or_without_a_site_a_phone_shows_what_it_wants() {
    let empty = Site::empty(DatabaseId::generate(&mut Repeatable::new(1)));
    for site in [
        site_with_a_trunk(),
        site_with_a_trunk().for_emergency(),
        empty,
    ] {
        let mut bench = Bench::new();
        bench.handle(Input::Site(Arc::new(site)));
        bench.call_from(HELP, caller(), "000");
        // Nobody can talk on the only line, if there is one.
        let leg = LegId {
            maker: Maker::Exchange,
            ..HELP
        };
        bench.sound(SoundEvent::Failed { leg });
        assert_eq!(bench.ours(HELP, T0), []);
        assert_eq!(bench.ready(HELP), [answered_with(HELP, None)]);
    }
}

/// Nobody waits in silence.
#[test]
fn without_the_sentence_there_is_a_no_after_200_milliseconds() {
    let begun = |sdp: bool| {
        let mut bench = Bench::new();
        if sdp {
            bench.call_from(HELP, caller(), "000");
        } else {
            bench.call_without_offer(HELP);
        }
        bench
    };
    let accepted = || {
        let mut bench = Bench::offered();
        bench.wait(1);
        bench.accepts_help(T0);
        bench
    };
    let has_only = |step: fn(&mut Bench) -> Vec<Output>| {
        let mut bench = begun(true);
        assert_eq!(step(&mut bench), []);
        bench
    };
    for mut bench in [
        begun(true),
        begun(false),
        has_only(|bench| bench.ours(HELP, T0)),
        has_only(|bench| bench.ready(HELP)),
        accepted(),
    ] {
        assert_eq!(bench.wait_for(Duration::from_millis(199)), []);
        assert_eq!(bench.wait_for(Duration::from_millis(1)), over());
        assert!(bench.is_empty());
        // What sound has made meanwhile comes too late.
        assert_eq!(bench.ours(HELP, T0), []);
        assert_eq!(bench.ready(HELP), []);
    }
}

/// Then a phone would show a call to 000 that is connected, and nobody would say anything in it.
#[test]
fn as_long_as_nobody_can_say_it_everybody_gets_a_no_at_once() {
    for exchange in [new_exchange(), new_exchange().with_sentence(false)] {
        let mut bench = Bench::empty();
        bench.exchange = exchange;
        bench.wait(0);
        for (leg, has_offered) in [(HELP, true), (urgent(2), false)] {
            let out = if has_offered {
                bench.call_from(leg, caller(), "000")
            } else {
                bench.call_without_offer(leg)
            };
            assert_eq!(out[0], end(leg, Cause::NoTrunk));
            assert!(
                matches!(out[1..], [Output::Journal(Store::Emergency, _)]),
                "{out:?}"
            );
            assert!(bench.is_empty());
        }
    }
}

/// A page says before that it cannot do this. So this one is broken, and gets no line either.
#[test]
fn a_page_never_calls_for_help() {
    for (kind, is_tried) in [(DeviceKind::Browser, false), (DeviceKind::App, true)] {
        let mut bench = Bench::with_lines(1);
        let mut site = Site::clone(&bench.exchange.site);
        site.extensions[0].devices[0].kind = kind;
        bench.handle(Input::Site(Arc::new(site)));
        let out = bench.call_from(HELP, caller(), "000");
        let is_refused = out[0] == end(HELP, Cause::NoTrunk);
        assert_eq!(is_refused, !is_tried, "{out:?}");
        assert_eq!(bench.is_empty(), !is_tried);
        // It is written down in any case: at once, or when it is over.
        let later = match is_tried {
            true => bench.gone(HELP, Gone::HungUp),
            false => Vec::new(),
        };
        let is_entry = |it: &Output| matches!(it, Output::Journal(Store::Emergency, _));
        assert!(out.iter().chain(&later).any(is_entry), "{out:?} {later:?}");
    }
}

/// An app hands the call over to the phone that it runs on.
#[test]
fn an_app_and_a_browser_get_a_no_at_once() {
    for kind in [DeviceKind::App, DeviceKind::Browser] {
        let mut site = site();
        site.extensions[0].devices[0].kind = kind;
        let mut bench = Bench::new();
        bench.handle(Input::Site(Arc::new(site)));
        let out = bench.call_from(HELP, caller(), "000");
        assert_eq!(out[0], end(HELP, Cause::NoTrunk));
        assert!(matches!(out[1..], [Output::Journal(Store::Emergency, _)]));
        assert!(bench.is_empty());
    }
}

/// Before the answer there is still a 503. After it, whatever is wrong with the sound of a phone
/// only concerns the round in which it comes.
#[test]
fn an_offer_that_is_of_no_use_ends_nothing_that_has_begun() {
    let unusable = |bench: &mut Bench, id| {
        let (leg, why) = (HELP, Unusable::NoCommonCodec);
        bench.sound(SoundEvent::Unusable { leg, id, why })
    };
    let mut bench = Bench::new();
    bench.call_from(HELP, caller(), "000");
    assert_eq!(unusable(&mut bench, T0), over());

    let mut bench = Bench::listening();
    let (leg, id) = (HELP, T1);
    let sdp = Some(sdp("only with a picture"));
    let out = bench.signal(SignalEvent::Offered { leg, id, sdp });
    assert_eq!(out.len(), 2, "{out:?}");
    let why = Rejection::NotAcceptable;
    let expected = Output::Signal(SignalOrder::Reject { leg, id, why });
    assert_eq!(unusable(&mut bench, T1), [expected]);
    // Also what comes about something that is long over.
    assert_eq!(unusable(&mut bench, OfferId { n: 7, ..T0 }), []);
    assert_eq!(bench.wait(SENTENCE - 1), []);
    assert_eq!(bench.wait(1), over());

    // This one has never said where it listens, and nobody can speak to it.
    let mut bench = Bench::offered();
    bench.accepts_help(T0);
    assert_eq!(unusable(&mut bench, T0), over());
}

/// To hold the call, or to use another codec.
#[test]
fn a_phone_can_agree_again_while_it_listens() {
    let mut bench = Bench::listening();
    let (leg, like) = (HELP, None);
    for n in 1..4 {
        let id = OfferId { n, ..T0 };
        let wants_ours = n == 2;
        let offer = (!wants_ours).then(|| sdp("again"));
        let out = bench.signal(SignalEvent::Offered {
            leg,
            id,
            sdp: offer,
        });
        let make = if wants_ours {
            SoundOrder::MakeOffer { leg, id, like }
        } else {
            SoundOrder::MakeAnswer { leg, id, like }
        };
        assert_eq!(out.last(), Some(&Output::Sound(make)));
        let sdp = sdp("ours");
        let accept = Output::Signal(SignalOrder::Accept { leg, id, sdp });
        assert_eq!(bench.ours(HELP, id), [accept]);
        assert_eq!(bench.accepts_help(id).len(), usize::from(wants_ours));
    }
    // We never offer anything, and nothing of this makes it longer.
    assert_eq!(bench.wait(SENTENCE - 1), []);
    assert_eq!(bench.wait(1), over());
    assert!(bench.is_empty());
}

/// Its reply to our offer may never come.
#[test]
fn a_phone_that_never_says_where_it_listens_is_let_go() {
    let (leg, id, why) = (HELP, T0, Rejection::NoReply);
    let mut bench = Bench::offered();
    let out = bench.signal(SignalEvent::Rejected { leg, id, why });
    let withdraw = Output::Sound(SoundOrder::Withdraw { leg, id });
    assert_eq!(out, [&[withdraw][..], &over()].concat());
    assert!(bench.is_empty());
}

#[test]
fn whoever_hangs_up_is_gone() {
    for mut bench in [Bench::listening(), Bench::offered()] {
        assert_eq!(bench.gone(HELP, Gone::HungUp), [close(HELP)]);
        assert!(bench.is_empty());
    }
    let mut bench = Bench::new();
    bench.call_from(HELP, caller(), "000");
    assert_eq!(bench.gone(HELP, Gone::Cancelled), [close(HELP)]);
    assert!(bench.is_empty());

    let mut bench = Bench::listening();
    assert_eq!(bench.sound(SoundEvent::Failed { leg: HELP }), over());
    assert!(bench.is_empty());
}

#[test]
fn nothing_else_ends_it() {
    let mut bench = Bench::listening();
    let (leg, joining) = (HELP, None);
    let to = Dialled::parse("102").unwrap();
    let result = Err(Cause::NotAllowed);
    let refused = Output::Signal(SignalOrder::TransferResult { leg, result });
    let out = bench.signal(SignalEvent::Transfer { leg, to, joining });
    assert_eq!(out, [refused]);
    assert_eq!(bench.signal(SignalEvent::Confirmed { leg }), []);
    assert_eq!(bench.sound(SoundEvent::Played { leg }), []);
    assert_eq!(
        bench.sound(SoundEvent::Quiet {
            leg,
            since: bench.now
        }),
        []
    );
    // Its phone is removed.
    assert_eq!(bench.handle(site_with_new_password("101", 1)), []);
    assert_eq!(bench.handle(site_without(&[("101", 1)])), []);
    for _ in 0..1000 {
        let out = bench.signal(in_vain(&caller(), "000", 7));
        assert_eq!(orders(out), []);
    }
    assert_eq!(bench.exchange.legs(Lane::Emergency), 1);
    assert_eq!(orders(bench.wait(SENTENCE - 1)), []);
    assert_eq!(orders(bench.wait(1)), over());
}

/// Nor does the line give it to anybody else. It hears that, whatever breaks on the way.
#[test]
fn a_line_cannot_give_a_call_for_help_away() {
    let line = LegId {
        maker: Maker::Exchange,
        ..HELP
    };
    for (fuse, leg) in [None, Some(0), Some(1), Some(2), Some(3)]
        .into_iter()
        .flat_map(|fuse| [(fuse, line), (fuse, HELP)])
    {
        let mut bench = Bench::with_lines(1);
        bench.call_from(HELP, caller(), "000");
        assert!(bench.exchange.legs.contains_key(&line));
        bench.exchange.fuse = fuse;
        let (to, joining) = (Dialled::parse("102").unwrap(), None);
        let out = bench.signal(SignalEvent::Transfer { leg, to, joining });
        let result = Err(Cause::NotAllowed);
        let refused = Output::Signal(SignalOrder::TransferResult { leg, result });
        let said = out.iter().filter(|it| **it == refused).count();
        assert_eq!(said, 1, "{fuse:?} {leg:?} {out:?}");
    }
}

#[test]
fn at_the_end_of_the_program_it_is_over() {
    let mut bench = Bench::listening();
    assert_eq!(bench.handle(Input::Stop), over());
    assert!(bench.is_empty());
    let out = bench.call_from(urgent(2), caller(), "000");
    assert_eq!(out[0], end(urgent(2), Cause::NoTrunk));
    assert_eq!(out.len(), 2);
    assert!(bench.is_empty());
}

/// Signalling and sound end every leg that is not in this list.
#[test]
fn its_leg_is_in_the_list_of_all_legs() {
    let mut bench = Bench::listening();
    let out = bench.wait_and_check(10);
    let lists = out.iter().filter(|output| match output {
        Output::Signal(SignalOrder::Check { legs, .. })
        | Output::Sound(SoundOrder::Check { legs, .. }) => *legs == [HELP],
        _ => false,
    });
    assert_eq!(lists.count(), 2, "{out:?}");
}

/// Whatever breaks in it, the phone hears the same as when there is no line, and not that it has to
/// wait before it dials again. The others notice nothing.
#[test]
fn a_call_for_help_that_breaks_is_over() {
    type Act = fn(&mut Bench);
    let steps: [Act; 5] = [
        |bench| {
            bench.call_from(HELP, caller(), "000");
        },
        |bench| {
            bench.ours(HELP, T0);
        },
        |bench| {
            bench.ready(HELP);
        },
        |bench| {
            let (leg, id, sdp) = (HELP, T1, Some(sdp("again")));
            bench.signal(SignalEvent::Offered { leg, id, sdp });
        },
        |bench| {
            bench.ours(HELP, T1);
        },
    ];
    for (n, step) in steps.iter().enumerate() {
        let mut breaks = 0;
        for fuse in 0.. {
            let mut bench = Bench::talking();
            for before in &steps[..n] {
                before(&mut bench);
            }
            bench.exchange.fuse = Some(fuse);
            step(&mut bench);
            if bench.exchange.fuse.take().is_some() {
                break;
            }
            breaks += 1;
            assert_eq!(bench.exchange.caught(), 1);
            // Beside the two that talk, there is either all of it or nothing.
            let is_up = bench.exchange.help.len();
            assert_eq!(bench.exchange.legs(Lane::Emergency), is_up);
            assert_eq!(bench.exchange.timers.len(), 1 + is_up);
            assert_eq!(bench.exchange.legs(Lane::Ordinary), 2);
            // And the next call hears the sentence. If it broke before the first one had a place, that
            // one was let in without any, and whoever dials again has given it up.
            let mut expected = Vec::new();
            let mut calls = bench.exchange.help.values();
            if calls.any(|help| !help.listener.has_place) {
                expected.extend([end(HELP, Cause::MadeRoom), close(HELP)]);
            }
            expected.extend(speaks(urgent(2)));
            let out = bench.call_from(urgent(2), caller(), "000");
            assert_eq!(orders(out), expected);
        }
        assert!(breaks >= 2, "step {n}: {breaks}");
    }

    let mut bench = Bench::listening();
    bench.exchange.fuse = Some(0);
    assert_eq!(bench.sound(SoundEvent::Played { leg: HELP }), over());
    assert!(bench.is_empty());
}
