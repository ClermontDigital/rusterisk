//! What comes first on a connection from the front.

#![no_main]

use libfuzzer_sys::fuzz_target;
use preface::{LONGEST, read, write};

fuzz_target!(|bytes: &[u8]| {
    match read(bytes) {
        Ok(Some((preface, length))) => {
            assert!(length <= LONGEST);
            // There is one way to write it, and what comes after it changes nothing.
            assert_eq!(bytes.get(..length), Some(write(preface).as_bytes()));
            for end in 0..length {
                assert_eq!(read(&bytes[..end]), Ok(None));
            }
        }
        Ok(None) => assert!(bytes.len() < LONGEST && !bytes.contains(&b'\n')),
        Err(_) => {}
    }
});
