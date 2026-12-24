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

use rustix::process::Signal;

use crate::support::{
    HERE, LONG, Running, Site,
    calls::{connect, phones, small_site},
    phone::Phone,
};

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
    assert_eq!(String::from_utf8(stderr).unwrap(), "");
    log
}

/// Waits until the server could connect. By then, phones can send something as well.
fn wait_for_socket(site: &Site) -> UnixStream {
    let start = Instant::now();
    loop {
        match UnixStream::connect(site.socket()) {
            Ok(stream) => return stream,
            Err(error) => assert!(start.elapsed() < LONG, "{error}"),
        }
        std::thread::sleep(Duration::from_millis(1));
    }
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
    let warns = |text| {
        let mut lines = said.lines();
        lines.any(|line| line.contains(" WARN ") && line.contains(text))
    };
    assert!(warns("no site yet, so there are no phones"), "{said}");
    // This test has some settings that an office must not have.
    assert!(warns(", RUSTERISK_TEST_SOUND_PORTS, "), "{said}");
}

/// The server may be down for days. This is the largest one that the rules allow.
#[test]
fn it_starts_with_the_site_that_it_has_kept() {
    let site = Site::new(SITE);
    let largest = serde_json::to_vec(&link::sample::largest()).unwrap();
    site.has_kept_whole(&largest);
    let mut command = site.command();
    let start = Instant::now();
    let running = Running::start_with(command.env_remove("RUSTERISK_SITE_FILE"));
    let time = start.elapsed();
    let memory = running.memory();
    println!("{} bytes, ready in {time:?}, {memory:?}", largest.len());
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    let revision = link::sample::largest().revision;
    let expected = format!("beginning with this site revision={revision} ");
    assert!(said.contains(&expected), "{said}");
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
    let mut stream = wait_for_socket(&site);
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

/// It has said more than its output and its own queue have room for, and nobody reads it.
fn with_a_full_log(site: &Site) -> (Running, [Phone; 2]) {
    let mut command = site.command();
    let running = Running::unread(command.env("RUSTERISK_LOG", "debug"));
    wait_for_socket(site);
    let phones = phones(site);
    let stranger = UdpSocket::bind((HERE, 0)).unwrap();
    for _ in 0..100 {
        for _ in 0..100 {
            // Worth a line of the log.
            let nonsense = b"nonsense";
            stranger.send_to(nonsense, (HERE, site.phone_port)).unwrap();
        }
        // Its socket has no room for all of them at once.
        std::thread::sleep(Duration::from_millis(10));
    }
    (running, phones)
}

/// As while Docker is stopped or updated. The engine must not wait for it, and above all not end.
#[test]
fn a_log_that_nobody_reads_holds_up_no_call() {
    let site = small_site();
    let (mut running, [mut first, mut second]) = with_a_full_log(&site);
    let mut call = connect(&mut first, &mut second);
    // Longer than any thread may hang.
    std::thread::sleep(Duration::from_secs(7));
    first.hang_up(&mut call.caller);
    second.is_hung_up();
    let help = first.call("000");
    let refused = first.expect("SIP/2.0 503");
    first.accept_refusal(&help, &refused);

    // Now somebody reads again.
    running.read();
    running.wait_until("Lines are missing here");
    running.wait_until("somebody calls for help");
    second.sign_in();
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well && said.contains("stopping"), "{said}");
}

#[test]
fn it_stops_when_asked_although_nobody_reads_the_log() {
    let site = small_site();
    let (running, _) = with_a_full_log(&site);
    let (is_well, _) = running.stop(Signal::TERM);
    assert!(is_well);
}

/// Both would write into the same files.
#[test]
fn a_second_engine_with_the_same_volume_ends_at_once() {
    let (site, other) = (Site::new(SITE), Site::new(SITE));
    let running = Running::start(&site);
    let mut second = other.command();
    let second = second.env("RUSTERISK_TEST_DATA", site.data());
    let Output { status, stdout, .. } = second.output().unwrap();
    assert_eq!(status.code(), Some(3));
    let said = String::from_utf8(stdout).unwrap();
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

/// After a power cut, the router can take longer than the engine.
#[test]
fn without_its_address_it_waits_and_still_stops_when_asked() {
    let site = Site::new(SITE);
    // Reserved for documents, so no machine has it.
    let mut command = site.command();
    let mut waiting = Running::begin(command.env("RUSTERISK_ADDRESS", "203.0.113.77"));
    waiting.wait_until("does not have that address");
    // Time to try a second time.
    std::thread::sleep(Duration::from_millis(1500));
    let (is_well, said) = waiting.stop(Signal::TERM);
    assert!(is_well, "{said}");
    assert_eq!(said.matches("waiting for the network").count(), 1, "{said}");
    // That is no fault of a site.
    assert!(!site.data().join("starts.json").exists());
}

/// Killed right after each start, as if the site made it fail.
#[test]
fn a_site_that_it_fails_with_does_not_keep_it_from_starting() {
    let site = Site::new(SITE);
    let older = SITE.replace("\"revision\": 7", "\"revision\": 6");
    assert_ne!(older, SITE);
    let small: link::Site = serde_json::from_str(SITE).unwrap();
    let small = serde_json::to_string(&small.for_emergency()).unwrap();
    site.has_kept_whole(SITE.as_bytes());
    site.has_kept("sites/1/previous.json", older.as_bytes());
    site.has_kept("emergency.json", small.as_bytes());
    let phones = r#"{"written_at":"2026-01-01T00:00:00Z","phones":[]}"#;
    site.has_kept("registrations.json", phones.as_bytes());
    let mut command = site.command();
    let command = command.env_remove("RUSTERISK_SITE_FILE");
    // What is left of a site has no revision of its own.
    let (whole, cut) = ("revision=7 extensions=2", "revision=0 extensions=2");
    let small = "revision=0 extensions=1";
    for (n, expected) in [whole, whole, whole, whole, cut, small, small]
        .into_iter()
        .enumerate()
    {
        let running = Running::start_with(command);
        running.signal(Signal::KILL);
        let (_, said) = running.end();
        let expected = format!("beginning with this site {expected}");
        assert!(said.contains(&expected), "{n}: {said}");
        // The small one gets another try without it.
        let has_no_list = said.contains("nobody knows which phones are still there");
        assert_eq!(has_no_list, n == 6, "{n}: {said}");
    }
    // Then there is nothing left, and it still starts.
    let (is_well, said) = Running::start_with(command).stop(Signal::TERM);
    assert!(is_well && said.contains("has no other one"), "{said}");
    // Nothing of it is gone, so that a person can look at it.
    for file in [
        "sites/1/current.aside.json",
        "sites/1/previous.aside.json",
        "emergency.aside.json",
        "devices.aside.json",
        "registrations.aside.json",
    ] {
        assert!(site.data().join(file).exists(), "{file}");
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
    let taken = UdpSocket::bind((HERE, 0)).unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let said = cannot("RUSTERISK_TEST_PHONE_PORT", &port);
    assert!(said.contains(&format!("UDP port {port} on")), "{said}");
    assert!(said.contains("Another program uses it"), "{said}");

    let broken = Site::new(&SITE.replace("\"102\"", "\"101\""));
    let said = cannot_start(&mut broken.command());
    let start = "  extension b60e3a5d18c7429f9e02d47f6a1c8b35: Each extension";
    let is_line = |line: &str| line.starts_with(start);
    assert!(said.lines().any(is_line), "{said}");
}
