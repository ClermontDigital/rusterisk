//! What the engine and the server say to each other, and the site that the server sends.
//!
//! The server sends the whole site each time. Both run the same `check`: the server before it
//! saves a change, and the engine before it uses one.

mod check;
mod frame;
mod message;
mod site;
mod small;

pub use self::{check::*, frame::*, message::*, site::*, small::*};

/// The version of the messages. Both sides say theirs in `Hello`.
pub const PROTOCOL: u16 = 1;
/// The version of `Site`. The engine says in `Hello` which ones it reads.
pub const FORMAT: u16 = 1;

#[cfg(any(test, feature = "testing"))]
pub mod sample;
