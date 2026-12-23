//! The program itself: how it starts, how it ends, and what it says when it cannot start.

#![allow(clippy::unwrap_used)]

use std::{
    fs,
    io::{BufRead, BufReader, Read},
    net::{Ipv4Addr, UdpSocket},
    process::{Child, ChildStdout, Command, Output, Stdio},
    sync::atomic::{AtomicU16, Ordering},
    time::{Duration, Instant},
};

use rustix::process::{Pid, Signal, kill_process};
use tempfile::TempDir;

const SITE: &str = include_str!("../../link/testdata/site.json");
const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;
/// Far longer than anything here takes. Reached only when a test fails.
const LONG: Duration = Duration::from_secs(10);

struct Site {
    folder: TempDir,
    phone_port: u16,
    sound_ports: String,
}

impl Site {
    fn new(json: &str) -> Self {
        static NEXT: AtomicU16 = AtomicU16::new(0);
        let folder = TempDir::new().unwrap();
        fs::write(folder.path().join("site.json"), json).unwrap();
        // Of each test and of each run its own.
        let process = u16::try_from(std::process::id() % 1000).unwrap();
        let first = 20_000 + process * 40 + NEXT.fetch_add(4, Ordering::SeqCst);
        Self {
            folder,
            phone_port: UdpSocket::bind((HERE, 0))
                .and_then(|socket| socket.local_addr())
                .unwrap()
                .port(),
            sound_ports: format!("{first}-{}", first + 3),
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rusterisk-engine"));
        command
            .env_clear()
            .env("RUSTERISK_SITE_FILE", self.folder.path().join("site.json"))
            .env("RUSTERISK_ADDRESS", HERE.to_string())
            .env("RUSTERISK_LOCAL_NETS", "127.0.0.0/8")
            .env("RUSTERISK_TEST_PHONE_PORT", self.phone_port.to_string())
            .env("RUSTERISK_TEST_SOUND_PORTS", &self.sound_ports)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

struct Running {
    child: Child,
    log: BufReader<ChildStdout>,
    said: String,
}

impl Running {
    fn start(site: &Site) -> Self {
        let mut child = site.command().spawn().unwrap();
        let mut log = BufReader::new(child.stdout.take().unwrap());
        let mut said = String::new();
        while !said.contains("ready for calls") {
            let length = log.read_line(&mut said).unwrap();
            assert!(length > 0, "it ended before it was ready:\n{said}");
        }
        Self { child, log, said }
    }

    /// Whether it ended well, and all it said.
    fn stop(mut self, signal: Signal) -> (bool, String) {
        let pid = Pid::from_child(&self.child);
        kill_process(pid, signal).unwrap();
        let asked = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(asked.elapsed() < LONG, "it does not end:\n{}", self.said);
            std::thread::sleep(Duration::from_millis(1));
        };
        self.log.read_to_string(&mut self.said).unwrap();
        let mut errors = self.child.stderr.take().unwrap();
        errors.read_to_string(&mut self.said).unwrap();
        (status.success(), std::mem::take(&mut self.said))
    }
}

impl Drop for Running {
    /// A test that fails must not leave it behind.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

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
