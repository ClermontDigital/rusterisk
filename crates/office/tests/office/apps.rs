//! An app on a mobile phone, beside the desk phone of the same person. While the server is there,
//! a push wakes the app, so it rings once it has signed in after the call began, and not where it
//! was before.

use link::Event;
use office::{Office, PhoneId, Setup, State};

use crate::common::{
    SECOND, both_talk, check_sound, close, has_ended, in_all_weathers, is, open_with, pick_up,
};

/// 101 has a desk phone.
const ANNA: PhoneId = 0;
/// 102 has one as well, and an app.
const DESK: PhoneId = 1;
const APP: PhoneId = 2;

/// Everybody has signed in, also the app, some time before any call.
fn open(given: Setup, server_is_here: bool) -> Office {
    let setup = Setup {
        apps: vec!["102"],
        ..given
    };
    open_with(setup, |office| office.server_is_here(server_is_here))
}

/// 101 calls 102, and the desk phone rings. `false` if a storm was in the way.
fn desk_phone_rings(office: &mut Office) -> bool {
    let patience = office.patience();
    office.dial(ANNA, "102");
    office.wait(
        "the desk phone to ring, or the call to fail",
        patience,
        |o| is(o, DESK, State::Ringing) || has_ended(o, ANNA),
    );
    is(office, DESK, State::Ringing)
}

/// How often the server heard that the apps of 102 are to be woken, and how each ringing ended.
fn told(office: &Office) -> (usize, Vec<bool>) {
    let extension = office.id_of("102");
    let wakes =
        |it: &&Event| matches!(it, Event::Ring { extension: whose, .. } if *whose == extension);
    let over = office.told.iter().filter_map(|it| match it {
        Event::RingOver { answered, .. } => Some(*answered),
        _ => None,
    });
    (office.told.iter().filter(wakes).count(), over.collect())
}

/// What a push does: the app opens a new connection and signs in.
fn wakes_up(office: &mut Office) {
    office.comes_in(APP);
    office.do_with(APP, |app, now| app.register(now));
}

#[test]
fn a1_an_app_that_is_woken_rings_once_it_has_signed_in_and_takes_the_call() {
    in_all_weathers(|given| {
        let weather = given.weather;
        let mut office = open(given, true);
        if !desk_phone_rings(&mut office) {
            close(office);
            return false;
        }
        // Where the app was before the call, nobody may be any more.
        if !office.is_storm() {
            assert!(office.call(APP).is_none());
            assert_eq!(told(&office), (1, vec![]));
        }

        wakes_up(&mut office);
        let patience = office.patience();
        let mut is_good = pick_up(&mut office, ANNA, APP);
        if is_good {
            office.wait(
                "the keys of the app, or the end of the call",
                patience,
                |o| o.is_ready(APP) || has_ended(o, APP) || has_ended(o, ANNA),
            );
            is_good = both_talk(&office, APP, ANNA) && office.is_ready(APP);
        }
        if is_good {
            // In a storm the desk phone can ring for longer than a call lives whose `ACK` never
            // arrives, so there the sound is counted first.
            if office.is_storm() {
                check_sound(&mut office, ANNA, APP, weather);
            }
            let is_quiet = office.wait("the desk phone to be quiet", patience, |o| {
                has_ended(o, DESK)
            });
            assert!(is_quiet || office.is_storm());
            assert_eq!(told(&office), (1, vec![true]));
            if !office.is_storm() {
                check_sound(&mut office, ANNA, APP, weather);
            }
        }
        close(office);
        is_good
    });
}

/// The push may never arrive, or the mobile phone has no network. An app that is still connected
/// from before then rings there, late, and an app without a connection does not ring at all.
#[test]
fn a2_an_app_that_does_not_wake_up_rings_where_it_was_after_ten_seconds() {
    in_all_weathers(|given| {
        let mut office = open(given, true);
        let start = office.now();
        if !desk_phone_rings(&mut office) {
            close(office);
            return false;
        }
        // The ten seconds begin when the call does, and that is not before 101 has dialled.
        let patience = office.patience();
        if let Some(left) = (9 * SECOND).checked_sub(office.now() - start) {
            office.run(left);
            assert!(office.call(APP).is_none(), "it rings too early");
        }
        office.wait(
            "the app to ring, or the call to fail",
            2 * SECOND + patience,
            |o| is(o, APP, State::Ringing) || has_ended(o, ANNA),
        );
        let rings = is(&office, APP, State::Ringing);
        assert!(rings || office.is_storm());

        office.hang_up(ANNA);
        let is_over = office.wait("both to stop ringing", patience, |o| {
            has_ended(o, DESK) && (!rings || has_ended(o, APP))
        });
        if is_over {
            assert_eq!(told(&office), (1, vec![false]));
        }
        close(office);
        rings && is_over
    });
}

/// Without the server nobody can send a push. Then an app rings at once where it is, like a page.
#[test]
fn a3_without_the_server_an_app_rings_at_once_beside_the_desk_phone() {
    in_all_weathers(|given| {
        let mut office = open(given, false);
        let patience = office.patience();
        office.dial(ANNA, "102");
        office.wait("both to ring, or the call to fail", patience, |o| {
            (is(o, DESK, State::Ringing) && is(o, APP, State::Ringing)) || has_ended(o, ANNA)
        });
        let is_good = pick_up(&mut office, ANNA, DESK);
        if is_good {
            let is_quiet = office.wait("the app to be quiet", patience, |o| has_ended(o, APP));
            assert!(is_quiet || office.is_storm());
        }
        assert_eq!(told(&office), (0, vec![]));
        close(office);
        is_good
    });
}
