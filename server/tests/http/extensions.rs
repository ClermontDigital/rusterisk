use serde_json::{Value, json};

use crate::support::TestServer;

#[tokio::test]
async fn a_new_extension_comes_with_a_working_desk_phone() {
    let test = TestServer::start().await;
    let created = test.create("101").await;
    let device = &created["device"];
    let username = device["username"].as_str().unwrap();
    let password = device["password"].as_str().unwrap();
    assert_eq!(
        created,
        json!({
            "number": "101",
            "name": "Reception",
            "device": {"username": username, "password": password, "realm": "rusterisk"},
            "applied": true,
        })
    );
    assert_eq!(username.len(), 17);
    assert_eq!(password.len(), 32);
    // The answer came after Asterisk had read the new device.
    assert!(test.asterisk.knows(&format!("[{username}](endpoint-desk)")));
}

#[tokio::test]
async fn the_password_is_shown_once_and_kept_nowhere() {
    let test = TestServer::start().await;
    let created = test.create("101").await;
    let password = created["device"]["password"].as_str().unwrap();
    let paired = test.pair("101").await;
    let secrets = [
        password,
        paired["sip"]["password"].as_str().unwrap(),
        paired["device_token"].as_str().unwrap(),
    ];

    let list = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    let desk = created["device"]["username"].as_str().unwrap();
    let phone = paired["sip"]["username"].as_str().unwrap();
    assert_eq!(
        list.json(),
        json!([{
            "number": "101",
            "name": "Reception",
            "devices": [
                {"username": desk, "kind": "desk", "name": null, "platform": null},
                {"username": phone, "kind": "mobile", "name": "Sam’s iPhone", "platform": "ios"},
            ],
        }])
    );

    for folder in ["data", "generated"] {
        for entry in std::fs::read_dir(test.path(folder)).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            for secret in secrets {
                let found = bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
                assert!(!found, "{path:?} holds a secret");
            }
        }
    }
}

#[tokio::test]
async fn a_number_is_used_once() {
    let test = TestServer::start().await;
    test.create("101").await;
    let body = json!({"number": "101", "name": "Other"});
    let response = test.admin("POST", "/api/v1/extensions", body).await;
    assert_eq!(response.status, 409);
    assert_eq!(response.error(), "extension_exists");
}

#[tokio::test]
async fn emergency_numbers_are_refused() {
    let test = TestServer::start().await;
    for number in ["106", "112", "911", "999"] {
        let body = json!({"number": number, "name": "Reception"});
        let response = test.admin("POST", "/api/v1/extensions", body).await;
        assert_eq!(response.status, 400);
        assert_eq!(response.error(), "emergency_number");
    }
}

#[tokio::test]
async fn deleting_an_extension_removes_its_devices_from_asterisk() {
    let test = TestServer::start().await;
    let created = test.create("101").await;
    let phone = test.pair("101").await;
    test.create("102").await;
    let response = test
        .admin("DELETE", "/api/v1/extensions/101", Value::Null)
        .await;
    assert_eq!((response.status, response.body.as_str()), (204, ""));
    for username in [&created["device"]["username"], &phone["sip"]["username"]] {
        assert!(!test.asterisk.knows(username.as_str().unwrap()));
    }
    assert!(!test.read("generated/directory.conf").contains("[101]"));
    assert!(test.read("generated/directory.conf").contains("[102]"));
    let again = test.admin("DELETE", "/api/v1/extensions/101", Value::Null);
    assert_eq!(again.await.status, 404);
}

#[tokio::test]
async fn revoking_a_device_removes_only_that_device() {
    let test = TestServer::start().await;
    let created = test.create("101").await;
    let lost = test.pair("101").await;
    let username = lost["sip"]["username"].as_str().unwrap();
    let path = format!("/api/v1/devices/{username}");
    assert_eq!(test.admin("DELETE", &path, Value::Null).await.status, 204);
    assert!(!test.asterisk.knows(username));
    assert!(
        test.asterisk
            .knows(created["device"]["username"].as_str().unwrap())
    );
    let token = lost["device_token"].as_str().unwrap();
    let response = test.call("DELETE", "/api/v1/device", token, Value::Null);
    assert_eq!(response.await.status, 401);
    assert_eq!(test.admin("DELETE", &path, Value::Null).await.status, 404);
}
