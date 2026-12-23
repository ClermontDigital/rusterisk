//! Management service for Rusterisk: the API, the database, the files Asterisk reads, and the
//! control connection that tells Asterisk to read them again.
//!
//! Calls never depend on this service. `docs/ARCHITECTURE.md` is the contract it follows.

pub mod ami;
pub mod api;
pub mod apply;
mod backoff;
mod complaints;
mod conf;
pub mod config;
pub mod db;
mod files;
pub mod generated;
pub mod http;
pub mod mail;
pub mod push;
mod random;
pub mod server;
pub mod signin;
#[cfg(test)]
mod test_log;
pub mod time;
pub mod types;
pub mod voicemail;
pub mod wake;
