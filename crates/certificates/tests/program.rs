//! The program as it is installed, with a stand-in for the authority on this machine: how it
//! starts, how it ends, and what it says.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::disallowed_methods
)]

#[path = "support/stand_in.rs"]
mod stand_in;

use std::{
    fs, hint,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use rustix::process::{Pid, Signal, kill_process};
use stand_in::{Instead, StandIn, until};
use tempfile::TempDir;
use types::{CertificateOrders, Timestamp};

const NAME: &str = "pbx.example";
/// The folder of the front, that of the account, and the one for the server.
const FOLDERS: [&str; 3] = ["tls/web", "certificates", "certificates-state"];
const CURRENT: &str = "tls/web/current.pem";
const PROOF: &str = "tls/web/proof.pem";
const STATE: &str = "certificates-state/state.json";
/// The first that a program deletes of what a killed one has left.
const LEFT: &str = "tls/web/new";

struct Site {
    folder: TempDir,
    authority: StandIn,
}

impl Site {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        for name in FOLDERS {
            fs::create_dir_all(folder.path().join(name)).unwrap();
        }
        let at = |name| folder.path().join(name);
        let authority = StandIn::new(NAME, at(PROOF), at(STATE));
        fs::write(at("roots.pem"), &authority.root).unwrap();
        Self { folder, authority }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// How many orders in a row have brought nothing.
    fn tries(&self) -> u64 {
        let state = fs::read(self.path(STATE)).unwrap();
        let state: serde_json::Value = serde_json::from_slice(&state).unwrap();
        state["web"]["tries"].as_u64().unwrap()
    }

    fn command(&self) -> Command {
        // The system can take rights away from every new file, and the front has to read one.
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "umask 077 && exec \"$0\""])
            .arg(env!("CARGO_BIN_EXE_rusterisk-certificates"))
            .env_clear()
            .env("RUSTERISK_NAME", NAME)
            .env("RUSTERISK_TEST_DIRECTORY", &self.authority.directory)
            .env("RUSTERISK_TEST_ROOTS", self.path("roots.pem"))
            .env("RUSTERISK_TEST_FOLDER", self.folder.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        command
    }

    fn start(&self) -> Running {
        Running::of(self.command())
    }

    /// Starts it, and waits until it listens for being asked to end. What a killed one has left
    /// goes only after that.
    fn start_and_wait(&self) -> Running {
        let left = self.path(LEFT);
        fs::write(&left, "left by one that was killed").unwrap();
        let running = self.start();
        until("it listens", || !left.exists());
        running
    }
}

/// The program while it runs. It never outlives its test.
struct Running {
    child: Child,
    said: Option<JoinHandle<String>>,
}

impl Running {
    fn of(mut command: Command) -> Self {
        let mut child = command.spawn().unwrap();
        let mut log = child.stderr.take().unwrap();
        let said = thread::spawn(move || {
            let mut said = String::new();
            log.read_to_string(&mut said).unwrap();
            said
        });
        let said = Some(said);
        Self { child, said }
    }

    /// Asks it to end. Gives all that it has said.
    fn stop(self) -> String {
        kill_process(Pid::from_child(&self.child), Signal::TERM).unwrap();
        let asked = Instant::now();
        let (is_well, said) = self.end();
        assert!(is_well, "{said}");
        // Docker waits for ten seconds, and nothing here is worth that.
        assert!(asked.elapsed() < Duration::from_secs(5), "{said}");
        said
    }

    /// Waits until it ends. Gives whether it ended well, and all that it has said.
    fn end(mut self) -> (bool, String) {
        until("the program ends", || {
            self.child.try_wait().unwrap().is_some()
        });
        let said = self.said.take().unwrap().join().unwrap();
        for line in said.lines() {
            let time = line.split_once(' ').unwrap().0;
            assert!(time.parse::<Timestamp>().is_ok(), "{said}");
        }
        (self.child.wait().unwrap().success(), said)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn it_orders_a_certificate_and_ends_when_it_is_asked_to() {
    let site = Site::new();
    let running = site.start();
    until("the certificate comes", || site.path(CURRENT).exists());
    until("the order has worked", || site.tries() == 0);
    let said = running.stop();
    assert!(
        said.contains(" looks after the certificate for pbx.example\n"),
        "{said}"
    );
    assert!(
        said.contains(" the new certificate for pbx.example is in use. "),
        "{said}"
    );
    assert!(said.contains("only for tests"), "{said}");
    assert!(said.ends_with(" ends\n"), "{said}");
    assert!(!site.path(PROOF).exists());
    for (name, mode) in [(CURRENT, 0o640), (STATE, 0o644)] {
        let about = fs::metadata(site.path(name)).unwrap();
        assert_eq!(about.permissions().mode() & 0o7777, mode, "{name}");
    }
    // The front looks once a second, so the proof was there for two of its looks.
    let ages = site.authority.seen().ages.clone();
    assert!(
        ages.len() == 1 && ages[0] > 2 * front::limits::LOOK,
        "{ages:?}"
    );

    // The next start finds everything as it has to be.
    let running = site.start_and_wait();
    thread::sleep(Duration::from_secs(1));
    let said = running.stop();
    assert!(!said.contains("orders a certificate"), "{said}");
    assert_eq!(site.authority.seen().orders.len(), 1);
}

#[test]
fn asked_to_end_in_the_middle_of_an_order_it_takes_the_proof_away() {
    let site = Site::new();
    let running = site.start();
    until("the proof is there", || site.path(PROOF).exists());
    let said = running.stop();
    assert!(said.ends_with(" ends\n"), "{said}");
    assert_eq!(fs::read_dir(site.path(FOLDERS[0])).unwrap().count(), 0);

    // The order counts, so a program that is started again and again makes no other.
    assert_eq!(site.tries(), 1);
    let running = site.start_and_wait();
    thread::sleep(Duration::from_secs(1));
    running.stop();
    assert_eq!(site.authority.seen().orders.len(), 1);
}

/// The library takes it for granted that this address is one.
#[test]
fn a_fault_ends_the_order_and_not_the_program() {
    let site = Site::new();
    let directory = r#"{"newNonce": "", "newAccount": "", "newOrder": ""}"#;
    let instead = Instead::Says(200, String::new(), directory.to_owned());
    site.authority.instead("directory", instead);
    let mut running = site.start();
    until("it asks", || !site.authority.seen().doors.is_empty());
    thread::sleep(Duration::from_secs(1));
    assert!(running.child.try_wait().unwrap().is_none());
    let said = running.stop();
    assert!(said.contains(" a fault of ours at "), "{said}");
    assert!(said.ends_with(" ends\n"), "{said}");
    assert_eq!(site.authority.seen().doors.len(), 1);
    assert_eq!(site.tries(), 1);
}

#[test]
fn what_a_killed_one_has_left_is_deleted() {
    let site = Site::new();
    // No order is due, so nothing here is written.
    let mut orders = CertificateOrders::default();
    orders.web.begin(NAME, Timestamp::now());
    fs::write(site.path(STATE), serde_json::to_vec(&orders).unwrap()).unwrap();
    let left = FOLDERS.map(|folder| format!("{folder}/new"));
    let left = [left.as_slice(), &[PROOF.to_owned()]].concat();
    assert_eq!(left[0], LEFT);
    for name in &left {
        fs::write(site.path(name), "with a key in it").unwrap();
    }
    // Asked to end as early as it listens, it still deletes all of it and ends well. The test
    // looks without a pause, so that it asks in the moment in which the first of them is gone.
    let running = site.start();
    let begun = Instant::now();
    while site.path(LEFT).exists() {
        assert!(begun.elapsed() < Duration::from_secs(30), "{LEFT} stays");
        hint::spin_loop();
    }
    let said = running.stop();
    assert!(said.ends_with(" ends\n"), "{said}");
    for name in &left {
        assert!(!site.path(name).exists(), "{name}");
    }
    assert!(site.authority.seen().doors.is_empty());
}

#[test]
fn without_what_it_needs_it_does_not_start() {
    let site = Site::new();
    let mut command = site.command();
    command.env_remove("RUSTERISK_NAME");
    let (is_well, said) = Running::of(command).end();
    assert!(!is_well);
    assert!(
        said.ends_with(" cannot start: RUSTERISK_NAME: is not set\n"),
        "{said}"
    );

    // Installed without a folder, it would order and could keep nothing.
    fs::remove_dir(site.path(FOLDERS[1])).unwrap();
    let running = site.start();
    until("it has tried", || site.path(STATE).exists());
    thread::sleep(Duration::from_millis(500));
    let said = running.stop();
    assert!(said.contains("account.pem cannot be written"), "{said}");
    assert!(site.authority.seen().doors.is_empty());
}
