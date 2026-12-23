//! Management service for Rusterisk: the API, the database, the files Asterisk reads, and the
//! control connection that tells Asterisk to read them again.
//!
//! Calls never depend on this service. `docs/ARCHITECTURE.md` is the contract it follows.

pub mod api;
mod conf;
pub mod config;
pub mod db;
mod files;
mod generated;
mod random;
pub mod server;
pub mod types;
