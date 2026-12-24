//! Starts and stops the program. Each file of tests uses a part of this.

#![allow(dead_code, clippy::indexing_slicing)]

pub mod calls;
pub mod phone;

use std::{
    fs,
    io::{BufRead, BufReader, Read},
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use rustix::process::{Pid, Signal, kill_process};
use tempfile::TempDir;
use types::FileSum;

pub const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;
/// Far longer than anything here takes. Reached only when a test fails.
pub const LONG: Duration = Duration::from_secs(10);

/// A site and ports for one test.
pub struct Site {
    folder: TempDir,
    pub phone_port: u16,
    pub sound_ports: String,
    never_dials: bool,
}

/// The engine of a test runs in the network of whoever has started the tests. So no site here has
/// a line that somebody could have: this says why one may not be used.
pub fn check_lines(json: &[u8], never_dials: bool) -> Result<(), String> {
    let site: Result<link::Site, _> = serde_json::from_slice(json);
    let site = site.map_err(|error| format!("this is no site: {error}"))?;
    for line in &site.trunks {
        let server = &line.server;
        if !never_dials {
            return Err(format!("a test that may dial has a line to {server}"));
        }
        // A name could lead anywhere, so it is refused as well.
        for host in [Some(server), line.domain.as_ref()].into_iter().flatten() {
            let address = host.parse::<Ipv4Addr>();
            if !address.is_ok_and(|address| address.is_documentation()) {
                return Err(format!("{host} is no address for documentation"));
            }
        }
        for net in &line.networks {
            let is_small = net.bits >= 24;
            if !matches!(net.address, IpAddr::V4(it) if is_small && it.is_documentation()) {
                return Err(format!("{net} is not only for documentation"));
            }
        }
    }
    Ok(())
}

impl Site {
    /// Without any line, so that phones can dial whatever they like.
    pub fn new(json: &str) -> Self {
        Self::with(json, false)
    }

    /// The name is the promise that no phone dials anything in this test. In return, its sites can
    /// have lines, with addresses for documentation only. `calls::phone` refuses such a site.
    pub fn this_test_never_dials(json: &str) -> Self {
        Self::with(json, true)
    }

    fn with(json: &str, never_dials: bool) -> Self {
        static NEXT: AtomicU16 = AtomicU16::new(0);
        check_lines(json.as_bytes(), never_dials).unwrap();
        let folder = TempDir::new().unwrap();
        fs::write(folder.path().join("site.json"), json).unwrap();
        fs::create_dir(folder.path().join("data")).unwrap();
        // Of each test and of each run its own, below those that the system gives to others. This
        // does not try whether they are free: a program that starts at that moment would get a copy
        // of the open port, and keep it for longer than this.
        let process = u16::try_from(std::process::id() % 250).unwrap();
        let first = 12_000 + process * 80 + NEXT.fetch_add(8, Ordering::SeqCst);
        Self {
            folder,
            phone_port: first + 4,
            sound_ports: format!("{first}-{}", first + 3),
            never_dials,
        }
    }

    pub fn file(&self) -> PathBuf {
        self.folder.path().join("site.json")
    }

    /// Where the server would connect.
    pub fn socket(&self) -> PathBuf {
        self.folder.path().join("engine.sock")
    }

    /// What the engine keeps.
    pub fn data(&self) -> PathBuf {
        self.folder.path().join("data")
    }

    /// As if an earlier engine had written this file.
    pub fn has_kept(&self, path: &str, content: &[u8]) {
        // Each of the others is a site.
        if !["devices.json", "registrations.json", "starts.json"].contains(&path) {
            check_lines(content, self.never_dials).unwrap();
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
    pub fn has_kept_whole(&self, json: &[u8]) {
        check_lines(json, self.never_dials).unwrap();
        self.write_whole(json);
    }

    /// The same with the largest site that the rules allow. How many bytes it has.
    ///
    /// Its lines have names, so nobody checks them here. See the test that uses this.
    pub fn has_kept_the_largest(&self) -> usize {
        assert!(self.never_dials, "the largest site has lines");
        let largest = serde_json::to_vec(&link::sample::largest()).unwrap();
        self.write_whole(&largest);
        largest.len()
    }

    fn write_whole(&self, json: &[u8]) {
        let site: link::Site = serde_json::from_slice(json).unwrap();
        let sum = FileSum::of(json);
        let list = link::DeskPhones::of(&site, sum).unwrap();
        self.write("sites/1/current.json", json);
        self.write("devices.json", &serde_json::to_vec(&list).unwrap());
        let record = serde_json::json!({ "newest": sum });
        self.write("starts.json", record.to_string().as_bytes());
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rusterisk-engine"));
        command
            .env_clear()
            .env("RUSTERISK_SITE_FILE", self.file())
            .env("RUSTERISK_ADDRESS", HERE.to_string())
            .env("RUSTERISK_LOCAL_NETS", "127.0.0.0/8")
            .env("RUSTERISK_TEST_PHONE_PORT", self.phone_port.to_string())
            .env("RUSTERISK_TEST_SOUND_PORTS", &self.sound_ports)
            .env("RUSTERISK_TEST_SOCKET", self.socket())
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
