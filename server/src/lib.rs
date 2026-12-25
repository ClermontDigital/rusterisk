//! Management service for Rusterisk: the API, the database, voicemail by mail, and the connection
//! that keeps the call engine in line with the database.
//!
//! Calls never depend on this service. `docs/ARCHITECTURE.md` is the contract it follows.

pub mod api;
mod backoff;
pub mod calls;
pub mod certificates;
pub mod check;
mod complaints;
pub mod config;
pub mod db;
pub mod engine;
/// The same stand-in that the tests of the whole service use.
#[cfg(test)]
#[path = "../tests/http/fake_engine.rs"]
mod fake_engine;
mod files;
pub mod http;
pub mod mail;
pub mod own;
pub mod push;
mod random;
pub mod restored;
pub mod server;
pub mod shut;
pub mod signin;
pub mod site;
pub mod snapshot;
#[cfg(test)]
mod test_log;
pub mod time;
pub mod types;
pub mod voicemail;
pub mod wake;
pub mod warnings;
