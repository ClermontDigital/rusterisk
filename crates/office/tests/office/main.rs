//! The whole office: phones, signalling, calls and sound, with messages that get lost on the way.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod apps;
mod calls;
mod common;
mod help;
mod homes;
mod lines;
mod messages;
mod odd;
mod pages;
mod rounds;
mod small_site;
mod strangers;
mod transfers;

use common::{close, in_all_weathers, open};
use office::{Setup, Weather};

/// Or a test that goes badly without a panic could not say what happened.
#[test]
fn an_office_that_is_closed_leaves_its_story_behind() {
    close(open(Setup::default()));
    let story = office::last_story();
    assert!(story.lines().count() > 10, "{story}");
}

/// With every third packet lost everything has to work, and whatever does not is named.
#[test]
#[should_panic(expected = "went well, and not [0, 1, 2,")]
fn a_test_that_goes_badly_without_a_storm_fails_and_names_its_seeds() {
    in_all_weathers(|given| {
        let weather = given.weather;
        close(open(given));
        weather != Weather::EveryThird
    });
}
