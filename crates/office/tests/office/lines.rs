//! Calls over phone lines, with a made-up provider at the other end. See `src/line.rs`.
//!
//! Signalling, calls and sound do this together here, and nowhere else before a real line is there.

use std::net::Ipv4Addr;

use link::{Entry, NumberFormat, ShownIn, Store, Trunk, TrunkPassword, TrunkSignIn};
use office::{
    Asks, End, LineId, Moods, Names, Nonces, Office, PhoneId, Provider, Setup, State, TakesCalls,
    Weather, Who,
    phone::{Change, Direction},
};
use types::{
    DisplayName, FullNumber, OfficeId, Secret, TrunkId, TrunkState, limits::SENTENCE_AFTER,
};

use crate::{
    common::{
        SECOND, both_talk, check_sound, close, connect, has_ended, has_left_a_message,
        in_all_weathers, is, open_with, pick_up, speaks_after_the_tone, takes_messages,
    },
    transfers::{give, waits_and_talks},
};

/// Whoever is at the other end of the first line, and of the second one.
const OUTSIDE: Who = Who::Outside(0);
const OTHER: Who = Who::Outside(1);
/// Nobody has these numbers.
const MOBILE: &str = "0491570156";
const CALLER: &str = "+61491570157";
/// Where the engine is seen from outside.
const PUBLIC: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 7);

/// How a line gets to its provider and proves who it is. Between them, these have every way in which
/// a number can be shown and written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// It signs in, and the server has a name.
    SignsIn,
    /// The provider knows it by its address.
    ByAddress,
    /// The provider stands in the office, such as an adapter for an old line.
    Inside,
    /// It does not sign in, and signs all that it asks for.
    SignsCalls,
}

const KINDS: [Kind; 4] = [
    Kind::SignsIn,
    Kind::ByAddress,
    Kind::Inside,
    Kind::SignsCalls,
];

fn main_number(n: LineId) -> String {
    format!("+6175550121{n}")
}

/// The first line has `n` 0.
fn provider(n: LineId, kind: Kind) -> Provider {
    let last = 10 + u8::try_from(n).unwrap();
    let (id, our_port) = (1 + u32::from(last) - 10, 5052 + u16::from(last));
    let sign_in = |register| TrunkSignIn {
        user: format!("line-{n}").into(),
        password: TrunkPassword::This(Secret::parse("a made-up password").unwrap()),
        register,
    };
    let line = Trunk {
        id: TrunkId(id),
        name: DisplayName::parse(&format!("Line {n}")).unwrap(),
        office: OfficeId(1),
        server: format!("203.0.113.{last}").into(),
        port: None,
        networks: vec!["203.0.113.0/24".parse().unwrap()],
        our_port,
        inside: false,
        sign_in: None,
        domain: None,
        from_user: None,
        shown_in: ShownIn::From,
        main_number: FullNumber::parse(&main_number(n)).unwrap(),
        sends: NumberFormat::InternationalWithPlus,
        calls: 4,
        minutes_a_day: 1000,
    };
    let moods = Moods::default();
    let asks_nothing = Moods {
        asks: Asks::Nothing,
        ..Moods::default()
    };
    let (line, moods) = match kind {
        Kind::SignsIn => (
            Trunk {
                server: format!("sip{n}.phones.invalid").into(),
                sign_in: Some(sign_in(true)),
                shown_in: ShownIn::AssertedIdentity,
                sends: NumberFormat::National,
                ..line
            },
            moods,
        ),
        Kind::ByAddress => (line, asks_nothing),
        Kind::Inside => (
            Trunk {
                server: format!("192.168.7.{last}").into(),
                networks: vec![format!("192.168.7.{last}/32").parse().unwrap()],
                inside: true,
                sends: NumberFormat::International,
                ..line
            },
            asks_nothing,
        ),
        Kind::SignsCalls => (
            Trunk {
                server: format!("voice{n}.phones.invalid").into(),
                port: Some(5070),
                domain: Some("voice.example".into()),
                sign_in: Some(sign_in(false)),
                from_user: Some("office".into()),
                shown_in: ShownIn::RemotePartyId,
                sends: NumberFormat::NationalWithoutZero,
                ..line
            },
            Moods {
                asks: Asks::Everything,
                asks_with: 401,
                nonces: Nonces::Kept,
                realms: vec!["voice.example"],
                ..Moods::default()
            },
        ),
    };
    let network = match kind {
        Kind::Inside => [192, 168, 7, last],
        _ => [203, 0, 113, last],
    };
    Provider {
        address: (network, line.port.unwrap_or(5060)).into(),
        line,
        moods,
    }
}

fn setup(setup: Setup, providers: Vec<Provider>) -> Setup {
    Setup {
        providers,
        public: Some(PUBLIC),
        ..setup
    }
}

/// Everybody signs in while the weather is fine, also the lines that can.
fn open(setup: Setup) -> Office {
    open_with(setup, |office| {
        let signs_in = |line: &LineId, office: &Office| {
            let line = &office.line(*line).terms;
            line.sign_in.as_ref().is_some_and(|it| it.register)
        };
        let lines = 0..office.lines.len();
        let lines: Vec<_> = lines.filter(|line| signs_in(line, office)).collect();
        office.wait("the lines to sign in", 5 * SECOND, |office| {
            lines.iter().all(|line| office.is_signed_in(*line))
        });
    })
}

/// With one line of this kind, in all weathers.
fn with_a_line(kind: Kind, test: impl Fn(Setup) -> bool) {
    in_all_weathers(|given| test(setup(given, vec![provider(0, kind)])));
}

/// Each of these once for every kind of line. As tests of their own they run side by side.
macro_rules! for_each_kind {
    ($($test:ident)*) => {
        $(mod $test {
            use super::Kind;

            #[test]
            fn on_a_line_that_signs_in() {
                super::$test(Kind::SignsIn);
            }

            #[test]
            fn on_a_line_known_by_its_address() {
                super::$test(Kind::ByAddress);
            }

            #[test]
            fn on_a_line_in_the_office() {
                super::$test(Kind::Inside);
            }

            #[test]
            fn on_a_line_that_signs_each_call() {
                super::$test(Kind::SignsCalls);
            }
        })*
    };
}

for_each_kind! {
    somebody_outside_is_called
    somebody_outside_calls
    a_line_takes_a_call_for_help
    a_phone_without_a_password_reaches_help
    help_calls_back
    somebody_outside_leaves_a_message
    somebody_outside_is_passed_on
}

/// Whether an entry for emergency services says that somebody has answered, and on which line.
fn for_help(office: &Office) -> Vec<(Option<u32>, bool)> {
    let entries = office.journal.iter().filter_map(|(store, entry)| {
        let Entry::Emergency {
            tried, connected, ..
        } = entry
        else {
            return None;
        };
        assert_eq!(*store, Store::Emergency);
        Some((tried.as_ref().map(|it| it.trunk.0), *connected))
    });
    entries.collect()
}

fn ends(office: &mut Office, a: impl Into<Who>, b: impl Into<Who>) {
    let (a, b) = (a.into(), b.into());
    let patience = 40 * SECOND;
    office.wait("the call to end on both sides", patience, |office| {
        has_ended(office, a) && has_ended(office, b)
    });
}

fn somebody_outside_is_called(kind: Kind) {
    with_a_line(kind, |setup| {
        let (weather, seed) = (setup.weather, setup.seed);
        let mut office = open(setup);
        let is_good = connect(&mut office, 0, MOBILE, OUTSIDE);
        if is_good {
            check_sound(&mut office, 0, OUTSIDE, weather);
            let who = if seed % 2 == 0 {
                OUTSIDE
            } else {
                Who::Phone(0)
            };
            office.hang_up(who);
            ends(&mut office, 0, OUTSIDE);
        }
        let called = &office.line(0).called;
        if weather != Weather::Storm {
            let called: Vec<_> = called.iter().map(|it| (&*it.number, &it.shown)).collect();
            assert_eq!(called, [("+61491570156", &Some(main_number(0)))]);
        }
        close(office);
        is_good
    });
}

fn somebody_outside_calls(kind: Kind) {
    with_a_line(kind, |setup| {
        let (weather, seed) = (setup.weather, setup.seed);
        let mut office = open(setup);
        office.call_in(0, Some(CALLER), &main_number(0));
        let is_good = pick_up(&mut office, OUTSIDE, 0);
        if is_good {
            let shown = &office.call(0).unwrap().shown;
            assert!(shown.contains("0491570157"), "{shown}");
            check_sound(&mut office, 0, OUTSIDE, weather);
            let who = if seed % 2 == 0 {
                OUTSIDE
            } else {
                Who::Phone(0)
            };
            office.hang_up(who);
            ends(&mut office, 0, OUTSIDE);
        }
        close(office);
        is_good
    });
}

fn somebody_outside_leaves_a_message(kind: Kind) {
    with_a_line(kind, |setup| {
        let weather = setup.weather;
        let setup = Setup {
            change: Box::new(|mut site| {
                takes_messages(&mut site, "101");
                site
            }),
            ..setup
        };
        let mut office = open(setup);
        office.call_in(0, Some(CALLER), &main_number(0));
        let is_good = speaks_after_the_tone(&mut office, OUTSIDE);
        if is_good {
            office.hang_up(OUTSIDE);
            let left = has_left_a_message(&mut office, OUTSIDE, weather);
            // As people dial it here, and as the phones show it.
            assert_eq!(left.number.as_deref(), Some("0491570157"));
        }
        close(office);
        is_good
    });
}

/// By the one who has called them, or by the one they have called.
fn somebody_outside_is_passed_on(kind: Kind) {
    with_a_line(kind, |setup| {
        let (weather, seed) = (setup.weather, setup.seed);
        let mut office = open(setup);
        let mut is_good = if seed % 2 == 0 {
            connect(&mut office, 0, MOBILE, OUTSIDE)
        } else {
            office.call_in(0, Some(CALLER), &main_number(0));
            pick_up(&mut office, OUTSIDE, 0)
        };
        if is_good {
            give(&mut office, 0, 0, |it, now| it.transfer(now, 0, "102"));
            is_good = waits_and_talks(&mut office, OUTSIDE, 1, weather);
        }
        if is_good {
            let shown = &office.call(1).unwrap().shown;
            let number = if seed % 2 == 0 { MOBILE } else { "0491570157" };
            assert!(shown.contains(number), "{shown}");
            check_sound(&mut office, 1, OUTSIDE, weather);
            let who = if seed / 2 % 2 == 0 {
                OUTSIDE
            } else {
                Who::Phone(1)
            };
            office.hang_up(who);
            ends(&mut office, 1, OUTSIDE);
        }
        close(office);
        is_good
    });
}

/// 101 talks to 102, and gives the call to a number outside.
#[test]
fn a_colleague_is_passed_on_to_somebody_outside() {
    in_all_weathers(|given| {
        let (weather, seed) = (given.weather, given.seed);
        let kind = KINDS[seed as usize % 4];
        let mut office = open(setup(given, vec![provider(0, kind)]));
        let mut is_good = connect(&mut office, 0, "102", 1);
        if is_good {
            let giver = seed as usize / 4 % 2;
            give(&mut office, giver, 0, |it, now| it.transfer(now, 0, MOBILE));
            is_good = waits_and_talks(&mut office, 1 - giver, OUTSIDE, weather);
            if is_good {
                check_sound(&mut office, 1 - giver, OUTSIDE, weather);
            }
        }
        close(office);
        is_good
    });
}

/// Two people outside have called, and 101 lets them talk to each other. As soon as one of them
/// hangs up, the other line is free as well.
#[test]
fn two_lines_are_joined() {
    in_all_weathers(|given| {
        let (weather, seed) = (given.weather, given.seed);
        let kinds = [KINDS[seed as usize % 4], KINDS[(seed as usize / 4 + 1) % 4]];
        let fine = Setup {
            weather: Weather::Fine,
            ..given
        };
        let providers = vec![provider(0, kinds[0]), provider(1, kinds[1])];
        let mut office = open(setup(fine, providers));
        for (line, who) in [(0, OUTSIDE), (1, OTHER)] {
            office.call_in(line, Some(CALLER), &main_number(line));
            assert!(pick_up(&mut office, who, 0));
            office.run(SECOND);
        }
        office.weather(weather);
        let (call, other) = if seed % 2 == 0 { (0, 1) } else { (1, 0) };
        give(&mut office, 0, call, |it, now| it.join(now, call, other));
        let patience = office.patience();
        let hear =
            |office: &Office| office.heard(OUTSIDE, OTHER) > 0 && office.heard(OTHER, OUTSIDE) > 0;
        office.wait("the two to hear each other", patience, |office| {
            hear(office) || has_ended(office, OUTSIDE) || has_ended(office, OTHER)
        });
        let is_good = hear(&office) && both_talk(&office, OUTSIDE, OTHER);
        if is_good {
            check_sound(&mut office, OUTSIDE, OTHER, weather);
            office.hang_up([OUTSIDE, OTHER][seed as usize / 2 % 2]);
            ends(&mut office, OUTSIDE, OTHER);
        }
        close(office);
        is_good
    });
}

/// The sentence that nobody can be reached never comes, and the journal has both entries.
fn a_line_takes_a_call_for_help(kind: Kind) {
    with_a_line(kind, |setup| {
        let weather = setup.weather;
        let mut office = open(setup);
        office.call_for_help_on_line(0, "000");
        let is_good = pick_up(&mut office, 0, OUTSIDE);
        if is_good {
            check_sound(&mut office, 0, OUTSIDE, weather);
        }
        if weather == Weather::Fine {
            assert_eq!(office.heard_recording(0), 0);
            assert_eq!(for_help(&office), [(Some(1), false), (Some(1), true)]);
            let called = &office.line(0).called;
            assert_eq!(called.len(), 1);
            assert_eq!(called[0].number, "000");
            assert_eq!(called[0].shown, Some(main_number(0)));
        }
        close(office);
        is_good
    });
}

/// Nobody has signed in at this phone, and it has a wrong password.
fn a_phone_without_a_password_reaches_help(kind: Kind) {
    with_a_line(kind, |setup| {
        let mut office = open(setup);
        office.phones[1].password = "wrong".into();
        office.do_with(1, |phone, now| phone.unregister(now));
        office.run(SECOND);
        office.call_for_help_on_line(1, "000");
        let is_good = pick_up(&mut office, 1, OUTSIDE);
        close(office);
        is_good
    });
}

/// The first line refuses, says nothing, or never rings. Then the second one has its turn.
#[test]
fn the_next_line_takes_a_call_for_help() {
    let refuses = Moods {
        refuses_calls: Some(503),
        ..Moods::default()
    };
    let wrong_password = Moods {
        nonces: Nonces::Refused,
        ..Moods::default()
    };
    for (what, moods) in [("refuses", refuses), ("wants more", wrong_password)] {
        println!("{what}");
        in_all_weathers(|given| {
            let first = provider(0, Kind::SignsCalls);
            let first = Provider {
                moods: moods.clone(),
                ..first
            };
            let mut office = open(setup(given, vec![first, provider(1, Kind::ByAddress)]));
            office.call_for_help_on_line(0, "000");
            let is_good = pick_up(&mut office, 0, OTHER);
            close(office);
            is_good
        });
    }
    let mut office = open(setup(
        Setup::default(),
        vec![provider(0, Kind::SignsIn), provider(1, Kind::ByAddress)],
    ));
    office.lines[0].moods.is_silent = true;
    office.call_for_help_on_line(0, "000");
    office.wait("the second line", SENTENCE_AFTER, |office| {
        is(office, OTHER, State::Ringing)
    });
    office.answer(OTHER);
    office.wait("both to talk", SECOND, |office| both_talk(office, 0, OTHER));
    close(office);
}

/// Everybody hears the sentence if no line takes the call, and nobody longer than that.
#[test]
fn no_line_takes_a_call_for_help() {
    for kind in KINDS {
        let first = provider(0, kind);
        let moods = Moods {
            refuses_calls: Some(503),
            ..first.moods.clone()
        };
        let first = Provider { moods, ..first };
        let mut office = open(setup(Setup::default(), vec![first]));
        office.call_for_help_on_line(0, "000");
        office.wait("the voice", SENTENCE_AFTER + SECOND, |office| {
            office.heard_recording(0) > 0
        });
        assert_eq!(for_help(&office), [(Some(1), false)]);
        close(office);
    }
}

/// Emergency services call back, and the phone that has called them rings, not only the one that the
/// number leads to.
fn help_calls_back(kind: Kind) {
    with_a_line(kind, |setup| {
        let mut office = open(setup);
        office.call_for_help_on_line(1, "000");
        let mut is_good = pick_up(&mut office, 1, OUTSIDE);
        office.hang_up(OUTSIDE);
        ends(&mut office, 1, OUTSIDE);
        office.run(5 * SECOND);
        if is_good {
            office.call_in(0, Some("+61255501000"), &main_number(0));
            is_good = pick_up(&mut office, OUTSIDE, 1);
        }
        close(office);
        is_good
    });
}

fn wants(office: &mut Office, who: Who, change: Change) {
    office.do_with(who, |phone, now| phone.offer_again(now, 0, change));
    office.run(2 * SECOND);
}

/// The other side hears music, on whichever side of the line it is, and hears everything again after
/// it.
#[test]
fn both_sides_can_hold_a_call_on_a_line() {
    for kind in KINDS {
        for who in [Who::Phone(0), OUTSIDE] {
            let mut office = open(setup(Setup::default(), vec![provider(0, kind)]));
            assert!(connect(&mut office, 0, MOBILE, OUTSIDE));
            wants(&mut office, who, Change::Pause);
            assert_eq!(
                office.call(who).unwrap().terms.way,
                Direction::NEITHER,
                "{kind:?} {who:?}"
            );
            let other = if who == OUTSIDE {
                Who::Phone(0)
            } else {
                OUTSIDE
            };
            let heard = |office: &Office| (office.heard(other, who), office.heard_recording(other));
            let before = heard(&office);
            office.run(10 * SECOND);
            let after = heard(&office);
            assert_eq!(after.0, before.0);
            let music = after.1 - before.1;
            assert!((498..=502).contains(&music), "{music} packets of music");
            wants(&mut office, who, Change::GoOn);
            check_sound(&mut office, 0, OUTSIDE, Weather::Fine);
            assert_eq!(office.call(who).unwrap().later_offers, [200, 200]);
            close(office);
        }
    }
}

/// Somebody outside puts us on hold, and a company has music of its own. That is what we hear.
#[test]
fn the_music_of_somebody_outside_comes_through() {
    let mut office = open(setup(Setup::default(), vec![provider(0, KINDS[0])]));
    assert!(connect(&mut office, 0, MOBILE, OUTSIDE));
    wants(&mut office, OUTSIDE, Change::Hold);
    assert_eq!(office.call(OUTSIDE).unwrap().terms.way, Direction::SENDS);
    let before = office.heard(0, OUTSIDE);
    office.run(10 * SECOND);
    let heard = office.heard(0, OUTSIDE) - before;
    assert!((498..=502).contains(&heard), "{heard} packets");
    assert_eq!(office.heard_recording(0), 0);
    wants(&mut office, OUTSIDE, Change::GoOn);
    check_sound(&mut office, 0, OUTSIDE, Weather::Fine);
    close(office);
}

/// How the engine gets on with what providers do. Each of them takes the call in the end.
#[test]
fn providers_differ() {
    let usual = Moods::default;
    let moods = [
        (
            "401",
            Moods {
                asks_with: 401,
                ..usual()
            },
        ),
        (
            "everything is signed",
            Moods {
                asks: Asks::Everything,
                ..usual()
            },
        ),
        (
            "one nonce for all",
            Moods {
                nonces: Nonces::Kept,
                ..usual()
            },
        ),
        (
            "two realms",
            Moods {
                realms: vec!["one.example", "two.example"],
                nonces: Nonces::Kept,
                ..usual()
            },
        ),
        (
            "no 100",
            Moods {
                tries_first: false,
                ..usual()
            },
        ),
        (
            "423",
            Moods {
                least_seconds: Some(1800),
                ..usual()
            },
        ),
        (
            "a short time",
            Moods {
                grants: Some(60),
                ..usual()
            },
        ),
        (
            "a long time",
            Moods {
                grants: Some(3600),
                ..usual()
            },
        ),
        (
            "no word outside of calls",
            Moods {
                says_it_is_there: None,
                ..usual()
            },
        ),
        (
            "404 for a question",
            Moods {
                says_it_is_there: Some(404),
                ..usual()
            },
        ),
    ];
    for (what, moods) in moods {
        println!("{what}");
        let first = Provider {
            moods,
            ..provider(0, Kind::SignsIn)
        };
        let mut office = open(setup(Setup::default(), vec![first]));
        for _ in 0..2 {
            assert!(connect(&mut office, 0, MOBILE, OUTSIDE), "{what}");
            check_sound(&mut office, 0, OUTSIDE, Weather::Fine);
            office.hang_up(0);
            ends(&mut office, 0, OUTSIDE);
            office.call_in(0, Some(CALLER), &main_number(0));
            assert!(pick_up(&mut office, OUTSIDE, 0), "{what}");
            office.hang_up(0);
            ends(&mut office, 0, OUTSIDE);
            // By then it had to sign in again.
            office.run(400 * SECOND);
            assert!(office.is_signed_in(0), "{what}");
        }
        assert_eq!(office.looks()[0].state, TrunkState::Ready, "{what}");
        close(office);
    }
}

/// Whoever is called hears nobody but the engine say what is wrong, and the page can say it as well.
#[test]
fn providers_that_take_no_call() {
    let usual = Moods::default;
    let failed = TrunkState::SignInFailed;
    let moods = [
        (
            Moods {
                nonces: Nonces::AlwaysStale,
                ..usual()
            },
            failed,
        ),
        (
            Moods {
                nonces: Nonces::Refused,
                ..usual()
            },
            failed,
        ),
        (
            Moods {
                refuses_to_sign_in: Some(403),
                refuses_calls: Some(403),
                ..usual()
            },
            failed,
        ),
        (
            Moods {
                is_silent: true,
                ..usual()
            },
            TrunkState::NoReply,
        ),
        (
            Moods {
                // It has said yes, so nobody can see that it means no. We go by our own time then.
                grants: Some(0),
                refuses_calls: Some(503),
                ..usual()
            },
            TrunkState::Ready,
        ),
    ];
    for (moods, state) in moods {
        println!("{moods:?}");
        let first = Provider {
            moods,
            ..provider(0, Kind::SignsIn)
        };
        let mut office = open_with(setup(Setup::default(), vec![first]), |office| {
            office.run(60 * SECOND);
        });
        assert_eq!(office.looks()[0].state, state);
        office.dial(0, MOBILE);
        office.wait("the end of the call", 20 * SECOND, |office| {
            has_ended(office, 0)
        });
        assert!(matches!(
            office.state(0),
            Some(State::Ended(End::Refused(_)))
        ));
        office.run(600 * SECOND);
        // Nobody is asked again and again.
        let asked = office.line(0).sign_ins;
        assert!((3..=60).contains(&asked), "{asked}");
        close(office);
    }
}

/// Whatever stands in a call from outside, it finds its number.
#[test]
fn providers_name_the_called_number_in_different_places() {
    for kind in KINDS {
        for names in [Names::Target, Names::To, Names::Nowhere] {
            for writes in [
                NumberFormat::National,
                NumberFormat::NationalWithoutZero,
                NumberFormat::International,
                NumberFormat::InternationalWithPlus,
            ] {
                let first = provider(0, kind);
                let moods = Moods {
                    names,
                    writes,
                    ..first.moods.clone()
                };
                let first = Provider { moods, ..first };
                let mut office = open(setup(Setup::default(), vec![first]));
                for from in [Some(CALLER), None] {
                    office.call_in(0, from, &main_number(0));
                    let good = pick_up(&mut office, OUTSIDE, 0);
                    assert!(good, "{kind:?} {names:?} {writes:?}");
                    let shown = office.call(0).unwrap().shown.clone();
                    let is_right = shown.contains("0491570157") == from.is_some();
                    assert!(is_right, "{shown}: {kind:?} {names:?} {writes:?}");
                    office.hang_up(0);
                    ends(&mut office, 0, OUTSIDE);
                }
                close(office);
            }
        }
    }
}

/// A voice of the provider says why nobody answers, and there is never a 200. The caller hears it.
#[test]
fn a_voice_before_the_answer_is_heard() {
    for kind in KINDS {
        let mut office = open(setup(Setup::default(), vec![provider(0, kind)]));
        office.lines[0].people.habits.talks_early = true;
        office.dial(0, MOBILE);
        office.wait("the line to ring", SECOND, |office| {
            is(office, OUTSIDE, State::Ringing) && is(office, 0, State::Ringing)
        });
        office.run(5 * SECOND);
        let early = office.phone(0).calls[0].codes.contains(&183);
        assert!(early, "{kind:?}: {:?}", office.phone(0).calls[0].codes);
        office.answer(OUTSIDE);
        office.wait("both to talk", SECOND, |office| {
            both_talk(office, 0, OUTSIDE)
        });
        check_sound(&mut office, 0, OUTSIDE, Weather::Fine);
        close(office);
    }
}

/// The line stays signed in for hours, and nothing gets lost of a call that long.
#[test]
fn a_line_stays_signed_in() {
    let mut office = open(setup(Setup::default(), vec![provider(0, Kind::SignsIn)]));
    let (signed, kept) = (office.line(0).sign_ins, office.line(0).kept_open);
    for _ in 0..60 {
        office.run(60 * SECOND);
        assert!(office.is_signed_in(0));
    }
    let line = office.line(0);
    // Every minute and with its challenge, and a packet every 20 seconds.
    let (signed, kept) = (line.sign_ins - signed, line.kept_open - kept);
    assert!((110..=130).contains(&signed), "{signed}");
    assert!((170..=190).contains(&kept), "{kept}");
    close(office);
}

/// Before any name server has answered again, and before the line has signed in.
#[test]
fn a_restart_keeps_the_lines() {
    for kind in KINDS {
        let mut office = open(setup(Setup::default(), vec![provider(0, kind)]));
        assert!(connect(&mut office, 0, MOBILE, OUTSIDE));
        office.restart();
        assert!(has_ended(&office, OUTSIDE), "{kind:?}");
        office.call_for_help_on_line(1, "000");
        assert!(pick_up(&mut office, 1, OUTSIDE), "{kind:?}");
        close(office);
    }
}

fn phone_of(call: usize) -> PhoneId {
    call % 4
}

/// Calls go out and come in at once on two lines, whoever answers does that sooner or later, and
/// some never. Nothing is left of any of them.
#[test]
fn many_calls_at_once() {
    in_all_weathers(|given| {
        let seed = usize::try_from(given.seed).unwrap();
        let kinds = [KINDS[seed % 4], KINDS[(seed / 4 + 1) % 4]];
        let given = Setup {
            extensions: vec![("101", 2), ("102", 2)],
            sound_legs: 60,
            ..given
        };
        let providers = vec![provider(0, kinds[0]), provider(1, kinds[1])];
        let mut office = open(setup(given, providers));
        for (n, line) in office.lines.iter_mut().enumerate() {
            line.people.habits.takes_calls = match (seed + n) % 3 {
                0 => TakesCalls::Never(486),
                1 => TakesCalls::WhenTold,
                _ => TakesCalls::After(2 * SECOND),
            };
        }
        for call in 0..8 {
            let line = (seed + call) % 2;
            match (seed / 2 + call) % 4 {
                0 => office.call_in(line, Some(CALLER), &main_number(line)),
                1 => office.call_in(line, None, &main_number(line)),
                2 => {
                    office.dial(phone_of(call), MOBILE);
                }
                _ => office.call_for_help_on_line(phone_of(call), "000"),
            }
            office.run(SECOND / 2);
            office.answer(phone_of(seed + call));
            office.run(SECOND);
            if call % 3 == 2 {
                office.hang_up(phone_of(call));
                office.hang_up(Who::Outside(line));
            }
        }
        for phone in 0..office.phones.len() {
            for call in 0..office.phone(phone).calls.len() {
                office.do_with(phone, |phone, now| phone.hang_up(now, call));
            }
        }
        for line in 0..2 {
            let who = Who::Outside(line);
            for call in 0..office.phone(who).calls.len() {
                office.do_with(who, |people, now| people.hang_up(now, call));
            }
        }
        office.close();
        true
    });
}
