//! Ports that no other test on this machine is given. The tests that start the whole program use
//! this file as well.

use std::{
    net::{Ipv4Addr, TcpListener},
    ops::Range,
    sync::{Mutex, PoisonError},
};

const BLOCK: u16 = 128;

/// The first of so many ports in a row. It is even.
///
/// They are below those that the system gives to whoever asks for any. Each process has blocks of
/// its own: it listens at the first TCP port of each until it ends.
pub fn claim(count: u16) -> u16 {
    static OURS: Mutex<(Range<u16>, Vec<TcpListener>)> = Mutex::new((0..0, Vec::new()));
    let mut ours = OURS.lock().unwrap_or_else(PoisonError::into_inner);
    let (left, claims) = &mut *ours;
    let takes = count.next_multiple_of(2);
    assert!(takes <= BLOCK);
    if left.len() < usize::from(takes) {
        let mut blocks = (20_000..32_000).step_by(BLOCK.into());
        let open = |first: u16| TcpListener::bind((Ipv4Addr::LOCALHOST, first)).ok();
        let (first, claim) = blocks
            .find_map(|first| Some((first, open(first)?)))
            .unwrap();
        claims.push(claim);
        *left = first..first + BLOCK;
    }
    let first = left.start;
    left.start += takes;
    first
}
