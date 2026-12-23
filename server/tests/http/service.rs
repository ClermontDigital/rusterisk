use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use rusterisk_server::server::Server;
use serde_json::{Value, json};
use tokio::net::TcpStream;

use crate::support::{TestServer, exchange, make_pipe, mode};

#[tokio::test]
async fn healthz_answers_ok_without_asterisk() {
    let test = TestServer::without_asterisk(|_| {}).await;
    let response = test.call("GET", "/healthz", "", Value::Null).await;
    assert_eq!(response.status, 200);
    assert_eq!(response.json(), json!({"status": "ok"}));
}

/// Whatever is wrong with the push settings, desk phones need the service.
#[tokio::test]
async fn push_settings_do_not_keep_the_service_from_starting() {
    let status = async |test: &TestServer| {
        let status = test.admin("GET", "/api/v1/status", Value::Null).await;
        status.json()["push"].clone()
    };
    let test = TestServer::start().await;
    let nothing = json!({"apns": "not_configured", "fcm": "not_configured"});
    assert_eq!(status(&test).await, nothing);
    let test = TestServer::with(|config| {
        config.push.apns_key_id = Some("ABC123DEFG".into());
        config.push.fcm_key_file = Some("/does/not/exist".into());
    })
    .await;
    assert_eq!(
        status(&test).await,
        json!({"apns": "failing", "fcm": "failing"})
    );
    assert!(test.create("101").await["applied"].as_bool().unwrap());

    let test = TestServer::with(|config| {
        let pipe = config.data_dir.with_file_name("pipe");
        make_pipe(&pipe);
        config.push.fcm_key_file = pipe.to_str().map(str::to_owned);
    })
    .await;
    assert_eq!(
        status(&test).await,
        json!({"apns": "not_configured", "fcm": "failing"})
    );
    assert!(test.create("101").await["applied"].as_bool().unwrap());
}

#[tokio::test]
async fn shutdown_stops_listening_and_does_not_hang() {
    let mut test = TestServer::start().await;
    let addr = test.addr();
    let _idle = TcpStream::connect(addr).await.unwrap();
    test.stop().await;
    assert!(TcpStream::connect(addr).await.is_err());
}

#[tokio::test]
async fn files_have_the_permissions_in_the_contract() {
    let test = TestServer::start().await;
    test.create("101").await;
    for name in [
        "admin-token",
        "ami-secret",
        "rusterisk.db",
        "setup-code",
        "totp-key",
    ] {
        assert_eq!(mode(&test.path("data").join(name)), 0o600, "{name}");
    }
    for name in [
        "manager_users.conf",
        "pjsip_devices.conf",
        "directory.conf",
        "voicemail_boxes.conf",
        "voicemail_callers.conf",
        "voicemail_erase",
    ] {
        assert_eq!(mode(&test.path("generated").join(name)), 0o640, "{name}");
    }
    assert_eq!(mode(&test.path("data")), 0o700);
    assert_eq!(fs::read_dir(test.path("generated")).unwrap().count(), 6);
}

#[tokio::test]
async fn a_restart_keeps_data_and_secrets_and_writes_the_files_again() {
    let mut test = TestServer::start().await;
    let desk = test.create("101").await;
    let phone = test.pair("101").await;
    let unused_code = test.pairing_code("101").await;
    let list = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    let names = [
        "data/admin-token",
        "data/ami-secret",
        "generated/manager_users.conf",
        "generated/pjsip_devices.conf",
        "generated/directory.conf",
    ];
    let before = names.map(|name| test.read(name));

    test.stop().await;
    for name in ["pjsip_devices.conf", "directory.conf", "manager_users.conf"] {
        fs::remove_file(test.path("generated").join(name)).unwrap();
    }
    test.start_again().await;

    assert_eq!(names.map(|name| test.read(name)), before);
    let after = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    assert_eq!(after.json(), list.json());
    let username = desk["device"]["username"].as_str().unwrap();
    assert!(test.read("generated/directory.conf").contains(username));
    assert_eq!(test.pair_with(&unused_code).await.status, 201);
    let token = phone["device_token"].as_str().unwrap();
    let signed_out = test.call("DELETE", "/api/v1/device", token, Value::Null);
    assert!(signed_out.await.applied());
}

/// Every file below a directory, with its contents.
fn contents(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(contents(&path));
        } else {
            let text = fs::read(&path).unwrap();
            found.insert(path, text);
        }
    }
    found
}

async fn refused_start(test: &TestServer) -> String {
    let started = Server::start(test.config.clone()).await;
    started.err().expect("this must not start").to_string()
}

/// The volume with the database is gone or was not mounted, while Asterisk still takes calls.
#[tokio::test]
async fn lost_data_does_not_empty_the_files() {
    for lost in ["data", "data/rusterisk.db"] {
        let mut test = TestServer::start().await;
        test.create("101").await;
        test.stop().await;
        let path = test.path(lost);
        if path.is_dir() {
            fs::remove_dir_all(&path).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        let before = contents(&test.path(""));
        // Docker starts it again and again.
        for _ in 0..2 {
            let error = refused_start(&test).await;
            assert!(error.contains("RUSTERISK_START_EMPTY=yes"), "{error}");
            assert_eq!(contents(&test.path("")), before);
        }
        // An empty file is no database either.
        fs::create_dir_all(test.path("data")).unwrap();
        fs::write(test.path("data/rusterisk.db"), "").unwrap();
        assert!(refused_start(&test).await.contains("RUSTERISK_START_EMPTY"));

        test.config.start_empty = true;
        test.start_again().await;
        assert!(!test.read("generated/directory.conf").contains("101"));
        // From then on there is a database, so the setting is not needed again.
        test.stop().await;
        test.config.start_empty = false;
        test.start_again().await;
    }
}

#[tokio::test]
async fn removing_the_last_extension_is_not_a_loss() {
    let mut test = TestServer::start().await;
    test.create("101").await;
    let before = test.read("generated/directory.conf");
    test.admin("DELETE", "/api/v1/extensions/101", Value::Null)
        .await;
    test.stop().await;
    // Even if the change never reached the files.
    fs::write(test.path("generated/directory.conf"), before).unwrap();
    test.start_again().await;
    assert!(!test.read("generated/directory.conf").contains("101"));
}

#[tokio::test]
async fn every_refusal_has_the_same_shape() {
    let test = TestServer::start().await;
    let token = test.admin_token();
    let long = format!("{{\"number\":\"101\",\"name\":\"{}\"}}", "a".repeat(20_000));
    let path = "/api/v1/extensions";
    let json_type = "application/json";
    for (method, path, kind, body, status, code) in [
        ("GET", "/", json_type, "", 404, "gui_off"),
        ("GET", "/api/v1/nothing", json_type, "", 404, "not_found"),
        ("PATCH", path, json_type, "{}", 405, "method_not_allowed"),
        ("POST", path, json_type, "", 400, "invalid_json"),
        ("POST", path, json_type, "{", 400, "invalid_json"),
        ("POST", path, json_type, "[]", 400, "invalid_body"),
        (
            "POST",
            path,
            json_type,
            "{\"number\":101,\"name\":\"A\"}",
            400,
            "invalid_body",
        ),
        ("POST", path, "text/plain", "{}", 415, "not_json"),
        ("POST", path, json_type, &long, 413, "too_large"),
    ] {
        let response = test.send(method, path, &token, kind, body).await;
        assert_eq!(response.status, status, "{method} {path}: {response:?}");
        assert_eq!(response.error(), code);
        assert!(response.head.contains("content-type: application/json"));
    }

    // A body that does not say how long it is gets the same limit.
    let mut request = format!(
        "POST {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n"
    );
    request.push_str(&format!("{:x}\r\n{long}\r\n0\r\n\r\n", long.len()));
    let response = exchange(test.addr(), request.as_bytes()).await;
    assert_eq!(response.status, 413);
    assert_eq!(response.error(), "too_large");
}

#[tokio::test]
async fn every_answer_tells_browsers_to_keep_out() {
    let test = TestServer::start().await;
    let token = test.admin_token();
    for (method, path, token, status) in [
        ("GET", "/healthz", "", 200),
        ("GET", "/api/v1/status", token.as_str(), 200),
        ("GET", "/api/v1/status", "", 401),
        ("PATCH", "/api/v1/status", &token, 405),
        ("POST", "/api/v1/extensions", &token, 400),
        ("GET", "/", "", 404),
    ] {
        let response = test.call(method, path, token, Value::Null).await;
        assert_eq!(response.status, status, "{method} {path}");
        for header in [
            "cache-control: no-store",
            "x-content-type-options: nosniff",
            "referrer-policy: no-referrer",
            "content-security-policy: default-src 'none'; frame-ancestors 'none'",
        ] {
            assert!(response.head.contains(header), "{method} {path}: {header}");
        }
    }
}

/// A browser that was told so would refuse a site that has no encryption, for a year.
#[tokio::test]
async fn only_an_encrypted_site_insists_on_encryption() {
    for (url, expected) in [
        (Some("https://pbx.example"), true),
        (Some("http://localhost:8080"), false),
        (None, false),
    ] {
        let test = TestServer::without_asterisk(|config| {
            config.url = url.map(|url| url.parse().unwrap());
        })
        .await;
        for path in ["/", "/healthz", "/api/v1/status"] {
            let response = test.call("GET", path, "", Value::Null).await;
            let header = "strict-transport-security: max-age=31536000\r\n";
            assert_eq!(response.head.contains(header), expected, "{url:?} {path}");
            assert_eq!(response.head.contains("strict-transport"), expected);
        }
    }
}
