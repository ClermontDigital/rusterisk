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

#[test]
fn a_fault_ends_one_call_and_no_other() {
    let mut site = site(&["101", "102", "103"].map(String::from));
    // Of its own, because this needs more than others.
    site.sound_ports = "29000-29007".into();
    let running = Running::start(&site);
    let [mut first, mut second] = phones(&site);
    let mut third = phone(&site, "103");
    let mut call = connect(&mut first, &mut second);
    third.call("*991");
    third.expect("SIP/2.0 100");
    talk(&call, &first, &second);
    first.hang_up(&mut call.caller);
    second.is_hung_up();
    let call = connect(&mut second, &mut first);
    talk(&call, &second, &first);
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    assert!(said.contains("panicked"), "{said}");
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
