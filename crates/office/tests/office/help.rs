//! Several calls to emergency services at once. The referee watches what holds for each of them, see
//! `src/referee/help.rs`, and most of the storms here are for that.

use link::{Entry, Store};
use office::{End, Office, PhoneId, Setup, State, Way, Weather};
use types::limits::{EMERGENCY_CALLS, EMERGENCY_LEGS_PER_DEVICE, SENTENCE_HEARD_AFTER};

use crate::common::{
    SECOND, close, has_ended, hears_that_there_is_no_line, in_all_weathers, is, open,
};

const HELP: &str = "sip:000@192.168.1.2";

fn state(office: &Office, phone: PhoneId, call: usize) -> State {
    office.phone(phone).calls[call].state
}

fn hang_up_all(office: &mut Office) {
    for phone in 0..office.phones.len() {
        for call in 0..office.phone(phone).calls.len() {
            office.do_with(phone, |phone, now| phone.hang_up(now, call));
        }
    }
}

/// How many calls the journal knows of.
fn written(office: &Office) -> u32 {
    let entries = office.journal.iter().map(|(store, entry)| match entry {
        Entry::Emergency { more, .. } if *store == Store::Emergency => 1 + more,
        other => panic!("{other:?}"),
    });
    entries.sum()
}

/// Two calls at once are enough for a phone. So a third one takes the place of the first, and
/// whoever dials again and again hears the voice each time.
#[test]
fn a_third_call_for_help_ends_the_first_one() {
    in_all_weathers(|setup| {
        let weather = setup.weather;
        let mut office = open(setup);
        for _ in 0..2 {
            office.call_for_help(0, HELP);
            office.run(2 * SECOND);
        }
        let is_good = hears_that_there_is_no_line(&mut office, 0, HELP, weather);
        if weather == Weather::Fine {
            assert_eq!(state(&office, 0, 0), State::Ended(End::HungUpThere));
            assert_eq!(state(&office, 0, 1), State::Talking);
        }
        hang_up_all(&mut office);
        close(office);
        is_good
    });
}

/// More phones than there are places. Nobody loses one before the sentence was heard whole, and
/// from then on whoever dials again gets one.
#[test]
fn everybody_calls_for_help_at_once() {
    const PHONES: usize = EMERGENCY_CALLS + 5;
    for weather in [Weather::Fine, Weather::EveryThird, Weather::Storm] {
        for seed in 0..3 {
            let mut office = open(Setup {
                extensions: vec![("101", 10), ("102", 10), ("103", PHONES - 20)],
                sound_legs: 60,
                weather,
                seed,
                ..Setup::default()
            });
            let hear = |office: &Office| {
                let phones = 0..PHONES;
                phones
                    .filter(|phone| is(office, *phone, State::Talking))
                    .count()
            };
            for phone in 0..PHONES {
                office.call_for_help(phone, HELP);
            }
            office.run(2 * SECOND);
            if weather == Weather::Fine {
                assert_eq!(hear(&office), EMERGENCY_CALLS);
            }
            office.run(SENTENCE_HEARD_AFTER);
            for phone in 0..PHONES {
                if has_ended(&office, phone) {
                    office.call_for_help(phone, HELP);
                }
            }
            office.run(2 * SECOND);
            if weather == Weather::Fine {
                assert_eq!(hear(&office), EMERGENCY_CALLS);
                let late = (0..PHONES).filter(|phone| office.phone(*phone).calls.len() == 2);
                let late: Vec<_> = late.collect();
                assert_eq!(late.len(), PHONES - EMERGENCY_CALLS);
                for phone in late {
                    assert_eq!(state(&office, phone, 0), State::Ended(End::Refused(503)));
                    assert_eq!(state(&office, phone, 1), State::Talking);
                }
            }
            hang_up_all(&mut office);
            close(office);
        }
    }
}

/// The phone does not say that it has heard of the end of its calls, so signalling still has them
/// and has no room for one more. That one is in the journal like all others.
#[test]
fn a_call_for_help_that_signalling_refuses_is_written_down() {
    let mut office = open(Setup::default());
    office.lose(|way, message| way == Way::To(0) && message.method() == "BYE");
    for _ in 0..EMERGENCY_LEGS_PER_DEVICE {
        office.call_for_help(0, HELP);
        office.run(2 * SECOND);
        assert!(is(&office, 0, State::Talking));
    }
    office.call_for_help(0, HELP);
    office.wait("the call to end", SECOND, |o| has_ended(o, 0));
    assert!(is(&office, 0, State::Ended(End::Refused(503))));
    office.run(SECOND);
    assert_eq!(written(&office), 4);
    office.lose(|_, _| false);
    office.run(10 * SECOND);
    hang_up_all(&mut office);
    close(office);
}

/// The phone hears of it at once and can dial again.
#[test]
fn the_engine_ends_while_somebody_hears_the_voice() {
    let mut office = open(Setup::default());
    for _ in 0..2 {
        let hears = hears_that_there_is_no_line(&mut office, 0, HELP, Weather::Fine);
        assert!(hears);
        office.restart();
        assert!(is(&office, 0, State::Ended(End::HungUpThere)));
    }
    assert_eq!(written(&office), 2);
    close(office);
}
