//! The record of who changed what, read from the database as an admin would.

use serde_json::{Value, json};
use sqlx::{ConnectOptions, Row, SqliteConnection, sqlite::SqliteConnectOptions};

use crate::support::{TestServer, until};

async fn open(test: &TestServer) -> SqliteConnection {
    let path = test.path("data/rusterisk.db");
    let options = SqliteConnectOptions::new().filename(path).read_only(true);
    options.connect().await.unwrap()
}

/// Each entry as `who action extension device`, oldest first.
async fn entries(test: &TestServer, kind: &str) -> Vec<String> {
    let sql = "SELECT coalesce(who_name, who_kind) AS who, action, extension, device, address, at \
               FROM audit WHERE kind = ? ORDER BY id";
    let rows = sqlx::query(sql).bind(kind);
    let rows = rows.fetch_all(&mut open(test).await).await.unwrap();
    rows.iter()
        .map(|row| {
            assert_eq!(row.get::<&str, _>("address"), "127.0.0.1");
            assert!(row.get::<i64, _>("at") > 1_700_000_000);
            ["who", "action", "extension", "device"]
                .map(|column| row.get::<Option<&str>, _>(column).unwrap_or("-"))
                .join(" ")
        })
        .collect()
}

#[tokio::test]
async fn every_change_is_recorded() {
    let test = TestServer::start().await;
    let desk = test.create("101").await;
    let desk = desk["device"]["username"].as_str().unwrap();
    let path = "/api/v1/extensions/101";
    let renamed = test.admin("PATCH", path, json!({"name": "New"})).await;
    assert!(renamed.applied());
    let devices = format!("{path}/devices");
    let added = test.admin("POST", &devices, Value::Null).await.json();
    let added = added["device"]["username"].as_str().unwrap();
    let phone = test.pair("101").await;
    let (token, phone) = (&phone["device_token"], &phone["sip"]["username"]);
    let (token, phone) = (token.as_str().unwrap(), phone.as_str().unwrap());
    let signed_out = test.call("DELETE", "/api/v1/device", token, Value::Null);
    assert!(signed_out.await.applied());
    let revoke = format!("/api/v1/devices/{desk}");
    assert!(test.admin("DELETE", &revoke, Value::Null).await.applied());
    assert!(test.admin("DELETE", path, Value::Null).await.applied());

    let expected = [
        format!("admin-token create_extension 101 {desk}"),
        "admin-token rename_extension 101 -".to_owned(),
        format!("admin-token add_desk_phone 101 {added}"),
        "admin-token offer_pairing 101 -".to_owned(),
        format!("pairing-code pair 101 {phone}"),
        format!("{phone} delete_device 101 {phone}"),
        format!("admin-token delete_device 101 {desk}"),
        "admin-token delete_extension 101 -".to_owned(),
    ];
    assert_eq!(entries(&test, "change").await, expected);
    assert!(entries(&test, "refusal").await.is_empty());
}

#[tokio::test]
async fn refused_sign_ins_are_recorded_but_not_every_one() {
    let test = TestServer::start().await;
    let status = "/api/v1/status";
    // Without a token nobody tried to sign in.
    assert_eq!(test.call("GET", status, "", Value::Null).await.status, 401);
    for _ in 0..5 {
        let admin = test.call("GET", status, "guess", Value::Null).await;
        assert_eq!(admin.status, 401);
        let phone = test.call("DELETE", "/api/v1/device", "guess", Value::Null);
        assert_eq!(phone.await.status, 401);
        assert_eq!(test.pair_with("guess").await.status, 403);
    }
    until(async || entries(&test, "refusal").await.len() >= 3).await;
    let mut refused = entries(&test, "refusal").await;
    refused.sort();
    let expected = ["admin_sign_in", "device_sign_in", "pair"];
    assert_eq!(refused, expected.map(|what| format!("unknown {what} - -")));
    assert!(entries(&test, "change").await.is_empty());
}
