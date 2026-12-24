//! The rules in "Signing in" of the contract, each with a test that fails without it.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::Row;
use tokio::time::{Instant, timeout};

use crate::{
    people::{
        Authenticator, BROWSER, Browser, PASSWORD, Person, SESSION, SITE, change, database,
        let_pass, setup_code, sign_in, site, wait_for_the_next_code,
    },
    support::{Held, Response, TestServer, mode, until},
};

async fn count(test: &TestServer, table: &str) -> i64 {
    let sql = format!("SELECT count(*) FROM {table}");
    let row = sqlx::query(&sql).fetch_one(&mut database(test).await).await;
    row.unwrap().get(0)
}

// The first account

#[tokio::test]
async fn the_first_account_needs_the_code_from_the_machine() {
    let test = site().await;
    let mut browser = Browser::default();
    assert_eq!(browser.state(&test).await, "setup");
    let code = setup_code(&test);
    assert_eq!(mode(&test.path("data/setup-code")), 0o600);
    let wrong = format!("{}0", &code[1..]);
    for guess in ["", &wrong, &test.admin_token()] {
        let body = json!({"code": guess, "name": "alice", "password": PASSWORD});
        let refused = browser.call(&test, "POST", "/api/v1/setup/start", body);
        let refused = refused.await;
        assert_eq!(
            (refused.status, refused.error()),
            (403, "invalid_setup_code".into())
        );
    }
    // Stored only as a hash.
    let row = sqlx::query("SELECT code_hash FROM setup_codes");
    let row = row.fetch_one(&mut database(&test).await).await.unwrap();
    assert_ne!(row.get::<String, _>(0), code);
}

#[tokio::test]
async fn nothing_is_saved_until_the_authenticator_works() {
    let test = site().await;
    let mut browser = Browser::default();
    let code = setup_code(&test);
    // Typed by hand, so in another form.
    let typed = format!("{} {}", code[..13].to_uppercase(), &code[13..]);
    let body = json!({"code": typed, "name": "alice", "password": PASSWORD});
    let started = browser.call(&test, "POST", "/api/v1/setup/start", body.clone());
    let started = started.await.json();
    let fields: Vec<_> = started.as_object().unwrap().keys().collect();
    assert_eq!(fields, ["enrolment", "totp_secret", "totp_url"]);
    let secret = started["totp_secret"].as_str().unwrap();
    let url = started["totp_url"].as_str().unwrap();
    assert!(url.starts_with("otpauth://totp/Rusterisk:alice?") && url.contains(secret));
    let finish = json!({"enrolment": started["enrolment"], "totp": "000000"});
    let wrong = browser
        .call(&test, "POST", "/api/v1/setup/finish", finish)
        .await;
    assert_eq!((wrong.status, wrong.error()), (403, "wrong_code".into()));
    assert_eq!(count(&test, "accounts").await, 0);
    assert_eq!(browser.state(&test).await, "setup");
    assert_eq!(setup_code(&test), code);

    // The code was not used up, so it can be started again.
    let started = browser
        .call(&test, "POST", "/api/v1/setup/start", body)
        .await
        .json();
    let totp = Authenticator::from(&started).code();
    let finish = json!({"enrolment": started["enrolment"], "totp": totp});
    let done = browser
        .call(&test, "POST", "/api/v1/setup/finish", finish)
        .await;
    assert_eq!(done.status, 201);
    let codes = done.json()["recovery_codes"].clone();
    let codes: Vec<String> = serde_json::from_value(codes).unwrap();
    assert_eq!(codes.len(), 10);
    assert_eq!(browser.state(&test).await, "signed_in");
    assert!(browser.is_in(&test).await);
}

/// The answer has the recovery codes, but the account is worth more: without it, the person has to
/// start again with an authenticator that already has an entry which will never work.
#[tokio::test]
async fn an_account_is_made_even_if_the_caller_hangs_up() {
    let test = site().await;
    let mut browser = Browser::default();
    let body = json!({"code": setup_code(&test), "name": "alice", "password": PASSWORD});
    let started = browser
        .call(&test, "POST", "/api/v1/setup/start", body)
        .await;
    let started = started.json();
    let authenticator = Authenticator::from(&started);

    // Another program has the database, so the change has to wait.
    let mut other = database(&test).await;
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut other)
        .await
        .unwrap();
    let body = json!({"enrolment": started["enrolment"], "totp": authenticator.code()});
    let finish = browser.call(&test, "POST", "/api/v1/setup/finish", body);
    let finish = timeout(Duration::from_millis(500), finish).await;
    assert!(finish.is_err(), "{finish:?}");
    sqlx::query("ROLLBACK").execute(&mut other).await.unwrap();

    until(async || !test.path("data/setup-code").exists()).await;
    let body = json!({"name": "alice", "password": PASSWORD, "totp": authenticator.next_code()});
    assert_eq!(sign_in(&test, &mut browser, body).await.status, 204);
}

#[tokio::test]
async fn five_wrong_codes_end_the_enrolment() {
    let test = site().await;
    let mut browser = Browser::default();
    let body = json!({"code": setup_code(&test), "name": "alice", "password": PASSWORD});
    let started = browser.call(&test, "POST", "/api/v1/setup/start", body);
    let started = started.await.json();
    let mut finish = async |totp: String| {
        let body = json!({"enrolment": started["enrolment"], "totp": totp});
        browser
            .call(&test, "POST", "/api/v1/setup/finish", body)
            .await
            .error()
    };
    for _ in 0..4 {
        assert_eq!(finish("000000".into()).await, "wrong_code");
    }
    assert_eq!(finish("000000".into()).await, "enrolment_ended");
    let right = Authenticator::from(&started).code();
    assert_eq!(finish(right).await, "enrolment_ended");
}

#[tokio::test]
async fn the_setup_code_and_the_admin_token_end_with_the_first_account() {
    let mut test = site().await;
    let (code, token) = (setup_code(&test), test.admin_token());
    let status = async |test: &TestServer| {
        let status = test.call("GET", "/api/v1/status", &token, Value::Null);
        status.await.status
    };
    assert_eq!(status(&test).await, 200);
    let mut alice = Person::first(&test, "alice").await;
    for name in ["setup-code", "admin-token"] {
        assert!(!test.path("data").join(name).exists(), "{name}");
    }
    let start = json!({"code": code, "name": "bob", "password": PASSWORD});
    for restarted in [false, true] {
        assert_eq!(status(&test).await, 401);
        let mut other = Browser::default();
        let again = other.call(&test, "POST", "/api/v1/setup/start", start.clone());
        assert_eq!(again.await.error(), "invalid_setup_code");
        assert_eq!(other.state(&test).await, "signed_out");
        if !restarted {
            // Even if the files are put back.
            std::fs::write(test.path("data/admin-token"), &token).unwrap();
            std::fs::write(test.path("data/setup-code"), &code).unwrap();
            test.stop().await;
            test.start_again().await;
        }
    }
    assert!(!test.path("data/admin-token").exists());
    // A restart does not sign anyone out.
    assert!(alice.browser.is_in(&test).await);
}

#[tokio::test]
async fn weak_passwords_and_bad_names_are_refused_before_anything_starts() {
    let test = site().await;
    let mut browser = Browser::default();
    for (name, password, error) in [
        ("Alice", PASSWORD, "invalid_account_name"),
        ("alice", "too short", "invalid_password"),
        ("alice", "password1234", "common_password"),
        ("alice.example", "Alice.Example", "common_password"),
    ] {
        let body = json!({"code": setup_code(&test), "name": name, "password": password});
        let refused = browser.call(&test, "POST", "/api/v1/setup/start", body);
        let refused = refused.await;
        assert_eq!((refused.status, refused.error()), (400, error.into()));
    }
}

// Signing in

fn without_date(response: &Response) -> String {
    let lines = response
        .head
        .lines()
        .filter(|line| !line.starts_with("date: "));
    lines.collect::<Vec<_>>().join("\n") + &response.body
}

#[tokio::test]
async fn a_failed_sign_in_does_not_say_which_part_was_wrong() {
    let test = site_behind_a_proxy().await;
    let alice = Person::first(&test, "alice").await;
    let mut answers = Vec::new();
    for (field, wrong) in [
        ("name", "bob"),
        ("name", "Not a name!"),
        ("password", "wrong password"),
        ("totp", "000000"),
        ("totp", ""),
        ("recovery_code", "0000-0000-0000-0000"),
    ] {
        let mut body = alice.credentials();
        body[field] = json!(wrong);
        if field == "recovery_code" {
            body.as_object_mut().unwrap().remove("totp");
        }
        // The name is not slowed down yet, and each has an address of its own.
        change(&test, "UPDATE accounts SET totp_step = 0").await;
        let address = format!("X-Forwarded-For: 192.0.2.{}\r\n", answers.len());
        let headers = format!("Origin: {SITE}\r\nContent-Type: application/json\r\n{address}");
        let mut browser = Browser::default();
        if answers.len() >= 4 {
            // Three wrong attempts for one name are free. A known browser has its own.
            browser
                .cookies
                .insert(BROWSER.into(), alice.browser.cookies[BROWSER].clone());
        }
        let answer = browser.send(&test, "POST", "/api/v1/session", &headers, body);
        let answer = answer.await;
        assert_eq!(
            (answer.status, answer.error()),
            (403, "sign_in_failed".into())
        );
        assert!(!answer.head.contains("set-cookie"));
        answers.push(without_date(&answer));
    }
    answers.dedup();
    assert_eq!(answers.len(), 1, "{answers:?}");
}

#[tokio::test]
async fn all_three_parts_are_needed() {
    let test = site().await;
    let alice = Person::first(&test, "alice").await;
    for (field, wrong) in [
        ("password", json!("wrong password")),
        ("totp", json!("000000")),
        ("totp", json!(alice.authenticator.after(4))),
    ] {
        let mut body = alice.credentials();
        body[field] = wrong;
        let answer = sign_in(&test, &mut alice.browser.clone(), body).await;
        assert_eq!(answer.error(), "sign_in_failed", "{field}");
    }
    for remove in ["name", "password", "totp"] {
        let mut body = alice.credentials();
        body.as_object_mut().unwrap().remove(remove);
        let answer = sign_in(&test, &mut Browser::default(), body).await;
        assert_eq!(
            (answer.status, answer.error()),
            (400, "invalid_body".into())
        );
    }
}

#[tokio::test]
async fn a_code_works_once() {
    let test = site().await;
    let alice = Person::first(&test, "alice").await;
    let mut browser = Browser::default();
    let (now, next) = (alice.credentials(), alice.authenticator.next_code());
    assert_eq!(sign_in(&test, &mut browser, now.clone()).await.status, 204);
    let again = sign_in(&test, &mut browser, now.clone()).await;
    assert_eq!(again.error(), "sign_in_failed");
    // The next one works, and after it the one before does not, even if it was never used.
    let mut later = now.clone();
    later["totp"] = json!(next);
    assert_eq!(sign_in(&test, &mut browser, later).await.status, 204);
    let earlier = sign_in(&test, &mut browser, now).await;
    assert_eq!(earlier.error(), "sign_in_failed");
}

#[tokio::test]
async fn one_code_used_twice_at_the_same_moment_signs_in_once() {
    let test = site().await;
    let alice = Person::first(&test, "alice").await;
    let body = alice.credentials();
    let (mut one, mut two) = (alice.browser.clone(), alice.browser.clone());
    let (one, two) = tokio::join!(
        sign_in(&test, &mut one, body.clone()),
        sign_in(&test, &mut two, body),
    );
    let mut both = [one.status, two.status];
    both.sort_unstable();
    assert_eq!(both, [204, 403]);
}

#[tokio::test]
async fn a_recovery_code_replaces_the_authenticator_once() {
    let test = site().await;
    let alice = Person::first(&test, "alice").await;
    let with = |code: &str| json!({"name": "alice", "password": PASSWORD, "recovery_code": code});
    let mut browser = Browser::default();
    let first = &alice.recovery_codes[0];
    assert_eq!(sign_in(&test, &mut browser, with(first)).await.status, 204);
    assert!(browser.is_in(&test).await);
    let again = sign_in(&test, &mut browser, with(first)).await;
    assert_eq!(again.error(), "sign_in_failed");
    let mut wrong = with(&alice.recovery_codes[1]);
    wrong["password"] = json!("wrong password");
    let wrong = sign_in(&test, &mut browser, wrong).await;
    assert_eq!(wrong.error(), "sign_in_failed");
    // The wrong password did not use it up.
    let typed = alice.recovery_codes[1].replace('-', "").to_uppercase();
    assert_eq!(sign_in(&test, &mut browser, with(&typed)).await.status, 204);
    assert_eq!(count(&test, "recovery_codes").await, 8);
    let row = sqlx::query("SELECT code_hash FROM recovery_codes");
    let rows = row.fetch_all(&mut database(&test).await).await.unwrap();
    assert!(rows.iter().all(|row| row.get::<String, _>(0).len() == 64));
}

// Sessions

#[tokio::test]
async fn a_session_ends_after_30_minutes_without_use() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    for _ in 0..3 {
        let_pass(&test, 29 * 60).await;
        assert!(alice.browser.is_in(&test).await, "it was used");
    }
    let_pass(&test, 30 * 60).await;
    assert_eq!(alice.browser.state(&test).await, "signed_out");
    assert!(!alice.browser.is_in(&test).await);
}

#[tokio::test]
async fn a_session_ends_after_12_hours_however_much_it_is_used() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    for _ in 0..24 {
        assert!(alice.browser.is_in(&test).await);
        let_pass(&test, 29 * 60 + 58).await;
    }
    assert!(alice.browser.is_in(&test).await);
    let_pass(&test, 60).await;
    assert!(!alice.browser.is_in(&test).await);
}

/// Such as while somebody copies it.
#[tokio::test]
async fn whoever_is_signed_in_can_look_while_another_program_holds_the_database() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut other = database(&test).await;
    let mut sql = async |statement| {
        let done = sqlx::raw_sql(statement).execute(&mut other);
        done.await.unwrap();
    };
    let new = json!({"number": "101", "name": "Reception"});
    // One that wants to write, and one that only reads.
    for hold in ["BEGIN IMMEDIATE", "BEGIN; SELECT * FROM site"] {
        // Otherwise the next use is still the same one, and nothing has to be saved.
        let_pass(&test, 60).await;
        sql(hold).await;
        assert!(alice.browser.is_in(&test).await);
        // Only the first try to save something takes five seconds.
        let start = Instant::now();
        assert!(alice.browser.is_in(&test).await);
        assert!(start.elapsed() < Duration::from_secs(4), "{hold}");

        let refused = alice.call(&test, "POST", "/api/v1/extensions", new.clone());
        let refused = refused.await;
        assert_eq!(
            (refused.status, refused.error()),
            (503, "database_held".into())
        );
        assert!(refused.head.contains("retry-after: 60"), "{refused:?}");
        sql("ROLLBACK").await;
    }
    let made = alice.call(&test, "POST", "/api/v1/extensions", new).await;
    assert_eq!(made.status, 201, "{made:?}");
}

#[tokio::test]
async fn whoever_is_signed_in_can_look_while_the_disk_is_full() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let_pass(&test, 60).await;
    let mut database = database(&test).await;
    let mut sql = async |statement| {
        let done = sqlx::raw_sql(statement).execute(&mut database);
        done.await.unwrap();
    };
    sql("CREATE TRIGGER full BEFORE UPDATE ON sessions \
         BEGIN SELECT RAISE(ABORT, 'no room'); END")
    .await;
    for _ in 0..3 {
        assert!(alice.browser.is_in(&test).await);
    }
    // It is not called used, so it ends as if nobody had been there.
    sql("DROP TRIGGER full").await;
    let_pass(&test, 29 * 60).await;
    assert!(!alice.browser.is_in(&test).await);
}

#[tokio::test]
async fn what_a_page_asks_by_itself_does_not_keep_a_session_going() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let expires = async |browser: &mut Browser| {
        let session = browser.call(&test, "GET", "/api/v1/session", Value::Null);
        session.await.json()["expires_at"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let_pass(&test, 15 * 60).await;
    let before = expires(&mut alice.browser).await;
    let background = "X-Rusterisk-Background: 1\r\n";
    let status = alice
        .browser
        .send(&test, "GET", "/api/v1/status", background, Value::Null)
        .await;
    assert_eq!(status.status, 200);
    assert_eq!(expires(&mut alice.browser).await, before);
    let status = alice
        .call(&test, "GET", "/api/v1/status", Value::Null)
        .await;
    assert_eq!(status.status, 200);
    assert!(expires(&mut alice.browser).await > before);
}

#[tokio::test]
async fn every_sign_in_makes_a_new_session_and_ends_the_one_before() {
    let test = site().await;
    let alice = Person::first(&test, "alice").await;
    let mut before = alice.browser.clone();
    let mut browser = alice.browser.clone();
    assert_eq!(
        sign_in(&test, &mut browser, alice.credentials())
            .await
            .status,
        204
    );
    assert_ne!(browser.cookies[SESSION], before.cookies[SESSION]);
    assert!(browser.is_in(&test).await);
    assert!(!before.is_in(&test).await);
    // A session that someone planted is not taken over.
    let planted = "ab".repeat(32);
    let mut browser = Browser::default();
    browser.cookies.insert(SESSION.into(), planted.clone());
    browser.cookies.insert(BROWSER.into(), planted.clone());
    wait_for_the_next_code(&test).await;
    assert_eq!(
        sign_in(&test, &mut browser, alice.credentials())
            .await
            .status,
        204
    );
    assert_ne!(browser.cookies[SESSION], planted);
    assert_ne!(browser.cookies[BROWSER], planted);
}

#[tokio::test]
async fn cookies_are_protected_and_stored_as_hashes() {
    let test = site().await;
    let alice = Person::first(&test, "alice").await;
    let mut browser = Browser::default();
    let answer = sign_in(&test, &mut browser, alice.credentials()).await;
    let set: Vec<_> = answer
        .head
        .lines()
        .filter(|l| l.starts_with("set-cookie"))
        .collect();
    assert_eq!(set.len(), 2);
    for cookie in set {
        assert!(cookie.starts_with("set-cookie: __host-rusterisk"));
        for part in ["; path=/", "; secure", "; httponly", "; samesite=strict"] {
            assert!(cookie.contains(part), "{cookie}: {part}");
        }
    }
    let (session, known) = (&browser.cookies[SESSION], &browser.cookies[BROWSER]);
    assert_eq!((session.len() * 4, known.len() * 4), (256, 256));
    let stored = std::fs::read(test.path("data/rusterisk.db")).unwrap();
    for secret in [session, known] {
        assert!(!stored.windows(64).any(|part| part == secret.as_bytes()));
    }
}

#[tokio::test]
async fn signing_out_ends_the_session() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut copy = alice.browser.clone();
    let answer = alice
        .call(&test, "DELETE", "/api/v1/session", Value::Null)
        .await;
    assert_eq!(answer.status, 204);
    assert!(!alice.browser.cookies.contains_key(SESSION));
    assert!(alice.browser.cookies.contains_key(BROWSER));
    assert!(!copy.is_in(&test).await);
}

// Requests from other sites

#[tokio::test]
async fn changes_from_other_sites_are_refused() {
    let test = site().await;
    let code = setup_code(&test);
    let mut alice = Person::first(&test, "alice").await;
    let json_type = "Content-Type: application/json\r\n";
    let new = json!({"number": "101", "name": "Reception"});
    let setup = json!({"code": code, "name": "bob", "password": PASSWORD});
    let finish = json!({"enrolment": "x", "totp": "000000"});
    for (method, path, body) in [
        ("POST", "/api/v1/extensions", new.clone()),
        ("DELETE", "/api/v1/extensions/101", Value::Null),
        ("DELETE", "/api/v1/session", Value::Null),
        (
            "POST",
            "/api/v1/accounts",
            json!({"confirm": alice.confirm()}),
        ),
        ("POST", "/api/v1/session", alice.credentials()),
        ("POST", "/api/v1/setup/start", setup),
        ("POST", "/api/v1/setup/finish", finish),
    ] {
        for headers in [
            json_type.to_owned(),
            format!("{json_type}Origin: https://evil.example\r\n"),
            // What a proxy or a client says about the address does not matter.
            format!(
                "{json_type}Origin: https://evil.example\r\nX-Forwarded-Host: evil.example\r\n\
                 X-Forwarded-Proto: https\r\n"
            ),
            format!("{json_type}Origin: https://anything\r\n"),
            format!("{json_type}Origin: http://pbx.example\r\n"),
            format!("{json_type}Origin: null\r\n"),
            format!("{json_type}Referer: {SITE}/\r\n"),
            format!("Origin: {SITE}\r\n"),
            format!("Origin: {SITE}\r\nContent-Type: text/plain\r\n"),
        ] {
            let sent = alice
                .browser
                .send(&test, method, path, &headers, body.clone());
            let refused = sent.await;
            assert_eq!(refused.status, 403, "{method} {path} {headers:?}");
            assert_eq!(refused.error(), "wrong_origin");
        }
    }
    assert!(alice.browser.is_in(&test).await);
    let created = alice.call(&test, "POST", "/api/v1/extensions", new).await;
    assert_eq!(created.status, 201);
}

#[tokio::test]
async fn pairing_and_tokens_need_no_site() {
    let test = site().await;
    // The admin token and the app send no Origin.
    test.create("101").await;
    let phone = test.pair("101").await;
    let token = phone["device_token"].as_str().unwrap();
    let gone = test.call("DELETE", "/api/v1/device", token, Value::Null);
    assert_eq!(gone.await.status, 200);
}

#[tokio::test]
async fn without_its_address_nobody_can_sign_in() {
    let test = TestServer::without_engine(|_| {}).await;
    let mut browser = Browser::default();
    let body = json!({"code": setup_code(&test), "name": "alice", "password": PASSWORD});
    let refused = browser.call(&test, "POST", "/api/v1/setup/start", body);
    assert_eq!(refused.await.error(), "sign_in_off");
    assert_eq!(browser.state(&test).await, "off");
}

// Requests that take their time

fn head(person: &Person, method: &str, path: &str) -> String {
    let cookie = &person.browser.cookies[SESSION];
    format!("{method} {path} HTTP/1.1\r\nOrigin: {SITE}\r\nCookie: {SESSION}={cookie}\r\n")
}

/// Whoever is removed could otherwise still add a phone for half a minute.
#[tokio::test]
async fn a_request_does_not_outlive_its_session() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let bob = Person::join(&test, "bob", &alice.offer(&test).await).await;
    let new = json!({"number": "101", "name": "Reception"});
    let adding = head(&bob, "POST", "/api/v1/extensions");
    let adding = Held::open(test.addr(), &adding, &new).await;
    // Looking changes nothing, but shows who has which phone.
    let looking = head(&bob, "GET", "/api/v1/extensions");
    let looking = Held::open(test.addr(), &looking, &json!({})).await;
    let body = json!({"confirm": alice.confirm()});
    let removed = alice.call(&test, "DELETE", "/api/v1/accounts/bob", body);
    assert_eq!(removed.await.status, 204);
    for held in [adding, looking] {
        let refused = held.finish().await;
        assert_eq!(
            (refused.status, refused.error()),
            (401, "unauthorized".into())
        );
    }
    assert_eq!(count(&test, "extensions").await, 0);
}

/// Someone else is signed in as Alice and wants to put their own authenticator in place of hers.
#[tokio::test]
async fn a_new_password_stops_an_authenticator_that_is_being_replaced() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut intruder = Person {
        name: "alice".into(),
        browser: Browser::default(),
        authenticator: Authenticator::from(&json!({"totp_secret": "A".repeat(32)})),
        recovery_codes: Vec::new(),
    };
    let body = alice.credentials();
    let there = sign_in(&test, &mut intruder.browser, body).await;
    assert_eq!(there.status, 204);
    wait_for_the_next_code(&test).await;
    let start = "/api/v1/account/authenticator/start";
    let body = json!({"confirm": alice.confirm()});
    let started = intruder.call(&test, "POST", start, body).await.json();
    wait_for_the_next_code(&test).await;
    let code = Authenticator::from(&started).code();
    let body = json!({"enrolment": started["enrolment"], "totp": code});
    let head = head(&intruder, "POST", "/api/v1/account/authenticator/finish");
    let held = Held::open(test.addr(), &head, &body).await;

    let body = json!({"new_password": "another good one", "confirm": alice.confirm()});
    let changed = alice.call(&test, "PUT", "/api/v1/account/password", body);
    assert_eq!(changed.await.status, 204);
    assert_eq!(held.finish().await.error(), "unauthorized");
    wait_for_the_next_code(&test).await;
    let mut body = alice.credentials();
    body["password"] = json!("another good one");
    assert_eq!(sign_in(&test, &mut alice.browser, body).await.status, 204);
}

#[tokio::test]
async fn a_request_does_not_outlive_the_admin_token() {
    let test = site().await;
    let head = format!(
        "POST /api/v1/extensions HTTP/1.1\r\nAuthorization: Bearer {}\r\n",
        test.admin_token()
    );
    let new = json!({"number": "101", "name": "Reception"});
    let held = Held::open(test.addr(), &head, &new).await;
    Person::first(&test, "alice").await;
    assert_eq!(held.finish().await.status, 401);
    assert_eq!(count(&test, "extensions").await, 0);
}

/// Scripts stop working then, and whoever looks after them has to learn why.
#[tokio::test]
async fn the_admin_token_says_that_it_has_ended() {
    let test = site().await;
    let status = async |token: &str| {
        let answer = test.call("GET", "/api/v1/status", token, Value::Null).await;
        assert_eq!(answer.status, 401);
        answer.error()
    };
    let token = test.admin_token();
    assert_eq!(status("guess").await, "unauthorized");
    Person::first(&test, "alice").await;
    assert_eq!(status(&token).await, "admin_token_ended");
    // Nobody learns whether they had the right one.
    assert_eq!(status("guess").await, "admin_token_ended");
    assert_eq!(status("").await, "unauthorized");
}

// Confirmed routes

/// Each with what it needs besides the confirmation.
fn confirmed_routes() -> [(&'static str, &'static str, Value); 4] {
    [
        ("POST", "/api/v1/accounts", json!({})),
        ("DELETE", "/api/v1/accounts/alice", json!({})),
        (
            "PUT",
            "/api/v1/account/password",
            json!({"new_password": "another good one"}),
        ),
        ("POST", "/api/v1/account/authenticator/start", json!({})),
    ]
}

#[tokio::test]
async fn confirmed_routes_need_the_password_and_a_code() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    for (method, path, body) in confirmed_routes() {
        let mut attempts = vec![body.clone()];
        for (field, wrong) in [("password", "wrong password"), ("totp", "000000")] {
            let mut body = body.clone();
            body["confirm"] = alice.confirm();
            body["confirm"][field] = json!(wrong);
            attempts.push(body);
        }
        for attempt in attempts {
            let refused = alice.call(&test, method, path, attempt).await;
            assert_eq!(refused.status, 403, "{method} {path}: {refused:?}");
            assert_eq!(refused.error(), "confirm_failed");
        }
        // A right one starts both counts again.
        alice.offer(&test).await;
    }
}

#[tokio::test]
async fn a_confirmation_uses_the_code_up() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let confirm = json!({"confirm": alice.confirm()});
    let offer = alice.call(&test, "POST", "/api/v1/accounts", confirm.clone());
    assert_eq!(offer.await.status, 201);
    let again = alice.call(&test, "POST", "/api/v1/accounts", confirm).await;
    assert_eq!(again.error(), "confirm_failed");
    let recovery = &alice.recovery_codes[0];
    let confirm = json!({"confirm": {"password": PASSWORD, "recovery_code": recovery}});
    let offer = alice.call(&test, "POST", "/api/v1/accounts", confirm.clone());
    assert_eq!(offer.await.status, 201);
    let again = alice.call(&test, "POST", "/api/v1/accounts", confirm).await;
    assert_eq!(again.error(), "confirm_failed");
}

#[tokio::test]
async fn a_mistake_in_the_rest_does_not_use_the_code_up() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut body = json!({"new_password": "password1234", "confirm": alice.confirm()});
    let path = "/api/v1/account/password";
    let refused = alice.call(&test, "PUT", path, body.clone()).await;
    assert_eq!(refused.error(), "common_password");
    body["new_password"] = json!("another good one");
    assert_eq!(alice.call(&test, "PUT", path, body).await.status, 204);
}

#[tokio::test]
async fn five_wrong_confirmations_end_the_session() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut wrong = json!({"confirm": alice.confirm()});
    wrong["confirm"]["password"] = json!("wrong password");
    let mut answers = Vec::new();
    while answers.len() < 5 {
        let answer = alice
            .call(&test, "POST", "/api/v1/accounts", wrong.clone())
            .await;
        match answer.status {
            // They are slowed down like wrong sign-ins.
            429 => tokio::time::sleep(Duration::from_millis(200)).await,
            status => answers.push(status),
        }
    }
    assert_eq!(answers, [403, 403, 403, 403, 401]);
    assert!(!alice.browser.is_in(&test).await);
}

#[tokio::test]
async fn a_wrong_confirmation_counts_as_a_wrong_sign_in() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let mut wrong = json!({"confirm": alice.confirm()});
    wrong["confirm"]["totp"] = json!("000000");
    for _ in 0..3 {
        let answer = alice.call(&test, "POST", "/api/v1/accounts", wrong.clone());
        assert_eq!(answer.await.status, 403);
    }
    let mut browser = alice.browser.clone();
    let waiting = sign_in(&test, &mut browser, alice.credentials()).await;
    assert_eq!(
        (waiting.status, waiting.error()),
        (429, "too_many_attempts".into())
    );
}

#[tokio::test]
async fn the_admin_token_cannot_do_what_needs_an_account() {
    let test = site().await;
    for (method, path, mut body) in confirmed_routes() {
        body["confirm"] = json!({"password": PASSWORD, "totp": "000000"});
        let refused = test.admin(method, path, body).await;
        assert_eq!(
            (refused.status, refused.error()),
            (403, "needs_account".into())
        );
    }
}

// Guessing

fn wait_of(response: &Response) -> u64 {
    assert_eq!(response.status, 429, "{response:?}");
    let line = response
        .head
        .lines()
        .find_map(|l| l.strip_prefix("retry-after: "));
    line.unwrap().parse().unwrap()
}

/// From addresses of their own, which a trusted proxy passes on.
async fn guess(test: &TestServer, address: &str, name: &str) -> Response {
    let headers = format!(
        "Origin: {SITE}\r\nContent-Type: application/json\r\nX-Forwarded-For: {address}\r\n"
    );
    let body = json!({"name": name, "password": "wrong password", "totp": "000000"});
    let mut stranger = Browser::default();
    stranger
        .send(test, "POST", "/api/v1/session", &headers, body)
        .await
}

async fn site_behind_a_proxy() -> TestServer {
    TestServer::without_engine(|config| {
        config.url = Some(SITE.parse().unwrap());
        config.trusted_proxies = "127.0.0.1".parse().unwrap();
    })
    .await
}

/// The connections of a proxy are not limited, so one client could otherwise have all of them.
#[tokio::test]
async fn unfinished_sign_ins_and_setups_are_limited_for_each_client() {
    // More than there are places for checking passwords, so they do not take those either.
    const LIMIT: usize = 3;
    let test = TestServer::without_engine(|config| {
        config.url = Some(SITE.parse().unwrap());
        config.trusted_proxies = "127.0.0.1".parse().unwrap();
        config.limits.arriving_per_address = LIMIT;
    })
    .await;
    let (here, there) = ("192.0.2.1", "192.0.2.2");
    for (name, path) in [
        ("alice", "/api/v1/session"),
        ("bob", "/api/v1/setup/start"),
        ("carol", "/api/v1/setup/finish"),
    ] {
        let head = format!("POST {path} HTTP/1.1\r\nOrigin: {SITE}\r\nX-Forwarded-For: {here}\r\n");
        let mut unfinished = Vec::new();
        for _ in 0..LIMIT {
            unfinished.push(Held::open(test.addr(), &head, &json!({})).await);
        }
        let refused = guess(&test, here, name).await;
        assert_eq!(
            (refused.status, refused.error()),
            (429, "too_many_requests".into()),
            "{path}"
        );
        assert_eq!(guess(&test, there, name).await.error(), "sign_in_failed");
        for held in unfinished {
            assert_eq!(held.finish().await.error(), "invalid_body", "{path}");
        }
    }
}

#[tokio::test]
async fn wrong_attempts_slow_down_the_name_and_the_address() {
    let test = site_behind_a_proxy().await;
    Person::first(&test, "alice").await;
    // Unknown names are treated in the same way.
    for (name, network) in [("alice", "198.51.100"), ("nobody", "203.0.113")] {
        for n in 1..=3 {
            let address = format!("{network}.{n}");
            assert_eq!(guess(&test, &address, name).await.status, 403);
        }
        let elsewhere = format!("{network}.9");
        assert!(wait_of(&guess(&test, &elsewhere, name).await) <= 2);
    }
    for name in ["a", "b", "c"] {
        assert_eq!(guess(&test, "192.0.2.1", name).await.status, 403);
    }
    wait_of(&guess(&test, "192.0.2.1", "d").await);
    assert_eq!(guess(&test, "192.0.2.2", "d").await.status, 403);
}

#[tokio::test]
async fn strangers_cannot_keep_the_owner_waiting() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    // From the same address, and more often than would ever be let through.
    for _ in 0..3 {
        assert_eq!(guess(&test, "", "alice").await.status, 403);
    }
    wait_of(&guess(&test, "", "alice").await);
    let mut stranger = Browser::default();
    wait_of(&sign_in(&test, &mut stranger, alice.credentials()).await);
    stranger.cookies.insert(BROWSER.into(), "ab".repeat(32));
    wait_of(&sign_in(&test, &mut stranger, alice.credentials()).await);

    // Signed out, but the browser is known.
    alice.browser.cookies.remove(SESSION);
    let mut owner = alice.browser.clone();
    assert_eq!(
        sign_in(&test, &mut owner, alice.credentials()).await.status,
        204
    );
    // Its own mistakes count, and only for itself.
    let mut wrong = alice.credentials();
    wrong["password"] = json!("wrong password");
    for _ in 0..3 {
        let mistake = sign_in(&test, &mut owner, wrong.clone()).await;
        assert_eq!(mistake.status, 403);
    }
    wait_of(&sign_in(&test, &mut owner, wrong.clone()).await);
}

#[tokio::test]
async fn the_cookie_of_a_known_browser_gives_no_access() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    alice.browser.cookies.remove(SESSION);
    assert!(!alice.browser.is_in(&test).await);
    let known = alice.browser.cookies[BROWSER].clone();
    alice.browser.cookies.insert(SESSION.into(), known);
    assert!(!alice.browser.is_in(&test).await);
}

#[tokio::test]
async fn wrong_setup_codes_slow_down_the_address() {
    let test = site().await;
    let mut browser = Browser::default();
    let body = json!({"code": "guess", "name": "alice", "password": PASSWORD});
    for _ in 0..3 {
        let wrong = browser.call(&test, "POST", "/api/v1/setup/start", body.clone());
        assert_eq!(wrong.await.status, 403);
    }
    wait_of(
        &browser
            .call(&test, "POST", "/api/v1/setup/start", body)
            .await,
    );
}

// The record

/// The refusals of one kind, as the account that they name.
async fn refused(test: &TestServer, action: &str) -> Vec<Option<String>> {
    let sql = "SELECT account FROM audit WHERE kind LIKE '%refusal' AND who_kind = 'unknown' \
               AND who_name IS NULL AND action = ? ORDER BY id";
    let rows = sqlx::query(sql).bind(action);
    let rows = rows.fetch_all(&mut database(test).await).await.unwrap();
    rows.iter().map(|row| row.get(0)).collect()
}

#[tokio::test]
async fn a_refused_sign_in_names_only_an_account_that_exists() {
    let test = site_behind_a_proxy().await;
    let mut alice = Person::first(&test, "alice").await;
    guess(&test, "192.0.2.1", "alice").await;
    until(async || refused(&test, "sign_in").await.len() == 1).await;
    guess(&test, "192.0.2.2", "my-secret-password").await;
    until(async || refused(&test, "sign_in").await.len() == 2).await;
    assert_eq!(
        refused(&test, "sign_in").await,
        [Some("alice".into()), None]
    );
    let stored = std::fs::read(test.path("data/rusterisk.db")).unwrap();
    let typed = b"my-secret-password";
    assert!(!stored.windows(typed.len()).any(|part| part == typed));

    let body = json!({"confirm": {"password": "wrong password", "totp": "000000"}});
    alice.call(&test, "POST", "/api/v1/accounts", body).await;
    until(async || refused(&test, "confirm").await == [Some("alice".to_owned())]).await;
}

/// Then someone else may know the password. Only the record says so, and not the answer.
#[tokio::test]
async fn a_right_password_with_a_wrong_code_is_recorded_as_that() {
    let test = site_behind_a_proxy().await;
    let mut alice = Person::first(&test, "alice").await;
    let code = alice.authenticator.code();
    let known = &mut alice.browser;
    for (password, totp, action) in [
        ("wrong password", code.as_str(), "sign_in"),
        (PASSWORD, "000000", "second_factor"),
    ] {
        let body = json!({"name": "alice", "password": password, "totp": totp});
        let refused_in = sign_in(&test, known, body).await;
        assert_eq!(refused_in.error(), "sign_in_failed");
        until(async || refused(&test, action).await == [Some("alice".to_owned())]).await;
        assert_eq!(
            count(&test, "audit WHERE action = 'second_factor'").await,
            i64::from(action == "second_factor")
        );
        // The next attempt may come at once.
        tokio::time::sleep(Duration::from_millis(1100)).await;
    }
}

/// So that people can see whether someone else signs in as them.
#[tokio::test]
async fn sign_ins_are_recorded_with_their_address() {
    let test = site_behind_a_proxy().await;
    let mut alice = Person::first(&test, "alice").await;
    let headers = format!(
        "Origin: {SITE}\r\nContent-Type: application/json\r\nX-Forwarded-For: 192.0.2.7\r\n"
    );
    let body = alice.credentials();
    let mut elsewhere = Browser::default();
    let there = elsewhere.send(&test, "POST", "/api/v1/session", &headers, body);
    assert_eq!(there.await.status, 204);
    let audit = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let newest = &audit.json()["entries"][0];
    assert_eq!(newest["action"], "sign_in");
    assert_eq!(newest["refused"], false);
    assert_eq!(newest["address"], "192.0.2.7");
    assert_eq!(newest["who"], json!({"kind": "account", "name": "alice"}));
}
