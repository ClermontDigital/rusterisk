use std::time::{Duration, SystemTime};

use ::types::DeviceKind;
use rusterisk_server::time::rfc3339;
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
    // The answer came after the call engine had taken the new device.
    let reception = test.extension("101").unwrap();
    assert_eq!(reception.name.as_str(), "Reception");
    let [desk] = &reception.devices[..] else {
        panic!("{reception:?}");
    };
    assert_eq!(desk.id.as_str(), username);
    assert_eq!((desk.kind, desk.connection_key), (DeviceKind::Desk, None));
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
        paired["sip"]["connection_key"].as_str().unwrap(),
        paired["device_token"].as_str().unwrap(),
    ];

    let list = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    let mut list = list.json();
    let from_now = |seconds| rfc3339(SystemTime::now() + Duration::from_secs(seconds));
    for device in list[0]["devices"].as_array_mut().unwrap() {
        let created_at = device.as_object_mut().unwrap().remove("created_at");
        let created_at = created_at.unwrap().as_str().unwrap().to_owned();
        assert!(created_at <= from_now(0) && created_at.len() == 20);
    }
    let desk = created["device"]["username"].as_str().unwrap();
    let phone = paired["sip"]["username"].as_str().unwrap();
    assert_eq!(
        list,
        json!([{
            "number": "101",
            "name": "Reception",
            "devices": [
                {"username": desk, "kind": "desk", "name": null, "platform": null, "office": null},
                {
                    "username": phone,
                    "kind": "mobile",
                    "name": "Sam’s iPhone",
                    "platform": "ios",
                    "office": null,
                },
            ],
            "nearly_full": false,
            "seconds": 30,
            "next": null,
            "shows": null,
            "minutes_a_day": null,
            "connection": null,
        }])
    );

    let site = serde_json::to_vec(&test.engine.site().unwrap()).unwrap();
    let mut places = vec![("the site".into(), site)];
    for entry in std::fs::read_dir(test.path("data")).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        places.push((path, bytes));
    }
    for (place, bytes) in places {
        for secret in secrets {
            let found = bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
            assert!(!found, "{place:?} holds a secret");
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
async fn deleting_an_extension_takes_its_devices_from_the_engine() {
    let test = TestServer::start().await;
    let created = test.create("101").await;
    let phone = test.pair("101").await;
    test.create("102").await;
    let response = test
        .admin("DELETE", "/api/v1/extensions/101", Value::Null)
        .await;
    assert!(response.applied());
    for username in [&created["device"]["username"], &phone["sip"]["username"]] {
        assert!(!test.knows(username.as_str().unwrap()));
    }
    assert!(test.extension("101").is_none() && test.extension("102").is_some());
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
    assert!(test.admin("DELETE", &path, Value::Null).await.applied());
    assert!(!test.knows(username));
    assert!(test.knows(created["device"]["username"].as_str().unwrap()));
    let token = lost["device_token"].as_str().unwrap();
    let response = test.call("DELETE", "/api/v1/device", token, Value::Null);
    assert_eq!(response.await.status, 401);
    assert_eq!(test.admin("DELETE", &path, Value::Null).await.status, 404);
}

/// Whoever removes a phone has to be told when it may still ring.
#[tokio::test]
async fn a_removal_that_the_engine_does_not_know_of_is_not_called_applied() {
    let test = TestServer::start().await;
    test.create("101").await;
    let (lost, own) = (test.pair("101").await, test.pair("101").await);
    let lost = lost["sip"]["username"].as_str().unwrap();
    test.engine.stop();
    test.until_status("unreachable", false).await;
    let before = rfc3339(SystemTime::now());

    let path = format!("/api/v1/devices/{lost}");
    assert!(!test.admin("DELETE", &path, Value::Null).await.applied());
    let status = test
        .admin("GET", "/api/v1/status", Value::Null)
        .await
        .json();
    assert_eq!(
        status["pending"]["reason"],
        "The call engine cannot be reached."
    );
    let since = status["pending"]["since"].as_str().unwrap();
    assert!(since >= before.as_str() && since <= rfc3339(SystemTime::now()).as_str());

    let token = own["device_token"].as_str().unwrap();
    let signed_out = test.call("DELETE", "/api/v1/device", token, Value::Null);
    assert!(!signed_out.await.applied());
    let paired = test.pair("101").await;
    assert_eq!(paired["applied"], json!(false));
    let path = "/api/v1/extensions/101";
    assert!(!test.admin("DELETE", path, Value::Null).await.applied());

    test.engine.start_again();
    test.until_status("connected", false).await;
    assert_eq!(test.engine.site().unwrap().extensions, []);
}

/// An older engine can know a stricter rule. It uses everything else.
#[tokio::test]
async fn what_the_engine_does_not_like_is_not_called_applied() {
    let test = TestServer::start().await;
    test.create("101").await;
    let lost = test.pair("101").await;
    test.engine.dislikes(&["extension 102"]);
    assert_eq!(test.create("102").await["applied"], false);
    let path = "/api/v1/extensions/102";
    let changes = [
        (path.to_owned(), json!({"name": "Sam"})),
        (format!("{path}/voicemail"), json!({"on": false})),
    ];
    for (path, change) in changes {
        let changed = test.admin("PATCH", &path, change).await;
        assert!(!changed.applied(), "{path}");
    }
    let path = format!("{path}/new-person");
    let changed = test.admin("POST", &path, json!({"name": "Alex"})).await;
    assert!(!changed.applied());
    let username = lost["sip"]["username"].as_str().unwrap();
    let path = format!("/api/v1/devices/{username}");
    assert!(test.admin("DELETE", &path, Value::Null).await.applied());
    let status = test.admin("GET", "/api/v1/status", Value::Null).await;
    let status = status.json();
    assert_eq!(status["pending"], Value::Null);
    assert_eq!(status["problems"][0]["row"], "extension 102");

    test.engine.dislikes(&[]);
    test.engine.dislikes_new_phones();
    let path = "/api/v1/extensions/101";
    let devices = format!("{path}/devices");
    let added = test.admin("POST", &devices, Value::Null).await;
    assert_eq!(added.json()["applied"], false);
    assert_eq!(test.pair("101").await["applied"], false);
    assert_eq!(test.create("103").await["applied"], false);
    let renamed = test.admin("PATCH", path, json!({"name": "Sam"})).await;
    assert!(renamed.applied());
}

#[tokio::test]
async fn an_extension_can_be_renamed() {
    let test = TestServer::start().await;
    let created = test.create("101").await;
    let username = created["device"]["username"].as_str().unwrap();
    let path = "/api/v1/extensions/101";
    let renamed = test.admin("PATCH", path, json!({"name": "O’Brien"})).await;
    assert!(renamed.applied());
    let extension = test.extension("101").unwrap();
    assert_eq!(extension.name.as_str(), "O'Brien");
    assert!(test.knows(username));
    let list = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    assert_eq!(list.json()[0]["name"], "O'Brien");

    let bad = test.admin("PATCH", path, json!({"name": "a\nb"})).await;
    assert_eq!((bad.status, bad.error().as_str()), (400, "invalid_name"));
    for path in ["/api/v1/extensions/102", "/api/v1/extensions/x"] {
        let missing = test.admin("PATCH", path, json!({"name": "A"})).await;
        assert_eq!(missing.status, 404);
    }
}

#[tokio::test]
async fn a_lost_password_is_replaced_with_a_second_desk_phone() {
    let test = TestServer::start().await;
    let old = test.create("101").await;
    let path = "/api/v1/extensions/101/devices";
    let added = test.admin("POST", path, Value::Null).await;
    assert_eq!(added.status, 201);
    let added = added.json();
    let device = &added["device"];
    let username = device["username"].as_str().unwrap();
    let password = device["password"].as_str().unwrap();
    assert_eq!(
        added,
        json!({
            "device": {"username": username, "password": password, "realm": "rusterisk"},
            "applied": true,
        })
    );
    assert_eq!(password.len(), 32);
    let old = old["device"]["username"].as_str().unwrap();
    assert!(test.knows(username) && test.knows(old));

    for _ in 0..8 {
        assert_eq!(test.admin("POST", path, Value::Null).await.status, 201);
    }
    let full = test.admin("POST", path, Value::Null).await;
    assert_eq!(
        (full.status, full.error().as_str()),
        (409, "too_many_devices")
    );
    let missing = test.admin("POST", "/api/v1/extensions/102/devices", Value::Null);
    assert_eq!(missing.await.status, 404);
}
