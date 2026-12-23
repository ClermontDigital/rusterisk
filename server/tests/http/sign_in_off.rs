//! Whatever is wrong with signing in, phones need the service: an Asterisk without files waits for
//! them, and someone may have to remove a lost phone.

use std::{fs, path::Path};

use serde_json::{Value, json};

use crate::{
    people::{Browser, PASSWORD, Person, SITE, change, setup_code, sign_in, site},
    support::TestServer,
};

/// A directory instead of a file stops even root, whom a file mode would not.
fn make_unreadable(path: &Path) {
    fs::remove_file(path).unwrap();
    fs::create_dir(path).unwrap();
}

/// As when a disk was replaced: Asterisk has no files, and starts only when it gets them.
fn lose_the_generated_files(test: &TestServer) {
    for name in ["pjsip_devices.conf", "directory.conf", "manager_users.conf"] {
        fs::remove_file(test.path("generated").join(name)).unwrap();
    }
}

type Break = fn(&mut TestServer);

/// As a bad one is taken. See `Config::from_lookup`.
const NO_ADDRESS: Break = |test| test.config.url = None;
const DAMAGED_KEY: Break = |test| fs::write(test.path("data/totp-key"), "damaged").unwrap();
const UNREADABLE_KEY: Break = |test| make_unreadable(&test.path("data/totp-key"));
const UNWRITABLE_KEY: Break = |test| {
    fs::remove_file(test.path("data/totp-key")).unwrap();
    // Where the new key is written first.
    fs::create_dir(test.path("data/.totp-key.tmp")).unwrap();
};
const DAMAGED_CODE: Break = |test| fs::write(test.path("data/setup-code"), "\u{1}").unwrap();
const UNREADABLE_CODE: Break = |test| make_unreadable(&test.path("data/setup-code"));

async fn restart_with(test: &mut TestServer, fault: Break) {
    test.stop().await;
    lose_the_generated_files(test);
    fault(test);
    test.start_again().await;
}

#[tokio::test]
async fn before_the_first_account_nothing_about_signing_in_stops_the_phones() {
    for (name, fault) in [
        ("no address", NO_ADDRESS),
        ("damaged key", DAMAGED_KEY),
        ("unreadable key", UNREADABLE_KEY),
        ("unwritable key", UNWRITABLE_KEY),
        ("damaged code", DAMAGED_CODE),
        ("unreadable code", UNREADABLE_CODE),
    ] {
        let mut test = site().await;
        let code = setup_code(&test);
        let desk = test.create("101").await;
        let desk = desk["device"]["username"].as_str().unwrap();
        let phone = test.pair("101").await;
        restart_with(&mut test, fault).await;

        for file in ["pjsip_devices.conf", "directory.conf"] {
            assert!(
                test.read(&format!("generated/{file}")).contains(desk),
                "{name}"
            );
        }
        let mut browser = Browser::default();
        assert_eq!(browser.state(&test).await, "off", "{name}");
        let body = json!({"code": code, "name": "alice", "password": PASSWORD});
        let start = browser.call(&test, "POST", "/api/v1/setup/start", body);
        let start = start.await;
        assert_eq!(
            (start.status, start.error()),
            (503, "sign_in_off".into()),
            "{name}"
        );
        // Phones and scripts carry on.
        let token = phone["device_token"].as_str().unwrap();
        let left = test.call("DELETE", "/api/v1/device", token, Value::Null);
        assert_eq!(left.await.status, 200, "{name}");
        let removed = test.admin("DELETE", "/api/v1/extensions/101", Value::Null);
        assert_eq!(removed.await.status, 200, "{name}");
    }
}

#[tokio::test]
async fn whoever_is_signed_in_can_still_remove_a_phone() {
    for (name, fault) in [
        ("damaged key", DAMAGED_KEY),
        ("unreadable key", UNREADABLE_KEY),
    ] {
        let mut test = site().await;
        let desk = test.create("101").await;
        let desk = desk["device"]["username"].as_str().unwrap();
        let mut alice = Person::first(&test, "alice").await;
        restart_with(&mut test, fault).await;

        assert!(test.read("generated/pjsip_devices.conf").contains(desk));
        assert_eq!(alice.browser.state(&test).await, "signed_in", "{name}");
        let path = format!("/api/v1/devices/{desk}");
        let removed = alice.call(&test, "DELETE", &path, json!({})).await;
        assert_eq!(removed.status, 200, "{name}");
        assert!(!test.read("generated/pjsip_devices.conf").contains(desk));

        // Everything that checks a password says why it does not.
        let body = json!({"confirm": alice.confirm()});
        for (method, path, body) in [
            ("POST", "/api/v1/accounts", body.clone()),
            ("DELETE", "/api/v1/accounts/alice", body),
            ("POST", "/api/v1/session", alice.credentials()),
        ] {
            let refused = alice.call(&test, method, path, body).await;
            assert_eq!(refused.error(), "sign_in_off", "{name}: {method} {path}");
        }
        assert_eq!(Browser::default().state(&test).await, "off", "{name}");
    }
}

/// Repairing it is all it takes.
#[tokio::test]
async fn signing_in_works_again_after_a_repair() {
    let mut test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let key = test.read("data/totp-key");
    restart_with(&mut test, DAMAGED_KEY).await;
    assert_eq!(alice.sign_in(&test).await.error(), "sign_in_off");
    test.stop().await;
    fs::write(test.path("data/totp-key"), key).unwrap();
    test.start_again().await;
    assert_eq!(alice.sign_in(&test).await.status, 204);
}

#[tokio::test]
async fn a_bad_admin_token_file_stops_only_the_token() {
    for fault in [
        (|test| fs::write(test.path("data/admin-token"), "").unwrap()) as Break,
        |test| make_unreadable(&test.path("data/admin-token")),
    ] {
        let mut test = site().await;
        let desk = test.create("101").await;
        let desk = desk["device"]["username"].as_str().unwrap();
        let token = test.admin_token();
        restart_with(&mut test, fault).await;
        assert!(test.read("generated/directory.conf").contains(desk));
        for token in [&token, "damaged"] {
            let refused = test.call("GET", "/api/v1/status", token, Value::Null);
            assert_eq!(refused.await.status, 401);
        }
        let mut alice = Person::first(&test, "alice").await;
        assert!(alice.browser.is_in(&test).await);
    }
}

#[tokio::test]
async fn a_damaged_account_does_not_keep_the_others_out() {
    for name in ["'Not A Name'", "CAST(x'ff' AS TEXT)"] {
        let mut test = site().await;
        test.create("101").await;
        let mut alice = Person::first(&test, "alice").await;
        let mut bob = Person::join(&test, "bob", &alice.offer(&test).await).await;
        let sql = format!("UPDATE accounts SET name = {name} WHERE name = 'bob'");
        change(&test, &sql).await;
        restart_with(&mut test, |_| {}).await;
        assert!(test.read("generated/directory.conf").contains("[101]"));
        assert_eq!(alice.sign_in(&test).await.status, 204);
        let list = alice.call(&test, "GET", "/api/v1/accounts", Value::Null);
        let list = list.await.json();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["name"], "alice");
        let body = bob.credentials();
        let refused = sign_in(&test, &mut bob.browser, body).await;
        assert_eq!(refused.error(), "sign_in_failed");
    }
}

#[tokio::test]
async fn without_an_address_the_pages_are_not_open_to_other_sites() {
    let mut test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    restart_with(&mut test, NO_ADDRESS).await;
    for origin in [SITE, "https://evil.example"] {
        let headers = format!("Origin: {origin}\r\nContent-Type: application/json\r\n");
        let body = json!({"number": "101", "name": "Reception"});
        let refused = alice
            .browser
            .send(&test, "POST", "/api/v1/extensions", &headers, body);
        assert_eq!(refused.await.error(), "sign_in_off");
    }
}
