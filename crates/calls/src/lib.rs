//! Who rings, who talks to whom, and when it ends.
//!
//! `Exchange` owns every call. It has no sockets, no clock and no threads: `crates/engine` tells it
//! what happened and when, and does what it answers. So a test can run a whole office in fake time.
//!
//! `plan` decides what happens to a call, `call` does it for one call, and `exchange` keeps all the
//! calls and brings each event to the one that it concerns. `round` is about two phones that talk
//! and want to hold the call or change its sound. `emergency` is a call to emergency services, and
//! `places` says how many of those there can be, and whose. `help` says which line gets such a call,
//! and when another one is tried as well. `redials` is about those who hang up on emergency services
//! again and again.

mod call;
mod complaints;
mod emergency;
mod exchange;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no line can take a call for help yet")
)]
mod help;
mod leg;
mod places;
mod plan;
mod record;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no line can take a call for help yet")
)]
mod redials;
mod round;

pub use exchange::{Exchange, Input, Output, Settings};
pub use record::Earlier;
