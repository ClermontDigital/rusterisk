//! The files of certificates that a front reads: one with a key and its chain, one with the
//! roots that desk phones know, and one with a proof. Whatever is in them, the front reads them
//! or says why not.
//!
//! Bytes alone do not come near a file that is right. So they are tried as they are, and then
//! as changes to a file that is right, which is made anew each time this runs.

#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;

use crate::made::{Authority, proof};

#[path = "../../tests/support/made.rs"]
mod made;

/// Files that are right: a key with its chain, a certificate by itself, the roots, and a proof.
static RIGHT: LazyLock<[Vec<u8>; 4]> = LazyLock::new(|| {
    let authority = Authority::new("fuzz");
    let made = authority.issue("pbx.example", 0, 4_000_000_000);
    [
        made.file().into_bytes(),
        made.der[0].clone(),
        authority.root().into_bytes(),
        proof("pbx.example").file().into_bytes(),
    ]
});

fuzz_target!(|bytes: &[u8]| {
    front::fuzz_certificate_file(bytes);
    // The first byte says which file. Every three after it are a place in it and a byte for
    // that place, and two that are left over cut it short.
    let Some((which, changes)) = bytes.split_first() else {
        return;
    };
    let mut file = RIGHT[usize::from(*which) % RIGHT.len()].clone();
    let changes = changes.chunks_exact(3);
    let cut = changes.remainder();
    for change in changes {
        let at = usize::from(u16::from_be_bytes([change[0], change[1]])) % file.len();
        file[at] = change[2];
    }
    if let [high, low] = *cut {
        let length = usize::from(u16::from_be_bytes([high, low]));
        file.truncate(length % (file.len() + 1));
    }
    front::fuzz_certificate_file(&file);
});
