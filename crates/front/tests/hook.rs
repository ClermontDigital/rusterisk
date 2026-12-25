//! The hook for faults of ours, as the program sets it with its first steps.
//!
//! A hook is for a whole program, and a file of tests is a program of its own. So this file
//! has one test and no other: a second one would speak through the same hook.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{
    io::{self, Write},
    panic,
    sync::{Arc, Mutex},
    thread,
};

/// Where the log is written to, so that the test can read it.
#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Write for Written {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A fault in any thread speaks through the log, once, and says where it was. What it had in
/// its hands, which can be what a client has sent, is in no line.
#[test]
fn a_fault_of_ours_speaks_through_the_log_and_says_only_where_it_was() {
    let written = Written::default();
    let begun = front::begin(written.clone()).unwrap();
    // The program itself speaks through the same log.
    begun.say("ready");

    let in_its_hands = String::from("what a client has sent");
    let line = line!() + 1;
    let fault = thread::spawn(move || assert!(in_its_hands.is_empty(), "{in_its_hands}"));
    let fault = fault.join();
    // The program ends, and its last lines get their moment.
    drop(begun);
    // From here on a fault is one of this test, and says what it has to say.
    drop(panic::take_hook());

    assert!(fault.is_err());
    let said = String::from_utf8(written.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 2, "{said}");
    let (time, rest) = lines[0].split_once(' ').unwrap();
    assert!(time.len() == 20 && time.ends_with('Z'), "{said}");
    assert_eq!(rest, "ready");
    let there = format!(" a fault of ours at {}:{line}:", file!());
    assert!(lines[1].contains(&there), "{said}");
    assert!(!said.contains("client"), "{said}");
}
