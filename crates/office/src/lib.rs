//! A whole office in one process, in fake time. Only for tests.
//!
//! `Office` connects `Sip`, `Exchange` and `Sound` as `crates/engine` does, but without threads and
//! sockets. Made-up phones talk to it over a made-up network, which loses, doubles and delays
//! packets. What one part tells another takes a moment too, because in the engine the parts run in
//! threads, and their messages can cross. For the same seed, everything happens in the same way.
//!
//! At the other end of a phone line there is a made-up provider, see `line`.
//!
//! The phones and a referee watch all the time. `Office::close` fails if one of them has
//! something to complain about, or if anything is left of a call. When a test fails, the office
//! prints everything that has happened.

pub mod line;
pub mod mailbox;
pub mod message;
pub mod meter;
pub mod network;
mod office;
pub mod page;
pub mod phone;
mod referee;
pub mod talk;

pub use line::{Asks, Line, Moods, Names, Nonces, Provider};
pub use mailbox::{Keeps, Left};
pub use network::Weather;
pub use office::{LineId, Office, Open, PageIs, PhoneId, Setup, Way, Who, last_story};
pub use phone::{End, GivenAway, Habits, Phone, State, TakesCalls};
