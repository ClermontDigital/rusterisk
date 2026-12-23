//! What happens when Asterisk goes away, comes back, or misbehaves.

use std::{sync::atomic::Ordering, time::Duration};

use rusterisk_server::ami::{AmiClient, AmiTiming, Control, ControlError, Module, Status};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

use crate::support::{TestServer, until};

#[tokio::test]
async fn changes_made_while_asterisk_is_down_arrive_when_it_is_back() {
    let mut test = TestServer::start().await;
    assert_eq!(test.create("101").await["applied"], json!(true));

    test.asterisk.stop().await;
    test.until_status("unreachable", false).await;
    let created = test.create("102").await;
    assert_eq!(created["applied"], json!(false));
    test.until_status("unreachable", true).await;
    // An Asterisk that starts now reads the new files without this service.
    let username = created["device"]["username"].as_str().unwrap();
    assert!(test.read("generated/pjsip_devices.conf").contains(username));

    test.asterisk.start();
    test.until_status("connected", false).await;
    assert!(test.asterisk.knows(username));
    assert_eq!(test.create("103").await["applied"], json!(true));
}

#[tokio::test]
async fn the_service_works_when_asterisk_was_never_there() {
    let mut test = TestServer::without_asterisk(|_| {}).await;
    test.until_status("unreachable", true).await;
    assert_eq!(test.create("101").await["applied"], json!(false));
    let list = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    assert_eq!(list.json().as_array().unwrap().len(), 1);
    test.asterisk.start();
    test.until_status("connected", false).await;
}

#[tokio::test]
async fn a_refused_reload_is_tried_again() {
    let test = TestServer::start().await;
    let refuse = &test.asterisk.shared.refuse_reload;
    refuse.store(true, Ordering::Relaxed);
    let created = test.create("101").await;
    assert_eq!(created["applied"], json!(false));
    let reloads = test.asterisk.count("Reload");
    until(async || test.asterisk.count("Reload") > reloads + 2).await;
    test.until_status("connected", true).await;
    refuse.store(false, Ordering::Relaxed);
    test.until_status("connected", false).await;
    assert!(
        test.asterisk
            .knows(created["device"]["username"].as_str().unwrap())
    );
}

#[tokio::test]
async fn an_asterisk_that_stops_answering_does_not_block_the_admin() {
    let test = TestServer::with(|config| {
        config.timing.apply.wait = Duration::from_millis(50);
        config.timing.ami.answer = Duration::from_millis(200);
        config.timing.ami.connect = Duration::from_millis(200);
        config.timing.ami.ping_every = Duration::from_millis(100);
    })
    .await;
    let ignore = &test.asterisk.shared.ignore_everything;
    ignore.store(true, Ordering::Relaxed);
    assert_eq!(test.create("101").await["applied"], json!(false));
    test.until_status("unreachable", true).await;
    ignore.store(false, Ordering::Relaxed);
    test.until_status("connected", false).await;
}

/// The caller hangs up right after asking. The change must not end up half done.
#[tokio::test]
async fn a_caller_that_hangs_up_does_not_stop_the_change() {
    let test = TestServer::start().await;
    let body = json!({"number": "101", "name": "Reception"}).to_string();
    let request = format!(
        "POST /api/v1/extensions HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer {}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        test.admin_token(),
        body.len()
    );
    let mut stream = TcpStream::connect(test.addr()).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    // The device appears in Asterisk whether or not anyone waits for the answer.
    until(async || {
        let list = test.admin("GET", "/api/v1/extensions", Value::Null).await;
        !list.json().as_array().unwrap().is_empty()
    })
    .await;
    drop(stream);
    until(async || test.asterisk.knows("(endpoint-desk)")).await;
    test.until_status("connected", false).await;
}

#[tokio::test]
async fn nothing_but_the_expected_actions_is_ever_sent() {
    let test = TestServer::with(|config| {
        config.timing.ami.ping_every = Duration::from_millis(10);
    })
    .await;
    test.create("101").await;
    until(async || test.asterisk.count("Ping") > 2).await;
    let actions = test.asterisk.shared.actions.lock().unwrap();
    for action in actions.iter() {
        let mut headers: Vec<&str> = action.keys().map(String::as_str).collect();
        headers.sort_unstable();
        let expected: &[&str] = match action["Action"].as_str() {
            "Login" => &["Action", "ActionID", "Events", "Secret", "Username"],
            "Reload" => &["Action", "ActionID", "Module"],
            "Ping" => &["Action", "ActionID"],
            other => panic!("unexpected {other}"),
        };
        assert_eq!(headers, expected);
    }
}

fn quick() -> AmiTiming {
    AmiTiming {
        connect: Duration::from_millis(200),
        answer: Duration::from_millis(200),
        ping_every: Duration::from_secs(60),
        retry_first: Duration::from_millis(5),
        retry_longest: Duration::from_millis(20),
    }
}

/// Peers that are not a working Asterisk. The client must give up on each and try again, without
/// ever claiming to be connected or sending the secret to something else.
#[tokio::test]
async fn bad_peers_are_dropped() {
    let greeting = "Asterisk Call Manager/11.0.0\r\n";
    let endless = format!("{greeting}{}", "a".repeat(200_000));
    for (name, says, secret_allowed) in [
        ("silence", "", false),
        ("another service", "SSH-2.0-OpenSSH_9.9\r\n", false),
        ("half a greeting", "Asterisk Call", false),
        ("endless greeting", &"a".repeat(200_000), false),
        ("endless answer", &endless, true),
        ("no answer", greeting, true),
        (
            "a refusal",
            &format!("{greeting}Response: Error\r\nActionID: 1\r\nMessage: no\r\n\r\n"),
            true,
        ),
        (
            "an answer to something else",
            &format!("{greeting}Response: Success\r\nActionID: 9\r\n\r\n"),
            true,
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let (client, task) = AmiClient::start(addr, "rusterisk", "s3cret", quick()).unwrap();
        for _ in 0..2 {
            let (mut stream, _) = timeout(Duration::from_secs(20), listener.accept())
                .await
                .unwrap_or_else(|_| panic!("{name}: the client gave up"))
                .unwrap();
            let _ = stream.write_all(says.as_bytes()).await;
            let mut heard = Vec::new();
            // Ends when the client hangs up.
            let _ = timeout(Duration::from_secs(20), stream.read_to_end(&mut heard))
                .await
                .unwrap_or_else(|_| panic!("{name}: the client holds on"));
            let heard = String::from_utf8(heard).unwrap();
            assert!(secret_allowed || heard.is_empty(), "{name}: {heard}");
            assert_eq!(*client.status().borrow(), Status::Unreachable, "{name}");
        }
        assert_eq!(
            client.reload(Module::Pjsip).await,
            Err(ControlError::Unreachable)
        );
        drop(client);
        timeout(Duration::from_secs(20), task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn a_wrong_secret_is_reported_as_unreachable_and_tried_again() {
    let mut test = TestServer::start().await;
    test.stop().await;
    // The data is lost but Asterisk still runs with the old secret.
    std::fs::remove_dir_all(test.path("data")).unwrap();
    test.asterisk.stop().await;
    let old = test.read("generated/manager_users.conf");
    test.start_again().await;
    let new = test.read("generated/manager_users.conf");
    assert_ne!(old, new);
    std::fs::write(test.path("generated/manager_users.conf"), old).unwrap();
    test.asterisk.start();
    until(async || test.asterisk.count("Login") > 3).await;
    test.until_status("unreachable", true).await;
    // Restarting Asterisk makes it read the new secret.
    std::fs::write(test.path("generated/manager_users.conf"), new).unwrap();
    test.until_status("connected", false).await;
}
