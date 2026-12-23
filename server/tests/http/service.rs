use std::{fs, os::unix::fs::PermissionsExt};

use serde_json::{Value, json};
use tokio::net::TcpStream;

use crate::support::{TestServer, exchange, mode};

#[tokio::test]
async fn healthz_answers_ok_without_asterisk() {
    let test = TestServer::without_asterisk(|_| {}).await;
    let response = test.call("GET", "/healthz", "", Value::Null).await;
    assert_eq!(response.status, 200);
    assert_eq!(response.json(), json!({"status": "ok"}));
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
        "rusterisk.db-wal",
    ] {
        assert_eq!(mode(&test.path("data").join(name)), 0o600, "{name}");
    }
    for name in ["manager_users.conf", "pjsip_devices.conf", "directory.conf"] {
        assert_eq!(mode(&test.path("generated").join(name)), 0o640, "{name}");
    }
    assert_eq!(mode(&test.path("data")), 0o700);
    assert_eq!(fs::read_dir(test.path("generated")).unwrap().count(), 3);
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
    assert_eq!(signed_out.await.status, 204);
}

#[tokio::test]
async fn a_damaged_token_file_stops_the_start() {
    let mut test = TestServer::start().await;
    test.stop().await;
    let path = test.path("data/admin-token");
    fs::write(&path, "").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let error = rusterisk_server::server::Server::start(test.config.clone()).await;
    let error = error.err().expect("an empty token must not be accepted");
    assert!(error.to_string().contains("admin-token"), "{error}");
}

#[tokio::test]
async fn every_refusal_has_the_same_shape() {
    let test = TestServer::start().await;
    let token = test.admin_token();
    let long = format!("{{\"number\":\"101\",\"name\":\"{}\"}}", "a".repeat(20_000));
    let path = "/api/v1/extensions";
    let json_type = "application/json";
    for (method, path, kind, body, status, code) in [
        ("GET", "/", json_type, "", 404, "not_found"),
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
async fn answers_are_not_cached() {
    let test = TestServer::start().await;
    let response = test.admin("GET", "/api/v1/status", Value::Null).await;
    assert!(response.head.contains("cache-control: no-store"));
}
