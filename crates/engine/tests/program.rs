//! The program itself: how it starts, how it ends, and what it says when it cannot start.

#![allow(clippy::unwrap_used)]

mod support;

use std::{
    net::UdpSocket,
    process::{Command, Output},
};

use rustix::process::Signal;

use crate::support::{HERE, Running, Site};

const SITE: &str = include_str!("../../link/testdata/site.json");

fn cannot_start(command: &mut Command) -> String {
    let Output {
        status,
        stdout,
        stderr,
    } = command.output().unwrap();
    let log = String::from_utf8(stdout).unwrap();
    assert!(!status.success(), "{log}");
    assert!(!log.contains("ready for calls"), "{log}");
    String::from_utf8(stderr).unwrap()
}

#[test]
fn it_ends_well_when_asked_and_gives_its_ports_back() {
    let site = Site::new(SITE);
    // Twice with the same ports, so the first one has to give them back.
    for signal in [Signal::TERM, Signal::INT] {
        let running = Running::start(&site);
        let taken = UdpSocket::bind((HERE, site.phone_port));
        assert!(taken.is_err(), "the port for phones is not open");
        let (is_well, said) = running.stop(signal);
        assert!(is_well, "{said}");
        assert!(said.contains("stopping"), "{said}");
    }
}

#[test]
fn it_logs_no_secret_of_the_site() {
    let running = Running::start(&Site::new(SITE));
    let (_, said) = running.stop(Signal::TERM);
    for secret in [
        "4448482b460c0d39e4aeb9cf9c69898a",
        "c018c41c1afaf2c0b66c64f97d0ee135657b699ad260f299234cd40a5d625e0e",
        "\"password\"",
    ] {
        assert!(SITE.contains(secret));
        assert!(!said.contains(secret), "{said}");
    }
}

#[test]
fn it_says_what_is_wrong_when_it_cannot_start() {
    let site = Site::new(SITE);
    let cannot = |name: &str, value: &str| cannot_start(site.command().env(name, value));

    let said = cannot("RUSTERISK_SITE_FILE", "");
    assert!(said.contains("RUSTERISK_SITE_FILE: has to name"), "{said}");
    let said = cannot("RUSTERISK_SITE_FILE", "/nowhere.json");
    assert!(said.contains("/nowhere.json cannot be read"), "{said}");
    // Reserved for documents, so no machine has it.
    let said = cannot("RUSTERISK_ADDRESS", "203.0.113.77");
    assert!(said.contains("does not have that address"), "{said}");

    let taken = UdpSocket::bind((HERE, 0)).unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let said = cannot("RUSTERISK_TEST_PHONE_PORT", &port);
    assert!(said.contains(&format!("UDP port {port} on")), "{said}");
    assert!(said.contains("Another program uses it"), "{said}");

    let broken = Site::new(&SITE.replace("\"102\"", "\"101\""));
    let said = cannot_start(&mut broken.command());
    assert!(said.contains("extension 101: Each extension"), "{said}");
}
