//! The request that opens a WebSocket. What is taken from it has to fit into the line for the
//! engine.

#![no_main]

use libfuzzer_sys::fuzz_target;
use preface::{
    Preface, Tls,
    app::{self, Visitor},
};
use webs::opening::{LONGEST, is_meant, read};

fuzz_target!(|bytes: &[u8]| {
    let Ok(Some(opening)) = read(bytes) else {
        return;
    };
    assert!(bytes.len() <= LONGEST);
    assert_eq!(is_meant(bytes), Some(true));
    let client = "192.0.2.1:50000".parse().expect("an address");
    let preface = Preface {
        client,
        tls: Tls::V1_3,
    };
    let who = opening.who;
    let visitor = Visitor { preface, who };
    // It can be too long for the line, and is never read as something else.
    if let Some(line) = app::write(&visitor) {
        assert_eq!(app::read(line.as_bytes()), Ok(Some(visitor)));
    }
});
