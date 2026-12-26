//! Whole calls in fake time. The names of the tests begin with the numbers that
//! `tests/calltest` uses for the same thing with real phones.

use std::time::Duration;

use link::{DeskPhones, Entry, Group, Party, Site, Store, Target};
use office::{End, Habits, Office, Phone, Setup, State, TakesCalls, Way, Weather, phone::Change};
use types::{
    Cause, DisplayName, FileSum, GroupId,
    limits::{RING_SECONDS, SENTENCE_TIME},
};

use crate::common::{
    SECOND, both_talk, check_sound, close, connect, has_ended, hears_that_there_is_no_line,
    hears_the_engine, in_all_weathers, is, open, open_with,
};

const NOW: Duration = Duration::ZERO;
/// Where no phone listens.
const ANOTHER_PORT: u16 = 50_123;

#[test]
fn a1_phones_sign_in() {
    in_all_weathers(|setup| {
        let is_storm = setup.weather == Weather::Storm;
        let mut office = setup.open();
        for phone in 0..office.phones.len() {
            office.do_with(phone, |phone, now| phone.register(now));
        }
        let has_result =
            |p: &Phone| p.registered_until.is_some() || p.refused_to_register.is_some();
        office.wait("a result for both", office.patience(), |o| {
            o.phones.iter().all(has_result)
        });
        let is_good = office.phones.iter().all(|p| p.registered_until.is_some());
        assert!(is_good || is_storm);
        for until in office.phones.iter().filter_map(|p| p.registered_until) {
            assert!(until > office.now() + 30 * SECOND);
        }
        office.close();
        is_good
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
        let patience = office.patience();
        for (caller, number, callee) in [(0, "102", 1), (1, "101", 0)] {
            if !connect(&mut office, caller, number, callee) {
                close(office);
                return false;
            }
            check_sound(&mut office, caller, callee, weather);
            let shown = &office.call(callee).unwrap().shown;
            let wanted = ["101", "102"][caller];
            assert!(shown.contains(&format!("sip:{wanted}@")), "{shown}");
            assert!(shown.starts_with(&format!("\"Phone {wanted}\"")), "{shown}");
            office.hang_up(caller);
            let are_free = office.wait("both to be free", patience, |o| {
                has_ended(o, caller) && has_ended(o, callee)
            });
            if !are_free {
                close(office);
                return false;
            }
        }
        close(office);
        true
    });
}

#[test]
fn a2_the_caller_hears_ringing() {
    in_all_weathers(|setup| {
        let mut office = open(setup);
        let patience = office.patience();
        office.dial(0, "102");
        office.wait("the phone to ring, or the call to fail", patience, |o| {
            is(o, 1, State::Ringing) || has_ended(o, 0)
        });
        let is_good = is(&office, 1, State::Ringing)
            && office.wait("the caller to hear it", patience, |o| {
                o.call(0).is_some_and(|call| call.codes.contains(&180))
            });
        close(office);
        is_good
    });
}

/// Somebody takes the call when the phone has been ringing for 20 seconds.
fn is_answered_late(setup: Setup, change: impl FnOnce(&mut Habits)) -> bool {
    let mut office = open(setup);
    let habits = &mut office.phones[1].habits;
    change(habits);
    habits.takes_calls = TakesCalls::After(20 * SECOND);
    let limit = 20 * SECOND + office.patience();
    office.dial(0, "102");
    office.wait("both to talk, or the call to fail", limit, |o| {
        both_talk(o, 0, 1) || has_ended(o, 0)
    });
    let is_good = both_talk(&office, 0, 1);
    close(office);
    is_good
}

#[test]
fn a2_a_call_that_is_answered_late() {
    in_all_weathers(|setup| is_answered_late(setup, |_| {}));
}

/// Its 180 can get lost when its 100 has arrived.
#[test]
fn a2_a_call_that_is_answered_late_by_a_phone_that_says_100() {
    in_all_weathers(|setup| is_answered_late(setup, |habits| habits.says_trying = true));
}

/// Two of the four times at which the INVITE comes again after a 100 are over when it rings. In a
/// storm that is too few for this test.
#[test]
fn a2_a_call_that_is_answered_late_by_a_phone_that_says_100_and_rings_late() {
    for weather in [Weather::Fine, Weather::EveryThird] {
        for seed in 0..40 {
            let setup = Setup {
                weather,
                seed,
                ..Setup::default()
            };
            let is_good = is_answered_late(setup, |habits| {
                habits.says_trying = true;
                habits.rings_after = 5 * SECOND;
            });
            assert!(is_good, "{weather:?}, seed {seed}");
        }
    }
}

/// Each phone rings while it waits for the other one. One of the two calls is taken, and the other
/// one is given up.
#[test]
fn a2_both_dial_each_other_at_once() {
    fn state(office: &Office, phone: usize, call: usize) -> Option<State> {
        office.phone(phone).calls.get(call).map(|it| it.state)
    }
    let is_over = |state: Option<State>| matches!(state, Some(State::Ended(_)));
    in_all_weathers(|setup| {
        let mut office = open(setup);
        let patience = office.patience();
        office.dial(0, "102");
        office.dial(1, "101");
        office.wait("both phones to ring", patience, |o| {
            [0, 1].iter().all(|p| state(o, *p, 1).is_some())
        });
        office.do_with(0, |phone, now| {
            phone.answer(now, 1);
            phone.hang_up(now, 0);
        });
        let is_good = office.wait("one call to go on alone", patience, |o| {
            [state(o, 0, 1), state(o, 1, 0)] == [Some(State::Talking); 2]
                && is_over(state(o, 0, 0))
                && is_over(state(o, 1, 1))
        });
        if is_good {
            office.run(3 * SECOND);
            for (listener, call, speaker) in [(0, 1, 1), (1, 0, 0)] {
                let ear = &office.phone(listener).calls[call].ear;
                assert!(ear.heard.contains_key(&speaker), "{listener} hears nothing");
            }
        }
        for phone in [0, 1] {
            office.do_with(phone, |phone, now| {
                phone.hang_up(now, 0);
                phone.hang_up(now, 1);
            });
        }
        office.close();
        is_good
    });
}

#[test]
fn a2e_the_other_side_hears_who_hung_up() {
    for who in [0, 1] {
        in_all_weathers(|setup| {
            let mut office = open(setup);
            let patience = office.patience();
            if !connect(&mut office, 0, "102", 1) {
                close(office);
                return false;
            }
            office.run(3 * SECOND);
            office.hang_up(who);
            let other = 1 - who;
            if !office.wait("the other one to hear it", patience, |o| {
                has_ended(o, other)
            }) {
                close(office);
                return false;
            }
            let end = office.state(other).unwrap();
            assert_eq!(end, State::Ended(End::HungUpThere));
            // Nothing is held longer than the messages need.
            office.wait("legs and sound to be free", patience, Office::is_free);
            let [
                (_, Entry::Began { .. }),
                (_, Entry::Rings { extensions, .. }),
                (_, Entry::Answered { by, .. }),
                (_, Entry::Ended { talked, why, .. }),
            ] = &office.journal[..]
            else {
                panic!("the journal has {:?}", office.journal);
            };
            let Party::Extension { id, number, device } = by else {
                panic!("answered by {by:?}");
            };
            assert_eq!(extensions, &[*id]);
            let phone = office.phone(1);
            assert_eq!((number.as_str(), device.as_str()), ("102", &*phone.user));
            assert_eq!(*why, Cause::HungUp);
            let extra = patience.as_secs() as u32;
            assert!((3..=3 + extra).contains(talked), "talked for {talked} s");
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
        // Before the first reply, and while it rings.
        let wait = Duration::from_millis(45 * setup.seed);
        let mut office = open(setup);
        let patience = office.patience();
        office.phones[1].habits.takes_calls = TakesCalls::After(2 * SECOND);
        office.dial(0, "102");
        office.run(wait);
        office.hang_up(0);
        office.wait("the caller to be free", patience, |o| has_ended(o, 0));
        office.wait("the phone to stop", patience, |o| has_ended(o, 1));
        let end = office.state(1);
        let good = [End::Cancelled, End::HungUpThere].map(|end| Some(State::Ended(end)));
        let is_good = end.is_none() || good.contains(&end);
        close(office);
        is_good
    });
}

/// The end of the caller and the answer of the phone cross, a millisecond later each time.
#[test]
fn a2f_the_caller_gives_up_as_the_phone_answers() {
    for weather in [Weather::Fine, Weather::EveryThird] {
        let mut ends = Vec::new();
        for n in 0..=60 {
            let mut office = open(Setup {
                weather,
                seed: n,
                ..Setup::default()
            });
            let patience = office.patience();
            office.phones[1].habits.takes_calls = TakesCalls::After(2 * SECOND);
            office.dial(0, "102");
            office.wait("the phone to ring", patience, |o| is(o, 1, State::Ringing));
            office.run(Duration::from_millis(1970 + n));
            office.hang_up(0);
            office.wait("both to be free", patience, |o| {
                has_ended(o, 0) && has_ended(o, 1)
            });
            office.wait("legs and sound to be free", patience, Office::is_free);
            ends.push(office.state(1));
            close(office);
        }
        // Some were too early and some too late, so what lies between them was tried as well.
        for end in [End::Cancelled, End::HungUpThere] {
            let end = Some(State::Ended(end));
            assert!(ends.contains(&end), "{weather:?}: never {end:?}");
        }
    }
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

/// What the caller gets, and how soon apart from the messages themselves.
fn refused(takes_calls: TakesCalls, number: &str, code: u16, limit: Duration) {
    in_all_weathers(|setup| {
        let mut office = open(setup);
        let limit = limit + office.patience();
        office.phones[1].habits.takes_calls = takes_calls;
        office.dial(0, number);
        office.wait("the call to end", limit, |o| has_ended(o, 0));
        let is_good = is(&office, 0, State::Ended(End::Refused(code)));
        close(office);
        is_good
    });
}

#[test]
fn a2g_a_busy_phone() {
    refused(TakesCalls::Never(486), "102", 486, NOW);
}

#[test]
fn a2g_a_phone_that_declines() {
    refused(TakesCalls::Never(603), "102", 486, NOW);
}

/// Broken, or not willing in a way that says nothing about the person.
#[test]
fn a2g_a_phone_that_cannot() {
    refused(TakesCalls::Never(500), "102", 480, NOW);
}

#[test]
fn a2g_a_number_that_does_not_exist() {
    for number in ["199", "7", "1234567", "0101", "*97", "+61102"] {
        refused(TakesCalls::WhenTold, number, 404, NOW);
    }
}

#[test]
fn a2g_nobody_answers() {
    refused(TakesCalls::WhenTold, "102", 480, 30 * SECOND);
}

/// The phone answers as the engine gives up, a millisecond later each time.
#[test]
fn a2g_the_answer_comes_as_the_time_runs_out() {
    let mut results = Vec::new();
    for n in 0..=60 {
        let mut office = open(Setup {
            seed: n,
            ..Setup::default()
        });
        let answers_after = 30 * SECOND - Duration::from_millis(40) + Duration::from_millis(n);
        office.phones[1].habits.takes_calls = TakesCalls::After(answers_after);
        office.dial(0, "102");
        office.wait("a call or its end", 32 * SECOND, |o| {
            both_talk(o, 0, 1) || (has_ended(o, 0) && has_ended(o, 1))
        });
        results.push(office.state(0));
        close(office);
    }
    let (talks, too_late) = (State::Talking, State::Ended(End::Refused(480)));
    for result in [talks, too_late] {
        assert!(results.contains(&Some(result)), "never {result:?}");
    }
    let is_one = |result: &Option<State>| [Some(talks), Some(too_late)].contains(result);
    assert!(results.iter().all(is_one), "{results:?}");
}

/// It has signed in and is gone since then. Nobody waits in silence for longer than that.
#[test]
fn a2g_a_phone_that_says_nothing() {
    refused(TakesCalls::Silent, "102", 480, 15 * SECOND);
}

/// An extension can ring for two minutes. Some phones stop by themselves when the time is over that
/// is in the `INVITE`, so that one has to be longer.
#[test]
fn a2g_a_phone_that_keeps_to_the_time_in_an_invite() {
    fn with_the_longest_time(mut site: Site) -> Site {
        site.extensions[1].seconds = *RING_SECONDS.end();
        site
    }
    let mut office = open(Setup {
        change: Box::new(with_the_longest_time),
        ..Setup::default()
    });
    office.phones[1].habits.keeps_to_expires = true;
    office.dial(0, "102");
    office.wait("the phone to ring", SECOND, |o| is(o, 1, State::Ringing));
    office.run(119 * SECOND);
    assert_eq!(office.state(1), Some(State::Ringing));
    office.wait("the call to end", 2 * SECOND, |o| has_ended(o, 0));
    assert!(is(&office, 0, State::Ended(End::Refused(480))));
    office.wait("the phone to stop", SECOND, |o| has_ended(o, 1));
    assert!(is(&office, 1, State::Ended(End::Cancelled)));
    close(office);
}

/// After a while nobody waits for it any more. When it is back, it is found without signing in.
#[test]
fn a2g_a_phone_without_power() {
    let mut office = open(Setup::default());
    // By then it has said once that it is there.
    office.run(61 * SECOND);
    office.lose(|way, _| matches!(way, Way::From(1) | Way::To(1)));
    office.run(61 * SECOND);
    office.dial(0, "102");
    office.wait("the call to end", SECOND, |o| has_ended(o, 0));
    assert!(is(&office, 0, State::Ended(End::Refused(480))));
    office.lose(|_, _| false);
    office.run(5 * SECOND);
    assert!(connect(&mut office, 0, "102", 1));
    close(office);
}

#[test]
fn a2g_a_phone_that_never_signed_in() {
    in_all_weathers(|setup| {
        let mut office = setup.open();
        let patience = office.patience();
        office.dial(0, "102");
        office.wait("the call to end", patience, |o| has_ended(o, 0));
        let is_good = is(&office, 0, State::Ended(End::Refused(480)));
        close(office);
        is_good
    });
}

/// There is no line to the outside yet, and a tone would not tell anybody to use a mobile phone.
#[test]
fn a2g_whoever_calls_for_help_hears_that_there_is_no_line() {
    let calls = [
        ("000", false),
        ("000", true),
        ("112", false),
        ("+61000", false),
    ];
    for (number, offers_late) in calls {
        in_all_weathers(|setup| {
            let weather = setup.weather;
            let mut office = open_with(setup, |office| {
                office.phones[0].habits.offers_late = offers_late;
            });
            let uri = format!("sip:{number}@192.168.1.2");
            let is_good = hears_that_there_is_no_line(&mut office, 0, &uri, weather);
            close(office);
            is_good
        });
    }
}

/// A voice is of no use to a text phone.
#[test]
fn a2g_a_text_phone_that_calls_for_help_is_refused_at_once() {
    refused(TakesCalls::WhenTold, "106", 503, NOW);
}

/// After two minutes everybody has heard it.
#[test]
fn a2g_the_voice_ends_by_itself() {
    let mut office = open(Setup::default());
    office.call_for_help(0, "sip:000@192.168.1.2");
    office.run(SENTENCE_TIME - SECOND);
    assert!(is(&office, 0, State::Talking));
    office.wait("the call to end", 2 * SECOND, |o| has_ended(o, 0));
    assert!(is(&office, 0, State::Ended(End::HungUpThere)));
    close(office);
}

/// To look something up, or because somebody else comes to the phone.
#[test]
fn whoever_calls_for_help_can_put_the_call_on_hold() {
    in_all_weathers(|setup| {
        let weather = setup.weather;
        let mut office = open(setup);
        let is_good = hears_that_there_is_no_line(&mut office, 0, "sip:000@192.168.1.2", weather)
            && change_works(&mut office, Change::Hold)
            && change_works(&mut office, Change::GoOn)
            && hears_the_engine(&mut office, 0, weather);
        close(office);
        is_good
    });
}

/// The phone gets what it wants. What it hears while it does not listen, it complains about by
/// itself. `false` if a storm was in the way.
fn change_works(office: &mut Office, change: Change) -> bool {
    let replies = |office: &Office| office.call(0).unwrap().later_offers.len();
    let (before, patience) = (replies(office), office.patience());
    office.do_with(0, |phone, now| phone.offer_again(now, 0, change));
    office.wait("a reply, or the end of the call", patience, |o| {
        replies(o) > before || has_ended(o, 0)
    });
    office.run(2 * SECOND);
    let is_good = office.call(0).unwrap().later_offers.last() == Some(&200);
    assert!(is_good || office.is_storm(), "{change:?}");
    is_good && is(office, 0, State::Talking)
}

/// However a phone calls for help, it is not refused for that, and the call is written down.
#[test]
fn a2g_emergency_calls_of_odd_phones() {
    for uri in [
        "sip:000@192.168.1.2",
        "sip:000%23@192.168.1.2",
        "urn:service:sos",
    ] {
        in_all_weathers(|setup| {
            let weather = setup.weather;
            let mut office = open_with(setup, |office| {
                let habits = &mut office.phones[0].habits;
                (habits.dials_oddly, habits.sends_from) = (true, Some(ANOTHER_PORT));
            });
            let is_good = hears_that_there_is_no_line(&mut office, 0, uri, weather);
            let stores = office.journal.iter().map(|(store, _)| store);
            let written = stores.filter(|store| **store == Store::Emergency).count();
            // A storm can take the answer, and every copy of the call.
            assert!(written == 1 || (written == 0 && !is_good), "{written}");
            close(office);
            is_good
        });
    }
}

/// The engine has lost its site. It still has what calls for help need, and the list of desk phones.
#[test]
fn a2g_with_the_list_of_desk_phones_nobody_outside_can_be_called_but_help() {
    fn small(site: Site) -> Site {
        let phones = DeskPhones::of(&site, FileSum::of(b"a site")).unwrap();
        let (site, renumbered) = site.with_desk_phones(&phones);
        assert_eq!(renumbered, []);
        site
    }
    let mut office = open(Setup {
        change: Box::new(small),
        ..Setup::default()
    });
    let uri = "sip:000@192.168.1.2";
    assert!(hears_that_there_is_no_line(
        &mut office,
        0,
        uri,
        Weather::Fine
    ));
    office.hang_up(0);
    for (number, code) in [("0733334444", 404), ("001164211234567", 404)] {
        office.dial(0, number);
        office.wait("the call to end", SECOND, |o| has_ended(o, 0));
        assert!(is(&office, 0, State::Ended(End::Refused(code))), "{number}");
    }
    let stores = office.journal.iter().map(|(store, _)| store);
    let written = stores.filter(|store| **store == Store::Emergency).count();
    assert_eq!(written, 1);
    assert!(connect(&mut office, 0, "102", 1));
    close(office);
}

/// From a colleague who does not want it to a group where nobody answers, and on to the last one.
#[test]
fn a2k_a_call_that_nobody_takes_goes_on() {
    fn with_a_way(mut site: Site) -> Site {
        site.extensions[1].then = Some(Target::Group(GroupId(1)));
        site.groups.push(Group {
            id: GroupId(1),
            number: None,
            name: DisplayName::parse("Office").unwrap(),
            members: vec![site.extensions[2].id],
            seconds: 20,
            then: Some(Target::Extension(site.extensions[3].id)),
        });
        site
    }
    in_all_weathers(|setup| {
        let weather = setup.weather;
        let mut office = open(Setup {
            extensions: vec![("101", 1), ("102", 1), ("103", 1), ("104", 1)],
            change: Box::new(with_a_way),
            ..setup
        });
        let patience = office.patience();
        for phone in &mut office.phones {
            phone.habits.says_trying = true;
        }
        office.phones[1].habits.takes_calls = TakesCalls::Never(486);
        office.dial(0, "102");
        // So long the group rings.
        let limit = 20 * SECOND + 4 * patience;
        office.wait("the last one to ring, or the call to fail", limit, |o| {
            is(o, 3, State::Ringing) || has_ended(o, 0)
        });
        if !is(&office, 3, State::Ringing) {
            close(office);
            return false;
        }
        // The word to stop may be lost on its way, and is sent again.
        office.wait("the one before it to stop", patience, |o| {
            !is(o, 2, State::Ringing)
        });
        office.answer(3);
        office.wait("both to talk, or the call to fail", patience, |o| {
            both_talk(o, 0, 3) || has_ended(o, 0) || has_ended(o, 3)
        });
        let is_good = both_talk(&office, 0, 3);
        if is_good {
            check_sound(&mut office, 0, 3, weather);
        }
        close(office);
        is_good
    });
}

/// The phone of the first one is gone, and nobody knows it yet. So the next one rings after 15
/// seconds, and not after the time that the site gives the first one.
#[test]
fn a2k_a_call_goes_on_from_a_phone_that_says_nothing() {
    fn with_a_colleague(mut site: Site) -> Site {
        let next = site.extensions[2].id;
        let first = &mut site.extensions[1];
        (first.seconds, first.then) = (120, Some(Target::Extension(next)));
        site
    }
    in_all_weathers(|setup| {
        let weather = setup.weather;
        let mut office = open(Setup {
            extensions: vec![("101", 1), ("102", 1), ("103", 1)],
            change: Box::new(with_a_colleague),
            ..setup
        });
        let patience = office.patience();
        office.phones[1].habits.takes_calls = TakesCalls::Silent;
        office.dial(0, "102");
        office.run(14 * SECOND);
        assert_eq!(office.state(2), None, "it rings too early");
        let limit = SECOND + patience;
        office.wait("the next one to ring, or the call to fail", limit, |o| {
            is(o, 2, State::Ringing) || has_ended(o, 0)
        });
        let mut is_good = is(&office, 2, State::Ringing);
        if is_good {
            office.answer(2);
            office.wait("both to talk, or the call to fail", patience, |o| {
                both_talk(o, 0, 2) || has_ended(o, 0) || has_ended(o, 2)
            });
            is_good = both_talk(&office, 0, 2);
        }
        if is_good {
            check_sound(&mut office, 0, 2, weather);
        }
        close(office);
        is_good
    });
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
        let patience = office.patience();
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
        if [1, 2].iter().any(|p| !is(&office, *p, State::Ringing)) {
            close(office);
            return false;
        }
        office.answer(1);
        // Up to 4 ms later. That is about how long an answer needs to become known.
        office.run(Duration::from_micros(100 * (seed % 40)));
        office.answer(2);
        // The slower one can believe for a moment that it has the call.
        office.wait("one to talk, and the others to stop", patience, |o| {
            let talking = phones.iter().filter(|p| is(o, **p, State::Talking));
            let is_quiet = |p| has_ended(o, p) || is(o, p, State::Talking);
            talking.count() < 2 && (0..4).all(is_quiet)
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
            says_trying: true,
            ..plain.clone()
        },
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
            ..plain.clone()
        },
        Habits {
            sends_from: Some(ANOTHER_PORT),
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

/// The one has only µ-law, and the other one only A-law. The office exchanges the two, so each of
/// them keeps its own.
#[test]
fn each_phone_has_another_kind_of_g711() {
    in_all_weathers(|setup| {
        let (weather, seed) = (setup.weather, setup.seed);
        let own = [[0, 8], [8, 0]][seed as usize % 2];
        let mut office = open_with(setup, |office| {
            office.phones[0].habits.offers_late = seed / 2 % 2 == 1;
            for (phone, codec) in office.phones.iter_mut().zip(own) {
                phone.habits.codecs = vec![codec];
            }
        });
        let patience = office.patience();
        // After a late offer, sound begins only with the ACK.
        let is_good = connect(&mut office, 0, "102", 1)
            && office.wait("sound for both", patience, |o| {
                o.heard(0, 1) > 0 && o.heard(1, 0) > 0
            });
        if is_good {
            check_sound(&mut office, 0, 1, weather);
            let codecs = [0, 1].map(|phone| {
                let voice = office.call(phone).unwrap().voice.as_ref();
                voice.unwrap().codec
            });
            assert_eq!(codecs, own);
        }
        close(office);
        is_good
    });
}

/// One of them has only a codec that nobody else has.
#[test]
fn no_common_codec() {
    in_all_weathers(|setup| {
        let who = setup.seed as usize % 2;
        let mut office = open(setup);
        office.phones[who].habits.codecs = vec![18];
        office.phones[1].habits.takes_calls = TakesCalls::After(SECOND);
        let patience = SECOND + office.patience();
        office.dial(0, "102");
        office.wait("the call to end", patience, |o| has_ended(o, 0));
        let is_good = is(&office, 0, State::Ended(End::Refused(488)));
        close(office);
        is_good
    });
}

/// The second phone answers with every codec that both have, and may send any of them (RFC 3264, 6.1
/// and 7). So the first one has to be told of all of them.
#[test]
fn an_answer_with_several_codecs() {
    let mut office = open_with(Setup::default(), |office| {
        office.phones[1].habits.answers_all = true;
    });
    assert!(connect(&mut office, 0, "102", 1));
    office.run(SECOND);
    assert!(office.wrong().is_empty(), "{:?}", office.wrong());
    check_sound(&mut office, 0, 1, Weather::Fine);
    close(office);
}

/// RFC 4733. The system on the other side takes orders by them, such as "press 1 for the sales team".
#[test]
fn keys_that_someone_presses() {
    in_all_weathers(|setup| {
        let mut office = open(setup);
        let patience = office.patience();
        let is_good = connect(&mut office, 0, "102", 1)
            && office.wait("sound for both", patience, |o| {
                o.heard(0, 1) > 0 && o.heard(1, 0) > 0
            });
        if !is_good {
            close(office);
            return false;
        }
        let pressed: [&[u8]; 2] = [&[1, 5, 5, 11], &[0, 10]];
        for (who, keys) in pressed.iter().enumerate() {
            for key in *keys {
                office.do_with(who, |phone, _| phone.press(0, *key));
            }
        }
        office.run(3 * SECOND);
        let heard = [(0, 1), (1, 0)].map(|(speaker, listener): (u16, usize)| {
            let ear = &office.call(listener).unwrap().ear;
            let mut keys = ear.heard[&speaker].keys.clone();
            // A storm mixes them, but each one says when it was pressed.
            keys.sort_by_key(|(_, at)| *at);
            keys.iter().map(|(key, _)| *key).collect::<Vec<_>>()
        });
        // A storm can lose all seven packets of a key, but it cannot make another one of it.
        for (heard, pressed) in heard.iter().zip(pressed) {
            let mut pressed = pressed.iter();
            let is_part = heard.iter().all(|key| pressed.any(|it| it == key));
            assert!(is_part, "{heard:?}");
        }
        let is_all = heard == pressed.map(<[u8]>::to_vec);
        assert!(is_all || office.is_storm(), "{heard:?}");
        close(office);
        true
    });
}

/// Someone is on the phone, gets another call, holds the first one, and goes back and forth.
#[test]
fn two_calls_on_one_phone() {
    // The calls of the first phone in the middle, and who is on the other side.
    const CALLS: [(usize, usize); 2] = [(0, 1), (1, 2)];
    let heard = |office: &Office, listener: usize, call: usize, speaker: usize| {
        let ear = &office.phone(listener).calls[call].ear;
        let heard = ear.heard.get(&(speaker as u16));
        let music = ear.recording.as_ref().map_or(0, |music| music.packets);
        heard.map_or(0, |heard| heard.packets) + music
    };
    let hear = |office: &Office| {
        CALLS.map(|(call, other)| [heard(office, 0, call, other), heard(office, other, 0, 0)])
    };
    let is_up = |office: &Office| {
        let is_up = |phone: usize, call: usize| {
            office.phone(phone).calls.get(call).map(|it| it.state) == Some(State::Talking)
        };
        is_up(0, 0) && is_up(0, 1) && is_up(1, 0) && is_up(2, 0)
    };
    in_all_weathers(|setup| {
        let mut office = open(Setup {
            extensions: vec![("101", 1), ("102", 1), ("103", 1)],
            ..setup
        });
        let patience = office.patience();
        let mut is_good = connect(&mut office, 0, "102", 1);
        for (call, change) in [
            (0, Change::Hold),
            (1, Change::Hold),
            (0, Change::GoOn),
            (0, Change::Hold),
            (1, Change::GoOn),
        ] {
            if !is_good {
                break;
            }
            let count = office.phone(0).calls[call].later_offers.len();
            office.do_with(0, |phone, now| phone.offer_again(now, call, change));
            is_good = office.wait("a yes", patience + 10 * SECOND, |o| {
                let offers = &o.phone(0).calls[call].later_offers;
                offers.len() > count && offers.last() == Some(&200)
            });
            // The other call comes in only now.
            if is_good && office.phone(0).calls.len() == 1 {
                is_good = connect(&mut office, 2, "101", 0);
            }
            if !is_good {
                break;
            }
            office.run(2 * SECOND);
            let before = hear(&office);
            office.run(2 * SECOND);
            is_good = is_up(&office);
            if is_good {
                let hears = [0, 1].map(|call| office.phone(0).calls[call].terms.way.hears);
                assert!(hears != [true, true], "both at once");
                let after = hear(&office);
                // On hold, the first phone does not listen, and the other one hears music.
                for call in [0, 1] {
                    let heard = [0, 1].map(|who| after[call][who] - before[call][who]);
                    let expected = [hears[call], true];
                    assert_eq!(heard.map(|heard| heard > 0), expected, "{call}: {heard:?}");
                    assert!(heard[1] > 20, "{call}: {heard:?}");
                }
            }
        }
        if is_good {
            // One of them ends, and the other one goes on.
            office.do_with(0, |phone, now| phone.hang_up(now, 0));
            is_good = office.wait("one phone to be free", patience, |o| has_ended(o, 1));
            let before = hear(&office)[1];
            office.run(2 * SECOND);
            is_good = is_good && both_talk(&office, 0, 2);
            let after = hear(&office)[1];
            let goes_on = [0, 1].map(|who| after[who] > before[who] + 20);
            assert!(
                !is_good || goes_on == [true; 2],
                "{before:?}, then {after:?}"
            );
        }
        assert!(is_good || office.is_storm());
        for call in 0..office.phone(0).calls.len() {
            office.do_with(0, |phone, now| phone.hang_up(now, call));
        }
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

/// The phones write addresses that nobody outside their own network knows, as behind Docker. Every
/// second one does not ask for replies at the port that it sends from.
#[test]
fn phones_behind_a_router() {
    in_all_weathers(|setup| {
        let weather = setup.weather;
        let mut office = open_with(setup, |office| {
            for (last, phone) in (7..).zip(&mut office.phones) {
                phone.habits.sends_from = (last % 2 == 0).then(|| phone.address.port());
                phone.believes(([10, 11, 12, last], ANOTHER_PORT).into());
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
