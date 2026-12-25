//! What a fault does to the whole program. The feature `faults` gives it numbers that break
//! something. A release has none of them.

#![cfg(feature = "faults")]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod support;

use std::time::Duration;

use rustix::process::Signal;

use crate::support::{
    Running,
    calls::{connect, phone, phones, site, small_site, talk},
};

/// The numbers break the exchange, the signalling and the sound, in this order.
#[test]
fn a_fault_ends_one_call_and_no_other() {
    let mut site = site(&["101", "102", "103"].map(String::from));
    // For four legs. If a fault left something of its own, there would soon be no room for a call.
    site.sound_ports = "11000-11007".into();
    let running = Running::start(&site);
    let [mut first, mut second] = phones(&site);
    let mut third = phone(&site, "103");
    // It hears at once that its call broke, and not only when the threads compare their legs.
    third.waits(Duration::from_secs(3));
    let mut call = connect(&mut first, &mut second);
    for _ in 0..3 {
        for number in ["*990", "*991", "*992"] {
            let broken = third.call(number);
            let refused = third.expect("SIP/2.0 500");
            third.accept_refusal(&broken, &refused);
        }
    }
    talk(&call, &first, &second);
    first.hang_up(&mut call.caller);
    second.is_hung_up();
    let call = connect(&mut second, &mut first);
    talk(&call, &second, &first);
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    assert_eq!(said.matches("panicked at").count(), 9, "{said}");
}

/// Each of them ends one call, and whoever dials can cause one.
#[test]
fn a_fault_that_comes_again_and_again_does_not_fill_the_log() {
    let site = small_site();
    let running = Running::start(&site);
    let mut phone = phone(&site, "101");
    // Not faster than a phone may dial.
    let mut dial = |number, times| {
        for _ in 0..times {
            let call = phone.call(number);
            let refused = phone.expect("SIP/2.0 500");
            phone.accept_refusal(&call, &refused);
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    dial("*990", 25);
    dial("*991", 1);
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    // Or else nobody would know that such an engine got into an office.
    let warns = |line: &&str| line.contains(" WARN ") && line.contains("built for tests");
    assert_eq!(said.lines().filter(warns).count(), 1, "{said}");
    let count = |thread| {
        let start = format!("thread '{thread}'");
        let is_one = |line: &&str| line.starts_with(&start) && line.contains(" panicked at ");
        said.lines().filter(is_one).count()
    };
    // After the first ten, there may be one more in ten seconds.
    assert!((10..15).contains(&count("exchange")), "{said}");
    assert_eq!(count("network"), 1, "{said}");
}

/// For somebody who tries real phones, as long as there is no recording of the sentence.
#[test]
fn whoever_calls_for_help_in_vain_can_hear_notes() {
    let site = small_site();
    let mut command = site.command();
    let running = Running::start_with(command.env("RUSTERISK_TEST_SENTENCE", "notes"));
    let mut phone = phone(&site, "101");
    let mut call = phone.call("000");
    // It is told what to show in both of them, because phones differ in where they read it.
    let rings = phone.expect("SIP/2.0 180");
    let answer = phone.expect("SIP/2.0 200");
    for message in [&rings, &answer] {
        let shown = message.header("p-asserted-identity");
        assert!(shown.contains("NOT CONNECTED"), "{shown}");
    }
    phone.confirm(&mut call, &answer);
    // There is silence for half a second first, and all of it has one value.
    let has_a_note = |_: &usize| {
        let mut packet = [0; 2000];
        let (length, from) = phone.sound.recv_from(&mut packet).unwrap();
        assert_eq!(from, answer.sound());
        packet[13..length].iter().any(|value| *value != packet[12])
    };
    assert_eq!((0..75).filter(has_a_note).count(), 50);
    phone.hang_up(&mut call);
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    let tells = |line: &&str| line.contains(" WARN ") && line.contains("hears notes in place");
    assert_eq!(said.lines().filter(tells).count(), 1, "{said}");
}

/// Docker starts it again then. Together, that may take 10 seconds.
#[test]
fn a_thread_that_stalls_ends_the_program_soon() {
    let site = small_site();
    let running = Running::start(&site);
    phone(&site, "101").call("*993");
    let (is_well, said) = running.end();
    assert!(!is_well, "{said}");
    assert!(
        said.contains("the exchange thread did not move on"),
        "{said}"
    );
}
