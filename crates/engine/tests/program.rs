//! The program itself: how it starts, how it ends, and what it says when it cannot start.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod support;

use std::{
    fs::DirEntry,
    io::Read,
    net::{Ipv4Addr, UdpSocket},
    os::unix::net::UnixStream,
    panic::{AssertUnwindSafe, catch_unwind},
    process::{Command, Output},
    time::{Duration, Instant},
};

use rustix::process::Signal;

use crate::support::{
    HERE, LONG, Running, Site,
    calls::{connect, phone, phones, small_site},
    check_lines,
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

/// Whatever somebody asks it for, it is no second engine.
#[test]
fn with_a_word_it_opens_nothing_and_reads_no_settings() {
    let site = small_site();
    let asked = |words: &[&str]| {
        // With this one, no engine starts, and its log would say so.
        let mut command = site.command();
        command.env("RUSTERISK_PLACE", "nowhere").args(words);
        let Output {
            status,
            stdout,
            stderr,
        } = command.output().unwrap();
        assert_eq!(String::from_utf8(stdout).unwrap(), "");
        assert!(!site.data().join("lock").exists());
        (status.code(), String::from_utf8(stderr).unwrap())
    };
    // Process 1 of the machine that this test runs on is something else.
    let (code, said) = asked(&["healthcheck"]);
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("process 1"), "{said}");
    for words in [&["health"][..], &[""], &["healthcheck", "now"]] {
        let usage = "usage: rusterisk-engine [healthcheck]\n";
        assert_eq!(asked(words), (Some(2), usage.into()), "{words:?}");
    }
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

/// None of these sites is given to an engine: nothing starts here.
#[test]
fn a_line_that_somebody_could_have_is_refused() {
    let with = |field: &str, value: serde_json::Value| {
        let mut site: serde_json::Value = serde_json::from_str(SITE).unwrap();
        site["trunks"][0][field] = value;
        site.to_string()
    };
    let server = |server: &str| with("server", server.into());
    let is_refused = |json: &str, because: &str| {
        // The promise not to dial does not help.
        let why = check_lines(json.as_bytes(), true).unwrap_err();
        let expected = format!("line 1: {because} could be somebody's");
        assert_eq!(why, expected);
        assert!(check_lines(json.as_bytes(), false).is_err(), "{because}");
    };
    let no_host = |host: &str| {
        let because = format!("{host:?}");
        is_refused(&server(host), &because);
        is_refused(&with("domain", host.into()), &because);
    };
    let no_net = |net: &str| {
        let nets = serde_json::json!(["203.0.113.0/24", "2001:db8::/32", net]);
        is_refused(&with("networks", nets), net);
    };

    // The first and the last address of each range for documentation.
    let ranges = [[192, 0, 2], [198, 51, 100], [203, 0, 113]];
    for (range, last) in ranges.into_iter().flat_map(|it| [(it, 0), (it, 255)]) {
        let [a, b, c] = range;
        let json = server(&Ipv4Addr::new(a, b, c, last).to_string());
        assert_eq!(check_lines(json.as_bytes(), true), Ok(()));
        assert!(check_lines(json.as_bytes(), false).is_err(), "{json}");
        // The next one on either side is somebody's.
        let c = if last == 0 { c - 1 } else { c + 1 };
        no_host(&Ipv4Addr::new(a, b, c, 255 - last).to_string());
    }
    // Public ones, private ones, and those of this machine. They go to the check and nowhere else.
    // As numbers, so that a search for addresses in the tests finds only those that an engine gets.
    for address in [
        [1, 1, 1, 1],
        [8, 8, 8, 8],
        [10, 0, 0, 1],
        [100, 64, 0, 1],
        [169, 254, 1, 1],
        [172, 16, 0, 1],
        [192, 168, 1, 1],
        [127, 0, 0, 1],
        [0, 0, 0, 0],
        [255, 255, 255, 255],
    ] {
        let address = Ipv4Addr::from(address).to_string();
        no_host(&address);
        no_net(&format!("{address}/24"));
    }
    // Names, and what is neither a name nor an address.
    for host in [
        "sip.example.com",
        "localhost",
        "203.0.113.10.example.com",
        "invalid",
        "sip.notinvalid",
        "sip.invalid.example.com",
        // Whoever reads only the beginning of these finds an address or another name.
        "203.0.113.10 sip.invalid",
        "203.0.113.10\tsip.invalid",
        "203.0.113.10;sip.invalid",
        "203.0.113.10:5060.invalid",
        "sip@sip.invalid",
        "203.0.113.10:5060",
        "203.0.113.010",
        " 203.0.113.10",
        "2001:db8::1",
        "::ffff:203.0.113.10",
        "",
    ] {
        no_host(host);
    }
    // One that is larger than its range has addresses of others.
    for net in [
        "203.0.113.0/23",
        "::ffff:203.0.113.0/120",
        "2001:db8::/31",
        "2001:db7::/32",
        "2001:db9::/32",
        "::1/128",
        "::/0",
    ] {
        no_net(net);
    }

    // Nobody can have these names.
    let largest = serde_json::to_vec(&link::sample::largest()).unwrap();
    for json in [server("sip.invalid").as_bytes(), &largest] {
        assert_eq!(check_lines(json, true), Ok(()));
        assert!(check_lines(json, false).is_err());
    }
    let why = check_lines(b"{}", true).unwrap_err();
    assert!(why.starts_with("this is no site"), "{why}");
}

/// Without this, nobody would have to keep to the rule.
#[test]
fn whatever_takes_a_site_refuses_such_a_line() {
    let refuses = |what: &str, because: &str, run: &dyn Fn()| {
        let panic = catch_unwind(AssertUnwindSafe(run)).expect_err(what);
        let text = panic.downcast_ref::<String>().map(String::as_str);
        let text = text.or_else(|| panic.downcast_ref::<&str>().copied());
        let text = text.unwrap();
        assert!(text.contains(because), "{what}: {text}");
    };
    let somebodys = SITE.replace("203.0.113.10", "sip.example.com");
    let (may_dial, never_dials) = (small_site(), Site::this_test_never_dials(SITE));
    let (has_a_line, is_a_name) = ("a test that may dial", "\"sip.example.com\" could be");

    let new = || drop(Site::new(SITE));
    refuses("a new site", has_a_line, &new);
    let new = || drop(Site::this_test_never_dials(&somebodys));
    refuses("one that never dials", is_a_name, &new);
    for (site, json, because) in [
        (&may_dial, SITE, has_a_line),
        (&never_dials, somebodys.as_str(), is_a_name),
    ] {
        let json = json.as_bytes();
        // The engine reads a site from each of these.
        for file in [
            "sites/1/current.json",
            "sites/1/current.aside.json",
            "sites/1/previous.json",
            "sites/1/previous.aside.json",
            "sites/1/emergency.json",
            "sites/1/emergency.aside.json",
        ] {
            refuses(file, because, &|| site.has_kept(file, json));
        }
        refuses("a whole site", because, &|| site.has_kept_whole(json));
        assert_eq!(site.data().read_dir().unwrap().count(), 0);
    }
    // Whoever has promised not to dial gets no phone.
    let new = || drop(phone(&never_dials, "101"));
    refuses("a phone", "never dials", &new);
}

#[test]
fn it_ends_well_when_asked_and_gives_its_ports_back() {
    let site = Site::this_test_never_dials(SITE);
    // Twice with the same ports, so the first one has to give them back.
    for signal in [Signal::TERM, Signal::INT] {
        let running = Running::start(&site);
        let taken = UdpSocket::bind((HERE, site.phone_port()));
        assert!(taken.is_err(), "the port for phones is not open");
        // On other systems, this address is not there.
        if cfg!(target_os = "linux") {
            let other = UdpSocket::bind(("127.0.0.2", site.phone_port()));
            assert!(other.is_ok(), "it is open at an address that nobody named");
        }
        let (is_well, said) = running.stop(signal);
        assert!(is_well, "{said}");
        assert!(said.contains("stopping"), "{said}");
    }
}

#[test]
fn it_logs_no_secret_of_the_site() {
    let running = Running::start(&Site::this_test_never_dials(SITE));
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

/// Two programs with the same version are two releases. Whoever hears which one this is can look up
/// which repairs are missing. On other systems, the engine cannot read its own program.
#[test]
#[cfg(target_os = "linux")]
fn only_this_machine_knows_which_program_it_is() {
    let program = std::fs::read(env!("CARGO_BIN_EXE_rusterisk-engine")).unwrap();
    let sum = types::FileSum::of(&program).to_string();
    let site = small_site();
    site.has_kept_whole(&std::fs::read(site.file()).unwrap());
    let mut command = site.command();
    let running = Running::start_with(command.env_remove("RUSTERISK_SITE_FILE"));
    let [mut first, mut second] = phones(&site);
    let mut call = connect(&mut first, &mut second);
    first.hang_up(&mut call.caller);
    second.is_hung_up();
    let help = first.call("000");
    let refused = first.expect("SIP/2.0 503");
    first.accept_refusal(&help, &refused);
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");

    let release = format!("{} {}", env!("CARGO_PKG_VERSION"), &sum[..12]);
    let record = std::fs::read_to_string(site.data().join("starts.json")).unwrap();
    let expected = format!("\"release\":\"{release}\"");
    assert!(record.contains(&expected), "{record}");
    assert_eq!(said.matches(&release).count(), 1, "{said}");
    // That is all that they hear about it.
    assert!(second.has_heard("User-Agent: Rusterisk\r\n"));
    let is_told = |phone: &Phone| phone.has_heard(&sum[..8]);
    assert!(!is_told(&first) && !is_told(&second));
}

#[test]
fn without_a_file_it_waits_for_the_server() {
    let site = Site::this_test_never_dials(SITE);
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
    assert!(warns(" with ports for 2 legs in all,"), "{said}");
    assert!(said.contains(" enough_for=\"2 legs in all\""), "{said}");
}

/// The server may be down for days. This is the largest one that the rules allow.
#[test]
fn it_starts_with_the_site_that_it_has_kept() {
    let site = Site::this_test_never_dials(SITE);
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
    let site = Site::this_test_never_dials(SITE);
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
    let site = Site::this_test_never_dials(SITE);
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
            stranger
                .send_to(nonsense, (HERE, site.phone_port()))
                .unwrap();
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

/// Somebody ends it by force, or the machine breaks down. The next engine still has to know whom to
/// ring when emergency services call back.
#[test]
fn a_call_for_help_is_on_the_disk_within_a_second() {
    let site = small_site();
    let running = Running::start(&site);
    let [mut first, _] = phones(&site);
    let help = first.call("000");
    let refused = first.expect("SIP/2.0 503");
    first.accept_refusal(&help, &refused);
    std::thread::sleep(Duration::from_secs(1));
    running.signal(Signal::KILL);
    running.end();
    let files = std::fs::read_dir(site.data().join("emergency")).unwrap();
    let read = |file: std::io::Result<DirEntry>| std::fs::read_to_string(file.unwrap().path());
    let entries: String = files.map(|file| read(file).unwrap()).collect();
    assert_eq!(
        entries.matches("\"dialled\":\"000\"").count(),
        1,
        "{entries}"
    );
}

/// Both would write into the same files.
#[test]
fn a_second_engine_with_the_same_volume_ends_at_once() {
    let [site, other] = [SITE; 2].map(Site::this_test_never_dials);
    let running = Running::start(&site);
    let mut second = other.command();
    let second = second.env("RUSTERISK_TEST_DATA", site.data());
    let Output { status, stdout, .. } = second.output().unwrap();
    assert_eq!(status.code(), Some(3));
    let said = String::from_utf8(stdout).unwrap();
    let expected = format!("another engine uses {} already", site.data().display());
    assert!(said.contains(&expected), "{said}");
    // It has the socket as well. With the same ports, somebody has started the same thing twice.
    let mut with_its_socket = other.command();
    with_its_socket.env("RUSTERISK_TEST_SOCKET", site.socket());
    let expected = format!("another engine uses {} already", site.socket().display());
    for mut third in [with_its_socket, site.command()] {
        let Output { status, stdout, .. } = third.output().unwrap();
        assert_eq!(status.code(), Some(3));
        let said = String::from_utf8(stdout).unwrap();
        assert!(said.contains(&expected), "{said}");
    }
    // It has not touched a folder of its own.
    assert!(!other.data().join("lock").exists());
    // The first one still has the socket for its server.
    UnixStream::connect(site.socket()).unwrap();

    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    // Now it is free, however the first one had ended.
    let running = Running::start_with(second);
    running.signal(Signal::KILL);
    running.end();
    let (is_well, said) = Running::start_with(second).stop(Signal::TERM);
    assert!(is_well, "{said}");
}

/// One of them can get the folder and the other one the ports.
#[test]
fn of_two_engines_that_start_in_the_same_moment_one_works() {
    let site = Site::this_test_never_dials(SITE);
    for _ in 0..10 {
        let [mut one, mut other] = [(); 2].map(|()| Running::begin(&mut site.command()));
        let start = Instant::now();
        while !one.has_ended() && !other.has_ended() {
            assert!(start.elapsed() < LONG, "both of them run");
            std::thread::sleep(Duration::from_millis(1));
        }
        let (second, mut first) = match one.has_ended() {
            true => (one, other),
            false => (other, one),
        };
        let (is_well, said) = second.end();
        assert!(!is_well && said.contains("another engine uses"), "{said}");
        first.wait_until("ready for calls");
        let (is_well, said) = first.stop(Signal::TERM);
        assert!(is_well, "{said}");
    }
}

/// After a power cut, the router can take longer than the engine.
#[test]
fn without_its_address_it_waits_and_still_stops_when_asked() {
    let site = Site::this_test_never_dials(SITE);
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
    let site = Site::this_test_never_dials(SITE);
    let older = SITE.replace("\"revision\": 7", "\"revision\": 6");
    assert_ne!(older, SITE);
    let small: link::Site = serde_json::from_str(SITE).unwrap();
    let small = serde_json::to_string(&small.for_emergency()).unwrap();
    site.has_kept_whole(SITE.as_bytes());
    site.has_kept("sites/1/previous.json", older.as_bytes());
    site.has_kept("sites/1/emergency.json", small.as_bytes());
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
        "sites/1/emergency.aside.json",
        "devices.aside.json",
        "registrations.aside.json",
    ] {
        assert!(site.data().join(file).exists(), "{file}");
    }
}

#[test]
fn it_says_what_is_wrong_when_it_cannot_start() {
    let site = Site::this_test_never_dials(SITE);
    let cannot = |name: &str, value: &str| cannot_start(site.command().env(name, value));

    let said = cannot("RUSTERISK_SITE_FILE", "");
    assert!(said.contains("RUSTERISK_SITE_FILE: has to name"), "{said}");
    let nowhere = site.file().with_file_name("nowhere.json");
    let said = cannot("RUSTERISK_SITE_FILE", nowhere.to_str().unwrap());
    assert!(said.contains("nowhere.json cannot be read"), "{said}");
    let taken = UdpSocket::bind((HERE, 0)).unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let said = cannot("RUSTERISK_TEST_PHONE_PORT", &port);
    assert!(said.contains(&format!("UDP port {port} on")), "{said}");
    assert!(said.contains("Another program uses it"), "{said}");

    let broken = Site::this_test_never_dials(&SITE.replace("\"102\"", "\"101\""));
    let said = cannot_start(&mut broken.command());
    let start = "  extension b60e3a5d18c7429f9e02d47f6a1c8b35: Each extension";
    let is_line = |line: &str| line.starts_with(start);
    assert!(said.lines().any(is_line), "{said}");
}
