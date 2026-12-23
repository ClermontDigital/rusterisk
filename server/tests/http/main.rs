//! Runs the whole service on a free port and talks to it over the network, with a stand-in for
//! Asterisk that speaks the real control protocol.

mod fake_ami;
mod support;

mod asterisk;
mod extensions;
mod hostile;
mod pairing;
mod service;
