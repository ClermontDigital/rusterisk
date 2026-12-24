//! The program itself: how it starts, how it ends, and what it says when it cannot start.

#![allow(clippy::unwrap_used)]

mod support;

use std::{
    io::Read,
    net::UdpSocket,
    os::unix::net::UnixStream,
    process::{Command, Output},
    time::{Duration, Instant},
};

use rustix::process::{Pid, Signal, kill_process};

use crate::support::{HERE, LONG, Running, Site};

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
        // On other systems, this address is not there.
        if cfg!(target_os = "linux") {
            let other = UdpSocket::bind(("127.0.0.2", site.phone_port));
            assert!(other.is_ok(), "it is open at an address that nobody named");
        }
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
fn without_a_file_it_waits_for_the_server() {
    let site = Site::new(SITE);
    let mut command = site.command();
    let running = Running::start_with(command.env_remove("RUSTERISK_SITE_FILE"));
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    assert!(said.contains("WARN"), "{said}");
    assert!(
        said.contains("no site yet, so there are no phones"),
        "{said}"
    );
}

/// The server may be down for days. This is the largest one that the rules allow.
#[test]
fn it_starts_with_the_site_that_it_has_kept() {
    let site = Site::new(SITE);
    let largest = serde_json::to_vec(&link::sample::largest()).unwrap();
    site.has_kept("sites/1/current.json", &largest);
    let mut command = site.command();
    let start = Instant::now();
    let running = Running::start_with(command.env_remove("RUSTERISK_SITE_FILE"));
    let time = start.elapsed();
    let memory = running.memory();
    println!("{} bytes, ready in {time:?}, {memory:?}", largest.len());
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    assert!(!said.contains("no site yet"), "{said}");
    // Only on Linux. The limits for calls leave this much for the site and the program.
    let kilobytes = |line: &String| {
        let number = line.strip_prefix("RssAnon: ")?.strip_suffix(" kB")?;
        number.parse::<usize>().ok()
    };
    let used = memory.iter().find_map(kilobytes);
    assert!(used.is_none_or(|used| used < 60 * 1024), "{memory:?}");
}

/// Whoever runs this test has another number than the server.
#[test]
fn only_the_server_can_connect() {
    let site = Site::new(SITE);
    let running = Running::start(&site);
    let start = Instant::now();
    let mut stream = loop {
        match UnixStream::connect(site.socket()) {
            Ok(stream) => break stream,
            Err(error) => assert!(start.elapsed() < LONG, "{error}"),
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    stream.set_read_timeout(Some(LONG)).unwrap();
    assert_eq!(stream.read(&mut [0; 9]).unwrap(), 0);
    let (_, said) = running.stop(Signal::TERM);
    assert!(said.contains("this user is not the server"), "{said}");
}

/// Calls matter more, and above all those for help.
#[test]
fn a_socket_that_cannot_be_opened_ends_nothing() {
    let site = Site::new(SITE);
    let mut command = site.command();
    let later = site.socket().with_file_name("later").join("engine.sock");
    let running = Running::start_with(command.env("RUSTERISK_TEST_SOCKET", &later));
    // Time to try a second time.
    std::thread::sleep(Duration::from_millis(1500));
    std::fs::create_dir(later.parent().unwrap()).unwrap();
    let start = Instant::now();
    while UnixStream::connect(&later).is_err() {
        assert!(start.elapsed() < LONG, "it does not try again");
        std::thread::sleep(Duration::from_millis(1));
    }
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    assert_eq!(
        said.matches("the server cannot connect").count(),
        1,
        "{said}"
    );
    assert_eq!(
        said.matches("the server can connect again").count(),
        1,
        "{said}"
    );
}

/// Nobody reads the log, and there is something to write all the time. Asks it to stop after this
/// time, or not at all. Gives how it ended, and its errors.
fn runs_with_a_full_log(mut asks_after: Option<Duration>) -> (bool, String) {
    let site = Site::new(SITE);
    let mut command = site.command();
    let mut child = command.env("RUSTERISK_LOG", "debug").spawn().unwrap();
    let phone = UdpSocket::bind((HERE, 0)).unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if asks_after.take_if(|time| start.elapsed() > *time).is_some() {
            kill_process(Pid::from_child(&child), Signal::TERM).unwrap();
        }
        if start.elapsed() > 2 * LONG {
            child.kill().unwrap();
            panic!("it does not end");
        }
        // Worth a line of the log, which soon has no more room.
        let _ = phone.send_to(b"nonsense", (HERE, site.phone_port));
        std::thread::sleep(Duration::from_millis(1));
    };
    let mut errors = String::new();
    child.stderr.unwrap().read_to_string(&mut errors).unwrap();
    (status.success(), errors)
}

/// It would hold up whoever writes to it, also the one who looks after the threads.
#[test]
fn a_log_that_nobody_reads_ends_the_program_soon() {
    let (is_well, errors) = runs_with_a_full_log(None);
    assert!(!is_well, "{errors}");
    assert!(
        errors.contains("the network thread did not move on"),
        "{errors}"
    );
}

/// By then the log is full, and nobody has noticed yet that a thread hangs. On a machine that is too
/// slow for that, it ends like any other time.
#[test]
fn it_stops_when_asked_although_nobody_reads_the_log() {
    let (is_well, errors) = runs_with_a_full_log(Some(Duration::from_secs(3)));
    assert!(is_well || errors.contains("ended by force"), "{errors}");
}

/// Both would write into the same files.
#[test]
fn a_second_engine_with_the_same_volume_ends_at_once() {
    let (site, other) = (Site::new(SITE), Site::new(SITE));
    let running = Running::start(&site);
    let mut second = other.command();
    let second = second.env("RUSTERISK_TEST_DATA", site.data());
    let Output { status, stderr, .. } = second.output().unwrap();
    assert_eq!(status.code(), Some(3));
    let said = String::from_utf8(stderr).unwrap();
    let expected = format!("another engine uses {} already", site.data().display());
    assert!(said.contains(&expected), "{said}");

    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    // Now it is free, however the first one had ended.
    let running = Running::start_with(second);
    running.signal(Signal::KILL);
    running.end();
    let (is_well, said) = Running::start_with(second).stop(Signal::TERM);
    assert!(is_well, "{said}");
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
