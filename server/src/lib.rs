//! Management service for Rusterisk: the API, the database, voicemail by mail, and the connection
//! that keeps the call engine in line with the database.
//!
//! Calls never depend on this service. `docs/ARCHITECTURE.md` is the contract it follows.

pub mod api;
mod backoff;
mod complaints;
pub mod config;
pub mod db;
pub mod engine;
mod files;
pub mod http;
pub mod mail;
pub mod push;
mod random;
pub mod server;
pub mod signin;
pub mod site;
#[cfg(test)]
mod test_log;
pub mod time;
pub mod types;
pub mod voicemail;
pub mod wake;
