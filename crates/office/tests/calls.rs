//! Whole calls in fake time. The names of the tests begin with the numbers that
//! `tests/calltest` uses for the same thing with real phones.

use std::{ops::Range, time::Duration};

use link::Entry;
use office::{End, Habits, Office, PhoneId, Setup, State, TakesCalls, Weather};
use types::Cause;

const SECOND: Duration = Duration::from_secs(1);
/// How long a message can take when it has to be sent again a few times.
const PATIENCE: Duration = Duration::from_secs(20);

/// Runs a test in fine weather, then with every third packet lost, and then in storms.
///
/// With every third packet lost, each message arrives at the third attempt at the latest, so
/// everything has to work. A storm can lose every copy of a message. Then a call may fail, but
/// nothing may be left of it, and it may not happen often.
fn in_all_weathers(test: impl Fn(Setup) -> bool) {
    for (weather, seeds, enough) in [
        (Weather::Fine, 0..5, 5),
        (Weather::EveryThird, 0..40, 40),
        (Weather::Storm, 0..100, 90),
    ] {
        let Range { end, .. } = seeds;
        let good = seeds.filter(|seed| {
            test(Setup {
                weather,
                seed: *seed,
                ..Setup::default()
            })
        });
        let good = good.count();
        assert!(good >= enough, "{weather:?}: only {good} of {end} went well");
    }
}

fn is(office: &Office, phone: PhoneId, state: State) -> bool {
    office.state(phone) == Some(state)
}

fn has_ended(office: &Office, phone: PhoneId) -> bool {
    matches!(office.state(phone), None | Some(State::Ended(_)))
}

fn both_talk(office: &Office, a: PhoneId, b: PhoneId) -> bool {
    is(office, a, State::Talking) && is(office, b, State::Talking)
}

/// Signs in while the weather is fine, because that is not what the test is about.
fn open_with(setup: Setup, change: impl FnOnce(&mut Office)) -> Office {
    let weather = setup.weather;
    let fine = Setup {
        weather: Weather::Fine,
        ..setup
    };
    let mut office = fine.open();
    change(&mut office);
    office.sign_in();
    office.weather(weather);
    office
}

fn open(setup: Setup) -> Office {
    open_with(setup, |_| {})
}

/// One phone calls the other, and both talk. `false` if a storm was in the way.
fn connect(office: &mut Office, caller: PhoneId, number: &str, callee: PhoneId) -> bool {
    office.dial(caller, number);
    office.wait("the phone to ring, or the call to fail", 2 * PATIENCE, |o| {
        is(o, callee, State::Ringing) || has_ended(o, caller)
    });
    if !is(office, callee, State::Ringing) {
        return false;
    }
    office.answer(callee);
    office.wait("both to talk, or the call to fail", 2 * PATIENCE, |o| {
        both_talk(o, caller, callee) || has_ended(o, caller) || has_ended(o, callee)
    });
    both_talk(office, caller, callee)
}

/// Everyone who is still in a call hangs up, and nothing may be left.
fn close(mut office: Office) {
    for phone in 0..office.phones.len() {
        office.hang_up(phone);
    }
    office.close();
}

/// Both hear each other, without gaps apart from those that the network makes.
fn check_sound(office: &mut Office, a: PhoneId, b: PhoneId, weather: Weather) {
    let before = [office.heard(a, b), office.heard(b, a)];
    office.run(10 * SECOND);
    let after = [office.heard(a, b), office.heard(b, a)];
    // 500 packets went each way, and each passes the network twice.
    let enough = match weather {
        Weather::Fine => 498..=502,
        Weather::EveryThird => 210..=235,
        Weather::Storm => 150..=450,
    };
    for (before, after) in before.into_iter().zip(after) {
        let heard = after - before;
        assert!(
            enough.contains(&heard),
            "{heard} of 500 packets came, not {enough:?}"
        );
    }
}

#[test]
fn a1_phones_sign_in() {
    in_all_weathers(|setup| {
        let mut office = setup.open();
        office.sign_in();
        for phone in &office.phones {
            let until = phone.registered_until.unwrap();
            assert!(until > office.now() + 30 * SECOND);
        }
        office.close();
        true
    });
}

#[test]
fn a1_a_phone_keeps_signing_in() {
    let mut office = open(Setup::default());
    office.run(3 * 3600 * SECOND);
    for phone in &office.phones {
        assert!(phone.registered_until.unwrap() > office.now());
        assert_eq!(phone.refused_to_register, None);
    }
    assert!(connect(&mut office, 0, "102", 1));
    close(office);
}

#[test]
fn a2_a_and_b_sound_both_ways() {
    in_all_weathers(|setup| {
        let weather = setup.weather;
        let mut office = open(setup);
        for (caller, number, callee) in [(0, "102", 1), (1, "101", 0)] {
            if !connect(&mut office, caller, number, callee) {
                close(office);
                return false;
            }
            check_sound(&mut office, caller, callee, weather);
            let shown = &office.call(callee).unwrap().shown;
            let wanted = ["101", "102"][caller];
            assert!(shown.contains(&format!("sip:{wanted}@")), "{shown}");
            assert!(
                shown.starts_with(&format!("\"Phone {wanted}\"")),
                "{shown}"
            );
            office.hang_up(caller);
            office.wait("both to be free", 2 * PATIENCE, |o| {
                has_ended(o, caller) && has_ended(o, callee)
            });
        }
        close(office);
        true
    });
}

#[test]
fn a2e_the_other_side_hears_who_hung_up() {
    for who in [0, 1] {
        in_all_weathers(|setup| {
            let weather = setup.weather;
            let mut office = open(setup);
            if !connect(&mut office, 0, "102", 1) {
                close(office);
                return false;
            }
            office.run(3 * SECOND);
            office.hang_up(who);
            let other = 1 - who;
            let limit = match weather {
                Weather::Fine => SECOND,
                _ => 2 * PATIENCE,
            };
            office.wait("the other one to hear it", limit, |o| has_ended(o, other));
            let end = office.state(other).unwrap();
            assert_eq!(end, State::Ended(End::HungUpThere));
            // Nothing is held longer than the messages need.
            office.wait("legs and sound to be free", limit, Office::is_free);
            let Some((
                _,
                Entry::Call {
                    answered_by,
                    talked,
                    why,
                    ..
                },
            )) = office.journal.last()
            else {
                panic!("the journal ends with {:?}", office.journal.last());
            };
            let answered_by = answered_by.as_ref().map(|device| device.as_str());
            assert_eq!(answered_by, Some(office.phone(1).user.as_str()));
            assert_eq!(*why, Cause::HungUp);
            assert!((3..=30).contains(talked), "talked for {talked} s");
            close(office);
            true
        });
    }
}

/// With room for two legs only, the next call fails if anything of this one was left.
#[test]
fn a2e_ports_are_used_again() {
    let mut office = open(Setup {
        sound_legs: 2,
        ..Setup::default()
    });
    for turn in 0..50 {
        assert!(connect(&mut office, 0, "102", 1), "call {turn}");
        check_sound(&mut office, 0, 1, Weather::Fine);
        office.hang_up(turn % 2);
        office.run(2 * SECOND);
    }
    close(office);
}

#[test]
fn a2f_the_caller_gives_up() {
    in_all_weathers(|setup| {
        // Before the first reply, while it rings, and around the answer.
        let wait = Duration::from_millis(45 * setup.seed);
        let mut office = open(setup);
        office.phones[1].habits.takes_calls = TakesCalls::After(2 * SECOND);
        office.dial(0, "102");
        office.run(wait);
        office.hang_up(0);
        office.wait("the caller to be free", 2 * PATIENCE, |o| has_ended(o, 0));
        office.wait("the phone to stop", 2 * PATIENCE, |o| has_ended(o, 1));
        let end = office.state(1);
        let good = [End::Cancelled, End::HungUpThere].map(|end| Some(State::Ended(end)));
        let is_good = end.is_none() || good.contains(&end);
        close(office);
        is_good
    });
}

#[test]
fn a2f_the_phone_stops_at_once() {
    let mut office = open(Setup::default());
    office.dial(0, "102");
    office.wait("the phone to ring", SECOND, |o| is(o, 1, State::Ringing));
    office.run(3 * SECOND);
    assert_eq!(office.call(0).unwrap().codes.last(), Some(&180));
    office.hang_up(0);
    office.wait("the phone to stop", SECOND, |o| has_ended(o, 1));
    assert!(is(&office, 1, State::Ended(End::Cancelled)));
    assert!(is(&office, 0, State::Ended(End::Cancelled)));
    office.wait("legs and sound to be free", SECOND, Office::is_free);
    close(office);
}

/// What the caller gets, and how soon in fine weather.
fn refused(takes_calls: TakesCalls, number: &str, code: u16, limit: Duration) {
    in_all_weathers(|setup| {
        let is_fine = setup.weather == Weather::Fine;
        let mut office = open(setup);
        office.phones[1].habits.takes_calls = takes_calls;
        office.dial(0, number);
        let limit = if is_fine {
            limit
        } else {
            limit + 2 * PATIENCE
        };
        office.wait("the call to end", limit, |o| has_ended(o, 0));
        let is_good = is(&office, 0, State::Ended(End::Refused(code)));
        close(office);
        is_good
    });
}

#[test]
fn a2g_a_busy_phone() {
    refused(TakesCalls::Never(486), "102", 486, SECOND);
}

#[test]
fn a2g_a_phone_that_declines() {
    refused(TakesCalls::Never(603), "102", 486, SECOND);
}

/// Broken, or not willing in a way that says nothing about the person.
#[test]
fn a2g_a_phone_that_cannot() {
    refused(TakesCalls::Never(500), "102", 480, SECOND);
}

#[test]
fn a2g_a_number_that_does_not_exist() {
    for number in ["199", "7", "1234567", "0101", "*97", "+61102"] {
        refused(TakesCalls::WhenTold, number, 404, SECOND);
    }
}

#[test]
fn a2g_nobody_answers() {
    refused(TakesCalls::WhenTold, "102", 480, 31 * SECOND);
}

/// It has signed in and is gone since then.
#[test]
fn a2g_a_phone_that_says_nothing() {
    refused(TakesCalls::Silent, "102", 480, 33 * SECOND);
}

#[test]
fn a2g_a_phone_that_never_signed_in() {
    in_all_weathers(|setup| {
        let mut office = setup.open();
        office.do_with(0, |phone, now| phone.register(now));
        office.dial(0, "102");
        office.wait("the call to end", 2 * PATIENCE, |o| has_ended(o, 0));
        let is_good = is(&office, 0, State::Ended(End::Refused(480)));
        close(office);
        is_good
    });
}

/// There is no line to the outside yet, so the phone can only say that it did not work.
#[test]
fn a2g_emergency_calls_fail_at_once() {
    for number in ["000", "112", "+61000"] {
        refused(TakesCalls::WhenTold, number, 503, SECOND);
    }
}

#[test]
fn a2h_three_phones_and_two_answer_at_once() {
    in_all_weathers(|setup| {
        let is_storm = setup.weather == Weather::Storm;
        let seed = setup.seed;
        let mut office = open(Setup {
            extensions: vec![("101", 1), ("102", 3)],
            ..setup
        });
        let phones = [1, 2, 3];
        office.dial(0, "102");
        for _ in 0..200 {
            if phones.iter().all(|p| is(&office, *p, State::Ringing)) {
                break;
            }
            office.run(SECOND / 10);
        }
        // In a storm, one of them may never ring.
        let all_ring = phones.iter().all(|p| is(&office, *p, State::Ringing));
        assert!(all_ring || is_storm, "not all of them ring");
        office.answer(1);
        // Up to 4 ms later. That is about how long an answer needs to become known.
        office.run(Duration::from_micros(100 * (seed % 40)));
        office.answer(2);
        office.wait("one to talk, and the others to stop", 2 * PATIENCE, |o| {
            (0..4).all(|p| has_ended(o, p) || is(o, p, State::Talking))
        });
        let mut talking = phones.to_vec();
        talking.retain(|p| is(&office, *p, State::Talking));
        let is_good = match *talking {
            [winner] if is(&office, 0, State::Talking) => {
                office.run(3 * SECOND);
                assert!(office.heard(0, winner) > 40 && office.heard(winner, 0) > 40);
                for loser in phones.into_iter().filter(|p| *p != winner) {
                    assert_eq!(office.heard(0, loser), 0, "{loser} is heard too");
                }
                true
            }
            _ => {
                assert!(is_storm, "{talking:?} talk");
                false
            }
        };
        close(office);
        is_good
    });
}

/// A phone that did not answer must not show a missed call.
#[test]
fn a2h_the_others_hear_that_someone_answered() {
    let mut office = open(Setup {
        extensions: vec![("101", 1), ("102", 2)],
        ..Setup::default()
    });
    assert!(connect(&mut office, 0, "102", 1));
    office.wait("the other one to stop", SECOND, |o| has_ended(o, 2));
    let call = office.call(2).unwrap();
    assert_eq!(call.state, State::Ended(End::Cancelled));
    let reason = call.reason.as_deref().unwrap_or("none");
    assert!(
        reason.starts_with("SIP") && reason.contains("cause=200"),
        "{reason}"
    );
    close(office);
}

/// But one whose caller gave up has to show it.
#[test]
fn a2f_a_missed_call_is_shown() {
    let mut office = open(Setup::default());
    office.dial(0, "102");
    office.run(2 * SECOND);
    office.hang_up(0);
    office.wait("the phone to stop", SECOND, |o| has_ended(o, 1));
    let reason = office.call(1).unwrap().reason.clone().unwrap_or_default();
    assert!(!reason.contains("cause=200"), "{reason}");
    close(office);
}

/// One declines, and the other one goes on ringing.
#[test]
fn a2h_one_is_busy_and_the_other_answers() {
    in_all_weathers(|setup| {
        let mut office = open(Setup {
            extensions: vec![("101", 1), ("102", 2)],
            ..setup
        });
        office.phones[2].habits.takes_calls = TakesCalls::Never(486);
        let is_good = connect(&mut office, 0, "102", 1);
        if is_good {
            office.run(2 * SECOND);
            assert!(is(&office, 1, State::Talking));
        }
        close(office);
        is_good
    });
}

/// Phones do all of this differently, and none of it may matter.
#[test]
fn habits_of_phones() {
    let plain = Habits::default();
    let all = [
        Habits {
            says_it_rings: false,
            ..plain.clone()
        },
        Habits {
            keeps_challenge: true,
            ..plain.clone()
        },
        Habits {
            forgets_at_once: true,
            ..plain.clone()
        },
        Habits {
            codecs: vec![0],
            ..plain.clone()
        },
        Habits {
            codecs: vec![0, 8],
            ..plain.clone()
        },
        Habits {
            codecs: vec![9, 18, 8],
            ..plain.clone()
        },
        Habits {
            contact: ";transport=UDP;ob;line=a%20b".into(),
            ..plain
        },
    ];
    for habits in &all {
        for who in [0, 1] {
            in_all_weathers(|setup| {
                let (weather, seed) = (setup.weather, setup.seed);
                let mut office = open_with(setup, |office| {
                    office.phones[who].habits = habits.clone();
                });
                let is_good = connect(&mut office, 0, "102", 1);
                if is_good {
                    check_sound(&mut office, 0, 1, weather);
                    office.hang_up(usize::from(seed % 2 == 1));
                }
                close(office);
                is_good
            });
        }
    }
}

/// The two have no codec in common, and nothing is converted yet.
#[test]
fn no_common_codec() {
    in_all_weathers(|setup| {
        let mut office = open(setup);
        office.phones[0].habits.codecs = vec![0];
        office.phones[1].habits.codecs = vec![8];
        office.phones[1].habits.takes_calls = TakesCalls::After(SECOND);
        office.dial(0, "102");
        office.wait("the call to end", 4 * PATIENCE, |o| has_ended(o, 0));
        let is_good = is(&office, 0, State::Ended(End::Refused(488)));
        close(office);
        is_good
    });
}

#[test]
fn both_hang_up_at_once() {
    in_all_weathers(|setup| {
        let mut office = open(setup);
        let is_good = connect(&mut office, 0, "102", 1);
        office.run(SECOND);
        close(office);
        is_good
    });
}

/// The phones write addresses that nobody outside their own network knows, as behind Docker.
#[test]
fn phones_behind_a_router() {
    in_all_weathers(|setup| {
        let weather = setup.weather;
        let mut office = open_with(setup, |office| {
            for (last, phone) in (7..).zip(&mut office.phones) {
                phone.believes(([10, 11, 12, last], 5060).into());
            }
        });
        let is_good = connect(&mut office, 0, "102", 1);
        if is_good {
            check_sound(&mut office, 0, 1, weather);
        }
        close(office);
        is_good
    });
}
