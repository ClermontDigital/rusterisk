//! The limits that the front is held to: how large it is, how much memory it takes for itself,
//! and how long clients wait for it. A build fails when one of them is missed.
//!
//! They hold for the program as it is in the image. So this needs Linux and Docker, and nothing
//! else that runs meanwhile:
//! `cargo test --package front --test limits -- --ignored --test-threads 1 --nocapture`.
//!
//! How much code it has is counted with the other tests, because that needs neither.

// Compiled where it can run, and nowhere else.
#![cfg(target_os = "linux")]
// Tests have addresses of this machine, and no names.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::disallowed_methods
)]

mod support;

use std::{
    fs, hint,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Barrier, OnceLock},
    thread,
    time::{Duration, Instant},
};

use front::limits::{HANDSHAKE_BYTES, LEAVERS, PHONES, STORE, UNFINISHED, WEB};
use rustix::{net::sockopt, process::Signal};
use rustls::{
    ClientConfig,
    version::{TLS12, TLS13},
};

use crate::support::{
    Behind, Client, Kept, LONG, Passed, Running, Site, Tried, address, image, long_hello,
    many_files, much, pour, tcp, until,
};

/// What a client says.
const ASKED: &[u8] = b"ASKED as a client would";
/// What the engine or the server says to that.
const ANSWERED: &[u8] = b"ANSWERED as the other side would";

/// What was measured is from the machines on which GitHub runs these tests, in December 2026.
/// Where a limit is one and a half times that, it is the largest of eight runs. What hardly
/// differs from one run to the next, as the lines and the memory, has a fifth more than the
/// most of 22 runs, so that it cannot grow by half before anybody decides.
///
/// The program, and an image with nothing in it but the program. Measured were 4,772,864 and
/// 4,781,056 bytes. A fifth more would be more than was planned, so these two stay as they
/// were planned.
const PROGRAM_BYTES: u64 = 5_000_000;
const IMAGE_BYTES: usize = 6_000_000;
/// Its own code without the tests, in lines that are neither empty nor a comment. A fifth more
/// than 2,839.
const LINES: usize = 3_406;
/// Memory of its own in kilobytes: with nobody there, with 100 clients, and with every place
/// taken. A fifth more than 428, 1,860 and 9,844 for desk phones, and 412, 1,848 and 7,296 for
/// pages.
const PHONES_MEMORY: [usize; 3] = [513, 2_232, 11_812];
const WEB_MEMORY: [usize; 3] = [494, 2_217, 8_755];
/// Every place taken, as much waiting on each connection as fits, and nobody reads: its own
/// memory and what the kernel holds for its connections, in kilobytes. For desk phones, and for
/// pages.
///
/// It has four parts: the front's own memory, what the kernel holds for the clients, what is on
/// the way behind the front, and what is on the way back. In 22 runs they were at most 21,100
/// and 16,176 and twice 8,550 for desk phones, and 54,348 together. For pages they were at most
/// 13,720 and 19,312 and 4,864 and 17,024, and 54,920 together. The limit for desk phones is
/// 66 MB, which was a fifth more than the most when it was set. For pages it is what was
/// planned, 60 MB.
///
/// The front asks the kernel for half of what it is to hold, because Linux keeps about twice
/// what it is asked for, and then somewhat more for its own bookkeeping. Of its own, a full
/// connection takes about 48 KB and not 32: `rustls` keeps the bytes that it has read beside
/// the piece that it has made of them.
const NOBODY_READS: (usize, usize) = (66 * 1024, 60 * 1024);
/// And each of the four parts by itself, a fifth more than the most that was measured, so that
/// none of them grows in the room that the others leave.
const PHONES_PARTS: [usize; 4] = [25_320, 19_411, 10_260, 10_260];
const WEB_PARTS: [usize; 4] = [16_464, 23_174, 5_836, 20_428];
/// What 100,000 connections may leave behind, in kilobytes. One and a half times 116, which was
/// the most in the first runs. Since then it was 108 to 124.
const LEFT_BEHIND: usize = 174;

/// What a thousand clients that never read may leave behind, in kilobytes: in the front, and in
/// the kernel for its clients. It is far less than the kernel would hold for a few of them, if
/// it kept anything of a connection that the front has let go of.
const LEFT_BY_WHO_NEVER_READS: usize = 2 * 1024;

/// The times. The same program is up to five times as fast on one of these machines as on
/// another, and they are shared with others. A limit must not be missed for that alone. So each
/// time may be three times what the slowest of twenty runs took. A fault that costs ten times
/// as much is still noticed, on all but the fastest of them. What a message takes is held to
/// what was planned, and against the same machine as well.
///
/// From the start of the program until its first client is passed on. It took 27 to 90 ms,
/// most of which the source of random numbers takes to be made ready.
const READY: Duration = Duration::from_millis(300);
/// From a kill until the next client is passed on, by a front that is started at once. It took
/// 28 to 51 ms.
const BACK: Duration = Duration::from_millis(160);
/// Until 64 clients that come at once from one address are all passed on. It took 13 to 51 ms.
const CROWD: Duration = Duration::from_millis(160);
/// How long a message is on its way through the front: for half of them, and for 999 of 1,000.
/// These two are the numbers that were planned, and every run has kept them. Half of them took
/// 7 to 41 microseconds. 999 of 1,000 took 0.02 to 1.11 ms, by what else the machine had to do
/// in that moment. So that number is held by the best of up to three passes: a fault of the
/// front is in every pass, and a neighbour on the machine is not.
const ADDED: (Duration, Duration) = (Duration::from_micros(100), Duration::from_micros(2_000));
const PASSES: u32 = 3;
/// And how many times as long as on the same machine without the front. That way has the same
/// kinds of sockets, and a thread between them that only copies. Both ways are measured in ten
/// turns, one after the other, and of each the least of the ten middle values counts: a fault
/// of the front is in every turn, and what else the machine does is not. It was 1.00 to 2.29
/// times as long in twenty runs, and this is one and a half times the most.
const ADDED_TIMES: f64 = 3.44;
/// A handshake as a client sees it, for half of them. No number was planned for it. It took
/// 0.67 to 1.47 ms.
const HANDSHAKE: Duration = Duration::from_micros(4_500);

/// From the end of a handshake until the first words of the client are behind the front, for
/// half of them. No number was planned for this either. It took 0.04 to 0.18 ms. Without the
/// front's care a client that sends one piece at a time waits 40 ms here.
const FIRST_WORDS: Duration = Duration::from_micros(550);

/// The program as it is in the image.
fn program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(image::program)
}

fn started(site: &Site) -> Running {
    Running::start_with(&mut site.command_of(program()))
}

/// How much memory of its own a front has now, in kilobytes: what it has asked for. Not its
/// code, and not what the kernel keeps for its sockets.
fn own_memory(front: &Running) -> usize {
    let status = fs::read_to_string(format!("/proc/{}/status", front.id())).unwrap();
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:"));
    let kilobytes = line.unwrap().trim().strip_suffix("kB").unwrap();
    kilobytes.trim().parse().unwrap()
}

/// The one in the middle, and the one that 999 of 1,000 stay below.
fn middle_and_most(times: &mut [Duration]) -> (Duration, Duration) {
    times.sort();
    (times[times.len() / 2], times[times.len() * 999 / 1000])
}

#[test]
#[ignore = "needs Docker"]
fn the_program_and_its_images_are_small() {
    let program = fs::metadata(program()).unwrap().len();
    eprintln!("the program has {program} bytes");
    assert!(program <= PROGRAM_BYTES);
    for role in ["phones", "web"] {
        let container = image::created(&image::image(role), "size");
        let (bytes, _) = image::contents(&container);
        image::well(&["rm", &container]);
        eprintln!("{role}: everything in the image has {bytes} bytes");
        assert!(bytes <= IMAGE_BYTES);
    }
}

/// The front is the first thing that a stranger reaches, so there is not much of it.
#[test]
fn its_code_is_not_much() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut lines = 0;
    for file in fs::read_dir(folder).unwrap() {
        let text = fs::read_to_string(file.unwrap().path()).unwrap();
        // The tests of a file, and what only they use, come last in it.
        let tests = ["\n#[cfg(test)]\nmod ", "\n#[cfg(test)]\npub mod "];
        let end = tests.iter().filter_map(|mark| text.find(*mark)).min();
        let code = &text[..end.unwrap_or(text.len())];
        let counted = code
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//"));
        lines += counted.count();
    }
    eprintln!("its own code has {lines} lines");
    assert!(lines <= LINES, "{lines} lines");
}

#[test]
#[ignore = "needs Docker"]
fn it_is_ready_soon_after_its_start() {
    for role in ["phones", "web"] {
        let site = Site::new(role);
        let behind = Behind::new(&site);
        let client = Client::of(&site);
        let config = client.config();
        let mut times = Vec::new();
        for _ in 0..10 {
            let start = Instant::now();
            let front = started(&site);
            let mut first = client.try_with(Arc::clone(&config), front.at);
            assert!(first.failed.is_none(), "{:?}", first.failed);
            first.send(ASKED);
            assert_eq!(behind.next().receive(ASKED.len()), ASKED);
            times.push(start.elapsed());
            let (well, said) = front.stop();
            assert!(well, "{said}");
        }
        times.sort();
        let (least, most) = (times[0], times[times.len() - 1]);
        eprintln!("{role}: its first client is passed on {least:?} to {most:?} after its start");
        assert!(most <= READY);
    }
}

#[test]
#[ignore = "needs Docker"]
fn a_handshake_is_quick() {
    many_files();
    for (role, version) in [("phones", &TLS13), ("phones", &TLS12), ("web", &TLS13)] {
        let site = Site::new(role);
        let _kept = Behind::new(&site).takes_all();
        let front = started(&site);
        let mut client = Client::of(&site);
        client.versions = vec![version];
        let config = client.config();
        let mut times: Vec<Duration> = (0..200)
            .map(|number| {
                client.from = address(1 + number / 50);
                let start = Instant::now();
                let tried = client.try_with(Arc::clone(&config), front.at);
                let time = start.elapsed();
                assert!(tried.failed.is_none(), "{:?}", tried.failed);
                time
            })
            .collect();
        let first = times[0];
        let (middle, most) = middle_and_most(&mut times);
        let version = version.version;
        eprintln!(
            "{role} with {version:?}: a handshake takes {middle:?}, and at most {most:?}. The \
             first one after the start took {first:?}"
        );
        assert!(middle <= HANDSHAKE);
    }
}

#[test]
#[ignore = "needs Docker"]
fn the_first_words_of_a_client_do_not_wait() {
    many_files();
    for (role, version) in [("phones", &TLS13), ("phones", &TLS12), ("web", &TLS13)] {
        let site = Site::new(role);
        let behind = Behind::new(&site);
        let front = started(&site);
        let mut client = Client::of(&site);
        client.versions = vec![version];
        let config = client.config();
        let mut times: Vec<Duration> = (0..200)
            .map(|number| {
                client.from = address(1 + number / 50);
                let mut tried = client.try_with(Arc::clone(&config), front.at);
                assert!(tried.failed.is_none(), "{:?}", tried.failed);
                // As a phone does that has just connected, and has not asked the kernel to
                // send every piece at once.
                let start = Instant::now();
                tried.send(ASKED);
                let mut passed = behind.next_at_once();
                assert_eq!(passed.receive(ASKED.len()), ASKED);
                start.elapsed()
            })
            .collect();
        let (middle, most) = middle_and_most(&mut times);
        let version = version.version;
        eprintln!(
            "{role} with {version:?}: the first words of a client are behind the front after \
             {middle:?}, and at most {most:?}"
        );
        assert!(middle <= FIRST_WORDS);
    }
}

#[test]
#[ignore = "needs Docker"]
fn clients_that_come_at_once_from_one_address_are_all_served() {
    many_files();
    for role in ["phones", "web"] {
        let site = Site::new(role);
        let kept = Behind::new(&site).takes_all();
        let front = started(&site);
        let client = Client::of(&site);
        let config = client.config();
        // As many as one address has in store.
        let all = usize::try_from(STORE).unwrap();
        let go = Barrier::new(all + 1);
        let took = thread::scope(|scope| {
            let coming: Vec<_> = (0..all)
                .map(|_| {
                    scope.spawn(|| {
                        go.wait();
                        let mut tried = client.try_with(Arc::clone(&config), front.at);
                        assert!(tried.failed.is_none(), "{:?}", tried.failed);
                        tried.send(ASKED);
                        tried
                    })
                })
                .collect();
            go.wait();
            let start = Instant::now();
            let mut clients: Vec<Tried> =
                coming.into_iter().map(|one| one.join().unwrap()).collect();
            until("all of them are passed on", || {
                (kept.count() == all).then_some(())
            });
            let took = start.elapsed();
            // Each of them is heard and answered, and none was sent away.
            let mut behind: Vec<Passed> = clients.iter().map(|one| kept.take(one.local)).collect();
            for (one, behind) in clients.iter_mut().zip(&mut behind) {
                assert_eq!(behind.receive(ASKED.len()), ASKED);
                behind.send(ANSWERED);
                assert_eq!(one.receive(ANSWERED.len()), ANSWERED);
            }
            assert!(front.all_ended().is_empty(), "{:?}", front.all_ended());
            took
        });
        eprintln!("{role}: {all} clients at once from one address are passed on after {took:?}");
        assert!(took <= CROWD);
    }
}

/// So many more clients, each of which has said something and has heard something.
fn more(
    clients: &mut Vec<(Tried, Passed)>,
    count: usize,
    client: &Client,
    config: &Arc<ClientConfig>,
    front: &Running,
    kept: &Kept,
) {
    for _ in 0..count {
        // From many addresses, because each has only so many handshakes in store.
        let mut client = client.clone();
        client.from = address(1 + u16::try_from(clients.len() / 40).unwrap());
        let mut tried = client.try_with(Arc::clone(config), front.at);
        assert!(tried.failed.is_none(), "{:?}", tried.failed);
        tried.send(ASKED);
        let mut behind = kept.take(tried.local);
        assert_eq!(behind.receive(ASKED.len()), ASKED);
        behind.send(ANSWERED);
        assert_eq!(tried.receive(ANSWERED.len()), ANSWERED);
        clients.push((tried, behind));
    }
}

#[test]
#[ignore = "needs Docker"]
fn its_own_memory_stays_small() {
    many_files();
    let both = [("phones", PHONES, PHONES_MEMORY), ("web", WEB, WEB_MEMORY)];
    for (role, numbers, most) in both {
        let site = Site::new(role);
        let kept = Behind::new(&site).takes_all();
        let front = started(&site);
        let client = Client::of(&site);
        let config = client.config();
        // It has looked at its certificates a few times by then.
        thread::sleep(Duration::from_secs(3));
        let empty = own_memory(&front);

        let mut clients = Vec::new();
        more(&mut clients, 100, &client, &config, &front, &kept);
        thread::sleep(Duration::from_secs(1));
        let hundred = own_memory(&front);

        // Every place behind the handshake. And every place before it, each with nearly as much
        // as a handshake may have.
        let places = numbers.places;
        more(&mut clients, places - 100, &client, &config, &front, &kept);
        let nearly_all = long_hello(HANDSHAKE_BYTES - 1024);
        let unfinished: Vec<TcpStream> = (0..UNFINISHED)
            .map(|number| {
                let from = address(200 + u16::try_from(number / 40).unwrap());
                let mut unfinished = tcp(from, front.at, None);
                unfinished.write_all(&nearly_all).unwrap();
                unfinished
            })
            .collect();
        thread::sleep(Duration::from_secs(1));
        let full = own_memory(&front);
        // All of them were there then: nobody had been closed, and nobody had to go.
        assert!(front.all_ended().is_empty(), "{:?}", front.all_ended());
        assert_eq!((clients.len(), unfinished.len()), (places, UNFINISHED));

        eprintln!(
            "{role}: {empty} KB of its own with nobody there, {hundred} KB with 100 clients, \
             {full} KB with {places} clients and {UNFINISHED} more that have not finished"
        );
        assert!(empty <= most[0] && hundred <= most[1] && full <= most[2]);
    }
}

/// What `ss` says about sockets, one line for each.
fn sockets(which: &[&str]) -> Vec<String> {
    let said = Command::new("ss")
        .args(["--no-header", "--oneline", "--numeric", "--memory"])
        .args(which)
        .output()
        .unwrap();
    assert!(said.status.success(), "{said:?}");
    let said = String::from_utf8(said.stdout).unwrap();
    said.lines().map(str::to_owned).collect()
}

/// What the kernel holds for a socket, in bytes, from its line: what has come and waits to be
/// read (`r`), what is set aside for it (`f`), and what waits to go (`w`). For a socket between
/// two programs of one machine it is what was sent and not read yet (`t`).
fn held(line: &str) -> [usize; 4] {
    let memory = line.split_once("skmem:(").unwrap().1;
    let memory = memory.split_once(')').unwrap().0;
    // `rb` and `tb` begin alike, and are the sizes that were set.
    let number = |name: &str| {
        let found = memory
            .split(',')
            .find_map(|field| field.strip_prefix(name)?.parse::<usize>().ok());
        found.unwrap()
    };
    [number("r"), number("f"), number("w"), number("t")]
}

/// What the kernel holds for the connections of clients to a front, in bytes. And how many
/// there are.
fn held_for_clients(front: &Running) -> (usize, usize) {
    let lines = sockets(&["--tcp", "src", &front.at.to_string()]);
    let all = lines.iter().map(|line| held(line));
    let bytes = all.map(|[came, aside, goes, _]| came + aside + goes).sum();
    (bytes, lines.len())
}

/// What the kernel holds between a front and whoever is behind it, in bytes: on the way there,
/// and on the way back. And how many connections there are.
fn held_behind(site: &Site) -> (usize, usize, usize) {
    let lines = sockets(&["--unix"]);
    let lines: Vec<Vec<&str>> = lines
        .iter()
        .map(|line| line.split_whitespace().collect())
        .collect();
    // A socket has a number, and names that of the other end. The ends behind the front are
    // known by the path at which they were taken.
    let path = site.socket();
    let path = path.to_str().unwrap();
    let behind = lines.iter().filter(|line| line.get(4) == Some(&path));
    let (mut there, mut back, mut ends) = (0, 0, 0);
    for end in behind {
        back += held(&end.join(" "))[3];
        let other = lines.iter().find(|line| line.get(5) == end.get(7));
        there += held(&other.unwrap().join(" "))[3];
        ends += 1;
    }
    (there, back, ends)
}

#[test]
#[ignore = "needs Docker"]
fn what_waits_when_nobody_reads_is_not_much() {
    many_files();
    let both = [
        ("phones", PHONES, NOBODY_READS.0, PHONES_PARTS),
        ("web", WEB, NOBODY_READS.1, WEB_PARTS),
    ];
    let mut too_much = Vec::new();
    for (role, numbers, most, most_of_each) in both {
        let site = Site::new(role);
        let kept = Behind::new(&site).takes_all();
        let front = started(&site);
        let mut client = Client::of(&site);
        // What the test itself keeps is small as well.
        client.keeps = Some(16 * 1024);
        let config = client.config();
        let places = numbers.places;
        let mut clients = Vec::new();
        more(&mut clients, places, &client, &config, &front, &kept);

        // Both sides of every connection send for as long as anything is taken, and nobody
        // reads. The engine and the server set the size of their end as the front sets its own.
        for (tried, behind) in &mut clients {
            tried.tls.sock.set_nonblocking(true).unwrap();
            behind.stream.set_nonblocking(true).unwrap();
            sockopt::set_socket_send_buffer_size(&behind.stream, numbers.kernel_out).unwrap();
        }
        // The clients first. What they send waits for as long as the connection is there.
        let (mut up, mut down, mut quiet) = (0, 0, 0);
        while quiet < 3 {
            let before = up;
            for (tried, _) in &mut clients {
                up += pour(&mut tried.tls);
            }
            quiet = if up == before { quiet + 1 } else { 0 };
            thread::sleep(Duration::from_millis(200));
        }
        // What is sent to them comes last, because a piece waits only so long for a desk
        // phone: until nothing more is taken, and on a machine that is slow for four seconds.
        // Then it is what was sent by then that is measured, which is less, and no piece has
        // waited too long.
        let began = Instant::now();
        quiet = 0;
        while quiet < 3 && began.elapsed() < Duration::from_secs(4) {
            let before = down;
            for (_, behind) in &mut clients {
                down += pour(&mut behind.stream);
            }
            quiet = if down == before { quiet + 1 } else { 0 };
            thread::sleep(Duration::from_millis(200));
        }
        // Which of the two it was, for whoever reads the numbers.
        let ended_by = if quiet < 3 {
            "for four seconds, which is less than is taken"
        } else {
            "until no more was taken"
        };
        // And every place before the end of a handshake, each with nearly as much as a
        // handshake may have. They come at the very end, because a handshake has only so
        // long as well.
        let nearly_all = long_hello(HANDSHAKE_BYTES - 1024);
        let unfinished: Vec<TcpStream> = (0..UNFINISHED)
            .map(|number| {
                let from = address(200 + u16::try_from(number / 40).unwrap());
                let mut unfinished = tcp(from, front.at, None);
                unfinished.write_all(&nearly_all).unwrap();
                unfinished
            })
            .collect();
        // Until the front has taken what they sent.
        thread::sleep(Duration::from_millis(500));

        let own = own_memory(&front);
        let (for_clients, connections) = held_for_clients(&front);
        let (there, back, behind) = held_behind(&site);
        let after = began.elapsed();
        // All of them were there then: nobody had been closed, and nobody had to go. If the
        // machine was so slow that a piece or a handshake had no time left, this says how
        // long it took.
        assert!(
            front.all_ended().is_empty(),
            "after {after:?}: {:?}",
            front.all_ended()
        );
        assert_eq!((connections, behind), (places + unfinished.len(), places));
        let kernel = (for_clients + there + back) / 1024;
        let (for_clients, there, back) = (for_clients / 1024, there / 1024, back / 1024);
        eprintln!(
            "{role}: with {places} clients that sent {up} bytes and were sent {down} \
             {ended_by}, and nobody reads: {own} KB of its own. The kernel holds {for_clients} KB for the clients, \
             {there} KB on the way behind the front and {back} KB on the way back. That was \
             {after:?} after the first of them was sent something"
        );
        // All are measured before any can fail.
        if own + kernel > most {
            too_much.push(format!("{role}: {} KB", own + kernel));
        }
        let names = [
            "of its own",
            "for the clients",
            "behind the front",
            "on the way back",
        ];
        let parts = [own, for_clients, there, back];
        for ((name, part), most) in names.into_iter().zip(parts).zip(most_of_each) {
            if part > most {
                too_much.push(format!("{role}: {part} KB {name}"));
            }
        }
    }
    assert!(too_much.is_empty(), "{too_much:?}");
}

/// The connections of clients to a front, as the kernel has them: how many are open, how many
/// are not open any more and still have bytes that wait to go, and how much the kernel holds
/// for all of them, in bytes.
fn kernel_has(front: &Running) -> (usize, usize, usize) {
    let lines = sockets(&["--tcp", "src", &front.at.to_string()]);
    let open = lines.iter().filter(|line| line.contains("ESTAB")).count();
    // Of one that is over for the kernel as well, `ss` knows no memory.
    let with_memory = lines.iter().filter(|line| line.contains("skmem:("));
    let all: Vec<(bool, [usize; 4])> = with_memory
        .map(|line| (line.contains("ESTAB"), held(line)))
        .collect();
    let waits = |(is_open, [_, _, goes, _]): &&(bool, [usize; 4])| !is_open && *goes > 0;
    let ended = all.iter().filter(waits).count();
    let bytes = all
        .iter()
        .map(|(_, [came, aside, goes, _])| came + aside + goes);
    (open, ended, bytes.sum())
}

/// What the front has ended does not live on in the kernel. A thousand clients ask, are sent
/// an answer, and never read it: half of them more than the kernel takes, half of them little
/// enough for the kernel and too much for the client. Whoever is behind the front ends each
/// connection. A phone says nothing more, because the kernel would let go by itself of a
/// connection that still hears something after its end. A browser ends as well, because for
/// pages the place lasts until it does. Of those that the front could tell the end, only so
/// many are kept at a time, each for a moment. Of the others nothing is kept at all.
#[test]
#[ignore = "needs Docker"]
fn what_the_front_has_ended_does_not_live_on_in_the_kernel() {
    many_files();
    // What fits into the kernel on the way to a client that takes next to nothing.
    let both = [("phones", 6 * 1024), ("web", 16 * 1024)];
    let mut too_much = Vec::new();
    for (role, fits) in both {
        let site = Site::new(role);
        let kept = Behind::new(&site).takes_all();
        let front = started(&site);
        let mut client = Client::of(&site);
        // The kernel takes very little for these clients.
        client.keeps = Some(2 * 1024);
        let config = client.config();
        // It has looked at its certificates a few times by then.
        thread::sleep(Duration::from_secs(3));
        let before = own_memory(&front) + kernel_has(&front).2 / 1024;

        let answer = much(fits);
        let mut clients = Vec::new();
        let mut most = 0;
        for number in 0..1000_usize {
            // From many addresses, because each has only so many handshakes in store.
            client.from = address(1 + u16::try_from(number / 40).unwrap());
            let mut tried = client.try_with(Arc::clone(&config), front.at);
            assert!(tried.failed.is_none(), "{:?}", tried.failed);
            tried.send(ASKED);
            let mut behind = kept.take(tried.local);
            assert_eq!(behind.receive(ASKED.len()), ASKED);
            if number % 2 == 0 {
                behind.stream.set_nonblocking(true).unwrap();
                pour(&mut behind.stream);
            } else {
                behind.send(&answer);
            }
            drop(behind);
            if role == "web" {
                // The answer goes on first. If the end of the browser were there before it, the
                // front would drop the answer, and nothing of this connection would wait.
                thread::sleep(Duration::from_millis(2));
                tried.end();
            }
            // It stays as it is until the test is over, and nothing is ever read.
            clients.push(tried);

            if number % 50 == 49 {
                until("the front has ended them", || {
                    (kernel_has(&front).0 == 0).then_some(())
                });
                thread::sleep(Duration::from_millis(200));
                most = most.max(kernel_has(&front).1);
            }
        }
        thread::sleep(Duration::from_secs(3));
        let still = kernel_has(&front).1;
        until(
            "the kernel has let go of all that the front has ended",
            || (kernel_has(&front).1 == 0).then_some(()),
        );
        let after = own_memory(&front) + kernel_has(&front).2 / 1024;
        eprintln!(
            "{role}: a thousand clients that never read. Of those that the front had ended, at \
             most {most} still had bytes waiting at one time, and {still} three seconds after \
             the last. With the kernel's part for clients it had {before} KB of its own before \
             them and {after} KB after them"
        );
        // All are measured before any can fail.
        if most > LEAVERS || still > LEAVERS {
            too_much.push(format!(
                "{role}: {most} at one time, {still} after three seconds"
            ));
        }
        // Half of them could be told the end, so some of those were there each time.
        if most == 0 {
            too_much.push(format!("{role}: none was kept for a moment"));
        }
        if after > before + LEFT_BY_WHO_NEVER_READS {
            too_much.push(format!("{role}: {before} KB before and {after} KB after"));
        }
    }
    assert!(too_much.is_empty(), "{too_much:?}");
}

/// Reads until all of it is there, and looks again and again without waiting, so that no time
/// passes between its arrival and the look.
fn look_until_all(from: &mut impl Read, into: &mut [u8]) {
    let start = Instant::now();
    let mut have = 0;
    while have < into.len() {
        match from.read(&mut into[have..]) {
            Ok(0) => panic!("it ended"),
            Ok(some) => have += some,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                assert!(start.elapsed() < LONG, "nothing comes");
                hint::spin_loop();
            }
            Err(error) => panic!("{error}"),
        }
    }
}

/// A thread that copies what comes from one side to the other, until one of them has gone.
fn copy(mut from: impl Read + Send + 'static, mut to: impl Write + Send + 'static) {
    thread::spawn(move || {
        let mut piece = [0; 4096];
        while let Ok(some @ 1..) = from.read(&mut piece) {
            if to.write_all(&piece[..some]).is_err() {
                break;
            }
        }
    });
}

/// A way like the one through the front, but without it: a TCP connection of this machine, a
/// Unix socket, and between them two threads that do nothing but copy. What a message takes
/// here says how fast this machine is at this moment.
fn plain_way() -> (TcpStream, UnixStream) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (inner, _) = listener.accept().unwrap();
    let (near, far) = UnixStream::pair().unwrap();
    client.set_nodelay(true).unwrap();
    inner.set_nodelay(true).unwrap();
    copy(inner.try_clone().unwrap(), near.try_clone().unwrap());
    copy(near, inner);
    client.set_nonblocking(true).unwrap();
    far.set_nonblocking(true).unwrap();
    (client, far)
}

/// What the turns of one pass have found for one way of a message.
#[derive(Default)]
struct Turns {
    /// Every time that was measured.
    all: Vec<Duration>,
    /// The middle value of each turn.
    middles: Vec<Duration>,
}

impl Turns {
    fn add(&mut self, mut turn: Vec<Duration>) {
        turn.sort();
        self.middles.push(turn[turn.len() / 2]);
        self.all.append(&mut turn);
    }

    /// The least of the middle values.
    fn least(&self) -> Duration {
        *self.middles.iter().min().unwrap()
    }
}

/// Sends a message one way and then the other, 500 times, and gives how long each way took.
fn there_and_back(
    near: &mut (impl Read + Write),
    far: &mut (impl Read + Write),
) -> [Vec<Duration>; 2] {
    let mut took = [Vec::new(), Vec::new()];
    // About as long as what a phone and the engine say to each other.
    let message = much(600);
    let mut came = vec![0; message.len()];
    // The first ones are not counted, because this way has just rested, or is new.
    for round in 0..510 {
        let sent = Instant::now();
        near.write_all(&message).unwrap();
        near.flush().unwrap();
        look_until_all(far, &mut came);
        let took_up = sent.elapsed();
        assert!(came == message);

        let sent = Instant::now();
        far.write_all(&message).unwrap();
        look_until_all(near, &mut came);
        let took_down = sent.elapsed();
        assert!(came == message);
        if round >= 10 {
            took[0].push(took_up);
            took[1].push(took_down);
        }
    }
    took
}

#[test]
#[ignore = "needs Docker"]
fn a_message_is_hardly_held_up() {
    let mut missed = Vec::new();
    for role in ["phones", "web"] {
        let site = Site::new(role);
        let behind = Behind::new(&site);
        let front = started(&site);
        let mut client = Client::of(&site).connect(front.at);
        client.send(ASKED);
        let mut passed = behind.next();
        assert_eq!(passed.receive(ASKED.len()), ASKED);
        client.tls.sock.set_nonblocking(true).unwrap();
        passed.stream.set_nonblocking(true).unwrap();
        // The same without the front, on the same machine. In turns, so that whatever else the
        // machine does meanwhile holds up both alike.
        let (mut near, mut far) = plain_way();
        let ways = ["from a client", "for a client"];
        // For each way, the least that 999 of 1,000 took in one pass.
        let mut best = [Duration::MAX; 2];
        for pass in 1..=PASSES {
            let mut through = [Turns::default(), Turns::default()];
            let mut beside = [Turns::default(), Turns::default()];
            for _ in 0..10 {
                let [up, down] = there_and_back(&mut client.tls, &mut passed.stream);
                through[0].add(up);
                through[1].add(down);
                let [up, down] = there_and_back(&mut near, &mut far);
                beside[0].add(up);
                beside[1].add(down);
            }
            for (number, way) in ways.into_iter().enumerate() {
                let (middle, most) = middle_and_most(&mut through[number].all);
                let (plain, _) = middle_and_most(&mut beside[number].all);
                let least = through[number].least();
                let plain_least = beside[number].least();
                let times = least.as_secs_f64() / plain_least.as_secs_f64();
                eprintln!(
                    "{role}, pass {pass}: a message {way} is through the front after {middle:?}, \
                     and 999 of 1,000 after {most:?}. Without the front it takes {plain:?}. In \
                     the best of ten turns it takes {least:?}, and {plain_least:?} without the \
                     front, so the front takes {times:.2} times as long"
                );
                best[number] = best[number].min(most);
                // All of them are measured before any can fail, and each says what it has
                // missed.
                if middle > ADDED.0 {
                    missed.push(format!("{role}, {way}: half of them took {middle:?}"));
                }
                if times > ADDED_TIMES {
                    missed.push(format!("{role}, {way}: {times:.2} times as long"));
                }
            }
            if best.iter().all(|most| *most <= ADDED.1) {
                break;
            }
        }
        for (way, most) in ways.into_iter().zip(best) {
            if most > ADDED.1 {
                missed.push(format!(
                    "{role}, {way}: 999 of 1,000 took {most:?} in the best of {PASSES} passes"
                ));
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
#[ignore = "needs Docker"]
fn many_connections_leave_little_behind() {
    many_files();
    let site = Site::new("phones");
    let behind = Behind::new(&site);
    let front = started(&site);
    let client = Client::of(&site);
    let config = client.config();
    thread::sleep(Duration::from_secs(3));
    let before = own_memory(&front);

    let (threads, each): (u16, u16) = (8, 12_500);
    let all = usize::from(threads) * usize::from(each);
    let start = Instant::now();
    thread::scope(|scope| {
        // The engine hears each of them, answers, and closes.
        scope.spawn(|| {
            for _ in 0..all {
                let mut passed = behind.next();
                assert_eq!(passed.receive(ASKED.len()), ASKED);
                passed.send(ANSWERED);
            }
        });
        for part in 0..threads {
            let (client, config, at) = (&client, &config, front.at);
            scope.spawn(move || {
                let mut client = client.clone();
                for number in 0..each {
                    // From thousands of addresses, which is more than the front remembers.
                    client.from = address(1 + part * 500 + number % 500);
                    let mut tried = client.try_with(Arc::clone(config), at);
                    assert!(tried.failed.is_none(), "{:?}", tried.failed);
                    tried.send(ASKED);
                    assert_eq!(tried.receive(ANSWERED.len()), ANSWERED);
                }
            });
        }
    });
    let took = start.elapsed();
    thread::sleep(Duration::from_secs(3));
    let after = own_memory(&front);
    eprintln!(
        "{before} KB of its own before {all} connections and {after} KB after them. They took \
         {took:?}"
    );
    assert!(after.saturating_sub(before) <= LEFT_BEHIND);
    // It still serves.
    let mut late = client.connect(front.at);
    late.send(ASKED);
    assert_eq!(behind.next().receive(ASKED.len()), ASKED);
}

#[test]
#[ignore = "needs Docker"]
fn after_a_kill_its_port_is_open_again_at_once() {
    let site = Site::new("phones");
    let kept = Behind::new(&site).takes_all();
    let client = Client::of(&site);
    let config = client.config();
    let mut front = started(&site);
    let at = front.at;
    let mut times = Vec::new();
    for _ in 0..5 {
        // Clients that are in the middle of something.
        let open: Vec<(Tried, Passed)> = (0..20)
            .map(|_| {
                let mut open = client.connect(at);
                open.send(ASKED);
                let mut behind = kept.take(open.local);
                assert_eq!(behind.receive(ASKED.len()), ASKED);
                (open, behind)
            })
            .collect();
        let killed = Instant::now();
        front.signal(Signal::KILL);
        let mut command = site.command_of(program());
        command.env("RUSTERISK_TEST_LISTEN", at.to_string());
        front = Running::start_with(&mut command);
        let mut next = client.try_with(Arc::clone(&config), at);
        assert!(next.failed.is_none(), "{:?}", next.failed);
        next.send(ASKED);
        assert_eq!(kept.take(next.local).receive(ASKED.len()), ASKED);
        times.push(killed.elapsed());
        drop(open);
    }
    times.sort();
    let (least, most) = (times[0], times[times.len() - 1]);
    eprintln!("after a kill the next client is passed on {least:?} to {most:?} later");
    assert!(most <= BACK);
}
