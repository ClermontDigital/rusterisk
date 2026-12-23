//! Who rings, who talks to whom, and when it ends.
//!
//! `Exchange` owns every call. It has no sockets, no clock and no threads: `crates/engine` tells it
//! what happened and when, and does what it answers. So a test can run a whole office in fake time.

mod exchange;

pub use exchange::{Exchange, Input, Output, Settings};
