//! The file in which the certificate program keeps how its orders go. The server reads it as well.

#![no_main]

use std::time::Duration;

use libfuzzer_sys::fuzz_target;
use types::{
    CertificateOrder, CertificateOrders, Timestamp,
    limits::{CERTIFICATE_PAUSE, CERTIFICATE_STATE_BYTES},
};

/// Both are in the seeds.
const PHONES: &str = "phones.pbx.example";
const WEB: &str = "pbx.example";

fuzz_target!(|bytes: &[u8]| {
    if bytes.len() > CERTIFICATE_STATE_BYTES {
        return;
    }
    let Ok(orders) = serde_json::from_slice::<CertificateOrders>(bytes) else {
        return;
    };
    assert_eq!(again(&orders), orders);
    // 25 December 2026, 01:00 UTC.
    let today = Timestamp::from_second(1_798_160_400).expect("a time");
    for (order, name) in [
        (&orders.phones, PHONES),
        (&orders.phones, WEB),
        (&orders.web, WEB),
    ] {
        goes_on(order, name, today);
        for wrong in [Timestamp::MIN, Timestamp::MAX] {
            any_clock(order, name, wrong);
        }
    }
    // Whatever was in the file before, after its next orders the program can read it again.
    let mut next = orders;
    next.phones.begin(PHONES, today);
    next.web.begin(WEB, today);
    let written = serde_json::to_vec(&next).expect("it can be written");
    assert!(written.len() <= CERTIFICATE_STATE_BYTES);
});

/// Written, and read once more.
fn again(orders: &CertificateOrders) -> CertificateOrders {
    let written = serde_json::to_vec(orders).expect("it can be written");
    serde_json::from_slice(&written).expect("what we write can be read")
}

/// Nothing in the file holds up an order for longer than a day, and each order holds up the next.
fn goes_on(order: &CertificateOrder, name: &str, now: Timestamp) {
    any_clock(order, name, now);
    let mut order = order.clone();
    order.begin(name, now);
    let wait = order.wait(name, now);
    assert!(wait > Duration::ZERO && wait <= CERTIFICATE_PAUSE);
    order.refuse_chain(now);
    assert_eq!(order.chain_refused(name), Some(now));
    assert_eq!(order.wait(name, now), CERTIFICATE_PAUSE);
    order.has_worked(now);
    assert_eq!(order.chain_refused(name), None);
    assert_eq!(order.failing_for(name, now), Duration::ZERO);
    assert_eq!(order.wait(name, now), CERTIFICATE_PAUSE);
}

/// With a clock that is far off as well, nothing here panics.
fn any_clock(order: &CertificateOrder, name: &str, now: Timestamp) {
    assert!(order.wait(name, now) <= CERTIFICATE_PAUSE);
    order.failing_for(name, now);
    let mut order = order.clone();
    order.begin(name, now);
    order.refuse_chain(now);
    order.has_worked(now);
}
