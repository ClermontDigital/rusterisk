//! What the program takes, so that nobody makes it heavy without noticing.
//!
//! `RUSTERISK_SHIPPED` names the program from the image, because one that was built for the tests
//! is much larger. What was measured is printed with `--nocapture`.

use std::{env, fs, path::Path, time::Duration};

use link::{Entry, Store};
use rusterisk_server::http::HttpLimits;
use tokio::{
    io::AsyncWriteExt,
    time::{Instant, sleep, timeout},
};
use types::{Caller, Cause, Dialled, RecordId, WayIn, Where};

use crate::{
    fake_engine::FakeEngine,
    log::Program,
    support::{exchange, until},
};

/// As many as the engine keeps in each store, for after the server was away.
const ENTRIES: usize = 10_000;

/// Starts of each kind. A busy machine can hold one of them up, or two. A server that has become
/// slow is slow in all of them, so what counts is the one in the middle.
const STARTS: usize = 5;

// All of these are a few times what it takes.
const STARTS_WITHIN: Duration = Duration::from_millis(500);
const CATCHES_UP_WITHIN: Duration = Duration::from_secs(60);
const AT_REST_KB: u64 = 5_000;
const AFTER_KB: u64 = 15_000;
const AT_MOST_KB: u64 = 100_000;
const CROWDED_KB: u64 = 20_000;

fn kilobytes(program: &Program, what: &str) -> u64 {
    let status = fs::read_to_string(format!("/proc/{}/status", program.id())).unwrap();
    let line = status.lines().find_map(|line| line.strip_prefix(what));
    line.unwrap()
        .trim()
        .trim_end_matches(" kB")
        .parse()
        .unwrap()
}

async fn time_of_a_start(dir: &Path) -> Duration {
    let start = Instant::now();
    let program = Program::start(dir, &[]).await;
    let question = b"GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n";
    let answer = exchange(program.connect().await, question).await;
    assert_eq!(answer.status, 200);
    start.elapsed()
}

#[tokio::test]
#[ignore = "needs RUSTERISK_SHIPPED"]
async fn the_server_is_light_and_starts_quickly() {
    assert!(env::var_os("RUSTERISK_SHIPPED").is_some());
    // The first time it makes its database.
    let (mut firsts, mut others) = (Vec::new(), Vec::new());
    for _ in 0..STARTS {
        let dir = tempfile::tempdir().unwrap();
        let _engine = FakeEngine::start(dir.path());
        firsts.push(time_of_a_start(dir.path()).await);
        others.push(time_of_a_start(dir.path()).await);
    }

    let dir = tempfile::tempdir().unwrap();
    let engine = FakeEngine::start(dir.path());
    let asked = engine.asked().len();
    let program = Program::start(dir.path(), &[]).await;
    until(async || engine.asked().len() > asked).await;
    sleep(Duration::from_secs(1)).await;
    let at_rest = kilobytes(&program, "RssAnon:");
    let all_at_rest = kilobytes(&program, "VmRSS:");

    for _ in 0..ENTRIES {
        let ended = Entry::Ended {
            record: RecordId::parse(&"a".repeat(32)).unwrap(),
            rang: 5,
            talked: 0,
            why: Cause::NoAnswer,
        };
        engine.writes(Store::Calls, ended);
        let emergency = Entry::Emergency {
            record: RecordId::parse(&"b".repeat(32)).unwrap(),
            by: Caller::Stranger(WayIn::LocalNetwork),
            address: Where::Direct([192, 0, 2, 7].into()),
            dialled: Dialled::parse("000").unwrap(),
            office: None,
            tried: None,
            connected: false,
            more: 0,
            more_tried: 0,
            more_connected: 0,
            waited: 0,
        };
        engine.writes(Store::Emergency, emergency);
        engine.writes(Store::Lines, Entry::Started);
    }
    let start = Instant::now();
    let saved = timeout(CATCHES_UP_WITHIN, async {
        while engine.unconfirmed() > 0 {
            sleep(Duration::from_millis(20)).await;
        }
    });
    saved.await.expect("everything is saved in time");
    let took = start.elapsed();
    sleep(Duration::from_secs(1)).await;
    let after = kilobytes(&program, "RssAnon:");
    let at_most = kilobytes(&program, "VmHWM:");
    println!(
        "It answers after {firsts:?} the first time, and later after {others:?}. At rest it has \
         {at_rest} KB of its own, {all_at_rest} with the program. It saved {} entries in \
         {took:?}, had {at_most} KB at most with the program, and has {after} KB of its own \
         after that.",
        ENTRIES * 3
    );
    for mut starts in [firsts, others] {
        starts.sort();
        assert!(starts[STARTS / 2] < STARTS_WITHIN, "{starts:?}");
    }
    assert!(at_rest < AT_REST_KB && after < AFTER_KB && at_most < AT_MOST_KB);
}

/// Every place is taken, by clients that do not finish the largest head that there can be.
#[tokio::test]
#[ignore = "needs RUSTERISK_SHIPPED"]
async fn a_crowd_does_not_make_the_server_heavy() {
    assert!(env::var_os("RUSTERISK_SHIPPED").is_some());
    let dir = tempfile::tempdir().unwrap();
    let program = Program::start(dir.path(), &[]).await;
    let at_rest = kilobytes(&program, "RssAnon:");
    let head = format!("GET /healthz HTTP/1.1\r\nX: {}", "x".repeat(16_000));
    let mut crowd = Vec::new();
    for _ in 0..HttpLimits::default().connections {
        let mut stream = program.connect().await;
        stream.write_all(head.as_bytes()).await.unwrap();
        crowd.push(stream);
    }
    sleep(Duration::from_secs(1)).await;
    let crowded = kilobytes(&program, "RssAnon:");
    println!("With every place taken it has {crowded} KB of its own, and {at_rest} KB before.");
    assert!(crowded > at_rest + 4_000, "they are really there");
    assert!(crowded < CROWDED_KB);
}
