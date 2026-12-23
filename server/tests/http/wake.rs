//! Calls to mobile phones, from the event of the dialplan to the answer that a phone gets.

use serde_json::{Value, json};

use crate::support::{Response, TestServer, until};

const CALL: &str = "5f0c1d1e-8a39-4b56-9d1c-0123456789ab";

async fn ask(test: &TestServer, token: &str, call: &str) -> Response {
    let path = format!("/api/v1/device/calls/{call}");
    test.call("GET", &path, token, Value::Null).await
}

/// Pairs a phone and returns its token.
async fn phone(test: &TestServer, extension: &str) -> String {
    let paired = test.pair(extension).await;
    paired["device_token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_phone_can_ask_if_its_call_still_rings() {
    let test = TestServer::start().await;
    for extension in ["101", "102"] {
        test.create(extension).await;
    }
    let phone_101 = phone(&test, "101").await;
    let phone_102 = phone(&test, "102").await;
    assert_eq!(ask(&test, &phone_101, CALL).await.status, 404);

    // The end of a call that never began here changes nothing.
    test.asterisk.event("WakeEnded", &[("CallID", CALL)]);
    for (number, (result, state)) in [
        (Some("answered"), "answered"),
        (Some("ended"), "ended"),
        (Some("Answered"), "ended"),
        (Some("anything"), "ended"),
        (None, "ended"),
    ]
    .into_iter()
    .enumerate()
    {
        let call = &CALL.replace("89ab", &format!("000{number}"));
        let fields = [("CallID", call.as_str()), ("Extension", "101")];
        test.asterisk.event("WakePhones", &fields);
        until(async || ask(&test, &phone_101, call).await.status == 200).await;
        let answer = ask(&test, &phone_101, call).await;
        assert_eq!(answer.json(), json!({"state": "ringing"}));
        let mut fields = vec![("CallID", call.as_str())];
        fields.extend(result.map(|result| ("Result", result)));
        test.asterisk.event("WakeEnded", &fields);
        let expected = json!({"state": state});
        until(async || ask(&test, &phone_101, call).await.json() == expected).await;
    }
    let fields = [("CallID", CALL), ("Extension", "101")];
    test.asterisk.event("WakePhones", &fields);
    until(async || ask(&test, &phone_101, CALL).await.status == 200).await;

    // Nobody learns that someone else has a call, or what a call ID looks like.
    let other = CALL.replace('5', "6");
    let upper = CALL.to_uppercase();
    for (token, call) in [
        (&phone_102, CALL),
        (&phone_101, other.as_str()),
        (&phone_101, upper.as_str()),
        (&phone_101, "x"),
        (&phone_101, "%00%0d%0a"),
    ] {
        let answer = ask(&test, token, call).await;
        assert_eq!(answer.status, 404, "{call}");
        assert_eq!(answer.error(), "call_not_found", "{call}");
    }
    let admin = ask(&test, &test.admin_token(), CALL).await;
    assert_eq!(admin.status, 401);
}

#[tokio::test]
async fn an_emergency_call_is_recorded_without_the_caller() {
    let mut test = TestServer::start().await;
    let desk = test.create("101").await;
    let desk = desk["device"]["username"].as_str().unwrap();
    test.asterisk.event(
        "EmergencyCall",
        &[
            ("Number", "000"),
            ("Endpoint", desk),
            ("Result", "no-trunk"),
        ],
    );
    let path = test.path("data/rusterisk.db");
    let newest = async || {
        let record = test.admin("GET", "/api/v1/audit", Value::Null).await;
        record.json()["entries"][0].clone()
    };
    until(async || newest().await["number"] == "000").await;
    let entry = newest().await;
    let expected = json!({
        "id": entry["id"],
        "at": entry["at"],
        "refused": false,
        "action": "emergency_call_failed",
        "who": {"kind": "device", "name": desk},
        "address": null,
        "extension": "101",
        "device": desk,
        "account": null,
        "number": "000",
    });
    assert_eq!(entry, expected);
    test.stop().await;
    let stored = std::fs::read(&path).unwrap();
    let stored = String::from_utf8_lossy(&stored);
    assert!(stored.contains(desk));
    assert!(!stored.contains("Secret Caller"));
    assert!(!stored.contains("0491570006"));
}
