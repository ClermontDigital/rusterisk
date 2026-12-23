//! Tries to get settings, SQL or control commands in through everything a caller can fill in.

use serde_json::{Value, json};

use crate::support::{TestServer, exchange};

const PAYLOADS: [&str; 22] = [
    "x\n[evil]\ntype=endpoint",
    "x\r\n[evil]",
    "x\r\n\r\nAction: Originate\r\nChannel: Local/s@default",
    "x\0y",
    "x\u{1b}[2J",
    "x\u{85}[evil]",
    "x\u{2028}[evil]",
    "x;comment",
    "x\\",
    "x\" <911>",
    "[evil](endpoint-desk)",
    "#include /etc/passwd",
    "#exec id",
    "x&PJSIP/evil",
    "x,30,S(1)",
    "${SHELL(id)}",
    "$[1+1]",
    "x=>y",
    "x' OR '1'='1",
    "x'); DROP TABLE extensions; --",
    "../../data/admin-token",
    "x%0aevil",
];

#[tokio::test]
async fn payloads_in_every_field_leave_no_trace() {
    let test = TestServer::start().await;
    test.create("101").await;
    let phone = test.pair("101").await;
    let device_token = phone["device_token"].as_str().unwrap();
    let files = ["manager_users.conf", "pjsip_devices.conf", "directory.conf"]
        .map(|name| format!("generated/{name}"));
    let before = files.clone().map(|name| test.read(&name));
    let list = test.admin("GET", "/api/v1/extensions", Value::Null).await;

    for payload in PAYLOADS {
        for body in [
            json!({"number": payload, "name": "Reception"}),
            json!({"number": format!("102{payload}"), "name": "Reception"}),
            json!({"number": "102", "name": payload}),
            json!({"number": "102", "name": format!("Reception{payload}")}),
        ] {
            let response = test.admin("POST", "/api/v1/extensions", body.clone()).await;
            assert_eq!(response.status, 400, "{body}");
            let code = response.error();
            assert!(["invalid_number", "invalid_name"].contains(&code.as_str()));
            assert!(!response.body.contains("evil"), "{response:?}");
        }

        let encoded: String = payload.bytes().map(|b| format!("%{b:02X}")).collect();
        for (method, path) in [
            ("DELETE", format!("/api/v1/extensions/{encoded}")),
            ("DELETE", format!("/api/v1/extensions/101{encoded}")),
            ("POST", format!("/api/v1/extensions/{encoded}/pairing")),
            ("DELETE", format!("/api/v1/devices/{encoded}")),
        ] {
            let response = test.admin(method, &path, Value::Null).await;
            assert_eq!(response.status, 404, "{method} {path}");
            assert_eq!(response.error(), "not_found");
        }

        let response = test.pair_with(payload).await;
        assert_eq!(response.status, 403, "{payload:?}");
        for (field, status) in [("provider", 400), ("token", 400), ("environment", 400)] {
            let mut body = json!({"provider": "fcm", "token": "abc", "environment": "sandbox"});
            body[field] = json!(payload);
            let response = test.call("PUT", "/api/v1/device/push", device_token, body);
            assert_eq!(response.await.status, status, "{field}: {payload:?}");
        }
    }

    assert_eq!(files.map(|name| test.read(&name)), before);
    let after = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    assert_eq!(after.json(), list.json());
}

/// A device name is free text, so it is accepted. It must then stay out of Asterisk's files.
#[tokio::test]
async fn device_names_never_reach_asterisk() {
    let test = TestServer::start().await;
    test.create("101").await;
    let mut accepted = 0;
    for payload in PAYLOADS {
        let code = test.pairing_code("101").await;
        let body = json!({"code": code, "device_name": payload, "platform": "android"});
        let response = test.call("POST", "/api/v1/pair", "", body).await;
        match response.status {
            201 => {
                accepted += 1;
                let phone = response.json();
                let token = phone["device_token"].as_str().unwrap();
                let list = test.admin("GET", "/api/v1/extensions", Value::Null).await;
                assert_eq!(list.json()[0]["devices"][1]["name"], json!(payload));
                for name in ["pjsip_devices.conf", "directory.conf"] {
                    let text = test.read(&format!("generated/{name}"));
                    assert!(!text.contains(payload));
                }
                let response = test.call("DELETE", "/api/v1/device", token, Value::Null);
                assert_eq!(response.await.status, 204);
            }
            status => assert_eq!(
                (status, response.error()),
                (400, "invalid_device_name".into())
            ),
        }
    }
    assert!(accepted > 5);
}

#[tokio::test]
async fn tokens_in_odd_requests_are_refused() {
    let test = TestServer::start().await;
    let token = test.admin_token();
    let start = "GET /api/v1/extensions HTTP/1.1\r\nHost: test\r\nConnection: close\r\n";
    for headers in [
        String::new(),
        "Authorization: \r\n".into(),
        "Authorization: Bearer\r\n".into(),
        "Authorization: Bearer \r\n".into(),
        format!("Authorization: Basic {token}\r\n"),
        format!("Authorization: {token}\r\n"),
        format!("Authorization: Bearer {}\r\n", &token[..63]),
        format!("Authorization: Bearer {token}0\r\n"),
        format!("Authorization: Bearer {}\r\n", token.to_uppercase()),
        format!("Authorization: Bearer x\r\nAuthorization: Bearer {token}\r\n"),
        format!("Cookie: token={token}\r\n"),
        "Authorization: Bearer \u{e9}\r\n".into(),
    ] {
        let request = format!("{start}{headers}\r\n");
        let response = exchange(test.addr(), request.as_bytes()).await;
        assert_eq!(response.status, 401, "{headers:?}");
        assert_eq!(response.error(), "unauthorized");
        assert!(response.head.contains("www-authenticate: bearer"));
    }
    let request = format!("{start}Authorization: Bearer {token}\r\n\r\n");
    assert_eq!(exchange(test.addr(), request.as_bytes()).await.status, 200);
}
