//! A site from before there were accounts, on its first start with this version.

use std::fs;

use serde_json::{Value, json};
use sqlx::{ConnectOptions, Row, SqliteConnection, sqlite::SqliteConnectOptions};

use crate::support::TestServer;

const ADMIN_TOKEN: &str = "1cfad9c5d1af729aa0677481b075a4244b3175cbf70254c020f7fde417077a20";
const PAIRING_CODE: &str = "z5evwjw332gavnp78jqc31bcd8";

/// Every row of the tables that people and phones depend on, with the columns of that time.
async fn rows(database: &mut SqliteConnection) -> Vec<String> {
    let mut all = Vec::new();
    for (table, columns) in [
        ("extensions", "id, number, name, created_at"),
        (
            "devices",
            "username, extension_id, kind, name, platform, digest, token_hash, push_provider, \
             push_token, push_environment, created_at",
        ),
        ("pairing_codes", "code_hash, extension_id, expires_at"),
    ] {
        let quoted: Vec<_> = columns.split(", ").map(|c| format!("quote({c})")).collect();
        let sql = format!(
            "SELECT {} AS row FROM {table} ORDER BY rowid",
            quoted.join(" || ' ' || ")
        );
        let found = sqlx::query(&sql).fetch_all(&mut *database).await.unwrap();
        all.extend(
            found
                .iter()
                .map(|row| format!("{table} {}", row.get::<&str, _>("row"))),
        );
    }
    all
}

async fn upgraded() -> (TestServer, Vec<String>) {
    let old = tempfile::tempdir().unwrap();
    let path = old.path().join("rusterisk.db");
    let options = SqliteConnectOptions::new().filename(&path);
    let mut database = options.create_if_missing(true).connect().await.unwrap();
    sqlx::raw_sql(include_str!("before-accounts.sql"))
        .execute(&mut database)
        .await
        .unwrap();
    let before = rows(&mut database).await;
    assert_eq!(before.len(), 2 + 4 + 1);
    let migrations = sqlx::query("SELECT version FROM _sqlx_migrations");
    let migrations = migrations.fetch_all(&mut database).await.unwrap();
    assert_eq!(migrations.len(), 1, "only the first migration");
    sqlx::Connection::close(database).await.unwrap();

    let test = TestServer::with(|config| {
        config.url = Some("https://pbx.example".parse().unwrap());
        fs::create_dir(&config.data_dir).unwrap();
        fs::copy(&path, config.data_dir.join("rusterisk.db")).unwrap();
        fs::write(config.data_dir.join("admin-token"), ADMIN_TOKEN).unwrap();
    })
    .await;
    (test, before)
}

async fn rows_of(test: &TestServer) -> Vec<String> {
    let path = test.path("data/rusterisk.db");
    let options = SqliteConnectOptions::new().filename(path).read_only(true);
    rows(&mut options.connect().await.unwrap()).await
}

#[tokio::test]
async fn an_upgrade_loses_no_phone_and_no_code() {
    let (mut test, before) = upgraded().await;
    assert_eq!(rows_of(&test).await, before);

    // Asterisk knows all four phones, with their passwords.
    let devices = test.read("generated/pjsip_devices.conf");
    for digest in [
        "f4431186f15f41541a38e0bc488cb5e9",
        "503008e9d9ad062c3374d95316faaa92",
        "5185f6ea17067ae3592f1605d476da5c",
        "e37922a95a1dc608c59c8177e47f39be",
    ] {
        assert_eq!(devices.matches(digest).count(), 1, "{digest}");
    }
    let extensions = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    let shown: Vec<_> = extensions
        .json()
        .as_array()
        .unwrap()
        .iter()
        .map(|extension| {
            let devices = extension["devices"].as_array().unwrap();
            let names: Vec<_> = devices.iter().map(|d| d["name"].clone()).collect();
            json!([extension["number"], extension["name"], names])
        })
        .collect();
    assert_eq!(
        shown,
        [
            json!(["101", "Zoë O'Brien", [null, "Zoë’s iPhone"]]),
            json!(["102", "Reception", [null, "Pixel"]]),
        ]
    );

    // The phones, the scripts and the code from before all still work.
    let push = json!({"provider": "fcm", "token": "new", "environment": "production"});
    for token in ["token-of-the-iphone", "token-of-the-pixel"] {
        let changed = test.call("PUT", "/api/v1/device/push", token, push.clone());
        assert_eq!(changed.await.status, 204, "{token}");
    }
    assert_eq!(test.admin_token(), ADMIN_TOKEN);
    assert_eq!(test.pair_with(PAIRING_CODE).await.status, 201);
    let session = test.call("GET", "/api/v1/session", "", Value::Null).await;
    assert_eq!(session.json(), json!({"state": "setup"}));

    // The next start finds nothing left to do.
    let before = rows_of(&test).await;
    test.stop().await;
    test.start_again().await;
    assert_eq!(rows_of(&test).await, before);
}

/// Nobody finds messages in a place that they were not told about.
#[tokio::test]
async fn an_upgrade_leaves_voicemail_off() {
    let (test, _) = upgraded().await;
    let settings = async |number: &str| {
        let path = format!("/api/v1/extensions/{number}/voicemail");
        test.admin("GET", &path, Value::Null).await.json()
    };
    let expected = |on| {
        json!({
            "on": on, "desk_listening": true, "mail_to": null, "mail_confirmed": false,
            "mail_recording": false, "mail_link": true, "nearly_full": false, "can_play": false,
            "messages": [],
        })
    };
    for number in ["101", "102"] {
        assert_eq!(settings(number).await, expected(false), "{number}");
    }
    assert!(!test.read("generated/directory.conf").contains("voicemail="));
    // Their mailboxes are ready for when someone switches them on.
    let boxes = test.read("generated/voicemail_boxes.conf");
    assert!(
        boxes.contains("eaeb4db6d12b84057=-\ned28ff3c15ee4982e=-\n"),
        "{boxes}"
    );
    let path = "/api/v1/extensions/101/voicemail";
    assert!(
        test.admin("PATCH", path, json!({"on": true}))
            .await
            .applied()
    );
    assert_eq!(settings("101").await, expected(true));
    assert_eq!(test.mailbox("101"), "eaeb4db6d12b84057");
    // For new people it is on.
    test.create("103").await;
    assert_eq!(settings("103").await, expected(true));
}

#[tokio::test]
async fn an_upgrade_keeps_the_audit_record() {
    let (test, _) = upgraded().await;
    let record = test.admin("GET", "/api/v1/audit", Value::Null).await.json();
    assert_eq!(record["more"], false);
    let entries = record["entries"].as_array().unwrap();
    let shown: Vec<_> = entries
        .iter()
        .rev()
        .map(|entry| {
            assert!(entry["at"].as_str().unwrap().starts_with("2026-12-23T"));
            assert_eq!(entry["address"], "192.0.2.1");
            assert_eq!(entry["who"]["name"], Value::Null);
            let refused = entry["refused"].as_bool().unwrap();
            ["action", "extension", "device"]
                .map(|field| entry[field].as_str().unwrap_or("-").to_owned())
                .join(" ")
                + &format!(" {} {refused}", entry["who"]["kind"].as_str().unwrap())
        })
        .collect();
    assert_eq!(
        shown,
        [
            "create_extension 101 d01ac492547eb77d3 admin-token false",
            "create_extension 102 d90163497c9df848b admin-token false",
            "create_extension 103 d9a89df4482f94013 admin-token false",
            "rename_extension 102 - admin-token false",
            "offer_pairing 101 - admin-token false",
            "pair 101 d0aa2e4aa33a2fbe3 pairing-code false",
            "offer_pairing 102 - admin-token false",
            "pair 102 d72e62308a3832410 pairing-code false",
            "offer_pairing 102 - admin-token false",
            "pair 102 dc27437e37b1a0ac2 pairing-code false",
            "delete_device 102 dc27437e37b1a0ac2 admin-token false",
            "delete_extension 103 - admin-token false",
            "pair - - unknown true",
            "admin_sign_in - - unknown true",
            "offer_pairing 102 - admin-token false",
        ]
    );
}
