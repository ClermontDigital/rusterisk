//! Runs the whole service on a free port and talks to it over the network, with a stand-in for the
//! call engine that speaks the real protocol.

// The helpers here are test code too, which clippy only sees for functions marked as tests.
#![allow(clippy::unwrap_used)]

mod fake_engine;
mod people;
mod support;

mod accounts;
mod answers;
mod audit;
mod browsers;
mod connections;
mod elsewhere;
mod extensions;
mod groups;
mod hostile;
mod hours;
mod lines;
mod log;
mod newcomers;
mod numbers;
mod offices;
mod others;
mod pairing;
mod requests;
mod service;
mod sign_in_off;
mod signing_in;
mod used_lines;
mod voicemail;
mod wake;
mod web;
#[cfg(target_os = "linux")]
mod weight;
