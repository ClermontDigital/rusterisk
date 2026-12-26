//! Nobody answers, and whoever has called leaves a message. What is written down has to be what the
//! caller has said after the tone, all of it and nothing else.

use office::{End, Keeps, Office, Setup, State, Weather, phone::Change};
use types::limits::LONGEST_MESSAGE;

use crate::common::{
    SECOND, close, has_ended, has_left_a_message, in_all_weathers, is, open, speaks_after_the_tone,
    takes_messages,
};

/// The hash, by its number in RFC 4733.
const HASH: u8 = 11;

/// 102 takes messages.
fn setup(setup: Setup) -> Setup {
    Setup {
        change: Box::new(|mut site| {
            takes_messages(&mut site, "102");
            site
        }),
        ..setup
    }
}

fn left(office: &Office) -> usize {
    office.mailbox.left.len()
}

#[test]
fn whoever_finds_nobody_leaves_a_message() {
    in_all_weathers(|given| {
        let (weather, seed) = (given.weather, given.seed);
        let mut office = open(setup(given));
        let extension = office.id_of("102");
        office.dial(0, "102");
        let is_good = speaks_after_the_tone(&mut office, 0);
        if is_good {
            assert!(office.heard_recording(0) > 0, "there was no tone");
            // In a storm the key can get lost, and nobody would press it once only.
            if seed % 2 == 0 && weather != Weather::Storm {
                office.do_with(0, |phone, _| phone.press(0, HASH));
                office.wait("the end after the key", 10 * SECOND, |it| has_ended(it, 0));
                assert!(is(&office, 0, State::Ended(End::HungUpThere)));
            } else {
                office.hang_up(0);
            }
            let left = has_left_a_message(&mut office, 0, weather);
            assert_eq!(left.extension, extension);
            assert_eq!(left.number.as_deref(), Some("101"));
        }
        close(office);
        is_good
    });
}

/// The mailbox is full, or the disk hangs. Then it is as if nobody took messages.
#[test]
fn without_a_place_for_it_the_call_is_refused() {
    for keeps in [Keeps::Nothing, Keeps::Silent] {
        in_all_weathers(|given| {
            let mut office = open(Setup {
                keeps,
                ..setup(given)
            });
            office.dial(0, "102");
            let patience = office.patience() + 10 * SECOND;
            office.wait("the refusal", patience, |office| has_ended(office, 0));
            let is_good = is(&office, 0, State::Ended(End::Refused(480)));
            assert_eq!((office.heard_recording(0), left(&office)), (0, 0));
            close(office);
            is_good
        });
    }
}

/// Somebody looks for a number in the middle of it, and the phone moves its sound.
#[test]
fn a_message_goes_on_whatever_the_phone_wants() {
    in_all_weathers(|given| {
        let weather = given.weather;
        let mut office = open(setup(given));
        office.dial(0, "102");
        let mut is_good = speaks_after_the_tone(&mut office, 0);
        let changes = [Change::Pause, Change::GoOn, Change::Move, Change::Ask];
        for change in changes {
            if is_good {
                office.do_with(0, |phone, now| phone.offer_again(now, 0, change));
                office.run(10 * SECOND);
                is_good = is(&office, 0, State::Talking);
            }
        }
        if is_good {
            office.hang_up(0);
            office.run(10 * SECOND);
            assert_eq!(left(&office), 1);
            let left = &office.mailbox.left[0];
            assert!((2490..=2520).contains(&left.length), "{left:?}");
            if weather == Weather::Fine {
                let codes = &office.call(0).unwrap().later_offers;
                assert_eq!(codes[..], [200; 4]);
                // Without the 10 seconds in which it said nothing.
                assert!((1980..=2020).contains(&left.blocks), "{left:?}");
            }
        }
        close(office);
        is_good
    });
}

/// What was said until then is there. A new engine knows nothing of the call.
#[test]
fn an_engine_that_has_to_end_keeps_what_was_said() {
    let mut office = open(setup(Setup::default()));
    office.dial(0, "102");
    assert!(speaks_after_the_tone(&mut office, 0));
    office.restart();
    let message = &office.mailbox.left[..];
    assert!(
        matches!(message, [left] if left.length >= 498),
        "{message:?}"
    );
    close(office);
}

#[test]
fn a_message_has_an_end() {
    let mut office = open(setup(Setup::default()));
    office.dial(0, "102");
    assert!(speaks_after_the_tone(&mut office, 0));
    office.run(LONGEST_MESSAGE - 11 * SECOND);
    assert!(is(&office, 0, State::Talking));
    office.run(2 * SECOND);
    assert!(is(&office, 0, State::Ended(End::HungUpThere)));
    let length = office.mailbox.left[0].length;
    assert!((8990..=9010).contains(&length), "{length}");
    close(office);
}

/// Most who hear a tone hang up at once. Nobody wants to listen to that.
#[test]
fn whoever_says_nothing_leaves_nothing() {
    let mut office = open(setup(Setup::default()));
    office.dial(0, "102");
    office.wait("the tone", 10 * SECOND, |office| {
        office.mailbox.spoken() > 0
    });
    office.run(SECOND);
    office.hang_up(0);
    office.run(SECOND);
    assert_eq!(left(&office), 0);
    close(office);
}
