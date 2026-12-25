//! More than one account, and changing or losing what they sign in with.

use std::{
    fs,
    io::Write,
    process::{Command, Output, Stdio},
    time::Duration,
};

use ::types::{Caller, Dialled, RecordId, WayIn, Where};
use link::{Entry, Store};
use rusterisk_server::{
    check::check_database, http::listener::WebUsers, server::Ended, signin::reset::reset_account,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
    task::spawn_blocking,
    time::timeout,
};

use crate::{
    people::{
        Authenticator, Browser, PASSWORD, Person, SITE, change, let_pass, sign_in, site,
        wait_for_the_next_code,
    },
    support::{PATIENCE, TestServer, mode, until},
};

async fn names(test: &TestServer, person: &mut Person) -> Vec<String> {
    let list = person
        .call(test, "GET", "/api/v1/accounts", Value::Null)
        .await;
    assert_eq!(list.status, 200, "{list:?}");
    let list = list.json();
    let list = list.as_array().unwrap().iter();
    list.map(|account| {
        assert_eq!(account.as_object().unwrap().len(), 3);
        assert!(account["created_at"].is_string() && account["last_sign_in_at"].is_string());
        account["name"].as_str().unwrap().to_owned()
    })
    .collect()
}

async fn start(test: &TestServer, code: &str, name: &str) -> String {
    let body = json!({"code": code, "name": name, "password": PASSWORD});
    let mut browser = Browser::default();
    let started = browser
        .call(test, "POST", "/api/v1/setup/start", body)
        .await;
    match started.status {
        200 => "started".into(),
        _ => started.error(),
    }
}

#[tokio::test]
async fn a_setup_code_makes_one_more_account_within_24_hours() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let code = alice.offer(&test).await;
    assert_eq!(start(&test, &code, "alice").await, "account_exists");
    let mut bob = Person::join(&test, "bob", &code).await;
    assert_eq!(names(&test, &mut bob).await, ["alice", "bob"]);
    assert_eq!(start(&test, &code, "carol").await, "invalid_setup_code");

    let code = alice.offer(&test).await;
    for (seconds, expected) in [(86_390, "started"), (10, "invalid_setup_code")] {
        let sql = format!("UPDATE setup_codes SET expires_at = expires_at - {seconds}");
        change(&test, &sql).await;
        assert_eq!(start(&test, &code, "carol").await, expected);
    }
}

#[tokio::test]
async fn deleting_an_account_ends_its_sessions_and_its_setup_codes() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut bob = Person::join(&test, "bob", &alice.offer(&test).await).await;
    let from_bob = bob.offer(&test).await;
    assert_eq!(start(&test, &from_bob, "carol").await, "started");
    let delete = async |person: &mut Person, name: &str| {
        let body = json!({"confirm": person.confirm()});
        let path = format!("/api/v1/accounts/{name}");
        let deleted = person.call(&test, "DELETE", &path, body).await;
        wait_for_the_next_code(&test).await;
        match deleted.status {
            204 => "deleted".into(),
            _ => deleted.error(),
        }
    };
    assert_eq!(delete(&mut alice, "carol").await, "not_found");
    assert_eq!(delete(&mut alice, "bob").await, "deleted");
    assert!(!bob.browser.is_in(&test).await);
    let refused = sign_in(&test, &mut Browser::default(), bob.credentials()).await;
    assert_eq!(refused.error(), "sign_in_failed");
    assert_eq!(start(&test, &from_bob, "carol").await, "invalid_setup_code");
    assert_eq!(delete(&mut alice, "alice").await, "last_account");
    assert!(alice.browser.is_in(&test).await);
}

#[tokio::test]
async fn a_new_password_ends_the_other_sessions() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut elsewhere = Browser::default();
    let there = sign_in(&test, &mut elsewhere, alice.credentials()).await;
    assert_eq!(there.status, 204);
    wait_for_the_next_code(&test).await;
    let new = "another good one";
    let body = json!({"new_password": new, "confirm": alice.confirm()});
    let changed = alice
        .call(&test, "PUT", "/api/v1/account/password", body)
        .await;
    assert_eq!(changed.status, 204);
    assert!(alice.browser.is_in(&test).await);
    assert!(!elsewhere.is_in(&test).await);

    wait_for_the_next_code(&test).await;
    let old = sign_in(&test, &mut elsewhere, alice.credentials()).await;
    assert_eq!(old.error(), "sign_in_failed");
    let mut credentials = alice.credentials();
    credentials["password"] = json!(new);
    assert_eq!(
        sign_in(&test, &mut elsewhere, credentials).await.status,
        204
    );
    // What is on paper goes on working, with the new password only.
    let recover = |password: &str| {
        let code = &alice.recovery_codes[0];
        json!({"name": "alice", "password": password, "recovery_code": code})
    };
    let old = sign_in(&test, &mut elsewhere, recover(PASSWORD)).await;
    assert_eq!(old.error(), "sign_in_failed");
    assert_eq!(
        sign_in(&test, &mut elsewhere, recover(new)).await.status,
        204
    );
}

#[tokio::test]
async fn replacing_the_authenticator() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut elsewhere = Browser::default();
    let there = sign_in(&test, &mut elsewhere, alice.credentials()).await;
    assert_eq!(there.status, 204);
    wait_for_the_next_code(&test).await;
    // The authenticator is lost, so a recovery code confirms it.
    let lost = json!({"password": PASSWORD, "recovery_code": alice.recovery_codes[0]});
    let path = "/api/v1/account/authenticator";
    let start = format!("{path}/start");
    let started = alice
        .call(&test, "POST", &start, json!({"confirm": lost}))
        .await;
    assert_eq!(started.status, 200, "{started:?}");
    let started = started.json();
    let new = Authenticator::from(&started);
    let finish = format!("{path}/finish");
    let body = |code: String| json!({"enrolment": started["enrolment"], "totp": code});

    // Until it has worked, the old one stays.
    let wrong = alice
        .call(&test, "POST", &finish, body("000000".into()))
        .await;
    assert_eq!(wrong.error(), "wrong_code");
    let old = sign_in(&test, &mut Browser::default(), alice.credentials()).await;
    assert_eq!(old.status, 204);
    // It belongs to the session that started it, and is no use for setting up an account.
    let theirs = elsewhere
        .call(&test, "POST", &finish, body(new.code()))
        .await;
    assert_eq!(theirs.error(), "enrolment_ended");
    let setup = "/api/v1/setup/finish";
    let other = elsewhere.call(&test, "POST", setup, body(new.code())).await;
    assert_eq!(other.error(), "enrolment_ended");

    // Kept, because half a minute may end before it is tried again.
    let proof = new.code();
    let done = alice
        .call(&test, "POST", &finish, body(proof.clone()))
        .await;
    assert_eq!(done.status, 200, "{done:?}");
    let codes: Vec<String> = serde_json::from_value(done.json()["recovery_codes"].clone()).unwrap();
    assert_eq!(codes.len(), 10);
    assert!(alice.browser.is_in(&test).await);
    assert!(!elsewhere.is_in(&test).await);
    // The code that proved it has been used.
    let mut with_new = alice.credentials();
    with_new["totp"] = json!(proof);
    let again = sign_in(&test, &mut alice.browser, with_new.clone()).await;
    assert_eq!(again.error(), "sign_in_failed");
    wait_for_the_next_code(&test).await;
    let old = alice.sign_in(&test).await;
    assert_eq!(old.error(), "sign_in_failed");
    with_new["totp"] = json!(new.code());
    assert_eq!(
        sign_in(&test, &mut alice.browser, with_new).await.status,
        204
    );
    let recover =
        |code: &str| json!({"name": "alice", "password": PASSWORD, "recovery_code": code});
    let old_code = recover(&alice.recovery_codes[1]);
    let old = sign_in(&test, &mut alice.browser, old_code).await;
    assert_eq!(old.error(), "sign_in_failed");
    let new_code = sign_in(&test, &mut alice.browser, recover(&codes[0])).await;
    assert_eq!(new_code.status, 204);
}

// Stored secrets

#[tokio::test]
async fn a_copy_of_the_database_does_not_reveal_authenticators() {
    let mut test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut bob = Person::join(&test, "bob", &alice.offer(&test).await).await;
    assert_eq!(mode(&test.path("data/totp-key")), 0o600);
    // A secret that is moved to another account does not work there.
    let stolen = "UPDATE accounts SET totp_secret = \
                  (SELECT totp_secret FROM accounts WHERE name = 'bob') WHERE name = 'alice'";
    let sql = "CREATE TABLE kept AS SELECT id, totp_secret FROM accounts";
    let mut db = crate::people::database(&test).await;
    sqlx::query(sql).execute(&mut db).await.unwrap();
    change(&test, stolen).await;
    let mut body = bob.credentials();
    body["name"] = json!("alice");
    let moved = sign_in(&test, &mut Browser::default(), body).await;
    assert_eq!(moved.error(), "sign_in_failed");
    let back = "UPDATE accounts SET totp_secret = \
                (SELECT totp_secret FROM kept WHERE kept.id = accounts.id)";
    change(&test, back).await;

    // Without the key, only recovery codes are left.
    test.stop().await;
    let key = test.read("data/totp-key");
    std::fs::remove_file(test.path("data/totp-key")).unwrap();
    test.start_again().await;
    let refused = alice.sign_in(&test).await;
    assert_eq!(refused.error(), "sign_in_failed");
    let code = &alice.recovery_codes[0];
    let body = json!({"name": "alice", "password": PASSWORD, "recovery_code": code});
    assert_eq!(sign_in(&test, &mut alice.browser, body).await.status, 204);

    test.stop().await;
    std::fs::write(test.path("data/totp-key"), key).unwrap();
    test.start_again().await;
    assert_eq!(bob.sign_in(&test).await.status, 204);
}

// The command on the machine itself

async fn run(test: &TestServer, arguments: &[&str]) -> Output {
    run_at(test, SITE, arguments).await
}

/// On a thread of its own. The service may be in the middle of writing to the database, and the
/// command waits for that.
async fn run_at(test: &TestServer, url: &str, arguments: &[&str]) -> Output {
    let mut command = command(test, url, arguments);
    let output = spawn_blocking(move || command.output());
    output.await.unwrap().unwrap()
}

fn command(test: &TestServer, url: &str, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rusterisk-server"));
    command
        .args(arguments)
        .env_clear()
        .env("RUSTERISK_DATA_DIR", test.path("data"))
        .env("RUSTERISK_WEB_SOCKET", &test.config.web_socket)
        .env("RUSTERISK_NAME", "test")
        .env("RUSTERISK_URL", url);
    if let ["reset-account" | "restored", ..] = arguments {
        // Otherwise they refuse, because the machine with the tests has no folder /trial.
        command.env("RUSTERISK_DEV_LISTEN", "127.0.0.1:0");
    }
    command
}

/// With someone at the keyboard. Returns whether it worked, what it printed, and what it asked or
/// complained about.
async fn reset_and_answer(
    test: &TestServer,
    name: &str,
    answer: &'static str,
) -> (bool, String, String) {
    run_and_answer(test, &["reset-account", name], answer).await
}

async fn run_and_answer(
    test: &TestServer,
    arguments: &[&str],
    answer: &'static str,
) -> (bool, String, String) {
    let mut program = command(test, SITE, arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // If it asks nothing, it may have ended already.
    let _ = program.stdin.take().unwrap().write_all(answer.as_bytes());
    let output = spawn_blocking(move || program.wait_with_output());
    let output = output.await.unwrap().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        output.status.success(),
        text(output.stdout),
        text(output.stderr),
    )
}

async fn reset(test: &TestServer, name: &str) -> String {
    let output = run(test, &["reset-account", name]).await;
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    code_for(name, &text)
}

/// The setup code in what a command has said.
fn code_for(name: &str, text: &str) -> String {
    assert!(
        text.contains(&format!("{SITE}/setup")) && text.contains(name),
        "{text}"
    );
    let code = text.lines().find_map(|line| line.strip_prefix("    "));
    code.unwrap().to_owned()
}

#[tokio::test]
async fn reset_account_keeps_the_name_and_takes_everything_else() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut bob = Person::join(&test, "bob", &alice.offer(&test).await).await;
    let from_alice = alice.offer(&test).await;
    let first = reset(&test, "alice").await;

    // The service is running, and notices at once.
    assert!(!alice.browser.is_in(&test).await);
    assert_eq!(alice.browser.state(&test).await, "signed_out");
    let refused = sign_in(&test, &mut Browser::default(), alice.credentials()).await;
    assert_eq!(refused.error(), "sign_in_failed");
    let recovery = &alice.recovery_codes[0];
    let body = json!({"name": "alice", "password": PASSWORD, "recovery_code": recovery});
    let refused = sign_in(&test, &mut Browser::default(), body).await;
    assert_eq!(refused.error(), "sign_in_failed");
    // A right attempt from this address, so that the wrong ones above no longer slow it down.
    let there = sign_in(&test, &mut Browser::default(), bob.credentials()).await;
    assert_eq!(there.status, 204);
    wait_for_the_next_code(&test).await;
    assert_eq!(
        start(&test, &from_alice, "carol").await,
        "invalid_setup_code"
    );
    assert!(bob.browser.is_in(&test).await);
    assert_eq!(names(&test, &mut bob).await, ["alice", "bob"]);

    // The one who is left cannot leave too.
    let body = json!({"confirm": bob.confirm()});
    let last = bob
        .call(&test, "DELETE", "/api/v1/accounts/bob", body)
        .await;
    assert_eq!(last.error(), "last_account");

    // It can be repeated, and then only the last code works, for this name only.
    let second = reset(&test, "alice").await;
    assert_eq!(start(&test, &first, "alice").await, "invalid_setup_code");
    assert_eq!(start(&test, &second, "carol").await, "other_account");
    assert_eq!(start(&test, &second, "bob").await, "other_account");
    let mut alice = Person::join(&test, "alice", &second).await;
    assert_eq!(names(&test, &mut alice).await, ["alice", "bob"]);
    assert_eq!(start(&test, &second, "alice").await, "invalid_setup_code");
}

/// The command and the service both write to the database, and each has to wait for the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_account_works_while_the_service_is_writing() {
    let test = std::sync::Arc::new(site().await);
    let mut alice = Person::first(&test, "alice").await;
    let mut bob = Person::join(&test, "bob", &alice.offer(&test).await).await;
    let writing = tokio::spawn({
        let test = test.clone();
        async move {
            let mut count = 0;
            while alice.browser.is_in(&test).await || count < 20 {
                count += 1;
                let new = json!({"number": (200 + count).to_string(), "name": "Desk"});
                let made = bob.call(&test, "POST", "/api/v1/extensions", new).await;
                assert_eq!(made.status, 201, "{made:?}");
            }
            let list = bob.call(&test, "GET", "/api/v1/extensions", Value::Null);
            assert_eq!(list.await.json().as_array().unwrap().len(), count);
        }
    });
    for _ in 0..5 {
        reset(&test, "alice").await;
    }
    writing.await.unwrap();
}

/// Even the only account. There is always one, so the admin token stays off.
#[tokio::test]
async fn reset_account_does_not_bring_the_admin_token_back() {
    let mut test = site().await;
    let token = test.admin_token();
    Person::first(&test, "alice").await;
    reset(&test, "alice").await;
    test.stop().await;
    test.start_again().await;
    assert!(!test.path("data/admin-token").exists());
    let refused = test.call("GET", "/api/v1/status", &token, Value::Null);
    assert_eq!(refused.await.status, 401);
    assert_eq!(Browser::default().state(&test).await, "signed_out");
}

#[tokio::test]
async fn reset_account_explains_what_is_wrong() {
    let mut test = site().await;
    let explain = async |test: &TestServer, name: &str| {
        let output = run(test, &["reset-account", name]).await;
        assert!(!output.status.success() && output.stdout.is_empty());
        String::from_utf8(output.stderr).unwrap()
    };
    assert!(explain(&test, "alice").await.contains("setup-code"));
    let mut alice = Person::first(&test, "alice").await;
    assert!(
        explain(&test, "Bob")
            .await
            .contains("The accounts are: alice")
    );
    assert!(alice.browser.is_in(&test).await);
    assert!(!run(&test, &["reset-account"]).await.status.success());
    // An empty database would later look as if someone had removed all phones.
    test.stop().await;
    let database = test.path("data/rusterisk.db");
    std::fs::remove_file(&database).unwrap();
    assert!(explain(&test, "alice").await.contains("no database"));
    assert!(!database.exists());
}

/// Whoever goes back to the release before brings the old password back as well.
#[tokio::test]
async fn reset_account_changes_nothing_while_an_update_is_being_tried() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let trial = test.path("trial/trial");
    fs::write(&trial, "").unwrap();
    let refused = reset_account(&test.config, "alice", |_| true).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("an update is being tried"), "{refused}");
    // On a machine of an office, where nobody knows whether one is.
    let mut command = command(&test, SITE, &["reset-account", "alice"]);
    command.env_remove("RUSTERISK_DEV_LISTEN");
    let refused = spawn_blocking(move || command.output().unwrap());
    let refused = refused.await.unwrap();
    assert!(!refused.status.success());
    let refused = String::from_utf8(refused.stderr).unwrap();
    assert!(refused.contains("no folder /trial"), "{refused}");
    fs::remove_file(&trial).unwrap();
    assert!(alice.browser.is_in(&test).await);
}

/// Everything in an older copy of the data that let somebody in, tried afterwards.
#[tokio::test]
async fn restored_lets_nobody_in_from_before() {
    let mut test = TestServer::with(|config| config.url = Some(SITE.parse().unwrap())).await;
    let mut alice = Person::first(&test, "alice").await;
    let mut bob = Person::join(&test, "bob", &alice.offer(&test).await).await;
    let mut desks = Vec::new();
    for number in ["101", "102"] {
        let new = json!({"number": number, "name": "Reception"});
        let made = alice.call(&test, "POST", "/api/v1/extensions", new).await;
        let desk = made.json()["device"]["username"].clone();
        desks.push(desk.as_str().unwrap().to_owned());
    }
    let mut pairing_code = async || {
        let path = "/api/v1/extensions/101/pairing";
        let offered = alice.call(&test, "POST", path, Value::Null).await;
        offered.json()["code"].as_str().unwrap().to_owned()
    };
    let phone = test.pair_with(&pairing_code().await).await.json();
    let app = phone["sip"]["username"].as_str().unwrap();
    let token = phone["device_token"].as_str().unwrap();
    let unused_pairing_code = pairing_code().await;
    let unused_setup_code = bob.offer(&test).await;
    let address = "UPDATE extensions SET mail_to = 'sam@office.example' WHERE number = '102'";
    change(&test, address).await;
    test.engine.until(|site| site.extensions.len() == 2).await;

    // The program only finds out that this machine has no ID.
    test.stop().await;
    fs::write(test.path("machine/machine"), "none").unwrap();
    test.start_again().await;
    assert_eq!(alice.sign_in(&test).await.error(), "data_waits");
    let only_desks = |site: &link::Site| site.extensions.iter().all(|it| it.devices.len() == 1);
    test.engine.until(only_desks).await;

    // A mistake in the name is noticed before anything is asked.
    let (worked, _, asked) = run_and_answer(&test, &["restored", "carol"], "none\nyes\n").await;
    assert!(!worked);
    assert!(asked.starts_with("nothing was changed."), "{asked}");
    assert!(asked.contains("The accounts are: alice, bob"), "{asked}");

    // 102 has a new desk phone since then, and the address is still the right one.
    let arguments = ["restored", "alice"];
    let (worked, said, asked) = run_and_answer(&test, &arguments, "1 2 3\n2\nnone\nyes\n").await;
    assert!(worked, "{asked}");
    for shown in [
        format!("  1. {} of Reception (101)", desks[0]),
        format!("  2. {} of Reception (102)", desks[1]),
        "  1. sam@office.example for Reception (102)".to_owned(),
        "removes 1 desk phones and 0 addresses for good, and all 1 apps".to_owned(),
    ] {
        assert!(asked.contains(&shown), "{asked}");
    }
    let code = code_for("alice", &said);
    assert_eq!(test.ended().await, Ended::Data);
    test.stop().await;
    test.start_again().await;

    let only_one = |site: &link::Site| site.extensions[1].devices.is_empty();
    test.engine.until(only_one).await;
    assert!(test.knows(&desks[0]) && !test.knows(&desks[1]) && !test.knows(app));
    assert!(!alice.browser.is_in(&test).await && !bob.browser.is_in(&test).await);
    // From elsewhere, because wrong attempts slow down whoever comes next from there.
    alice.browser.address = Some("192.0.2.7".into());
    assert_eq!(alice.sign_in(&test).await.error(), "sign_in_failed");
    bob.browser.address = Some("192.0.2.8".into());
    let recovery = &bob.recovery_codes[0];
    let body = json!({"name": "bob", "password": PASSWORD, "recovery_code": recovery});
    let refused = sign_in(&test, &mut bob.browser, body).await;
    assert_eq!(refused.error(), "sign_in_failed");
    let refused = test
        .call("DELETE", "/api/v1/device", token, Value::Null)
        .await;
    assert_eq!(refused.status, 401);
    assert_eq!(test.pair_with(&unused_pairing_code).await.status, 403);
    let refused = start(&test, &unused_setup_code, "carol").await;
    assert_eq!(refused, "invalid_setup_code");
    assert!(!test.path("data/admin-token").exists());

    // The one who was named sets the account up again, and the address is still there.
    assert_eq!(start(&test, &code, "bob").await, "other_account");
    let mut alice = Person::join(&test, "alice", &code).await;
    assert_eq!(names(&test, &mut alice).await, ["alice", "bob"]);
    let path = "/api/v1/extensions/102/voicemail";
    let voicemail = alice.call(&test, "GET", path, Value::Null).await;
    assert_eq!(voicemail.json()["mail_to"], "sam@office.example");
}

/// Only someone at the server gets back in, and only by saying so. Otherwise, whoever can damage an
/// account could make a new first one.
#[tokio::test]
async fn when_the_only_account_is_damaged_someone_at_the_server_can_start_afresh() {
    for (damage, shown) in [
        ("UPDATE accounts SET name = 'Not A Name'", "Not A Name"),
        // A terminal would obey these: escape, new lines, a one-character escape sequence, delete,
        // and one that turns the direction of the text around.
        (
            "UPDATE accounts SET name = CAST(x'1b0d0ac29b7fe280aeff' AS TEXT)",
            "\"\\u{1b}\\r\\n\\u{9b}\\u{7f}\\u{202e}",
        ),
        (
            // Nothing may refer to an account that does not exist, or the server does not start.
            "DELETE FROM recovery_codes; DELETE FROM sessions; DELETE FROM known_browsers; \
             UPDATE accounts SET id = CAST(x'ff' AS TEXT)",
            "alice",
        ),
    ] {
        let mut test = site().await;
        let token = test.admin_token();
        test.create("101").await;
        let mut alice = Person::first(&test, "alice").await;
        change(&test, damage).await;
        let is_shut = async |test: &TestServer| {
            assert_eq!(Browser::default().state(test).await, "signed_out");
            let refused = test.call("GET", "/api/v1/status", &token, Value::Null);
            assert_eq!(refused.await.status, 401);
            assert!(!test.path("data/setup-code").exists());
            assert!(!test.path("data/admin-token").exists());
        };
        for answer in ["", "\n", "y\n", "YES\n", "no\nyes\n"] {
            let (worked, said, asked) = reset_and_answer(&test, "alice", answer).await;
            assert!(!worked && said.is_empty(), "{answer:?}: {said}");
            assert!(asked.contains(shown), "{asked}");
            assert!(asked.contains("nothing was changed"), "{asked}");
            let obeyed = |c: char| c != '\n' && c.is_control() || c == '\u{202e}';
            assert!(!asked.contains(obeyed), "{asked:?}");
        }
        is_shut(&test).await;
        test.stop().await;
        test.start_again().await;
        is_shut(&test).await;
        assert_ne!(alice.sign_in(&test).await.status, 204);

        let (worked, said, asked) = reset_and_answer(&test, "alice", "yes\n").await;
        assert!(worked, "{asked}");
        assert!(said.contains("start the server again"), "{said}");
        let code = test.path("data/setup-code");
        assert!(said.contains(code.to_str().unwrap()), "{said}");
        // The one that is running offers nothing.
        assert!(!code.exists());
        test.stop().await;
        test.start_again().await;
        // Even the same name is free again, and the phones are still there.
        let mut alice = Person::first(&test, "alice").await;
        let list = alice.call(&test, "GET", "/api/v1/extensions", Value::Null);
        assert_eq!(list.await.json()[0]["number"], "101");
        let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null);
        let record = record.await.json();
        let mut entries = record["entries"].as_array().unwrap().iter();
        let removed = entries.find(|entry| entry["action"] == "delete_account");
        let removed = removed.unwrap();
        assert_eq!(removed["who"]["kind"], "command");
        let account = removed["account"].as_str().unwrap();
        assert!(account.contains(shown.trim_start_matches('"')), "{account}");
    }
}

#[tokio::test]
async fn a_damaged_account_is_kept_while_there_is_another_one() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut bob = Person::join(&test, "bob", &alice.offer(&test).await).await;
    change(
        &test,
        "UPDATE accounts SET name = 'Not A Name' WHERE name = 'bob'",
    )
    .await;
    let (worked, _, asked) = reset_and_answer(&test, "bob", "yes\n").await;
    assert!(!worked);
    assert!(asked.contains("The accounts are: alice"), "{asked}");
    assert!(!asked.contains("yes"), "{asked}");
    // So it can still be repaired.
    change(
        &test,
        "UPDATE accounts SET name = 'bob' WHERE name = 'Not A Name'",
    )
    .await;
    assert_eq!(bob.sign_in(&test).await.status, 204);
}

/// One that nobody can sign in to does not count.
#[tokio::test]
async fn the_last_account_that_works_cannot_be_deleted() {
    let no_codes = "DELETE FROM recovery_codes \
                    WHERE account_id = (SELECT id FROM accounts WHERE name = 'bob')";
    let no_authenticator = "UPDATE accounts SET totp_secret = x'00' WHERE name = 'bob'";
    let no_password = "UPDATE accounts SET password_hash = 'x' WHERE name = 'bob'";
    let no_name = "UPDATE accounts SET name = 'Not A Name' WHERE name = 'bob'";
    for (damage, may_leave) in [
        (vec![no_name], false),
        (vec![no_password], false),
        (vec![no_codes, no_authenticator], false),
        // Each of these leaves another way in.
        (vec![no_codes], true),
        (vec![no_authenticator], true),
    ] {
        let test = site().await;
        let mut alice = Person::first(&test, "alice").await;
        Person::join(&test, "bob", &alice.offer(&test).await).await;
        for sql in &damage {
            change(&test, sql).await;
        }
        let body = json!({"confirm": alice.confirm()});
        let path = "/api/v1/accounts/alice";
        let left = alice.call(&test, "DELETE", path, body).await;
        if may_leave {
            assert_eq!(left.status, 204, "{damage:?}: {left:?}");
        } else {
            assert_eq!(left.error(), "last_account", "{damage:?}");
        }
        assert_eq!(alice.browser.is_in(&test).await, !may_leave);
    }
}

/// Someone may need them in order to repair just that.
#[tokio::test]
async fn the_commands_work_with_a_bad_site_address() {
    let mut test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    for bad in [
        "not an address",
        "http://pbx.example",
        "https://pbx.example/phones",
    ] {
        let healthy = run_at(&test, bad, &["healthcheck"]).await;
        assert!(healthy.status.success(), "{bad}: {healthy:?}");
    }
    let reset = ["reset-account", "alice"];
    let output = run_at(&test, "http://pbx.example", &reset).await;
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("give RUSTERISK_URL a valid address"),
        "{text}"
    );
    assert!(!alice.browser.is_in(&test).await);
    // It says no when it should.
    test.stop().await;
    let healthy = run_at(&test, SITE, &["healthcheck"]).await;
    assert!(!healthy.status.success());
}

/// It runs as the same user as the server, and that user has nothing to do with the pages.
#[tokio::test]
async fn the_user_of_the_health_check_gets_nothing_else() {
    let test = TestServer::without_engine(|config| {
        let WebUsers { front, own } = config.web_users;
        config.web_users = WebUsers {
            front: own,
            own: front,
        };
    })
    .await;
    let healthy = run(&test, &["healthcheck"]).await;
    assert!(healthy.status.success(), "{healthy:?}");
    let token = test.admin_token();
    for (method, path) in [
        ("GET", "/"),
        ("GET", "/api/v1/session"),
        ("GET", "/api/v1/status"),
        ("POST", "/healthz"),
        ("GET", "/healthz/"),
        ("GET", "/nothing"),
    ] {
        let answer = test.call(method, path, &token, Value::Null).await;
        assert_eq!(
            (answer.status, answer.error()),
            (403, "forbidden".into()),
            "{method} {path}"
        );
    }
}

/// The scripts of an update go by the number that it ends with. It works without a name, because
/// nobody may miss a call to emergency services for a mistake in the settings.
#[tokio::test]
async fn it_says_whether_calls_are_up() {
    let mut test = TestServer::without_engine(|config| {
        let WebUsers { front, own } = config.web_users;
        config.web_users = WebUsers {
            front: own,
            own: front,
        };
        config.name = None;
        // That limit is for clients.
        config.limits.requests_per_address = 0;
    })
    .await;
    test.engine.start_again();
    let mut nameless = command(&test, SITE, &["calls"]);
    nameless.env_remove("RUSTERISK_NAME");
    let quiet = spawn_blocking(move || nameless.output().unwrap());
    let quiet = quiet.await.unwrap();
    assert_eq!(quiet.status.code(), Some(0), "{quiet:?}");
    let text = String::from_utf8(quiet.stdout).unwrap();
    assert!(text.contains("No ordinary call is up.\nLAST CALL TO 000: there is none"));
    // The server answers the health check too, but nobody gets to the pages.
    let mut nameless = command(&test, SITE, &["healthcheck"]);
    nameless.env_remove("RUSTERISK_NAME");
    let unhealthy = spawn_blocking(move || nameless.output().unwrap());
    assert!(!unhealthy.await.unwrap().status.success());

    test.engine.has_emergency_legs(2);
    let call = Entry::Emergency {
        record: RecordId::parse(&"a".repeat(32)).unwrap(),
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
    test.engine.writes(Store::Emergency, call);
    until(async || test.engine.unconfirmed() == 0).await;
    let emergency = run(&test, &["calls"]).await;
    assert_eq!(emergency.status.code(), Some(9), "{emergency:?}");
    let text = String::from_utf8(emergency.stdout).unwrap();
    assert!(text.contains("\nA CALL TO 000 IS UP. "), "{text}");
    assert!(text.contains("days ago, on 1 Jan 1970, 00:00."), "{text}");

    test.stop().await;
    let unknown = run(&test, &["calls"]).await;
    assert_eq!(unknown.status.code(), Some(1), "{unknown:?}");
}

/// It says that it comes for nobody, and asks for the site that this server is for.
#[tokio::test]
async fn the_health_check_is_a_request_for_this_site() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("web.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let check = |name: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rusterisk-server"));
        command.arg("healthcheck").env_clear();
        command.env("RUSTERISK_WEB_SOCKET", &socket);
        command.env("RUSTERISK_NAME", name);
        spawn_blocking(move || command.output().unwrap().status.success())
    };
    let wanted = "1 0.0.0.0 0 1.3\nGET /healthz HTTP/1.1\r\nConnection: close\r\n\
                  Host: pbx.example\r\n\r\n";
    for (status, is_healthy) in [("200", true), ("421", false), ("503", false)] {
        let checked = check("pbx.example");
        let accepted = timeout(PATIENCE, listener.accept()).await;
        let (mut stream, _) = accepted.expect("it connects").unwrap();
        let mut request = vec![0; wanted.len()];
        stream.read_exact(&mut request).await.unwrap();
        assert_eq!(String::from_utf8(request).unwrap(), wanted);
        let answer = format!("HTTP/1.1 {status} \r\n\r\n");
        stream.write_all(answer.as_bytes()).await.unwrap();
        drop(stream);
        assert_eq!(checked.await.unwrap(), is_healthy, "{status}");
    }
    // One that takes the question and never answers is not healthy, and Docker waits for 5 s.
    let checked = check("pbx.example");
    let _silent = listener.accept().await.unwrap();
    let checked = timeout(Duration::from_millis(4500), checked).await;
    assert!(!checked.expect("it gives up").unwrap());
    // Without a name the server answers nobody.
    for name in ["", "https://pbx.example"] {
        assert!(!check(name).await.unwrap(), "{name}");
    }
}

/// A new release is asked before it takes the place of the old one.
#[tokio::test]
async fn a_copy_of_the_data_can_be_made_and_checked() {
    let test = TestServer::start().await;
    test.create("101").await;
    let made = run(&test, &["snapshot"]).await;
    assert!(made.status.success(), "{made:?}");
    let snapshot = test.path("data/snapshot/rusterisk.db");
    let said = String::from_utf8(made.stdout).unwrap();
    assert_eq!(said.trim_end(), snapshot.display().to_string());
    assert_eq!(mode(&snapshot), 0o600);
    let copy = test.path("data/before.new");
    fs::copy(&snapshot, &copy).unwrap();
    let good = check_database(&test.config, "before.new").await.unwrap();
    assert!(good.starts_with("before.new is good."), "{good}");
    fs::write(&copy, "this is something else entirely").unwrap();
    assert!(check_database(&test.config, "before.new").await.is_err());
    // The machine with the tests has not what an installed server has.
    let refused = run(&test, &["check-database", "before.new"]).await;
    assert!(!refused.status.success() && refused.stdout.is_empty());
    let refused = String::from_utf8(refused.stderr).unwrap();
    assert!(refused.contains("needs the compose.yaml"), "{refused}");
}

// The record

#[tokio::test]
async fn the_record_says_who_changed_what() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut bob = Person::join(&test, "bob", &alice.offer(&test).await).await;
    let new = json!({"number": "101", "name": "Reception"});
    let created = bob.call(&test, "POST", "/api/v1/extensions", new).await;
    let desk = created.json()["device"]["username"].clone();
    let body = json!({"new_password": "another good one", "confirm": bob.confirm()});
    bob.call(&test, "PUT", "/api/v1/account/password", body)
        .await;
    reset(&test, "bob").await;
    let body = json!({"confirm": alice.confirm()});
    alice
        .call(&test, "DELETE", "/api/v1/accounts/bob", body)
        .await;
    let code = &alice.recovery_codes[0];
    let body = json!({"name": "alice", "password": PASSWORD, "recovery_code": code});
    sign_in(&test, &mut alice.browser, body).await;
    // The authenticator may be in other hands here too.
    let code = &alice.recovery_codes[1];
    let body = json!({"confirm": {"password": PASSWORD, "recovery_code": code}});
    let offered = alice.call(&test, "POST", "/api/v1/accounts", body).await;
    assert_eq!(offered.status, 201);

    let page = async |alice: &mut Person, query: &str| {
        let path = format!("/api/v1/audit{query}");
        alice.call(&test, "GET", &path, Value::Null).await
    };
    let all = page(&mut alice, "").await.json();
    assert_eq!(all["more"], false);
    let entries = all["entries"].as_array().unwrap();
    let shown: Vec<_> = entries
        .iter()
        .map(|e| {
            assert_eq!(e.as_object().unwrap().len(), 20);
            assert_eq!(e["clock_wrong"], false);
            assert!(e["at"].as_str().unwrap().ends_with('Z'));
            let is_local = e["who"]["kind"] == "command";
            assert_eq!(e["address"].is_null(), is_local);
            json!([
                e["who"]["kind"],
                e["who"]["name"],
                e["action"],
                e["account"],
                e["extension"]
            ])
        })
        .collect();
    assert_eq!(
        shown,
        [
            json!(["account", "alice", "offer_account", null, null]),
            json!(["account", "alice", "use_recovery_code", "alice", null]),
            json!(["account", "alice", "sign_in", "alice", null]),
            json!(["account", "alice", "use_recovery_code", "alice", null]),
            json!(["account", "alice", "delete_account", "bob", null]),
            json!(["command", null, "reset_account", "bob", null]),
            json!(["account", "bob", "change_password", "bob", null]),
            json!(["account", "bob", "create_extension", null, "101"]),
            json!(["account", "bob", "create_account", "bob", null]),
            json!(["account", "alice", "offer_account", null, null]),
            json!(["account", "alice", "create_account", "alice", null]),
        ]
    );
    assert_eq!(entries[7]["device"], desk);

    // Page by page, nothing is missing and nothing comes twice.
    let mut pages = Vec::new();
    let mut before = String::new();
    loop {
        let part = page(&mut alice, &format!("?limit=3{before}")).await.json();
        let part_entries = part["entries"].as_array().unwrap().clone();
        before = format!("&before={}", part_entries.last().unwrap()["id"]);
        pages.push(part_entries.len());
        assert_eq!(
            &entries[pages.iter().sum::<usize>() - part_entries.len()..][..part_entries.len()],
            part_entries
        );
        if part["more"] == false {
            break;
        }
    }
    assert_eq!(pages, [3, 3, 3, 2]);
    for bad in [
        "?limit=0",
        "?limit=101",
        "?limit=x",
        "?before=x",
        "?limit=-1",
        // Otherwise somebody would take everything for what they have asked for.
        "?only=calls",
        "?only=Emergencies",
        "?only=",
        "?only=emergencies&only=emergencies",
        "?Only=emergencies",
        "?kind=emergency&limit=3",
    ] {
        let refused = page(&mut alice, bad).await;
        assert_eq!(
            (refused.status, refused.error()),
            (400, "invalid_query".into())
        );
    }
}

/// An account can be called like something else in the record, and is still told apart.
#[tokio::test]
async fn names_in_the_record_are_not_mistaken() {
    let test = site().await;
    let mut admin = Person::first(&test, "unknown").await;
    let guess = json!({"name": "unknown", "password": "wrong password", "totp": "000000"});
    sign_in(&test, &mut Browser::default(), guess).await;
    let mut entries = Vec::new();
    // A refusal is written down after the answer.
    while entries.len() < 2 {
        let audit = admin.call(&test, "GET", "/api/v1/audit", Value::Null).await;
        entries = audit.json()["entries"].as_array().unwrap().clone();
    }
    assert_eq!(entries[0]["who"], json!({"kind": "unknown", "name": null}));
    assert_eq!(entries[0]["refused"], true);
    assert_eq!(
        entries[1]["who"],
        json!({"kind": "account", "name": "unknown"})
    );
    assert_eq!(entries[1]["refused"], false);
}

/// What is kept for a session that has ended is not kept for ever.
#[tokio::test]
async fn ended_sessions_are_cleared_away() {
    let test = site().await;
    let alice = Person::first(&test, "alice").await;
    let_pass(&test, 31 * 60).await;
    assert_eq!(
        sign_in(&test, &mut Browser::default(), alice.credentials())
            .await
            .status,
        204
    );
    let sessions = sqlx::query("SELECT 1 FROM sessions");
    let sessions = sessions
        .fetch_all(&mut crate::people::database(&test).await)
        .await;
    assert_eq!(sessions.unwrap().len(), 1);
}
