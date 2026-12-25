//! The images of the front, seen from outside: what is in them, and that the program runs in
//! them as it is meant to run: as a user of its own, without rights, and with one folder that
//! it can write in.
//!
//! Needs Linux and Docker:
//! `cargo test --package front --test container -- --ignored`.

// Compiled where it can run, and nowhere else.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod support;

use std::{
    fs,
    net::{Ipv4Addr, SocketAddrV4},
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{Duration, Instant},
};

use front::limits::SETTLED;
use preface::Tls;

use crate::support::{
    Behind, Client, LONG, NAME, PHONES_NAME, Site, all_ended,
    image::{self, docker, well},
    until,
};

/// What a client says.
const ASKED: &[u8] = b"ASKED as a client would";
/// What the engine or the server says to that.
const ANSWERED: &[u8] = b"ANSWERED as the other side would";

/// The two that run: the user of each, and its port inside the container.
const BOTH: [(&str, u32, u16); 2] = [("phones", 10004, 5061), ("web", 10003, 8443)];

#[test]
#[ignore = "needs Docker"]
fn an_image_holds_the_program_and_nothing_else() {
    for (role, user, _) in BOTH {
        let image = image::image(role);
        let container = image::created(&image, "contents");
        let (_, entries) = image::contents(&container);
        well(&["rm", &container]);
        // Docker puts these into every container, and all of them are empty.
        let of_docker = |name: &str| {
            let top = name.split('/').next().unwrap();
            [".dockerenv", "dev", "etc", "proc", "sys"].contains(&top)
        };
        let (theirs, ours): (Vec<_>, Vec<_>) =
            entries.iter().partition(|entry| of_docker(&entry.name));
        assert!(theirs.iter().all(|entry| entry.bytes == 0), "{theirs:?}");
        // The program, and the folder for the one file that it writes, which is its own.
        let mut ours: Vec<_> = ours
            .iter()
            .map(|entry| (entry.name.as_str(), entry.owner, entry.bytes > 0))
            .collect();
        ours.sort();
        let expected = [
            ("problem/", (user, user), false),
            ("rusterisk-front", (0, 0), true),
        ];
        assert_eq!(ours, expected, "{role}");

        let format = "{{.Config.User}} {{json .Config.Entrypoint}}";
        let how = well(&["image", "inspect", "--format", format, &image]);
        assert_eq!(how, format!("{user}:{user} [\"/rusterisk-front\"]"));
        let format = "{{json .Config.Env}}";
        let told = well(&["image", "inspect", "--format", format, &image]);
        assert!(
            told.contains(&format!("\"RUSTERISK_FRONT={role}\"")),
            "{told}"
        );

        // Docker asks the program itself whether it is well: every second while it starts, for
        // up to a minute, and every half minute after that.
        let format = "{{json .Config.Healthcheck}}";
        let asks = well(&["image", "inspect", "--format", format, &image]);
        for part in [
            "\"Test\":[\"CMD\",\"/rusterisk-front\",\"healthcheck\"]",
            "\"Interval\":30000000000",
            "\"Timeout\":5000000000",
            "\"StartPeriod\":60000000000",
            "\"StartInterval\":1000000000",
        ] {
            assert!(asks.contains(part), "{part} is not in {asks}");
        }
    }
}

/// A container of the front, with a volume for the one file that it writes. Both have names of
/// their own, so that they touch nothing that was there before, and both are removed again.
struct Container {
    name: String,
    volume: String,
}

impl Container {
    /// Started as it is meant to run. Its certificates and the socket behind it are those of
    /// the site.
    fn start(role: &str, port: u16, site: &Site) -> Self {
        let image = image::image(role);
        let name = format!("{image}-{}", std::process::id());
        let container = Self {
            volume: format!("{name}-problem"),
            name,
        };
        let tls = site.file("current.pem");
        let tls = tls.parent().unwrap().to_str().unwrap();
        let socket = site.socket();
        let socket = socket.to_str().unwrap();
        // The front is another user than whoever runs this test.
        fs::set_permissions(socket, fs::Permissions::from_mode(0o666)).unwrap();
        well(&[
            "run",
            "--detach",
            "--name",
            &container.name,
            "--read-only",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--memory",
            "128m",
            "--cpus",
            "1",
            "--ulimit",
            "core=0",
            "--publish",
            &format!("127.0.0.1::{port}"),
            "--env",
            &format!("RUSTERISK_NAME={NAME}"),
            "--env",
            &format!("RUSTERISK_PHONES_NAME={PHONES_NAME}"),
            "--mount",
            &format!("type=bind,src={tls},dst=/tls,readonly"),
            "--mount",
            &format!("type=bind,src={socket},dst=/run/{role}/{role}.sock"),
            "--mount",
            &format!("type=volume,src={},dst=/problem", container.volume),
            &image,
        ]);
        container
    }

    fn said(&self) -> String {
        well(&["logs", &self.name])
    }

    /// Where its port is on this machine, once it is ready.
    fn ready(&self, role: &str, port: u16) -> SocketAddrV4 {
        let it_says = format!("ready as {role} on 0.0.0.0:{port}");
        let start = Instant::now();
        while !self.said().contains(&it_says) {
            assert!(start.elapsed() < LONG, "{}", self.said());
            std::thread::sleep(Duration::from_millis(20));
        }
        let at = well(&["port", &self.name, &format!("{port}/tcp")]);
        at.lines().next().unwrap().parse().unwrap()
    }

    /// What Docker says about it: `starting`, `healthy` or `unhealthy`.
    fn health(&self) -> String {
        let format = "{{.State.Health.Status}}";
        well(&["inspect", "--format", format, &self.name])
    }

    /// What the kernel says about the program in it.
    fn status(&self) -> String {
        let id = well(&["inspect", "--format", "{{.State.Pid}}", &self.name]);
        fs::read_to_string(format!("/proc/{id}/status")).unwrap()
    }

    /// A file of it, copied out. Nothing if it is not there.
    fn file(&self, path: &str, to: &Path) -> Option<Vec<u8>> {
        let from = format!("{}:{path}", self.name);
        let (is_there, _) = docker(&["cp", &from, to.to_str().unwrap()]);
        is_there.then(|| fs::read(to).unwrap())
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        docker(&["rm", "--force", &self.name]);
        docker(&["volume", "rm", &self.volume]);
    }
}

#[test]
#[ignore = "needs Docker"]
fn it_runs_without_rights_and_passes_clients_on() {
    for (role, user, port) in BOTH {
        let site = Site::new(role);
        let behind = Behind::new(&site);
        let before = Instant::now();
        let container = Container::start(role, port, &site);
        let at = container.ready(role, port);
        assert_eq!(container.health(), "starting");

        // It is the user of its image, and has no rights that a program could use.
        let status = container.status();
        let line = |name: &str| {
            let found = status.lines().find_map(|line| line.strip_prefix(name));
            let words: Vec<&str> = found.unwrap().split_whitespace().collect();
            words.join(" ")
        };
        assert_eq!(line("Uid:"), format!("{user} {user} {user} {user}"));
        assert_eq!(line("Gid:"), format!("{user} {user} {user} {user}"));
        for rights in ["CapInh:", "CapPrm:", "CapEff:", "CapBnd:", "CapAmb:"] {
            assert_eq!(line(rights), "0000000000000000", "{rights}");
        }
        assert_eq!(line("NoNewPrivs:"), "1");

        // Docker asks it every second whether it is well. The answer is yes when it has run
        // for a while, and not before. Nothing of the question gets behind the front or into
        // its log.
        let waiting = Instant::now();
        loop {
            let health = container.health();
            if health == "healthy" {
                break;
            }
            let said = container.said();
            assert!(waiting.elapsed() < 3 * SETTLED, "{health}: {said}");
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(before.elapsed() >= SETTLED, "{:?}", before.elapsed());
        assert!(behind.gets_nothing(Duration::from_millis(100)));
        let said = container.said();
        assert!(all_ended(&said).is_empty(), "{said}");

        // A client from outside reaches the engine or the server through it, and back.
        let mut client = Client::of(&site);
        client.from = Ipv4Addr::LOCALHOST;
        let mut client = client.connect(at);
        client.send(ASKED);
        let mut passed = behind.next();
        assert_eq!(passed.first.tls, Tls::V1_3);
        let from = passed.first.client;
        assert!(!from.ip().is_unspecified() && from.port() != 0, "{from}");
        eprintln!("{role}: in its container the front sees a client of this machine as {from}");
        assert_eq!(passed.receive(ASKED.len()), ASKED);
        passed.send(ANSWERED);
        assert_eq!(client.receive(ANSWERED.len()), ANSWERED);

        // It has written its one file, into a volume that took over the owner of its folder.
        let copy = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("problem-of-{role}"));
        let written = until("the front writes about its certificate", || {
            container.file("/problem/problem", &copy)
        });
        let problems = preface::problem::read(&written).unwrap();
        assert!(problems.ends.is_some() && problems.no_certificate.is_none());

        // It ends when Docker asks it to, and does not have to be killed.
        let asked = Instant::now();
        well(&["stop", "-t", "5", &container.name]);
        assert!(asked.elapsed() < Duration::from_secs(3));
        let format = "{{.State.ExitCode}} {{.State.OOMKilled}}";
        let ended = well(&["inspect", "--format", format, &container.name]);
        assert_eq!(ended, "0 false");
        let said = container.said();
        assert!(
            said.contains("ends, and so do the connections that were open: 1"),
            "{said}"
        );
        // As it is installed, it has no setting that is only for tests. And Docker has not
        // asked it more often than a front takes for the question.
        assert!(said.contains(" reads its certificates, and"), "{said}");
        assert!(!said.contains(" only for tests"), "{said}");
        assert!(!said.contains(" from 127.0.0.1"), "{said}");
    }
}
