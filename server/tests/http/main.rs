//! Runs the whole service on a free port and talks to it over the network, with a stand-in for
//! Asterisk that speaks the real control protocol.

// The helpers here are test code too, which clippy only sees for functions marked as tests.
#![allow(clippy::unwrap_used)]

mod fake_ami;
mod people;
#[path = "../../src/voicemail/sample.rs"]
mod sample;
mod support;

mod accounts;
mod asterisk;
mod audit;
mod connections;
mod extensions;
mod hostile;
mod log;
mod pairing;
mod service;
mod sign_in_off;
mod signing_in;
mod upgrade;
mod voicemail;
mod wake;
mod web;
