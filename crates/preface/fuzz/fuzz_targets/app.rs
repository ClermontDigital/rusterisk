//! What comes first on a connection of an app or of a page, and what the engine says to it.

#![no_main]

use libfuzzer_sys::fuzz_target;
use preface::app::{Answer, LONGEST, read, write};

fuzz_target!(|bytes: &[u8]| {
    match read(bytes) {
        Ok(Some(visitor)) => {
            assert!(bytes.len() <= LONGEST);
            // There is one way to write it.
            let written = write(&visitor);
            assert_eq!(written.as_deref().map(str::as_bytes), Some(bytes));
        }
        Ok(None) => assert!(bytes.len() < LONGEST && !bytes.contains(&b'\n')),
        Err(_) => {}
    }
    if let Ok(Some((answer, length))) = Answer::read(bytes) {
        assert_eq!(bytes.get(..length), Some(answer.line().as_bytes()));
    }
});
