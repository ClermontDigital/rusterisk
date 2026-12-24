//! Who rings, who talks to whom, and when it ends.
//!
//! `Exchange` owns every call. It has no sockets, no clock and no threads: `crates/engine` tells it
//! what happened and when, and does what it answers. So a test can run a whole office in fake time.
//!
//! `plan` decides what happens to a call, `call` does it for one call, and `exchange` keeps all the
//! calls and brings each event to the one that it concerns.

mod call;
mod exchange;
mod leg;
mod plan;
mod record;

pub use exchange::{Exchange, Input, Output, Settings};
