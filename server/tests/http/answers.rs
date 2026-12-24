//! The answers that the web pages are tested with. They are in a file, so that those tests do not
//! need this server. When an answer changes, the pages have to follow.

use std::fs;

use ::types::DeviceId;
use serde_json::{Value, json};

use crate::{
    people::{Person, SITE, wait_for_the_next_code},
    support::{Message, Response, TestServer, until},
};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/answers.json");

/// When this fails, it has written the file anew. `npm run check` in `web/` then says what the
/// pages do not know yet.
#[tokio::test]
async fn the_web_pages_are_tested_with_what_this_server_answers() {
    let mut now = answers().await;
    settle("", &mut now, &mut Vec::new());
    let known = fs::read_to_string(FILE).unwrap_or_default();
    if serde_json::from_str::<Value>(&known).ok() != Some(now.clone()) {
        fs::write(FILE, format!("{now:#}\n")).unwrap();
        panic!("tests/answers.json was not right. It is now:\n{now:#}");
    }
}

/// Everything that differs each time becomes the same.
fn settle(name: &str, value: &mut Value, phones: &mut Vec<String>) {
    match value {
        Value::Array(all) => {
            for one in all {
                settle(name, one, phones);
            }
        }
        Value::Object(all) => {
            for (name, one) in all {
                settle(name, one, phones);
            }
        }
        Value::String(text) => match name {
            "username" | "device" => {
                if !phones.contains(text) {
                    phones.push(text.clone());
                }
                let place = phones.iter().position(|phone| phone == text);
                *text = format!("d{}", place.unwrap() + 1);
            }
            "password" | "code" | "setup_code" | "enrolment" | "totp_secret" | "totp_url" => {
                *text = "secret".into();
            }
            "delete_on" => *text = "2026-05-01".into(),
            _ if text.len() == 20 && text.ends_with('Z') => *text = "2026-01-31T09:30:00Z".into(),
            _ => {}
        },
        _ => {}
    }
}

async fn answers() -> Value {
    let test = TestServer::with(|config| config.url = Some(SITE.parse().unwrap())).await;
    let extension = test.create("101").await;
    let audit = get(&test, "audit?limit=1").await;
    let pairing = post(&test, "extensions/101/pairing").await;
    let paired = test.pair_with(pairing["code"].as_str().unwrap()).await;
    assert_eq!(paired.status, 201);
    let extensions = get(&test, "extensions").await;
    let phone = post(&test, "extensions/101/devices").await;
    let fine = status(&test, |now| now["voicemail"]["state"] == "ready").await;

    test.engine.stop();
    until(async || get(&test, "status").await["engine"] == "unreachable").await;
    let name = json!({"name": "Front desk"});
    let renamed = test.admin("PATCH", "/api/v1/extensions/101", name).await;
    assert!(!renamed.applied());
    let unreachable = get(&test, "status").await;
    test.engine.start_again();
    test.until_status("connected", false).await;

    // The engine fails after a stolen phone was removed.
    let stolen = test.create("102").await["device"]["username"].clone();
    let stolen = DeviceId::parse(stolen.as_str().unwrap()).unwrap();
    let before = test.engine.site().unwrap();
    test.engine.has_signed_in(&[stolen]);
    let removed = test.admin("DELETE", "/api/v1/extensions/102", Value::Null);
    assert!(removed.await.applied());
    test.engine.sets_its_site_aside(before);
    test.engine.start_again();
    let previous = status(&test, |now| now["removed_phones"][0].is_object()).await;
    test.engine.has_signed_in(&[]);
    assert_eq!(post(&test, "engine/try-again").await["applied"], true);

    let small = test.engine.site().unwrap().for_emergency();
    test.engine.sets_its_site_aside(small);
    test.engine.start_again();
    let emergency_only = status(&test, |now| now["set_aside"].is_object()).await;
    assert_eq!(post(&test, "engine/try-again").await["applied"], true);

    test.engine.dislikes(&["extension 103"]);
    test.create("103").await;
    let left_out = status(&test, |now| now["problems"][0].is_object()).await;

    test.leave("101", &Message::new(1, 5)).await;
    let voicemail = get(&test, "extensions/101/voicemail").await;

    // This ends the time of the admin token.
    let mut anna = Person::first(&test, "anna").await;
    let session = anna.call(&test, "GET", "/api/v1/session", Value::Null);
    let session = good(session.await);
    let accounts = anna.call(&test, "GET", "/api/v1/accounts", Value::Null);
    let accounts = good(accounts.await);
    let body = json!({"confirm": anna.confirm()});
    let invited = anna.call(&test, "POST", "/api/v1/accounts", body);
    let invited = good(invited.await);
    wait_for_the_next_code(&test).await;
    let body = json!({"confirm": anna.confirm()});
    let path = "/api/v1/account/authenticator/start";
    let enrolment = good(anna.call(&test, "POST", path, body).await);

    json!({
        "GET status": {
            "fine": fine,
            "unreachable": unreachable,
            "previous": previous,
            "emergency_only": emergency_only,
            "left_out": left_out,
        },
        "GET extensions": extensions,
        "GET extensions/101/voicemail": voicemail,
        "GET audit": audit,
        "GET session": session,
        "GET accounts": accounts,
        "POST extensions": extension,
        "POST extensions/101/devices": phone,
        "POST extensions/101/pairing": pairing,
        "POST accounts": invited,
        "POST account/authenticator/start": enrolment,
    })
}

fn good(response: Response) -> Value {
    assert!(matches!(response.status, 200 | 201), "{response:?}");
    response.json()
}

async fn get(test: &TestServer, path: &str) -> Value {
    let path = format!("/api/v1/{path}");
    good(test.admin("GET", &path, Value::Null).await)
}

async fn post(test: &TestServer, path: &str) -> Value {
    let path = format!("/api/v1/{path}");
    good(test.admin("POST", &path, Value::Null).await)
}

/// The first one that is like this, once the engine has answered everything.
async fn status(test: &TestServer, is_so: impl Fn(&Value) -> bool) -> Value {
    until(async || {
        let now = get(test, "status").await;
        let is_settled = now["pending"].is_null() || now["set_aside"].is_object();
        now["engine_status"].is_object() && is_settled && is_so(&now)
    })
    .await;
    get(test, "status").await
}
