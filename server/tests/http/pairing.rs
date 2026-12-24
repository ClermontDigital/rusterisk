use std::{
    fs,
    time::{Duration, SystemTime},
};

use ::types::{DeviceKind, KeyHash};
use rusterisk_server::time::rfc3339;
use serde_json::{Value, json};
use tokio::task::JoinSet;

use crate::{
    people::{Browser, PASSWORD, Person, change, sign_in, site, wait_for_the_next_code},
    support::TestServer,
};

const APNS: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn push() -> Value {
    json!({"provider": "apns", "token": APNS, "environment": "sandbox"})
}

#[tokio::test]
async fn a_phone_gets_everything_it_needs() {
    let test = TestServer::start().await;
    test.create("101").await;
    let path = "/api/v1/extensions/101/pairing";
    let offered = test.admin("POST", path, Value::Null).await.json();
    // In this format the order of the text is the order of time.
    let from_now = |seconds| rfc3339(SystemTime::now() + Duration::from_secs(seconds));
    let expires = offered["expires_at"].as_str().unwrap().to_owned();
    assert!(expires > from_now(570) && expires <= from_now(600));

    let response = test.pair_with(offered["code"].as_str().unwrap()).await;
    assert_eq!(response.status, 201);
    let paired = response.json();
    let (token, sip) = (&paired["device_token"], &paired["sip"]);
    assert_eq!(
        paired,
        json!({
            "device_token": token,
            "extension": "101",
            "name": "Reception",
            "sip": {
                "username": sip["username"],
                "password": sip["password"],
                "realm": "rusterisk",
                "connection_key": sip["connection_key"],
                "ws_url": "wss://pbx.example/ws",
            },
            "applied": true,
        })
    );
    assert_eq!(token.as_str().unwrap().len(), 64);
    let username = sip["username"].as_str().unwrap();
    // The engine gets the hash of the key, which is no use to anyone who finds it.
    let key = sip["connection_key"].as_str().unwrap();
    let extension = test.extension("101").unwrap();
    let app = extension.devices.iter().find(|d| d.id.as_str() == username);
    let app = app.expect("the engine has the phone");
    assert_eq!(app.kind, DeviceKind::App);
    assert_eq!(app.connection_key, Some(KeyHash::of(key)));
    assert!(!format!("{extension:?}").contains(key));

    let token = token.as_str().unwrap();
    let response = test.call("PUT", "/api/v1/device/push", token, push()).await;
    assert_eq!(response.status, 204, "{response:?}");
    let response = test.call("DELETE", "/api/v1/device", token, Value::Null);
    assert!(response.await.applied());
    assert!(!test.knows(username));
}

#[tokio::test]
async fn a_code_works_once_even_for_two_phones_at_the_same_moment() {
    let test = std::sync::Arc::new(TestServer::start().await);
    test.create("101").await;
    let code = test.pairing_code("101").await;
    let mut phones = JoinSet::new();
    for _ in 0..10 {
        let (test, code) = (test.clone(), code.clone());
        phones.spawn(async move { test.pair_with(&code).await.status });
    }
    let mut statuses = phones.join_all().await;
    statuses.sort_unstable();
    assert_eq!(statuses[0], 201);
    assert!(statuses[1..].iter().all(|status| *status == 403));
}

#[tokio::test]
async fn used_expired_and_invented_codes_look_the_same() {
    let test = TestServer::start().await;
    test.create("101").await;
    let used = test.pairing_code("101").await;
    assert_eq!(test.pair_with(&used).await.status, 201);

    let short = TestServer::with(|config| config.timing.pairing_code_life = Duration::ZERO).await;
    short.create("101").await;
    let expired = short.pairing_code("101").await;

    let answers = [
        test.pair_with(&used).await,
        short.pair_with(&expired).await,
        test.pair_with("0123456789abcdefghjkmnpqrs").await,
        test.pair_with("").await,
    ];
    for answer in &answers {
        assert_eq!(answer.status, 403);
        assert_eq!(answer.error(), "invalid_code");
        assert_eq!(answer.body, answers[0].body);
    }
}

#[tokio::test]
async fn a_cancelled_code_pairs_nothing() {
    let test = TestServer::start().await;
    test.create("101").await;
    test.create("102").await;
    let (cancelled, other) = (
        test.pairing_code("101").await,
        test.pairing_code("101").await,
    );
    let cancel = async |number: &str, code: &str| {
        let path = format!("/api/v1/extensions/{number}/pairing");
        test.admin("DELETE", &path, json!({"code": code})).await
    };
    // Only with the extension it was made for.
    assert_eq!(cancel("102", &cancelled).await.status, 404);
    assert_eq!(cancel("101", &cancelled).await.status, 204);
    assert_eq!(test.pair_with(&cancelled).await.status, 403);
    // Whoever cancels a code learns when a phone was faster.
    assert_eq!(test.pair_with(&other).await.status, 201);
    for code in [&cancelled, &other, "invented"] {
        let late = cancel("101", code).await;
        assert_eq!((late.status, late.error()), (404, "not_found".into()));
    }
    let record = test.admin("GET", "/api/v1/audit", Value::Null).await;
    assert_eq!(record.body.matches("cancel_pairing").count(), 1);
    assert!(!record.body.contains(&cancelled));
}

/// However it ends.
#[tokio::test]
async fn a_code_works_as_long_as_the_session_that_made_it() {
    let test = site().await;
    test.create("101").await;
    let by_token = test.pairing_code("101").await;
    let used_in_time = test.pairing_code("101").await;
    assert_eq!(test.pair_with(&used_in_time).await.status, 201);
    let mut alice = Person::first(&test, "alice").await;
    // The admin token has ended with the first account.
    let refused = test.pair_with(&by_token).await;
    assert_eq!(
        (refused.status, refused.error()),
        (403, "invalid_code".into())
    );

    let offer = async |browser: &mut Browser| {
        let path = "/api/v1/extensions/101/pairing";
        let offered = browser.call(&test, "POST", path, Value::Null).await;
        assert_eq!(offered.status, 201, "{offered:?}");
        offered.json()["code"].as_str().unwrap().to_owned()
    };
    for end in [
        "signs out",
        "new password elsewhere",
        "12 hours",
        "30 minutes",
        "nothing",
    ] {
        let mut here = Browser::default();
        let signed_in = sign_in(&test, &mut here, alice.credentials()).await;
        assert_eq!(signed_in.status, 204, "{signed_in:?}");
        wait_for_the_next_code(&test).await;
        let code = offer(&mut here).await;
        match end {
            "signs out" => {
                let gone = here.call(&test, "DELETE", "/api/v1/session", Value::Null);
                assert_eq!(gone.await.status, 204);
            }
            "new password elsewhere" => {
                let body = json!({"new_password": PASSWORD, "confirm": alice.confirm()});
                let path = "/api/v1/account/password";
                assert_eq!(alice.call(&test, "PUT", path, body).await.status, 204);
                wait_for_the_next_code(&test).await;
            }
            "12 hours" => {
                change(&test, "UPDATE sessions SET created_at = created_at - 43200").await;
            }
            "30 minutes" => {
                let unused = "UPDATE sessions SET last_used_at = last_used_at - 1800";
                change(&test, unused).await;
            }
            _ => {}
        }
        let paired = test.pair_with(&code).await;
        let wanted = if end == "nothing" { 201 } else { 403 };
        assert_eq!(paired.status, wanted, "{end}");
    }

    assert_eq!(alice.sign_in(&test).await.status, 204);
    wait_for_the_next_code(&test).await;
    let for_bob = alice.offer(&test).await;
    let mut bob = Person::join(&test, "bob", &for_bob).await;
    let code = offer(&mut bob.browser).await;
    let body = json!({"confirm": alice.confirm()});
    let removed = alice.call(&test, "DELETE", "/api/v1/accounts/bob", body);
    assert_eq!(removed.await.status, 204);
    assert_eq!(test.pair_with(&code).await.status, 403);
}

/// A start of the server ends every pairing that was under way.
#[tokio::test]
async fn a_code_ends_with_the_run_of_the_server_that_made_it() {
    let mut test = TestServer::start().await;
    test.create("101").await;
    let (code, token) = (test.pairing_code("101").await, test.admin_token());
    test.stop().await;
    fs::remove_file(test.path("data/admin-token")).unwrap();
    test.start_again().await;
    assert_ne!(test.admin_token(), token);
    let refused = test.pair_with(&code).await;
    assert_eq!(
        (refused.status, refused.error()),
        (403, "invalid_code".into())
    );
    test.pair("101").await;
}

#[tokio::test]
async fn a_mistake_in_the_request_does_not_use_up_the_code() {
    let test = TestServer::start().await;
    test.create("101").await;
    let code = test.pairing_code("101").await;
    for (name, platform) in [("Phone", "windows"), ("", "ios"), ("a\nb", "ios")] {
        let body = json!({"code": code, "device_name": name, "platform": platform});
        assert_eq!(
            test.call("POST", "/api/v1/pair", "", body).await.status,
            400
        );
    }
    assert_eq!(test.pair_with(&code).await.status, 201);
}

#[tokio::test]
async fn guessing_codes_is_slowed_down() {
    let test = TestServer::with(|config| config.pair_attempts_per_minute = 3).await;
    test.create("101").await;
    // Pairing many phones is not guessing, and neither is a mistake in the request.
    for _ in 0..4 {
        test.pair("101").await;
        let mistake = test.call("POST", "/api/v1/pair", "", json!({})).await;
        assert_eq!(mistake.status, 400);
    }
    for _ in 0..3 {
        assert_eq!(test.pair_with("guess").await.status, 403);
    }
    let code = test.pairing_code("101").await;
    let response = test.pair_with(&code).await;
    assert_eq!(response.status, 429);
    assert_eq!(response.error(), "too_many_attempts");
    assert!(response.head.contains("retry-after: "));
    // Only pairing is limited.
    let status = test.admin("GET", "/api/v1/status", Value::Null).await;
    assert_eq!(status.status, 200);
}

#[tokio::test]
async fn an_extension_has_a_limited_number_of_devices() {
    let test = TestServer::start().await;
    test.create("101").await;
    for _ in 0..9 {
        test.pair("101").await;
    }
    let response = test.pair_with(&test.pairing_code("101").await).await;
    assert_eq!(response.status, 409);
    assert_eq!(response.error(), "too_many_devices");
}

#[tokio::test]
async fn pairing_needs_an_extension() {
    let test = TestServer::start().await;
    for number in ["101", "abc", "911"] {
        let path = format!("/api/v1/extensions/{number}/pairing");
        let response = test.admin("POST", &path, Value::Null).await;
        assert_eq!(response.status, 404);
    }
}

/// Without this the phone would be paired and then never connect.
#[tokio::test]
async fn pairing_needs_an_address_for_the_app() {
    let mut test = TestServer::start().await;
    test.create("101").await;
    test.stop().await;
    let address = test.config.ws_url.take();
    test.start_again().await;
    let path = "/api/v1/extensions/101/pairing";
    let refused = test.admin("POST", path, Value::Null).await;
    for response in [refused, test.pair_with("guess").await] {
        assert_eq!(response.status, 409);
        assert_eq!(response.error(), "no_app_address");
    }
    test.stop().await;
    test.config.ws_url = address;
    test.start_again().await;
    test.pair("101").await;
}

#[tokio::test]
async fn devices_cannot_act_on_each_other_or_as_the_admin() {
    let test = TestServer::start().await;
    test.create("101").await;
    test.create("102").await;
    let (one, two) = (test.pair("101").await, test.pair("102").await);
    let one_token = one["device_token"].as_str().unwrap();
    let two_token = two["device_token"].as_str().unwrap();
    let two_name = two["sip"]["username"].as_str().unwrap();

    // Naming the other device, in every place a name could go, changes nothing for it.
    let mut body = push();
    body["username"] = json!(two_name);
    body["device"] = json!(two_name);
    for path in [
        "/api/v1/device/push",
        &format!("/api/v1/device/push?username={two_name}"),
    ] {
        let response = test.call("PUT", path, one_token, body.clone()).await;
        assert_eq!(response.status, 204);
    }
    for (method, path) in [
        ("DELETE", format!("/api/v1/devices/{two_name}")),
        ("DELETE", "/api/v1/extensions/102".to_owned()),
        ("POST", "/api/v1/extensions/102/pairing".to_owned()),
        ("DELETE", "/api/v1/extensions/102/pairing".to_owned()),
        ("GET", "/api/v1/extensions".to_owned()),
        ("GET", "/api/v1/status".to_owned()),
    ] {
        let response = test.call(method, &path, one_token, json!({})).await;
        assert_eq!(response.status, 401, "{method} {path}");
    }
    for path in [
        format!("/api/v1/device/{two_name}"),
        format!("/api/v1/device/../devices/{two_name}"),
        format!("/api/v1/device%2F..%2Fdevices%2F{two_name}"),
    ] {
        let response = test.call("DELETE", &path, one_token, Value::Null).await;
        assert!(
            [401, 404].contains(&response.status),
            "{path}: {response:?}"
        );
    }

    let path = format!("/api/v1/device?username={two_name}");
    let response = test.call("DELETE", &path, one_token, json!({"username": two_name}));
    assert!(response.await.applied());
    // The first is gone and the second is not.
    assert!(!test.knows(one["sip"]["username"].as_str().unwrap()));
    assert!(test.knows(two_name));
    let response = test.call("PUT", "/api/v1/device/push", one_token, push());
    assert_eq!(response.await.status, 401);
    let response = test.call("PUT", "/api/v1/device/push", two_token, push());
    assert_eq!(response.await.status, 204);
}

#[tokio::test]
async fn the_admin_token_and_a_hash_are_not_device_tokens() {
    let test = TestServer::start().await;
    test.create("101").await;
    let phone = test.pair("101").await;
    let list = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    assert!(!list.body.contains("token"));
    let sip = &phone["sip"];
    for token in [
        test.admin_token(),
        sip["password"].as_str().unwrap().to_owned(),
        sip["username"].as_str().unwrap().to_owned(),
        sip["connection_key"].as_str().unwrap().to_owned(),
        "%".to_owned(),
        "' OR 1=1 --".to_owned(),
    ] {
        let response = test.call("PUT", "/api/v1/device/push", &token, push());
        assert_eq!(response.await.status, 401);
    }
}

#[tokio::test]
async fn push_details_are_checked() {
    let test = TestServer::start().await;
    test.create("101").await;
    let phone = test.pair("101").await;
    let token = phone["device_token"].as_str().unwrap();
    for (field, value, code) in [
        ("provider", "mqtt", "invalid_provider"),
        ("token", "../x", "invalid_push_token"),
        ("environment", "test", "invalid_environment"),
    ] {
        let mut body = push();
        body[field] = json!(value);
        let response = test.call("PUT", "/api/v1/device/push", token, body).await;
        assert_eq!(response.status, 400);
        assert_eq!(response.error(), code);
    }
}

#[tokio::test]
async fn a_phone_cannot_change_its_push_details_all_the_time() {
    let test = TestServer::start().await;
    test.create("101").await;
    let (first, second) = (test.pair("101").await, test.pair("101").await);
    let change = async |phone: &Value, body: Value| {
        let token = phone["device_token"].as_str().unwrap();
        test.call("PUT", "/api/v1/device/push", token, body).await
    };
    // A mistake is not a change.
    assert_eq!(change(&first, json!({})).await.status, 400);
    for _ in 0..10 {
        assert_eq!(change(&first, push()).await.status, 204);
    }
    let refused = change(&first, push()).await;
    assert_eq!(refused.status, 429);
    assert_eq!(refused.error(), "too_many_attempts");
    assert!(refused.head.contains("retry-after: "));
    assert_eq!(change(&second, push()).await.status, 204);
}
