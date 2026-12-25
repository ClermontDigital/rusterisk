//! Who rings, who talks to whom, and when it ends.
//!
//! `Exchange` owns every call. It has no sockets, no clock and no threads: `crates/engine` tells it
//! what happened and when, and does what it answers. So a test can run a whole office in fake time.
//!
//! `plan` decides what happens to a call, `call` does it for one call, and `exchange` keeps all the
//! calls and brings each event to the one that it concerns. `round` is about two phones that talk
//! and want to hold the call or change its sound. `emergency` is a call to emergency services, and
//! `places` says how many of those there can be, and whose. `help` says which line gets such a call,
//! and when another one is tried as well, `room` keeps what was made for them on a full line, and
//! `reach` knows whether anybody is still there. `redials` is about those who hang up on emergency
//! services again and again, `back` about whom those services may call back, and `minutes` about what
//! calls to the outside use up. `uses` writes down what each line did, and `strange` keeps what
//! comes from there and is not in the site.

mod back;
mod call;
mod complaints;
mod emergency;
mod exchange;
mod help;
mod leg;
mod minutes;
mod places;
mod plan;
mod reach;
mod record;
mod redials;
mod room;
mod round;
mod strange;
mod uses;

pub use exchange::{Exchange, Input, Output, Settings};
pub use minutes::{OnLine, OnLines, UsedUp};
pub use record::Earlier;
