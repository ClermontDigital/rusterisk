use std::{
    fs::{self, File},
    slice,
    time::{Duration, SystemTime},
};

use ::types::{DeviceId, limits::SECOND_PLACES_TOLD};
use rusterisk_server::server::Ended;
use serde_json::{Value, json};
use tokio::net::UnixStream;

use crate::{
    fake_engine::{self, DISK_IS_BEHIND, Fault},
    support::{TestServer, exchange, make_pipe, mode, until},
};

#[tokio::test]
async fn healthz_answers_ok_without_a_call_engine() {
    let test = TestServer::without_engine(|_| {}).await;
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
    let _idle = test.connect().await;
    test.stop().await;
    let socket = &test.config.web_socket;
    assert!(UnixStream::connect(socket).await.is_err());
}

#[tokio::test]
async fn files_have_the_permissions_in_the_contract() {
    let test = TestServer::start().await;
    test.create("101").await;
    assert_eq!(mode(&test.path("data")), 0o700);
    let mut names = Vec::new();
    for entry in fs::read_dir(test.path("data")).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(mode(&path), 0o600, "{path:?}");
        names.push(path.file_name().unwrap().to_str().unwrap().to_owned());
    }
    // The database has more than one file while it is open.
    names.retain(|name| !name.starts_with("rusterisk.db-"));
    names.sort();
    let expected = [
        "admin-token",
        "machine",
        "rusterisk.db",
        "setup-code",
        "totp-key",
    ];
    assert_eq!(names, expected);
}

#[tokio::test]
async fn a_restart_keeps_data_and_secrets_and_tells_the_engine_again() {
    let mut test = TestServer::start().await;
    let desk = test.create("101").await;
    let phone = test.pair("101").await;
    let list = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    let names = ["data/admin-token", "data/setup-code", "data/totp-key"];
    let before = names.map(|name| test.read(name));
    let site = test.engine.site().unwrap();

    test.stop().await;
    test.engine.has(None);
    test.start_again().await;
    let again = test.engine.until(|_| true).await;

    assert_eq!(names.map(|name| test.read(name)), before);
    assert_eq!(again, site);
    let after = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    assert_eq!(after.json(), list.json());
    assert!(test.knows(desk["device"]["username"].as_str().unwrap()));
    let token = phone["device_token"].as_str().unwrap();
    let signed_out = test.call("DELETE", "/api/v1/device", token, Value::Null);
    assert!(signed_out.await.applied());
}

/// The volume with the database is gone or was not mounted. The engine still has the phones.
#[tokio::test]
async fn lost_data_takes_no_phones_away() {
    for lost in ["data", "data/rusterisk.db"] {
        let mut test = TestServer::start().await;
        test.create("101").await;
        let before = test.engine.site().unwrap();
        test.stop().await;
        let path = test.path(lost);
        if path.is_dir() {
            fs::remove_dir_all(&path).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        // Docker may start it again and again.
        for _ in 0..2 {
            test.start_again().await;
            until(async || {
                let status = test.admin("GET", "/api/v1/status", Value::Null).await;
                let status = status.json();
                let reason = status["pending"]["reason"].as_str().unwrap_or_default();
                reason.contains("RUSTERISK_START_EMPTY=yes")
            })
            .await;
            assert_eq!(test.engine.site().as_ref(), Some(&before));
            test.stop().await;
        }
        test.start_again().await;
        assert_eq!(test.create("102").await["applied"], false);
        assert_eq!(test.engine.site().as_ref(), Some(&before));
        test.stop().await;

        test.config.start_empty = true;
        test.start_again().await;
        test.until_status("connected", false).await;
        assert!(test.extension("101").is_none() && test.extension("102").is_some());
        // From then on the two belong together, so the setting is not needed again.
        test.stop().await;
        test.config.start_empty = false;
        test.start_again().await;
        test.until_status("connected", false).await;
    }
}

#[tokio::test]
async fn the_status_says_why_the_engine_is_away() {
    let test = TestServer::start().await;
    let status = async || {
        let status = test.admin("GET", "/api/v1/status", Value::Null).await;
        status.json()
    };
    assert_eq!(status().await["engine_trouble"], Value::Null);
    test.engine.stop();
    until(async || status().await["engine_trouble"].is_object()).await;
    let away = status().await;
    assert_eq!(away["engine"], "unreachable");
    assert_eq!(away["pending"], Value::Null);
    let trouble = json!({"kind": "unreachable", "reason": "The call engine cannot be reached."});
    assert_eq!(away["engine_trouble"], trouble);
}

/// A page has to tell a phone that may still ring from one that may ring after a restart.
#[tokio::test]
async fn the_status_says_what_a_change_still_needs() {
    let test = TestServer::with(|config| {
        config.timing.engine.ask_every = Duration::from_millis(20);
    })
    .await;
    let until_pending = async |state: Value| {
        until(async || {
            let status = test.admin("GET", "/api/v1/status", Value::Null).await;
            status.json()["pending"]["state"] == state
        })
        .await;
    };
    test.create("101").await;
    until_pending(Value::Null).await;
    test.engine.goes_wrong(Fault::CannotSave);
    assert_eq!(test.create("102").await["applied"], true);
    until_pending(json!("not_saved")).await;
    test.engine.stop();
    test.until_status("unreachable", true).await;
    assert_eq!(test.create("103").await["applied"], false);
    until_pending(json!("not_applied")).await;
    test.engine.start_again();
    until_pending(json!("not_saved")).await;
    // It tries again by itself, and then the engine says so.
    test.engine.goes_wrong(Fault::None);
    until_pending(Value::Null).await;
}

/// Somebody has put a copy from before a phone was stolen back, and the engine has its own disk.
#[tokio::test]
async fn an_older_copy_of_the_data_shuts_the_pages() {
    let mut test = TestServer::start().await;
    test.create("101").await;
    test.create("102").await;
    test.stop().await;
    let (database, copy) = (test.path("data/rusterisk.db"), test.path("copy.db"));
    fs::copy(&database, &copy).unwrap();
    test.start_again().await;
    let gone = test.admin("DELETE", "/api/v1/extensions/102", Value::Null);
    assert!(gone.await.applied());
    test.stop().await;
    fs::copy(&copy, &database).unwrap();
    test.start_again().await;
    assert_eq!(test.ended().await, Ended::Data);
    assert!(test.extension("102").is_none(), "the engine keeps its site");
    test.stop().await;
    // Also after another start.
    for _ in 0..2 {
        test.start_again().await;
        test.engine.until(|site| site.extensions.len() == 2).await;
        let shut = test.admin("GET", "/api/v1/status", Value::Null).await;
        assert_eq!((shut.status, &*shut.error()), (503, "data_waits"));
        let health = test.call("GET", "/healthz", "", Value::Null).await;
        assert_eq!(health.status, 200);
        assert_eq!(health.json(), json!({"status": "waits"}));
        test.stop().await;
    }
}

/// Whoever goes back to the release before brings the data from before it back as well.
#[tokio::test]
async fn nobody_changes_anything_while_an_update_is_being_tried() {
    let test = TestServer::start().await;
    test.create("101").await;
    let trial = test.path("trial/trial");
    fs::write(&trial, "").unwrap();
    let remove = async || {
        let path = "/api/v1/extensions/101";
        test.admin("DELETE", path, Value::Null).await
    };
    let shut = remove().await;
    assert_eq!((shut.status, &*shut.error()), (503, "update_on_trial"));
    assert!(shut.head.to_lowercase().contains("retry-after: 60"));
    let health = async || test.call("GET", "/healthz", "", Value::Null).await.json();
    assert_eq!(health().await, json!({"status": "ok"}));
    let long_ago = SystemTime::now() - Duration::from_secs(16 * 60);
    let file = File::options().write(true).open(&trial).unwrap();
    file.set_modified(long_ago).unwrap();
    assert_eq!(health().await, json!({"status": "trial"}));

    fs::remove_file(&trial).unwrap();
    assert_eq!(health().await, json!({"status": "ok"}));
    assert!(remove().await.applied());
}

/// Only the database goes back with the release before.
#[tokio::test]
async fn no_file_beside_the_database_changes_while_an_update_is_being_tried() {
    let mut test = TestServer::start().await;
    let trial = test.path("trial/trial");
    let secrets = ["admin-token", "setup-code", "totp-key"];
    let secrets = secrets.map(|name| test.path("data").join(name));
    test.stop().await;
    let before = secrets.clone().map(|path| fs::read(path).unwrap());
    fs::write(&trial, "").unwrap();
    test.start_again().await;
    test.stop().await;
    for (path, before) in secrets.iter().zip(before) {
        assert_eq!(fs::read(path).unwrap(), before, "{path:?}");
        fs::remove_file(path).unwrap();
    }
    test.start_again().await;
    test.stop().await;
    assert!(secrets.iter().all(|path| !path.exists()));
    fs::remove_file(&trial).unwrap();
    test.start_again().await;
    assert!(secrets.iter().all(|path| path.exists()));
}

#[tokio::test]
async fn removing_the_last_extension_is_not_a_loss() {
    let mut test = TestServer::start().await;
    test.create("101").await;
    let before = test.engine.site();
    let path = "/api/v1/extensions/101";
    let removed = test.admin("DELETE", path, Value::Null).await;
    assert!(removed.applied());
    test.stop().await;
    // Even if the change never reached the engine.
    test.engine.has(before);
    test.start_again().await;
    test.engine.until(|site| site.extensions.is_empty()).await;
}

#[tokio::test]
async fn the_status_has_what_the_engine_says() {
    let test = TestServer::start().await;
    test.create("101").await;
    let status = async || {
        test.admin("GET", "/api/v1/status", Value::Null)
            .await
            .json()
    };
    // Before it had a site, it said that it has none.
    until(async || status().await["engine_status"]["warnings"] == json!([])).await;
    let known = status().await;
    let expected = json!({
        "version": "0.1.0",
        "legs": 0,
        "emergency_legs": 0,
        "phones": 0,
        "memory_kb": 40_000,
        "processor_ms": 1_500,
        "takes_apps": false,
        "warnings": [],
        "dropped": [{"address": "198.51.100.7", "times": 12}],
    });
    assert_eq!(known["engine_status"], expected);
    let no_route = json!([{"office": 1, "name": "Office", "state": "no_route", "ready": false}]);
    assert_eq!(known["emergency"], no_route);
    assert_eq!(known["set_aside"], Value::Null);
    assert_eq!(known["journal"], "ready");

    // What somebody should look at comes in its own words.
    test.engine.goes_wrong(Fault::CannotSave);
    test.create("102").await;
    let expected = json!([DISK_IS_BEHIND]);
    until(async || status().await["engine_status"]["warnings"] == expected).await;

    // Nobody can say then what a call to emergency services would find.
    test.engine.stop();
    until(async || status().await["engine"] == "unreachable").await;
    let gone = status().await;
    assert_eq!(gone["engine_status"], Value::Null);
    assert_eq!(gone["emergency"], Value::Null);
}

/// The engine is back at the site from before a phone was stolen.
#[tokio::test]
async fn the_status_names_removed_phones_that_work_again() {
    let test = TestServer::start().await;
    test.create("101").await;
    let stolen = test.create("102").await["device"]["username"].clone();
    let phone = DeviceId::parse(stolen.as_str().unwrap()).unwrap();
    let removed = async || {
        let status = test.admin("GET", "/api/v1/status", Value::Null).await;
        status.json()["removed_phones"].clone()
    };
    assert_eq!(removed().await, json!([]));
    let before = test.engine.site().unwrap();
    test.engine.has_signed_in(slice::from_ref(&phone));
    let gone = test.admin("DELETE", "/api/v1/extensions/102", Value::Null);
    assert!(gone.await.applied());
    assert_eq!(removed().await, json!([]));

    test.engine.sets_its_site_aside(before);
    test.engine.start_again();
    let named = json!([{"username": stolen, "extension": "102"}]);
    until(async || removed().await == named).await;
    // Where a phone is signed in from can be where somebody lives.
    let address = &fake_engine::phone(&phone).address.ip().to_string();
    let status = test.admin("GET", "/api/v1/status", Value::Null).await;
    assert!(!status.body.contains(address), "{}", status.body);
    let stored = fs::read(test.path("data/rusterisk.db")).unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains(address));
    test.engine.stop();
    until(async || removed().await == Value::Null).await;
}

/// Then two phones may have one password.
#[tokio::test]
async fn the_status_names_phones_that_sign_in_from_two_places() {
    let test = TestServer::with(|config| {
        config.timing.engine.ask_every = Duration::from_millis(20);
    })
    .await;
    let mut phones = Vec::new();
    for number in ["101", "102", "103"] {
        let username = test.create(number).await["device"]["username"].clone();
        phones.push(DeviceId::parse(username.as_str().unwrap()).unwrap());
    }
    let places = async || {
        let status = test.admin("GET", "/api/v1/status", Value::Null).await;
        status.json()["second_places"].clone()
    };
    until(async || places().await == json!([])).await;
    // The first one has one place, and the last one is not in the database.
    phones.push(DeviceId::parse("dffffffffffffffff").unwrap());
    let mut signed_in: Vec<_> = phones.iter().map(fake_engine::phone).collect();
    for phone in &mut signed_in[1..] {
        phone.also_at = "2001:db8::7".parse().ok();
    }
    // In the order of the engine.
    signed_in.reverse();
    let one = signed_in[1].clone();
    test.engine.has_phones(signed_in);
    let named = [("103", &phones[2]), ("102", &phones[1])].map(|(extension, username)| {
        json!({
            "username": username.as_str(),
            "extension": extension,
            "address": "203.0.113.9",
            "also_at": "2001:db8::7",
        })
    });
    let named = json!(named);
    until(async || places().await == named).await;
    // No engine should say more.
    test.engine.has_phones(vec![one; SECOND_PLACES_TOLD + 1]);
    let count = async || places().await.as_array().map(Vec::len);
    until(async || count().await == Some(SECOND_PLACES_TOLD)).await;
    // Where a phone is can be where somebody lives.
    let stored = fs::read(test.path("data/rusterisk.db")).unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains("2001:db8::7"));
    test.engine.stop();
    until(async || places().await == Value::Null).await;
}

#[tokio::test]
async fn someone_can_try_a_site_again_that_the_engine_has_set_aside() {
    let test = TestServer::start().await;
    test.create("101").await;
    let site = test.engine.site().unwrap();
    test.engine.sets_its_site_aside(site.for_emergency());
    test.engine.start_again();
    let status = async || {
        test.admin("GET", "/api/v1/status", Value::Null)
            .await
            .json()
    };
    until(async || status().await["set_aside"].is_object()).await;
    let aside = status().await;
    assert_eq!(aside["set_aside"]["in_use"], "emergency_only");
    assert!(aside["set_aside"]["since"].as_str().unwrap().ends_with('Z'));
    assert_eq!(aside["set_aside"]["again_at"], Value::Null);
    assert_eq!(aside["pending_changes"], true);

    let again = test.admin("POST", "/api/v1/engine/try-again", Value::Null);
    assert!(again.await.applied());
    assert!(test.extension("101").is_some());
    assert_eq!(status().await["set_aside"], Value::Null);
    let audit = test.admin("GET", "/api/v1/audit?limit=1", Value::Null);
    let newest = &audit.await.json()["entries"][0];
    assert_eq!(newest["action"], "try_site_again");
    assert_eq!(newest["who"]["kind"], "admin-token");
}

/// It cannot say which one it has failed with.
#[tokio::test]
async fn the_status_says_when_the_engine_keeps_going_back() {
    let test = TestServer::start().await;
    test.create("101").await;
    let before = test.engine.site().unwrap();
    test.create("102").await;
    let goes_back = async || {
        test.until_status("connected", false).await;
        test.engine.stop();
        test.engine.has(Some(before.clone()));
        test.engine.start_again();
    };
    goes_back().await;
    test.engine.until(|site| *site != before).await;
    goes_back().await;
    let status = async || {
        test.admin("GET", "/api/v1/status", Value::Null)
            .await
            .json()
    };
    until(async || status().await["set_aside"].is_object()).await;
    let status = status().await;
    let aside = &status["set_aside"];
    assert_eq!(aside["in_use"], "previous");
    let (since, again_at) = (aside["since"].as_str(), aside["again_at"].as_str());
    assert!(again_at.unwrap() > since.unwrap(), "{aside}");
    let reason = status["pending"]["reason"].as_str().unwrap();
    assert!(reason.contains("keeps going back"), "{reason}");
    let again = test.admin("POST", "/api/v1/engine/try-again", Value::Null);
    assert!(again.await.applied());
    assert!(test.extension("102").is_some());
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
    let response = exchange(test.connect().await, request.as_bytes()).await;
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
        // Only the server's own command has it.
        ("GET", "/calls", &token, 404),
    ] {
        let response = test.call(method, path, token, Value::Null).await;
        assert_eq!(response.status, status, "{method} {path}");
        for header in [
            "cache-control: no-store",
            "x-content-type-options: nosniff",
            "referrer-policy: no-referrer",
            "cross-origin-opener-policy: same-origin",
            "x-robots-tag: noindex",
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
        let test = TestServer::without_engine(|config| {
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
