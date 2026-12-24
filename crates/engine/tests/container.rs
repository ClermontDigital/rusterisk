//! The container that `compose.yaml` describes, seen from outside: what it may do, and who gets in.
//!
//! Needs Linux, Docker and the port 5060:
//! `cargo test --package engine --test container -- --ignored`.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod support;

use std::{
    fs,
    process::Command,
    time::{Duration, Instant},
};

use types::limits::{ENGINE_USER, MEMORY_BYTES, PHONE_PORT, PROXY_USER, SERVER_USER};

use crate::support::{HERE, LONG, Site, calls::small_site, phone::Phone};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../compose.yaml");
/// The one that `server/Dockerfile` names as well. In the image of the engine, there is nothing that
/// could try anything.
const NODE: &str =
    "node:24-alpine3.22@sha256:191c9f0080fcbbc6547a85dc0ff7988072214a355aabdc1d2ec55a7dae5eea8a";
/// Says whom the folder belongs to, on what kind of disk it is, what happens to an attempt to remove
/// the socket, and what it heard first.
const VISIT: &str = r#"
const fs = require("fs");
const path = "/run/engine/engine.sock";
let heard = "nothing";
const socket = require("net").connect(path);
socket.on("data", (bytes) => { heard = bytes.subarray(4).toString(); socket.destroy(); });
socket.on("error", (error) => { heard = error.code; });
socket.on("close", () => {
  const { uid, mode } = fs.statSync("/run/engine");
  const kind = fs.statfsSync("/run/engine").type.toString(16);
  let removal = "removed";
  try { fs.unlinkSync(path); } catch (error) { removal = error.code; }
  console.log([uid, (mode & 0o7777).toString(8), kind, removal, heard].join(" "));
});
"#;

/// How long everything has to be open before the engine counts as healthy.
const LONG_ENOUGH: Duration = Duration::from_secs(10);

/// What Linux calls a disk in memory.
const IN_MEMORY: &str = "1021994";

/// Fills the disk of the engine once that has its reserve, and stays.
const FILL: &str = r#"
const fs = require("fs");
const wait = setInterval(() => {
  if (!fs.existsSync("/data/reserve")) return;
  clearInterval(wait);
  const file = fs.openSync("/data/other", "w");
  try { for (;;) fs.writeSync(file, Buffer.alloc(4096)); } catch (error) { console.log(error.code); }
  setInterval(() => {}, 1000);
}, 50);
"#;

/// Sends one request of each kind again and again for 2 seconds, and says which had an answer.
const ASK: &str = r#"
const socket = require("dgram").createSocket("udp4");
const address = process.argv[1];
const methods = ["INVITE", "OPTIONS", "REGISTER"];
const heard = new Set();
const request = (method) => [
  `${method} sip:101@${address} SIP/2.0`,
  `Via: SIP/2.0/UDP 127.0.0.1;branch=z9hG4bK${method};rport`,
  "Max-Forwards: 70",
  `From: <sip:visitor@${address}>;tag=visitor`,
  `To: <sip:101@${address}>`,
  `Call-ID: ${method}-of-a-visitor`,
  `CSeq: 1 ${method}`,
  "Contact: <sip:visitor@127.0.0.1>",
  "Content-Length: 0",
  "", "",
].join("\r\n");
const send = () => methods.forEach((method) => socket.send(request(method), 5060, address));
const end = () => {
  clearInterval(again);
  clearTimeout(last);
  socket.close();
  console.log([...heard].sort().join(" ") || "nothing");
};
const again = setInterval(send, 100);
const last = setTimeout(end, 2000);
socket.on("message", (bytes) => {
  const [, method] = /^CSeq: 1 (\w+)/m.exec(bytes.toString());
  if (heard.size < methods.length && heard.add(method).size === methods.length) end();
});
"#;

fn docker(args: &[&str]) -> (bool, String) {
    let output = Command::new("docker").args(args).output().unwrap();
    let said = [output.stdout, output.stderr].concat();
    let said = String::from_utf8(said).unwrap().trim().to_owned();
    (output.status.success(), said)
}

fn well(args: &[&str]) -> String {
    let (is_well, said) = docker(args);
    assert!(is_well, "{args:?}: {said}");
    said
}

/// What Docker thinks of it, by the health check of the image.
fn health(name: &str) -> String {
    well(&["inspect", "--format", "{{.State.Health.Status}}", name])
}

/// The same question by hand, and as somebody else.
fn is_well(name: &str) -> (bool, String) {
    let who = ["exec", "--user", "65534:65534", name];
    let what = ["/rusterisk-engine", "healthcheck"];
    docker(&[&who[..], &what].concat())
}

/// It becomes so by itself, and Docker looks once a second.
fn wait_until_healthy(name: &str) {
    let start = Instant::now();
    while health(name) != "healthy" {
        let is_late = start.elapsed() > LONG_ENOUGH + LONG;
        assert!(!is_late, "it is never healthy: {:?}", is_well(name));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Runs a program in a container, and gives what it says. What Docker says itself, such as that it
/// fetches the image, is left out.
fn run(network: &str, how: &[&str]) -> String {
    let mut command = Command::new("docker");
    command.args(["run", "--rm", "--network", network]);
    command.args(how);
    let output = command.output().unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// Has a name of its own, so that it touches nothing that was there before, and leaves nothing
/// behind.
struct Container {
    site: Site,
    project: String,
}

impl Container {
    fn start() -> Self {
        let container = Self {
            site: small_site(),
            project: format!("rusterisk-test-{}", std::process::id()),
        };
        container.compose(&["up", "--build", "--detach"]);
        container.wait(1);
        container
    }

    fn compose(&self, args: &[&str]) {
        let mut command = Command::new("docker");
        command.args(["compose", "--project-name", &self.project, "--file", FILE]);
        command.env("RUSTERISK_SITE_FILE", self.site.file());
        assert!(command.args(args).status().unwrap().success(), "{args:?}");
    }

    fn name(&self) -> String {
        format!("{}-engine-1", self.project)
    }

    /// Until it is ready for calls for this time.
    fn wait(&self, times: usize) -> String {
        let start = Instant::now();
        loop {
            let said = well(&["logs", &self.name()]);
            if said.matches("ready for calls").count() == times {
                return said;
            }
            assert!(start.elapsed() < LONG, "{said}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Someone who has the folder of the socket as every client has it.
    fn visit(&self, user: u32) -> String {
        let user = format!("{user}:{user}");
        let folder = format!("{}_run:/run/engine:ro", self.project);
        let who = ["--user", &user, "--volume", &folder];
        let how = [&who[..], &[NODE, "node", "--eval", VISIT]].concat();
        run("none", &how)
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        self.compose(&["down", "--volumes"]);
    }
}

/// A container that is removed again, also if it does not end by itself.
struct Alone(String);

impl Alone {
    /// An engine without a network. `also` is what is different about it.
    fn start(container: &Container, also: &[&str]) -> Self {
        let how = [also, &["rusterisk-engine"]].concat();
        Self::run(format!("{}-alone", container.project), "none", &how)
    }

    /// `how` ends with the image and what to do in it.
    fn run(name: String, network: &str, how: &[&str]) -> Self {
        let alone = Self(name);
        let start = ["run", "--detach", "--network", network, "--name", &alone.0];
        well(&[&start[..], how].concat());
        alone
    }

    fn wait_until(&self, it_says: &str) {
        let start = Instant::now();
        loop {
            let said = well(&["logs", &self.0]);
            if said.contains(it_says) {
                return;
            }
            assert!(start.elapsed() < LONG, "it does not say {it_says}: {said}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// With which code it ended, and all it said.
    fn end(&self) -> (String, String) {
        let state = "{{.State.Status}} {{.State.ExitCode}}";
        let start = Instant::now();
        loop {
            let state = well(&["inspect", "--format", state, &self.0]);
            let said = well(&["logs", &self.0]);
            if let Some(code) = state.strip_prefix("exited ") {
                return (code.into(), said);
            }
            assert!(start.elapsed() < LONG, "it does not end: {said}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Alone {
    fn drop(&mut self) {
        docker(&["rm", "--force", &self.0]);
    }
}

/// A small disk, which is there as long as a container uses it.
struct SmallDisk(String);

impl SmallDisk {
    fn new(container: &Container) -> Self {
        let disk = Self(format!("{}-small", container.project));
        let how = format!("o=size=12m,mode=700,uid={ENGINE_USER},gid={ENGINE_USER}");
        let kind = [
            "--opt",
            "type=tmpfs",
            "--opt",
            "device=tmpfs",
            "--opt",
            &how,
        ];
        let create = ["volume", "create", &disk.0];
        well(&[&create[..], &kind].concat());
        disk
    }

    fn at(&self, path: &str) -> String {
        format!("{}:{path}", self.0)
    }
}

impl Drop for SmallDisk {
    fn drop(&mut self) {
        docker(&["volume", "rm", &self.0]);
    }
}

/// A network of Docker without a way out, which is there as long as a container uses it.
struct Network(String);

impl Network {
    fn new(container: &Container) -> Self {
        let network = Self(format!("{}-inside", container.project));
        well(&["network", "create", "--internal", &network.0]);
        network
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        docker(&["network", "rm", &self.0]);
    }
}

/// Docker takes them from the private ranges.
fn addresses(network: &str) -> String {
    let addresses = "{{(index .IPAM.Config 0).Subnet}}";
    well(&["network", "inspect", "--format", addresses, network])
}

/// Where the engine only knows its address there by its way to other networks.
fn in_a_data_centre_it_warns_of_its_own_network(container: &Container) {
    let list = format!("RUSTERISK_LOCAL_NETS={}", addresses("bridge"));
    let settings = [
        "RUSTERISK_ADDRESS=127.0.0.1",
        "RUSTERISK_LISTEN=0.0.0.0",
        "RUSTERISK_PLACE=cloud",
        &list,
    ];
    let mut how: Vec<&str> = settings.iter().flat_map(|it| ["--env", it]).collect();
    how.push("rusterisk-engine");
    let name = format!("{}-warned", container.project);
    let engine = Alone::run(name, "bridge", &how);
    engine.wait_until("RUSTERISK_LOCAL_NETS has the address of this machine");
}

fn in_a_data_centre_it_answers_only_networks_in_the_list(container: &Container) {
    let network = Network::new(container);
    // What a visitor in the same network has an answer to, and what the engine says meanwhile.
    let visit = |settings: &[&str]| {
        let site = format!("{}:/site.json:ro", container.site.file().display());
        let mut how = vec!["--volume", &site];
        let always = [
            "RUSTERISK_SITE_FILE=/site.json",
            "RUSTERISK_ADDRESS=127.0.0.1",
            "RUSTERISK_LISTEN=0.0.0.0",
        ];
        let settings = always.iter().chain(settings);
        how.extend(settings.flat_map(|it| ["--env", it]));
        how.push("rusterisk-engine");
        let name = format!("{}-visited", container.project);
        let engine = Alone::run(name, &network.0, &how);
        engine.wait_until("ready for calls");
        let address = "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}";
        let address = well(&["inspect", "--format", address, &engine.0]);
        let heard = run(&network.0, &[NODE, "node", "--eval", ASK, &address]);
        (heard, well(&["logs", &engine.0]))
    };
    let everything = "INVITE OPTIONS REGISTER";
    let no_way_in = "No desk phone can connect";
    let (heard, said) = visit(&[]);
    assert_eq!(heard, everything, "{said}");
    assert!(!said.contains(no_way_in), "{said}");
    let is_office = said.contains("place=Office local=[\"");
    assert!(is_office, "{said}");

    let (heard, said) = visit(&["RUSTERISK_PLACE=cloud"]);
    assert_eq!(heard, "nothing", "{said}");
    assert!(said.contains(no_way_in), "{said}");
    assert!(said.contains("place=Cloud local=[]"), "{said}");
    // It has heard the visitor all the same.
    let expected = "packets from a network where no phone may be";
    assert!(said.contains(expected), "{said}");

    // The second one has the office address, which it warns of.
    let own = addresses(&network.0);
    let list = format!("RUSTERISK_LOCAL_NETS={own}, 127.0.0.0/8");
    let (heard, said) = visit(&["RUSTERISK_PLACE=cloud", &list]);
    assert_eq!(heard, everything, "{said}");
    let own_address = "RUSTERISK_LOCAL_NETS has the address of this machine";
    assert!(said.contains(own_address), "{said}");
    let expected = format!("place=Cloud local=[\"{own}\", \"127.0.0.0/8\"]");
    assert!(said.contains(&expected), "{said}");
    assert!(!said.contains(no_way_in), "{said}");
}

/// The next start still has to know that nobody is to blame for the end of this one.
fn a_disk_that_others_have_filled_still_takes_what_matters(container: &Container) {
    let disk = SmallDisk::new(container);
    let volume = disk.at("/var/lib/engine");
    let how = ["--volume", &volume, "--env", "RUSTERISK_ADDRESS=127.0.0.1"];
    let engine = Alone::start(container, &how);
    engine.wait_until("ready for calls");
    let (name, volume) = (format!("{}-other", container.project), disk.at("/data"));
    let how = ["--volume", &volume, NODE, "node", "--eval", FILL];
    let other = Alone::run(name, "none", &how);
    other.wait_until("ENOSPC");

    well(&["stop", &engine.0]);
    let (code, said) = engine.end();
    let expected = "uses its reserve on the disk";
    assert!(code == "0" && said.contains(expected), "{code}: {said}");
    let record = well(&["exec", &other.0, "cat", "/data/starts.json"]);
    assert!(record.contains("\"at_risk\":false"), "{record}");
    // It knows which start of the machine this is, also in a container. Otherwise it would take a
    // power cut for a fault of its own.
    let machine = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    assert!(record.contains(machine.trim()), "{record}");
    let (is_there, _) = docker(&["exec", &other.0, "ls", "/data/reserve"]);
    assert!(!is_there);
}

#[test]
#[ignore = "needs Docker"]
fn the_container_can_do_no_more_than_it_has_to() {
    let container = Container::start();
    let name = container.name();

    // What the kernel says about the process.
    let pid = well(&["inspect", "--format", "{{.State.Pid}}", &name]);
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let value = |name: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(name));
        let words: Vec<_> = line.unwrap().split_whitespace().collect();
        words.join(" ")
    };
    let user = [ENGINE_USER.to_string().as_str(); 4].join(" ");
    assert_eq!((value("Uid:"), value("Gid:")), (user.clone(), user));
    for capabilities in ["CapInh:", "CapPrm:", "CapEff:", "CapBnd:", "CapAmb:"] {
        assert_eq!(value(capabilities), "0000000000000000", "{capabilities}");
    }
    let filters = (value("NoNewPrivs:"), value("Seccomp:"));
    assert_eq!(filters, ("1".into(), "2".into()));
    let group = fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
    let group = group.trim().strip_prefix("0::").unwrap();
    let limit = |name| fs::read_to_string(format!("/sys/fs/cgroup{group}/{name}")).unwrap();
    assert_eq!(limit("memory.max").trim(), MEMORY_BYTES.to_string());
    assert_eq!(limit("memory.swap.max").trim(), "0");
    assert_eq!(limit("pids.max").trim(), "64");

    let limits = fs::read_to_string(format!("/proc/{pid}/limits")).unwrap();
    let mut limits = limits.lines();
    let core = limits.find_map(|line| line.strip_prefix("Max core file size"));
    let core: Vec<_> = core.unwrap().split_whitespace().collect();
    assert_eq!(core, ["0", "0", "bytes"]);

    // Nothing can be written but the folder of the socket.
    let (is_well, said) = docker(&["cp", FILE, &format!("{name}:/new")]);
    assert!(!is_well && said.contains("read-only"), "{said}");

    // Phones reach it at the address of the office, and nobody at another one.
    let ports = well(&["port", &name]);
    assert_eq!(ports.lines().count(), 41, "{ports}");
    for port in ports.lines() {
        assert!(port.contains(&format!("/udp -> {HERE}:")), "{port}");
    }
    let mut phone = Phone::new("101", (HERE, PHONE_PORT).into());
    phone.sign_in();
    // A release does not know the numbers that make it fail on purpose. *995 is refused in any case,
    // so a test of `calls` looks closer.
    for number in ["*990", "*991", "*992", "*993", "*994", "*995"] {
        let call = phone.call(number);
        let refused = phone.expect("SIP/2.0 404");
        phone.accept_refusal(&call, &refused);
    }

    // Docker must not drop lines of the log, because it does not say so.
    let mode = "{{index .HostConfig.LogConfig.Config \"mode\"}}";
    let mode = well(&["inspect", "--format", mode, &name]);
    assert_ne!(mode, "non-blocking");

    // Without a network, there is no address that phones could be told. It waits for one. However
    // long that takes, it does not work until then.
    let alone = Alone::start(&container, &[]);
    alone.wait_until("RUSTERISK_ADDRESS");
    std::thread::sleep(LONG_ENOUGH + Duration::from_secs(2));
    let not_open = "process 1 has no exchange thread";
    let (works, said) = is_well(&alone.0);
    assert!(!works && said.contains(not_open), "{said}");
    assert_eq!(health(&alone.0), "starting");
    let start = Instant::now();
    well(&["network", "disconnect", "none", &alone.0]);
    well(&["network", "connect", "bridge", &alone.0]);
    // With another address, phones could sign in and would hear nothing. In all other tests of
    // whole calls, somebody tells the engine its address.
    let address = "{{.NetworkSettings.Networks.bridge.IPAddress}}";
    let address = well(&["inspect", "--format", address, &alone.0]);
    alone.wait_until(&format!("address={address}:5060"));
    alone.wait_until("ready for calls");
    let (works, said) = is_well(&alone.0);
    let too_new = "thread has been running for less than 10 seconds";
    assert!(!works && said.contains(too_new), "{said}");
    wait_until_healthy(&alone.0);
    // The kernel counts in hundredths of a second.
    let time = start.elapsed() + Duration::from_millis(10);
    assert!(time >= LONG_ENOUGH, "healthy after {time:?}");
    assert_eq!(is_well(&alone.0), (true, String::new()));
    drop(alone);

    // With another program as process 1, nobody can tell. That does not count as well.
    let how = ["--init", "--env", "RUSTERISK_ADDRESS=127.0.0.1"];
    let alone = Alone::start(&container, &how);
    alone.wait_until("ready for calls");
    let (works, said) = is_well(&alone.0);
    assert!(!works && said.contains(not_open), "{said}");
    drop(alone);

    // Only the engine can read what it keeps, and no other engine can use it.
    let in_volume = |command: &[&str]| {
        let volume = format!("{}_engine:/data:ro", container.project);
        let how = [&["--volume", &volume, NODE][..], command].concat();
        run("none", &how)
    };
    let stat = |path| in_volume(&["stat", "-c", "%u %a", path]);
    assert_eq!(stat("/data"), format!("{ENGINE_USER} 700"));
    assert_eq!(stat("/data/lock"), format!("{ENGINE_USER} 600"));
    let volume = format!("{}_engine:/var/lib/engine", container.project);
    let (code, said) = Alone::start(&container, &["--volume", &volume]).end();
    let expected = "another engine uses /var/lib/engine already";
    assert!(code == "3" && said.contains(expected), "{said}");

    a_disk_that_others_have_filled_still_takes_what_matters(&container);
    in_a_data_centre_it_answers_only_networks_in_the_list(&container);
    in_a_data_centre_it_warns_of_its_own_network(&container);

    // The server gets in, and nobody else, not even root or the engine's own user. Nobody can take
    // away the socket, and it needs no disk.
    let of_the_engine = format!("{ENGINE_USER} 755 {IN_MEMORY} EROFS");
    let hello = container.visit(SERVER_USER);
    let expected = format!("{of_the_engine} {{\"Hello\":");
    assert!(hello.starts_with(&expected), "{hello}");
    for other in [0, ENGINE_USER, PROXY_USER] {
        let said = container.visit(other);
        assert_eq!(said, format!("{of_the_engine} nothing"), "{other}");
    }

    // So it is process 1: compose.yaml has neither "init: true" nor "pid: host".
    wait_until_healthy(&name);

    // The next engine lets the server in as well. The journal goes on.
    container.compose(&["restart"]);
    let said = container.wait(2);
    phone.sign_in();
    assert_eq!(container.visit(SERVER_USER), hello);
    assert!(!said.contains("ERROR"), "{said}");
}
