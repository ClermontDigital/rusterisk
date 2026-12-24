//! The file in which a front says what is wrong with its certificate.

#![no_main]

use libfuzzer_sys::fuzz_target;
use preface::problem::{LONGEST, read, write};

fuzz_target!(|bytes: &[u8]| {
    let Ok(problems) = read(bytes) else {
        return;
    };
    assert!(bytes.len() <= LONGEST);
    let written = write(&problems);
    assert_eq!(read(written.as_bytes()), Ok(problems));
    // There is one way to write it. What is left out are the words of a later version.
    let text = String::from_utf8_lossy(bytes);
    let is_known = |line: &&str| written.split_inclusive('\n').any(|known| known == *line);
    let known: String = text.split_inclusive('\n').filter(is_known).collect();
    assert_eq!(known, written);
});
