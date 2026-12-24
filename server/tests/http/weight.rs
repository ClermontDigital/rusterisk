//! What the program takes, so that nobody makes it heavy without noticing.
//!
//! `RUSTERISK_SHIPPED` names the program from the image, because one that was built for the tests
//! is much larger. What was measured is printed with `--nocapture`.

use std::{env, fs, time::Duration};

use link::{Entry, Store};
use tokio::time::{Instant, sleep, timeout};
use types::{Caller, Cause, Dialled, RecordId};

use crate::{
    fake_engine::FakeEngine,
    log::Program,
    support::{exchange, until},
};

/// As many as the engine keeps in each store, for after the server was away.
const ENTRIES: usize = 10_000;

// All of these are a few times what it takes.
const STARTS_WITHIN: Duration = Duration::from_millis(500);
const CATCHES_UP_WITHIN: Duration = Duration::from_secs(60);
const AT_REST_KB: u64 = 5_000;
const AFTER_KB: u64 = 15_000;
const AT_MOST_KB: u64 = 100_000;

fn kilobytes(program: &Program, what: &str) -> u64 {
    let status = fs::read_to_string(format!("/proc/{}/status", program.id())).unwrap();
    let line = status.lines().find_map(|line| line.strip_prefix(what));
    line.unwrap()
        .trim()
        .trim_end_matches(" kB")
        .parse()
        .unwrap()
}

#[tokio::test]
#[ignore = "needs RUSTERISK_SHIPPED"]
async fn the_server_is_light_and_starts_quickly() {
    assert!(env::var_os("RUSTERISK_SHIPPED").is_some());
    let dir = tempfile::tempdir().unwrap();
    let engine = FakeEngine::start(dir.path());
    // The first time it makes its database.
    let mut starts = Vec::new();
    for _ in 0..3 {
        let start = Instant::now();
        let program = Program::start(dir.path(), &[]).await;
        let question = b"GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n";
        let answer = exchange(program.connect().await, question).await;
        assert_eq!(answer.status, 200);
        starts.push(start.elapsed());
    }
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
            by: Caller::Stranger,
            address: [192, 0, 2, 7].into(),
            dialled: Dialled::parse("000").unwrap(),
            office: None,
            tried: None,
            connected: false,
            more: 0,
            more_tried: 0,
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
        "It answers after {starts:?}. At rest it has {at_rest} KB of its own, {all_at_rest} with \
         the program. It saved {} entries in {took:?}, had {at_most} KB at most with the program, \
         and has {after} KB of its own after that.",
        ENTRIES * 3
    );
    assert!(starts.iter().all(|time| *time < STARTS_WITHIN));
    assert!(at_rest < AT_REST_KB && after < AFTER_KB && at_most < AT_MOST_KB);
}
