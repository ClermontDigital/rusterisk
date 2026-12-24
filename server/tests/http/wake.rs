//! Calls to mobile phones, from what the call engine says to the answer that a phone gets.

use ::types::{CallId, ExtensionNumber};
use link::Event;
use serde_json::{Value, json};

use crate::support::{Response, TestServer, until};

const CALL: &str = "5f0c1d1e-8a39-4b56-9d1c-0123456789ab";

async fn ask(test: &TestServer, token: &str, call: &str) -> Response {
    let path = format!("/api/v1/device/calls/{call}");
    test.call("GET", &path, token, Value::Null).await
}

fn rings(test: &TestServer, call: &str) {
    test.engine.says(&Event::Ring {
        call: CallId::parse(call).unwrap(),
        extension: ExtensionNumber::parse("101").unwrap(),
    });
}

fn is_over(test: &TestServer, call: &str, answered: bool) {
    let call = CallId::parse(call).unwrap();
    test.engine.says(&Event::RingOver { call, answered });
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
    is_over(&test, CALL, true);
    for (end, answered, state) in [("0001", true, "answered"), ("0002", false, "ended")] {
        let call = &CALL.replace("89ab", end);
        rings(&test, call);
        until(async || ask(&test, &phone_101, call).await.status == 200).await;
        let answer = ask(&test, &phone_101, call).await;
        assert_eq!(answer.json(), json!({"state": "ringing"}));
        is_over(&test, call, answered);
        let expected = json!({"state": state});
        until(async || ask(&test, &phone_101, call).await.json() == expected).await;
    }
    rings(&test, CALL);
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
