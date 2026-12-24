//! What a fault does to the whole program. The feature `faults` gives it numbers that break
//! something. A release has none of them.

#![cfg(feature = "faults")]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod support;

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
    let mut call = connect(&mut first, &mut second);
    for _ in 0..3 {
        for number in ["*990", "*991", "*992"] {
            let broken = third.call(number);
            if number == "*991" {
                // With the leg, everything is gone that could still answer.
                third.expect("SIP/2.0 100");
            } else {
                let refused = third.expect("SIP/2.0 500");
                third.accept_refusal(&broken, &refused);
            }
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
