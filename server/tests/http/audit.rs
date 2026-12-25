//! The record of who changed what, read from the database as an admin would.

use link::{Entry, Store};
use serde_json::{Value, json};
use sqlx::{ConnectOptions, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use types::{Caller, Dialled, RecordId, WayIn, Where};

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

/// It asks for everything or only for calls to emergency numbers, and then for older entries as
/// long as there are more. It knows such a call by the name of the action.
#[tokio::test]
async fn the_page_activity_gets_what_it_asks_for() {
    let test = TestServer::start().await;
    test.create("101").await;
    for _ in 0..60 {
        let call = Entry::Emergency {
            record: RecordId::parse(&"a".repeat(32)).unwrap(),
            by: Caller::Stranger(WayIn::LocalNetwork),
            address: Where::Direct([192, 0, 2, 7].into()),
            dialled: Dialled::parse("000").unwrap(),
            office: None,
            tried: None,
            connected: false,
            more: 0,
            more_tried: 0,
            more_connected: 0,
            waited: 0,
        };
        test.engine.writes(Store::Emergency, call);
    }
    test.engine
        .writes_something_new(Store::Emergency, r#"{"New":{}}"#);
    until(async || test.engine.unconfirmed() == 0).await;
    test.create("102").await;

    let ask = async |only: Option<&str>| {
        let (mut entries, mut pages) = (Vec::<Value>::new(), Vec::new());
        loop {
            let before = entries
                .last()
                .map(|entry| format!("before={}", entry["id"]));
            let query: Vec<_> = only.map(str::to_owned).into_iter().chain(before).collect();
            let path = match query.join("&").as_str() {
                "" => "/api/v1/audit".to_owned(),
                query => format!("/api/v1/audit?{query}"),
            };
            let page = test.admin("GET", &path, Value::Null).await;
            assert_eq!(page.status, 200, "{path}");
            let page = page.json();
            let found = page["entries"].as_array().unwrap();
            pages.push(found.len());
            entries.extend(found.iter().cloned());
            if page["more"] == false {
                break (entries, pages);
            }
        }
    };
    let (mut all, pages) = ask(None).await;
    assert_eq!(pages, [50, 13]);
    let (calls, pages) = ask(Some("only=emergencies")).await;
    assert_eq!(pages, [50, 11]);
    all.retain(|entry| entry["action"].as_str().unwrap().starts_with("emergency_"));
    assert_eq!(calls, all);
    assert_eq!(calls[0]["action"], "emergency_call_unread");
}
