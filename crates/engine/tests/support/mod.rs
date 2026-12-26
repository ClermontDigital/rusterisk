//! Starts and stops the program. Each file of tests uses a part of this.

#![allow(dead_code, clippy::indexing_slicing, clippy::disallowed_methods)]

pub mod calls;
#[path = "../../src/test_support/claims.rs"]
mod claims;
pub mod phone;

use std::{
    fs,
    io::{BufRead, BufReader, Read},
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use rustix::process::{Pid, Signal, kill_process};
use tempfile::TempDir;
use types::{FileSum, Net};

pub const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;
/// Far longer than anything here takes. Reached only when a test fails.
pub const LONG: Duration = Duration::from_secs(10);

/// A site and ports for one test.
pub struct Site {
    folder: TempDir,
    phone_port: u16,
    pub sound_ports: String,
    line_ports: String,
    pub app_sound_port: u16,
    never_dials: bool,
}

/// The engine of a test runs in the network of whoever has started the tests. So no site here has
/// a line that somebody could have: this says why one may not be used.
pub fn check_lines(json: &[u8], never_dials: bool) -> Result<(), String> {
    let site: Result<link::Site, _> = serde_json::from_slice(json);
    let site = site.map_err(|error| format!("this is no site: {error}"))?;
    if !never_dials && !site.trunks.is_empty() {
        let why = "a test that may dial has a line. Take it out of the site, or use \
                   `Site::this_test_never_dials`";
        return Err(why.into());
    }
    for line in &site.trunks {
        let id = line.id.0;
        let mut hosts = [Some(&line.server), line.domain.as_ref()]
            .into_iter()
            .flatten();
        if let Some(host) = hosts.find(|host| !is_nobodys(host)) {
            return Err(format!("line {id}: {host:?} could be somebody's"));
        }
        if let Some(net) = line.networks.iter().find(|net| !is_nobodys_net(net)) {
            return Err(format!("line {id}: {net} could be somebody's"));
        }
    }
    Ok(())
}

/// Whether it is an address for documentation (RFC 5737) or a name that nobody can have (RFC 6761).
fn is_nobodys(host: &str) -> bool {
    match host.parse::<Ipv4Addr>() {
        Ok(address) => address.is_documentation(),
        // Some systems read an address with a space and anything after it as that address.
        Err(_) => {
            let is_of_a_name = |b: u8| b.is_ascii_alphanumeric() || b"-.".contains(&b);
            host.ends_with(".invalid") && host.bytes().all(is_of_a_name)
        }
    }
}

/// Whether there are only addresses for documentation in it (RFC 5737 and 3849).
fn is_nobodys_net(net: &Net) -> bool {
    match net.address {
        IpAddr::V4(address) => net.bits >= 24 && address.is_documentation(),
        IpAddr::V6(address) => net.bits >= 32 && address.segments()[..2] == [0x2001, 0xdb8],
    }
}

/// Fails where the test has given it the site.
#[track_caller]
fn must_be_nobodys(json: &[u8], never_dials: bool) {
    if let Err(why) = check_lines(json, never_dials) {
        panic!("{why}");
    }
}

impl Site {
    /// Without any line, so that phones can dial whatever they like.
    #[track_caller]
    pub fn new(json: &str) -> Self {
        Self::with(json, false)
    }

    /// The name is the promise that no phone dials anything in this test. In return, its sites can
    /// have lines.
    ///
    /// The promise only keeps the phones of `calls` away. Others on this machine could still call,
    /// and an engine can ask a line something by itself. What keeps all of that in is the address:
    /// a line here has one for documentation, or a name that nobody can have.
    #[track_caller]
    pub fn this_test_never_dials(json: &str) -> Self {
        Self::with(json, true)
    }

    #[track_caller]
    fn with(json: &str, never_dials: bool) -> Self {
        must_be_nobodys(json.as_bytes(), never_dials);
        let folder = TempDir::new().unwrap();
        fs::write(folder.path().join("site.json"), json).unwrap();
        fs::create_dir(folder.path().join("data")).unwrap();
        // This does not try whether they are free: a program that starts at that moment would get a
        // copy of the open port, and keep it for longer than this.
        let first = claims::claim(9);
        Self {
            folder,
            phone_port: first + 4,
            sound_ports: format!("{first}-{}", first + 3),
            line_ports: format!("{}-{}", first + 6, first + 7),
            app_sound_port: first + 8,
            never_dials,
        }
    }

    pub fn phone_port(&self) -> u16 {
        self.phone_port
    }

    /// Nobody checks what a test writes there by itself.
    pub fn file(&self) -> PathBuf {
        self.folder.path().join("site.json")
    }

    /// Where the server would connect.
    pub fn socket(&self) -> PathBuf {
        self.folder.path().join("engine.sock")
    }

    /// Where the front would bring apps and pages.
    pub fn apps_socket(&self) -> PathBuf {
        self.folder.path().join("ws.sock")
    }

    /// What the engine keeps. `has_kept` puts a site there. Nobody checks what a test writes there
    /// by itself.
    pub fn data(&self) -> PathBuf {
        self.folder.path().join("data")
    }

    /// As if an earlier engine had written this file.
    #[track_caller]
    pub fn has_kept(&self, path: &str, content: &[u8]) {
        // These have no line in them. `registrations.json` says where phones are, and the engine
        // calls them there, but only on local networks. `command` makes that this machine.
        // Everything else is looked at as a site.
        if !["devices.json", "registrations.json", "starts.json"].contains(&path) {
            must_be_nobodys(content, self.never_dials);
        }
        self.write(path, content);
    }

    fn write(&self, path: &str, content: &[u8]) {
        let path = self.data().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let sum = FileSum::of(content).to_string();
        fs::write(path, [sum.as_bytes(), b"\n", content].concat()).unwrap();
    }

    /// The same with the last site that the server has sent.
    #[track_caller]
    pub fn has_kept_whole(&self, json: &[u8]) {
        must_be_nobodys(json, self.never_dials);
        let site: link::Site = serde_json::from_slice(json).unwrap();
        let sum = FileSum::of(json);
        let list = link::DeskPhones::of(&site, sum).unwrap();
        self.write("sites/1/current.json", json);
        self.write("devices.json", &serde_json::to_vec(&list).unwrap());
        let record = serde_json::json!({ "newest": sum });
        self.write("starts.json", record.to_string().as_bytes());
    }

    /// Whoever changes a path in it, or which networks are local, has to know which lines and
    /// phones the engine finds then.
    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rusterisk-engine"));
        command
            .env_clear()
            .env("RUSTERISK_SITE_FILE", self.file())
            .env("RUSTERISK_ADDRESS", HERE.to_string())
            .env("RUSTERISK_LOCAL_NETS", "127.0.0.0/8")
            .env("RUSTERISK_TEST_PHONE_PORT", self.phone_port.to_string())
            .env("RUSTERISK_TEST_SOUND_PORTS", &self.sound_ports)
            .env("RUSTERISK_TEST_LINE_PORTS", &self.line_ports)
            .env(
                "RUSTERISK_TEST_APP_SOUND_PORT",
                self.app_sound_port.to_string(),
            )
            .env("RUSTERISK_TEST_SOCKET", self.socket())
            .env("RUSTERISK_TEST_APPS_SOCKET", self.apps_socket())
            .env("RUSTERISK_TEST_DATA", self.data())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

/// The program, ready for calls.
pub struct Running {
    child: Child,
    /// Up to now, in its log and as errors.
    said: Arc<Mutex<String>>,
    readers: Vec<JoinHandle<()>>,
}

impl Running {
    pub fn start(site: &Site) -> Self {
        Self::start_with(&mut site.command())
    }

    pub fn start_with(command: &mut Command) -> Self {
        let mut running = Self::begin(command);
        running.wait_until("ready for calls");
        running
    }

    /// It may never get ready.
    pub fn begin(command: &mut Command) -> Self {
        let mut running = Self::unread(command);
        running.read();
        running
    }

    /// Nobody reads what it says, as while Docker is stopped.
    pub fn unread(command: &mut Command) -> Self {
        Self {
            child: command.spawn().unwrap(),
            said: Arc::default(),
            readers: Vec::new(),
        }
    }

    /// From now on, and what it has said already.
    pub fn read(&mut self) {
        let log = self.child.stdout.take().unwrap();
        let errors = self.child.stderr.take().unwrap();
        self.readers = vec![keep(log, &self.said), keep(errors, &self.said)];
    }

    pub fn wait_until(&mut self, it_says: &str) {
        let start = Instant::now();
        while !self.said().contains(it_says) {
            let end = self.child.try_wait().unwrap();
            assert!(end.is_none(), "it ended before it said: {it_says}");
            assert!(start.elapsed() < LONG, "it does not say: {it_says}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn has_ended(&mut self) -> bool {
        self.child.try_wait().unwrap().is_some()
    }

    fn said(&self) -> String {
        self.said.lock().unwrap().clone()
    }

    /// What it uses, and what of that is not just the program file.
    pub fn memory(&self) -> Vec<String> {
        let status = fs::read_to_string(format!("/proc/{}/status", self.child.id()));
        let status = status.unwrap_or_default();
        let lines = status
            .lines()
            .filter(|line| line.starts_with("VmRSS") || line.starts_with("RssAnon"));
        lines
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    }

    /// How long the processor has worked for it. Only on Linux.
    pub fn work(&self) -> Option<Duration> {
        let stat = fs::read_to_string(format!("/proc/{}/stat", self.child.id())).ok()?;
        // In hundredths of a second, by itself and for it in the kernel.
        let mut fields = stat.split(' ').skip(13);
        let mut next = || fields.next()?.parse::<u64>().ok();
        Some(Duration::from_millis((next()? + next()?) * 10))
    }

    pub fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.child), signal).unwrap();
    }

    /// Whether it ended well, and all it said.
    pub fn stop(self, signal: Signal) -> (bool, String) {
        self.signal(signal);
        self.end()
    }

    /// The same, for a program that ends by itself.
    pub fn end(mut self) -> (bool, String) {
        let asked = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(asked.elapsed() < LONG, "it does not end");
            thread::sleep(Duration::from_millis(1));
        };
        for reader in self.readers.drain(..) {
            reader.join().unwrap();
        }
        (status.success(), self.said())
    }
}

/// Adds each line to `said`, until there are no more.
fn keep(from: impl Read + Send + 'static, said: &Arc<Mutex<String>>) -> JoinHandle<()> {
    let said = Arc::clone(said);
    thread::spawn(move || {
        for line in BufReader::new(from).lines() {
            let mut said = said.lock().unwrap();
            said.push_str(&line.unwrap());
            said.push('\n');
        }
    })
}

impl Drop for Running {
    /// A test that fails must not leave it behind.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
        if thread::panicking() {
            eprintln!("The program had said:\n{}", self.said());
        }
    }
}
