//! A page in a browser, beside the desk phone of the same person. What it says comes through a
//! connection, and all of its sound is sealed and comes to one port.

use link::Store;
use office::{End, Office, PageIs, PhoneId, Setup, State, Weather, phone::Change};
use types::limits::SOUND_CHECK_WITHIN;

use crate::common::{
    SECOND, both_talk, check_sound, close, has_ended, has_left_a_message, in_all_weathers, is,
    open, pick_up, speaks_after_the_tone, takes_messages,
};

/// 101 has a desk phone.
const ANNA: PhoneId = 0;
/// 102 has one as well, and a page.
const DESK: PhoneId = 1;
const PAGE: PhoneId = 2;

fn with_a_page(given: Setup, place: PageIs) -> Setup {
    Setup {
        pages: vec![("102", place)],
        ..given
    }
}

/// The page and this phone talk, and the sound of the page has its keys. `false` if a storm was in
/// the way.
fn is_sealed(office: &mut Office, other: PhoneId) -> bool {
    let patience = office.patience() + 2 * SECOND;
    office.wait(
        "the keys of the page, or the end of the call",
        patience,
        |o| o.is_ready(PAGE) || has_ended(o, PAGE) || has_ended(o, other),
    );
    both_talk(office, PAGE, other) && office.is_ready(PAGE)
}

/// The page calls 101, and they talk.
fn page_calls(office: &mut Office) -> bool {
    office.dial(PAGE, "101");
    pick_up(office, PAGE, ANNA) && is_sealed(office, ANNA)
}

#[test]
fn p1_a_page_calls_a_desk_phone_and_both_hear_each_other() {
    for place in [PageIs::InTheOffice, PageIs::Outside] {
        in_all_weathers(|given| {
            let weather = given.weather;
            let mut office = open(with_a_page(given, place));
            let is_good = page_calls(&mut office);
            if is_good {
                check_sound(&mut office, PAGE, ANNA, weather);
                let shown = &office.call(ANNA).unwrap().shown;
                assert!(shown.contains("sip:102@"), "{shown}");
            }
            close(office);
            is_good
        });
    }
}

#[test]
fn p2_a_page_rings_beside_its_desk_phone_and_takes_the_call() {
    in_all_weathers(|given| {
        let weather = given.weather;
        let mut office = open(with_a_page(given, PageIs::InTheOffice));
        let patience = office.patience();
        office.dial(ANNA, "102");
        office.wait("both to ring, or the call to fail", patience, |o| {
            (is(o, DESK, State::Ringing) && is(o, PAGE, State::Ringing)) || has_ended(o, ANNA)
        });
        let is_good = pick_up(&mut office, ANNA, PAGE) && is_sealed(&mut office, ANNA);
        if is_good {
            // In a storm the desk phone can ring for longer than a call lives whose `ACK` never
            // arrives, so there the sound is counted first.
            if office.is_storm() {
                check_sound(&mut office, ANNA, PAGE, weather);
            }
            let is_quiet = office.wait("the desk phone to be quiet", patience, |o| {
                has_ended(o, DESK)
            });
            assert!(is_quiet || office.is_storm());
            if !office.is_storm() {
                check_sound(&mut office, ANNA, PAGE, weather);
            }
            let shown = &office.call(PAGE).unwrap().shown;
            assert!(shown.contains("sip:101@"), "{shown}");
        }
        close(office);
        is_good
    });
}

/// The sound does not go through the connection, so the call goes on. When the page is back, the
/// call is still its own.
#[test]
fn p3_a_page_whose_connection_breaks_goes_on_talking() {
    in_all_weathers(|given| {
        let weather = given.weather;
        let mut office = open(with_a_page(given, PageIs::Outside));
        if !page_calls(&mut office) {
            close(office);
            return false;
        }
        office.cut(PAGE);
        check_sound(&mut office, PAGE, ANNA, weather);
        office.comes_in(PAGE);
        office.do_with(PAGE, |page, now| page.register(now));
        office.run(2 * SECOND);
        let are_there = both_talk(&office, PAGE, ANNA);
        assert!(are_there || office.is_storm());
        office.hang_up(PAGE);
        let patience = office.patience();
        let is_over = office.wait("the other end to hear of it", patience, |o| {
            has_ended(o, ANNA)
        });
        close(office);
        are_there && is_over
    });
}

/// Somebody closes the tab. Nobody is left to talk to, and the other end hears that at once.
#[test]
fn p4_a_page_that_is_closed_ends_its_call() {
    in_all_weathers(|given| {
        let mut office = open(with_a_page(given, PageIs::InTheOffice));
        if !page_calls(&mut office) {
            close(office);
            return false;
        }
        office.leaves(PAGE);
        let patience = office.patience();
        let is_over = office.wait("the other end to hear of it", patience, |o| {
            has_ended(o, ANNA)
        });
        if is_over {
            assert!(is(&office, ANNA, State::Ended(End::HungUpThere)));
        }
        close(office);
        is_over
    });
}

/// From the WLAN to the mobile network, say. Its sound comes from another address, and what it
/// says comes through another connection. The engine notices later that the old one is dead.
#[test]
fn p5_a_page_on_another_network_is_heard_again() {
    for (weather, seeds) in [(Weather::Fine, 3), (Weather::EveryThird, 10)] {
        for seed in 0..seeds {
            let given = Setup {
                weather,
                seed,
                ..Setup::default()
            };
            let mut office = open(with_a_page(given, PageIs::Outside));
            assert!(page_calls(&mut office), "{weather:?} {seed}");
            let old = office.moves(PAGE).expect("a connection");
            // It asks from where it is now, and the sound needs no more than that.
            office.run(3 * SECOND);
            check_sound(&mut office, PAGE, ANNA, weather);
            office.comes_in(PAGE);
            office.do_with(PAGE, |page, now| page.register(now));
            office.run(2 * SECOND);
            office.is_found_dead(old);
            office.run(2 * SECOND);
            assert!(both_talk(&office, PAGE, ANNA), "{weather:?} {seed}");
            office.hang_up(ANNA);
            let patience = office.patience();
            office.wait("the page to hear of it", patience, |o| has_ended(o, PAGE));
            close(office);
        }
    }
}

/// A page says before that it cannot do this, and names a phone that can. One that tries all the
/// same gets no line, and it is written down like every other call for help.
#[test]
fn p6_a_page_gets_no_line_for_a_call_for_help() {
    let mut office = open(with_a_page(Setup::default(), PageIs::InTheOffice));
    office.dial(PAGE, "000");
    office.wait("the refusal", SECOND, |o| has_ended(o, PAGE));
    assert!(is(&office, PAGE, State::Ended(End::Refused(503))));
    office.run(SECOND);
    let stores = office.journal.iter().map(|(store, _)| store);
    let written = stores.filter(|store| **store == Store::Emergency).count();
    assert_eq!(written, 1);
    close(office);
}

/// Every connection ends with the engine. The page comes back by itself, and can be called.
#[test]
fn p7_after_a_restart_of_the_engine_the_page_is_back() {
    for seed in 0..3 {
        let given = Setup {
            seed,
            ..Setup::default()
        };
        let mut office = open(with_a_page(given, PageIs::InTheOffice));
        office.restart();
        office.run(2 * SECOND);
        office.dial(ANNA, "102");
        assert!(pick_up(&mut office, ANNA, PAGE) && is_sealed(&mut office, ANNA));
        check_sound(&mut office, ANNA, PAGE, Weather::Fine);
        close(office);
    }
}

#[test]
fn p8_a_page_leaves_a_message() {
    in_all_weathers(|given| {
        let weather = given.weather;
        let mut office = open(Setup {
            change: Box::new(|mut site| {
                takes_messages(&mut site, "101");
                site
            }),
            ..with_a_page(given, PageIs::InTheOffice)
        });
        office.dial(PAGE, "101");
        let is_good = speaks_after_the_tone(&mut office, PAGE);
        if is_good {
            assert!(office.heard_recording(PAGE) > 0, "there was no tone");
            office.hang_up(PAGE);
            let left = has_left_a_message(&mut office, PAGE, weather);
            assert_eq!(left.number.as_deref(), Some("102"));
        }
        close(office);
        is_good
    });
}

/// Nobody is called. The engine answers by itself and plays a tone, and hangs up when its time is
/// over. The journal hears nothing of it.
#[test]
fn p10_a_phone_and_a_page_check_their_sound() {
    for phone in [ANNA, PAGE] {
        in_all_weathers(|given| {
            let weather = given.weather;
            let mut office = open(with_a_page(given, PageIs::InTheOffice));
            office.dial(phone, "*99");
            let patience = office.patience() + 2 * SECOND;
            office.wait("the tone, or the end of the call", patience, |o| {
                o.heard_recording(phone) > 0 || has_ended(o, phone)
            });
            let mut is_good = office.heard_recording(phone) > 0;
            if is_good {
                // A page that has its sound hangs up. Whoever sits at a phone listens for a while.
                let patience = patience + SOUND_CHECK_WITHIN;
                office.wait("the end of the tone", patience, |o| has_ended(o, phone));
                // A storm can take the end. On a network that loses packets, a page needs a part
                // of that time for the keys of its sound.
                is_good = is(&office, phone, State::Ended(End::HungUpThere));
                let heard = office.heard_recording(phone);
                assert!(weather != Weather::Fine || heard > 450, "{heard} packets");
            }
            office.run(SECOND);
            let mut stores = office.journal.iter().map(|(store, _)| store);
            assert!(stores.all(|store| *store != Store::Calls));
            close(office);
            is_good
        });
    }
}

/// What a page wants to change in a call, it says with sealed sound as well.
#[test]
fn p9_a_page_puts_a_call_on_hold_and_takes_it_back() {
    let mut office = open(with_a_page(Setup::default(), PageIs::InTheOffice));
    assert!(page_calls(&mut office));
    let replies = |office: &Office| office.call(PAGE).unwrap().later_offers.len();
    for change in [Change::Hold, Change::GoOn] {
        let before = replies(&office);
        office.do_with(PAGE, |page, now| page.offer_again(now, 0, change));
        office.wait("a reply", SECOND, |o| replies(o) > before);
        assert_eq!(
            office.call(PAGE).unwrap().later_offers.last(),
            Some(&200),
            "{change:?}"
        );
        office.run(2 * SECOND);
    }
    assert!(both_talk(&office, PAGE, ANNA) && office.is_ready(PAGE));
    check_sound(&mut office, PAGE, ANNA, Weather::Fine);
    close(office);
}
