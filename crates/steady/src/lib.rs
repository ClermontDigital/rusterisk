//! What keeps a program going when something around it stands still: a log that nobody waits for,
//! and a watchdog that notices a thread that hangs.
//!
//! Each program that runs for long can have both, so nothing else comes with them.

mod log;
mod watchdog;

pub use crate::{
    log::Log,
    watchdog::{Pulse, Watchdog},
};
