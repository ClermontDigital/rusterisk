//! A whole office in one process, in fake time. Only for tests.
//!
//! `Office` connects `Sip`, `Exchange` and `Sound` as `crates/engine` does, but without threads and
//! sockets. Made-up phones talk to it over a made-up network, which loses, doubles and delays
//! packets. What one part tells another takes a moment too, because in the engine the parts run in
//! threads, and their messages can cross. For the same seed, everything happens in the same way.
//!
//! The phones and a referee watch all the time. `Office::close` fails if one of them has
//! something to complain about, or if anything is left of a call. When a test fails, the office
//! prints everything that has happened.

pub mod message;
pub mod network;
mod office;
pub mod phone;
mod referee;
pub mod talk;

pub use network::Weather;
pub use office::{Office, Open, PhoneId, Setup, Way};
pub use phone::{End, Habits, Phone, State, TakesCalls};
