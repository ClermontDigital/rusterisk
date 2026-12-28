//! The answers that the web pages are tested with. They are in a file, so that those tests do not
//! need this server. When an answer changes, the pages have to follow.

use std::{cell::RefCell, fs, time::Duration};

use ::types::{
    Caller, DeviceId, Dialled, FullNumber, OfficeId, RecordId, Timestamp, TrunkId, WayIn, Where,
};
use link::{EmergencyState, EngineStatus, Entry, Event, OfficeStatus, Store, Tried};
use rusterisk_server::{
    config::Config,
    mail::MailSettings,
    types::{MailAddress, SecretHash},
};
use serde_json::{Value, json};

use crate::{
    fake_engine::{self, Fault},
    hours::{HOURS, always, never},
    lines::{LINES, first, with_lines},
    people::{self, Authenticator, Browser, Person, SITE, wait_for_the_next_code},
    support::{Message, PATIENCE, Response, TestServer, until},
    used_lines::{calls_a_mobile, in_trouble, office, once, ready},
};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/answers.json");

/// When this fails, it has written the file anew. `npm run check` in `web/` then says what the
/// pages do not know yet.
#[tokio::test]
async fn the_web_pages_are_tested_with_what_this_server_answers() {
    let mut now = answers().await;
    settle("", &mut now, &mut Vec::new());
    let known = fs::read_to_string(FILE).unwrap_or_default();
    if serde_json::from_str::<Value>(&known).ok() != Some(now.clone()) {
        fs::write(FILE, format!("{now:#}\n")).unwrap();
        panic!("tests/answers.json was not right. It is now:\n{now:#}");
    }
}

const NAMED_BY_TIME: [&str; 8] = [
    "id", "group", "group_id", "line", "lines", "line_id", "hours", "hours_id",
];

/// Everything that differs each time becomes the same.
fn settle(name: &str, value: &mut Value, phones: &mut Vec<String>) {
    match value {
        Value::Array(all) => {
            for one in all {
                settle(name, one, phones);
            }
        }
        Value::Object(all) => {
            for (name, one) in all {
                settle(name, one, phones);
            }
        }
        Value::Number(_) if name == "free_percent" => *value = 50.into(),
        // There is one group and one line, and both are named by the time.
        Value::Number(id) if NAMED_BY_TIME.contains(&name) => {
            if id.as_u64().is_some_and(|id| id > 1_000_000_000) {
                *value = 1.into();
            }
        }
        Value::String(text) => match name {
            "username" | "device" => {
                if !phones.contains(text) {
                    phones.push(text.clone());
                }
                rename(text, phones);
            }
            // What a phone does is written down under its own name.
            "name" => rename(text, phones),
            // What the server says about the password of a line, and never the password itself.
            "password" if ["set", "unreadable"].contains(&text.as_str()) => {}
            "password" | "setup_code" | "enrolment" | "totp_secret" | "totp_url"
            | "recovery_codes" | "secret" => *text = "secret".into(),
            "delete_on" => *text = "2026-05-01".into(),
            // The revision of a site goes by the time.
            "warnings" => {
                if let Some((start, _)) = text.split_once(" Its revision: ") {
                    *text = format!("{start} Its revision: 1800000000");
                }
            }
            _ if text.len() == 20 && text.ends_with('Z') => *text = "2026-01-31T09:30:00Z".into(),
            _ => {}
        },
        _ => {}
    }
}

fn rename(phone: &mut String, phones: &[String]) {
    if let Some(place) = phones.iter().position(|known| known == phone) {
        *phone = format!("d{}", place + 1);
    }
}

/// Each with the request that it is the answer to.
type Answers = Vec<(&'static str, Value)>;

async fn answers() -> Value {
    let mut all = about_an_extension().await;
    all.extend(about_accounts().await);
    all.push(("GET audit", about_calls_for_help().await));
    all.extend(about_offices().await);
    all.extend(about_other_systems().await);
    all.extend(about_groups().await);
    let (lines, no_password) = about_lines().await;
    all.extend(lines);
    all.extend(about_numbers().await);
    all.extend(about_hours().await);
    let (routes, no_phone) = about_routes().await;
    all.extend(routes);
    let (used, untried, tried) = about_a_used_line().await;
    all.extend(used);
    let mut statuses = about_the_engine().await;
    statuses.extend(about_the_connection().await);
    statuses.push(("held", about_a_held_database().await));
    statuses.extend(about_failures_of_the_engine().await);
    statuses.push(("older_copy", about_an_older_copy().await));
    statuses.push(("second_places", about_second_places().await));
    statuses.push(("line_password", no_password));
    statuses.push(("callback_without_phone", no_phone));
    statuses.push(("line_untried", untried));
    statuses.push(("line_tried", tried));
    statuses.extend(about_the_server().await);
    all.push(("GET status", Value::from_iter(statuses)));
    Value::from_iter(all)
}

async fn about_an_extension() -> Answers {
    let test = TestServer::start().await;
    let added = test.create("101").await;
    let mut pairing = post(&test, "extensions/101/pairing").await;
    let paired = test.pair_with(pairing["code"].as_str().unwrap()).await;
    assert_eq!(paired.status, 201);
    pairing["code"] = "secret".into();
    let list = get(&test, "extensions").await;
    let phone = post(&test, "extensions/101/devices").await;
    let device = format!("devices/{}", phone["device"]["username"].as_str().unwrap());

    test.leave("101", &Message::new(1, 5)).await;
    let voicemail = get(&test, "extensions/101/voicemail").await;
    // As if it had been mailed.
    let hash = SecretHash::of("the-key").to_hex();
    let sql = "UPDATE voicemail SET link_expires_at = left_at + 604800, link_hash";
    people::change(&test, &format!("{sql} = '{hash}'")).await;
    let linked = test.call("GET", "/api/v1/voicemail-link", "the-key", Value::Null);
    let linked = good(linked.await);
    let unknown = test.admin("DELETE", "/api/v1/extensions/999", Value::Null);
    let unknown = unknown.await;
    assert_eq!(unknown.status, 404);

    let mut all = vec![
        ("POST extensions", added),
        ("POST extensions/101/pairing", pairing),
        ("GET extensions", list),
        ("POST extensions/101/devices", phone),
        ("GET extensions/101/voicemail", voicemail),
        ("GET voicemail-link", linked),
        ("error", unknown.json()),
    ];
    let settings = json!({"mail_link": false});
    let person = json!({"name": "Kim"});
    for (name, path, body) in [
        ("PATCH extensions/101", None, json!({"name": "Office"})),
        ("PATCH extensions/101/voicemail", None, settings),
        ("DELETE devices/d1", Some(&device), Value::Null),
        ("POST extensions/101/new-person", None, person),
        ("DELETE extensions/101", None, Value::Null),
        ("POST engine/try-again", None, Value::Null),
    ] {
        let (method, known) = name.split_once(' ').unwrap();
        let path = format!("/api/v1/{}", path.map_or(known, String::as_str));
        all.push((name, good(test.admin(method, &path, body).await)));
    }
    all
}

async fn about_accounts() -> Answers {
    let off = TestServer::without_engine(|_| {}).await;
    let off = session(&off, &mut Browser::default()).await;
    let test = people::site().await;
    let setup = session(&test, &mut Browser::default()).await;
    let mut anna = Person::first(&test, "anna").await;
    let signed_in = session(&test, &mut anna.browser).await;
    let signed_out = session(&test, &mut Browser::default()).await;

    let accounts = anna.call(&test, "GET", "/api/v1/accounts", Value::Null);
    let accounts = good(accounts.await);
    let body = json!({"confirm": anna.confirm()});
    let invited = anna.call(&test, "POST", "/api/v1/accounts", body);
    let invited = good(invited.await);
    wait_for_the_next_code(&test).await;
    let body = json!({"confirm": anna.confirm()});
    let path = "/api/v1/account/authenticator/start";
    let enrolment = good(anna.call(&test, "POST", path, body).await);
    let totp = Authenticator::from(&enrolment).code();
    let body = json!({"enrolment": enrolment["enrolment"], "totp": totp});
    let path = "/api/v1/account/authenticator/finish";
    let codes = good(anna.call(&test, "POST", path, body).await);

    let sessions = json!({
        "off": off,
        "setup": setup,
        "signed_in": signed_in,
        "signed_out": signed_out,
    });
    vec![
        ("GET session", sessions),
        ("GET accounts", accounts),
        ("POST accounts", invited),
        ("POST account/authenticator/start", enrolment),
        ("POST account/authenticator/finish", codes),
    ]
}

/// An area code that is asked for, refused, confirmed and written down.
async fn about_offices() -> Answers {
    let test = TestServer::with(|config| config.url = SITE.parse().ok()).await;
    let mut anna = Person::first(&test, "anna").await;
    let path = "/api/v1/offices/1";
    let mut refused = Vec::new();
    for area_code in ["7", "07"] {
        let body = json!({"area_code": area_code});
        let answer = anna.call(&test, "PATCH", path, body).await;
        assert!(matches!(answer.status, 400 | 403), "{answer:?}");
        refused.push(answer.json());
    }
    let body = json!({"area_code": "07", "confirm": anna.confirm()});
    let changed = good(anna.call(&test, "PATCH", path, body).await);
    let list = anna.call(&test, "GET", "/api/v1/offices", Value::Null);
    let list = good(list.await);
    let record = anna.call(&test, "GET", "/api/v1/audit", Value::Null);
    let record = good(record.await)["entries"][0].clone();
    let several = about_several_offices().await;
    let one = vec![
        ("GET offices", list),
        ("PATCH offices/1", changed),
        ("errors of offices/1", refused.into()),
        ("audit entry of offices/1", record),
    ];
    one.into_iter().chain(several).collect()
}

/// The connection of another system with an extension of its own, whose person calls with a page
/// in a browser, and where such pages are from.
async fn about_other_systems() -> Answers {
    let test = TestServer::with(|config| config.url = SITE.parse().ok()).await;
    test.create("101").await;
    let mut anna = Person::first(&test, "anna").await;
    let mut entries = Vec::new();
    let origin = json!({"origin": "https://office.example.com"});
    let allowed = confirmed(&test, &mut anna, "POST", "/api/v1/origins", origin.clone()).await;
    entries.push(newest_entry(&test, &mut anna).await);
    let origins = read(&test, &mut anna, "origins").await;
    let website = json!({
        "name": "Website",
        "rights": ["people"],
        "first_number": "200",
        "last_number": "299",
        "networks": ["203.0.113.20"],
    });
    let added = confirmed(&test, &mut anna, "POST", "/api/v1/connections", website).await;
    entries.push(newest_entry(&test, &mut anna).await);
    let whose = "/api/v1/extensions/101/connection";
    let to = json!({"connection": added["id"]});
    let handed = confirmed(&test, &mut anna, "PUT", whose, to).await;
    entries.push(newest_entry(&test, &mut anna).await);
    // Without a line nobody outside can be called, so this needs no confirmation.
    let page = "/api/v1/extensions/101/browser";
    let page = good(anna.call(&test, "PUT", page, json!({})).await);
    entries.push(newest_entry(&test, &mut anna).await);
    let connections = read(&test, &mut anna, "connections").await;
    let extensions = read(&test, &mut anna, "extensions").await;
    let stolen = json!({"stolen": true});
    let secret = "/api/v1/connections/1/secret";
    let secret = confirmed(&test, &mut anna, "POST", secret, stolen).await;
    entries.push(newest_entry(&test, &mut anna).await);
    let removed = anna.call(&test, "DELETE", "/api/v1/connections/1", Value::Null);
    let removed = good(removed.await);
    entries.push(newest_entry(&test, &mut anna).await);
    let gone = confirmed(&test, &mut anna, "DELETE", "/api/v1/origins", origin).await;
    entries.push(newest_entry(&test, &mut anna).await);
    vec![
        ("GET origins", origins),
        ("POST origins", allowed),
        ("DELETE origins", gone),
        ("GET connections", connections),
        ("POST connections", added),
        ("POST connections/1/secret", secret),
        ("DELETE connections/1", removed),
        ("PUT extensions/101/connection", handed),
        ("PUT extensions/101/browser", page),
        ("GET extensions, one of another system", extensions),
        ("audit entries of other systems", entries.into()),
    ]
}

/// A second office with a line and a phone of its own, and what is said before either changes.
async fn about_several_offices() -> Answers {
    let test = TestServer::with(with_lines).await;
    for number in ["101", "102"] {
        test.create(number).await;
    }
    let mut anna = Person::first(&test, "anna").await;
    let mut errors = Vec::new();
    let mut refused = async |anna: &mut Person, method: &str, path: &str, body: Value| {
        let path = format!("/api/v1/{path}");
        let answer = anna.call(&test, method, &path, body).await;
        assert!(matches!(answer.status, 400 | 403 | 409), "{answer:?}");
        errors.push(answer.json());
    };
    let north = json!({"name": "North", "area_code": "03", "networks": ["192.168.7.0/24"]});
    refused(&mut anna, "POST", "offices", north.clone()).await;
    confirmed(&test, &mut anna, "POST", LINES, first()).await;
    let home = json!({"networks": ["192.168.1.0/24"]});
    confirmed(&test, &mut anna, "PATCH", "/api/v1/offices/1", home).await;
    let mut wrong = north.clone();
    wrong["networks"] = json!(["10.0.0.0/24", "192.168.1.7"]);
    refused(&mut anna, "POST", "offices", wrong.clone()).await;
    wrong["networks"] = json!(["203.0.113.7"]);
    refused(&mut anna, "POST", "offices", wrong).await;
    refused(&mut anna, "DELETE", "offices/1", json!({})).await;
    // Offices and lines are named by the time. Below, the office is told apart by its ID, so no line
    // can have the same.
    let another_second = || tokio::time::sleep(Duration::from_secs(1));
    another_second().await;
    let added = confirmed(&test, &mut anna, "POST", "/api/v1/offices", north).await;
    another_second().await;
    let new_office = newest_entry(&test, &mut anna).await;
    let id = added["id"].clone();
    let mut sales = first();
    sales.as_object_mut().unwrap().remove("limits");
    sales["name"] = json!("Sales");
    sales["office"] = id.clone();
    sales["main_number"] = json!("03 5550 0002");
    confirmed(&test, &mut anna, "POST", LINES, sales).await;
    let phones = read(&test, &mut anna, "extensions").await;
    let phone = phones[0]["devices"][0]["username"].clone();
    let body = json!({"office": id, "phones": [phone]});
    refused(&mut anna, "PUT", "desk-phones/office", body.clone()).await;
    let placed = confirmed(&test, &mut anna, "PUT", "/api/v1/desk-phones/office", body).await;
    let new_place = newest_entry(&test, &mut anna).await;
    let path = format!("offices/{id}");
    refused(&mut anna, "DELETE", &path, json!({})).await;
    let mut all = vec![
        ("POST offices", added),
        ("PUT desk-phones/office", placed),
        (
            "GET offices, several",
            read(&test, &mut anna, "offices").await,
        ),
        (
            "GET extensions, one in another office",
            read(&test, &mut anna, "extensions").await,
        ),
        ("errors about offices", errors.into()),
        ("audit entries of offices", json!([new_office, new_place])),
    ];
    // This one is not the first. The record names the phone in the middle of a text.
    let id = id.to_string();
    let phone = format!("({})", phone.as_str().unwrap());
    for (_, answer) in &mut all {
        let text = answer.to_string().replace(&id, "2");
        let text = text.replace(&phone, "(d1)");
        *answer = serde_json::from_str(&text).unwrap();
    }
    all
}

/// One group, what it is told apart from, and why something about it is refused.
async fn about_groups() -> Answers {
    let test = TestServer::start().await;
    for number in ["101", "102"] {
        test.create(number).await;
    }
    let group = |number: &str, members: &[&str]| {
        json!({
            "name": "Orders",
            "number": number,
            "members": members,
            "seconds": 20,
            "next": {"kind": "extension", "extension": "102"},
        })
    };
    let ask = async |method: &str, path: &str, body: Value| {
        let path = format!("/api/v1/{path}");
        test.admin(method, &path, body).await
    };
    let added = good(ask("POST", "groups", group("600", &["101", "102"])).await);
    let path = format!("groups/{}", added["id"]);
    let next = json!({"kind": "group", "group": added["id"]});
    let unanswered = "extensions/101/unanswered";
    let body = json!({"seconds": 25, "next": next});
    let goes_on = good(ask("PUT", unanswered, body).await);
    let groups = get(&test, "groups").await;
    let extensions = get(&test, "extensions").await;

    let mut refused = Vec::new();
    for (method, path, body) in [
        ("POST", "groups", group("600", &["101", "102"])),
        ("PATCH", &path, json!({"members": ["101", "999"]})),
        ("PATCH", &path, json!({"seconds": 1})),
        ("PATCH", &path, json!({"next": next})),
        ("DELETE", &path, Value::Null),
        ("DELETE", "extensions/102", Value::Null),
    ] {
        let answer = ask(method, path, body).await;
        assert!(matches!(answer.status, 400 | 409), "{answer:?}");
        refused.push(answer.json());
    }
    let changed = good(ask("PATCH", &path, json!({"number": null})).await);
    let ends = json!({"seconds": 30, "next": null});
    good(ask("PUT", unanswered, ends).await);
    let removed = good(ask("DELETE", &path, Value::Null).await);
    let record = get(&test, "audit").await["entries"][0].clone();
    vec![
        ("POST groups", added),
        ("PUT extensions/101/unanswered", goes_on),
        ("GET groups", groups),
        ("GET extensions, one goes to a group", extensions),
        ("errors about groups", refused.into()),
        ("PATCH groups/1", changed),
        ("DELETE groups/1", removed),
        ("audit entry of groups/1", record),
    ]
}

/// The first line, why one is refused, and what is written down about it.
async fn confirmed(
    test: &TestServer,
    person: &mut Person,
    method: &str,
    path: &str,
    mut body: Value,
) -> Value {
    body["confirm"] = person.confirm();
    let answer = good(person.call(test, method, path, body).await);
    wait_for_the_next_code(test).await;
    answer
}

/// As somebody who has signed in sees it, because the token of the first day is over by then.
async fn read(test: &TestServer, person: &mut Person, path: &str) -> Value {
    let path = format!("/api/v1/{path}");
    good(person.call(test, "GET", &path, Value::Null).await)
}

async fn newest_entry(test: &TestServer, person: &mut Person) -> Value {
    read(test, person, "audit").await["entries"][0].clone()
}

/// By then the engine has said how it is, or the file would differ from time to time.
async fn status_with_the_engine(test: &TestServer, person: &mut Person) -> Value {
    let known = async {
        loop {
            let now = read(test, person, "status").await;
            if now["engine_status"].is_object() {
                break now;
            }
        }
    };
    tokio::time::timeout(PATIENCE, known).await.unwrap()
}

/// And the status when the server cannot read the password of one.
async fn about_lines() -> (Answers, Value) {
    let test = TestServer::with(with_lines).await;
    for number in ["101", "102"] {
        test.create(number).await;
    }
    let mut anna = Person::first(&test, "anna").await;
    let mut refused = Vec::new();
    let mut wrong = first();
    wrong["networks"] = json!(["203.0.113.0/24", "10.0.0.1"]);
    let mut too_many = first();
    too_many["limits"]["minutes_a_day"] = json!(9_999);
    for line in [first(), wrong, too_many] {
        let answer = anna.call(&test, "POST", LINES, line).await;
        assert!(matches!(answer.status, 400 | 403 | 409), "{answer:?}");
        refused.push(answer.json());
    }
    let added = confirmed(&test, &mut anna, "POST", LINES, first()).await;
    let path = format!("{LINES}/{}", added["id"]);
    let changed = confirmed(&test, &mut anna, "PATCH", &path, json!({"calls": 10})).await;
    let lines = read(&test, &mut anna, "lines").await;
    let limits = read(&test, &mut anna, "limits").await;
    let offices = read(&test, &mut anna, "offices").await;
    let record = newest_entry(&test, &mut anna).await;

    let sign_in = json!({"user": "0755501234", "password": "Not for anybody", "register": true});
    let sign_in = json!({"sign_in": sign_in});
    confirmed(&test, &mut anna, "PATCH", &path, sign_in).await;
    let signs_in = read(&test, &mut anna, "lines").await;
    let first_password = newest_entry(&test, &mut anna).await;
    let sign_in = json!({"user": "0755509999", "password": "Not for you", "register": true});
    let sign_in = json!({"sign_in": sign_in});
    confirmed(&test, &mut anna, "PATCH", &path, sign_in).await;
    let next_password = newest_entry(&test, &mut anna).await;
    let elsewhere = json!({"server": "sip.another.example"});
    let elsewhere = anna.call(&test, "PATCH", &path, elsewhere).await;
    assert_eq!(elsewhere.status, 400, "{elsewhere:?}");
    refused.push(elsewhere.json());
    // As with the key of another machine.
    let sql = "UPDATE lines SET password = zeroblob(length(password))";
    people::change(&test, sql).await;
    let lost = read(&test, &mut anna, "lines").await;
    let no_password = status_with_the_engine(&test, &mut anna).await;
    let without = TestServer::start().await;
    let all = vec![
        ("POST lines", added),
        ("PATCH lines/1", changed),
        ("GET lines", lines),
        (
            "GET lines, without the settings",
            get(&without, "lines").await,
        ),
        ("GET lines, one signs in", signs_in),
        ("GET lines, one with a lost password", lost),
        ("GET limits", limits),
        ("GET offices, one with a line", offices),
        ("errors about lines", refused.into()),
        ("audit entry of lines/1", record),
        ("audit entry of lines/1, which signs in now", first_password),
        (
            "audit entry of lines/1, with another password",
            next_password,
        ),
    ];
    (all, no_password)
}

/// Who is rung when emergency services call back, what is said before nobody is any more, and the
/// status when no phone can ring.
async fn about_routes() -> (Answers, Value) {
    let test = TestServer::with(with_lines).await;
    for number in ["101", "102"] {
        test.create(number).await;
    }
    let mut anna = Person::first(&test, "anna").await;
    let mut line = first();
    line["callback"] = Value::Null;
    let line = confirmed(&test, &mut anna, "POST", LINES, line).await["id"].clone();
    let line = format!("{LINES}/{line}");
    let route = format!("{line}/emergency");
    let to = |extension: &str| json!({"callback": extension});
    let meant = json!({"without_emergency": true});
    let elsewhere = json!({"server": "sip.another.example"});
    let without = read(&test, &mut anna, "lines").await;

    let mut refused = Vec::new();
    for callback in ["999", "102"] {
        let answer = anna.call(&test, "PUT", &route, to(callback)).await;
        assert!(matches!(answer.status, 400 | 403), "{answer:?}");
        refused.push(answer.json());
    }
    let set = confirmed(&test, &mut anna, "PUT", &route, to("102")).await;
    let mut entries = vec![newest_entry(&test, &mut anna).await];
    for (method, path, body) in [
        ("PATCH", &line, elsewhere),
        ("DELETE", &route, json!({})),
        ("DELETE", &line, json!({})),
        ("DELETE", &route, meant.clone()),
        ("DELETE", &line, meant.clone()),
    ] {
        let answer = anna.call(&test, method, path, body).await;
        assert!(matches!(answer.status, 403 | 409), "{answer:?}");
        refused.push(answer.json());
    }
    let phones = read(&test, &mut anna, "extensions").await;
    let phone = phones[1]["devices"][0]["username"].as_str().unwrap();
    let phone = format!("/api/v1/devices/{phone}");
    good(anna.call(&test, "DELETE", &phone, Value::Null).await);
    let lines = read(&test, &mut anna, "lines").await;
    let no_phone = status_with_the_engine(&test, &mut anna).await;
    let removed = confirmed(&test, &mut anna, "DELETE", &route, meant).await;
    entries.push(newest_entry(&test, &mut anna).await);
    let all = vec![
        ("PUT lines/1/emergency", set),
        ("DELETE lines/1/emergency", removed),
        ("GET lines, nobody can be rung", lines),
        ("GET lines, one without a route", without),
        ("errors about routes", refused.into()),
        ("audit entries of routes", entries.into()),
    ];
    (all, no_phone)
}

/// A line that an engine uses, before and after somebody has tried it, and the status both times.
async fn about_a_used_line() -> (Answers, Value, Value) {
    let (test, mut alice, id) = office().await;
    let line = format!("{LINES}/{id}");
    let proof = format!("{line}/proof");
    let is_ready = json!("ready");
    let said =
        |right: bool| json!({"both_heard": true, "number_shown": true, "address_right": right});
    let phones = read(&test, &mut alice, "extensions").await;
    let phone = phones[0]["devices"][0]["username"].as_str();
    let phone = DeviceId::parse(phone.unwrap()).unwrap();
    test.engine.has_signed_in(&[phone]);
    test.engine.has_line("Reception", in_trouble());
    once(&test, &mut alice, &is_ready).await;
    let trouble = read(&test, &mut alice, "lines").await;

    let untried = read(&test, &mut alice, "status").await;
    let mut refused = Vec::new();
    for right in [false, true] {
        let answer = alice.call(&test, "PUT", &proof, said(right)).await;
        assert!(matches!(answer.status, 400 | 409), "{answer:?}");
        refused.push(answer.json());
    }
    test.engine.has_line("Reception", ready());
    calls_a_mobile(&test, &id);
    until(async || test.engine.unconfirmed() == 0).await;
    let proven = confirmed(&test, &mut alice, "PUT", &proof, said(true)).await;
    let mut entries = vec![newest_entry(&test, &mut alice).await];
    // The engine says it a moment later.
    let is_new = |lines: &Value| lines["items"][0]["now"]["held_back"] == false;
    let mut lines = read(&test, &mut alice, "lines").await;
    let changes = async {
        while !is_new(&lines) {
            tokio::time::sleep(Duration::from_millis(10)).await;
            lines = read(&test, &mut alice, "lines").await;
        }
    };
    tokio::time::timeout(PATIENCE, changes).await.unwrap();
    let tried = read(&test, &mut alice, "status").await;
    let other = json!({"server": "sip.another.example"});
    let answer = alice.call(&test, "PATCH", &line, other).await;
    assert_eq!(answer.status, 403, "{answer:?}");
    refused.push(answer.json());
    let taken_back = good(alice.call(&test, "DELETE", &proof, Value::Null).await);
    entries.push(newest_entry(&test, &mut alice).await);
    let all = vec![
        ("GET lines, one in trouble", trouble),
        ("GET lines, one that was tried", lines),
        ("PUT lines/1/proof", proven),
        ("DELETE lines/1/proof", taken_back),
        ("errors about proofs", refused.into()),
        ("audit entries of proofs", entries.into()),
    ];
    (all, untried, tried)
}

/// Three numbers of one line, what is refused about one, and what is written down about them.
async fn about_numbers() -> Answers {
    const NUMBERS: &str = "/api/v1/numbers";
    let test = TestServer::with(with_lines).await;
    for number in ["101", "102"] {
        test.create(number).await;
    }
    let mut anna = Person::first(&test, "anna").await;
    let line = confirmed(&test, &mut anna, "POST", LINES, first()).await["id"].clone();
    let to = |extension: &str| json!({"kind": "extension", "extension": extension});
    let messages = json!({"kind": "messages", "extension": "102"});
    let number = |number: &str, name: Option<&str>, target: &Value| json!({"number": number, "name": name, "target": target, "when_closed": null});
    let add = |numbers: &[Value]| json!({"line": line, "numbers": numbers});
    let main = json!(["+61755501234"]);

    let mut refused = Vec::new();
    for (method, body) in [
        ("POST", add(&[])),
        ("POST", add(&[number("12", None, &to("101"))])),
        ("POST", add(&[number("07 5550 1234", None, &to("101"))])),
        ("POST", add(&[number("07 5550 1235", None, &to("999"))])),
        ("PATCH", json!({"numbers": ["+61755501299"]})),
        ("DELETE", json!({"numbers": main})),
    ] {
        let answer = anna.call(&test, method, NUMBERS, body).await;
        assert!(matches!(answer.status, 400 | 404 | 409), "{answer:?}");
        refused.push(answer.json());
    }

    let two = add(&[
        number("07 5550 1235", Some("Repairs"), &messages),
        number("1300 975 707", None, &json!({"kind": "closed"})),
    ]);
    let added = confirmed(&test, &mut anna, "POST", NUMBERS, two).await;
    let all = read(&test, &mut anna, "numbers").await;
    let mut entries = vec![newest_entry(&test, &mut anna).await];
    let both = json!(["+61755501235", "+611300975707"]);
    let closed = json!({"numbers": both, "target": {"kind": "not_in_use"}});
    let changed = confirmed(&test, &mut anna, "PATCH", NUMBERS, closed).await;
    entries.push(newest_entry(&test, &mut anna).await);
    let path = format!("{NUMBERS}/+61755501235/name");
    let name = json!({"name": null});
    let renamed = good(anna.call(&test, "PUT", &path, name).await);
    entries.push(newest_entry(&test, &mut anna).await);
    let gone = json!({"numbers": both});
    let removed = confirmed(&test, &mut anna, "DELETE", NUMBERS, gone).await;
    entries.push(newest_entry(&test, &mut anna).await);

    // The extension 101 shows a number of its own, and could call nobody for a while.
    let add_again = add(&[number("07 5550 1235", None, &to("101"))]);
    confirmed(&test, &mut anna, "POST", NUMBERS, add_again).await;
    let outside = "/api/v1/extensions/101/outside";
    let of = |shows: Value, minutes: Value| json!({"shows": shows, "minutes_a_day": minutes});
    let shown = json!("+61755501235");
    let mut about_outside = Vec::new();
    for body in [
        of(json!("+61755501299"), Value::Null),
        of(Value::Null, json!(2001)),
    ] {
        let answer = anna.call(&test, "PUT", outside, body).await;
        assert!(matches!(answer.status, 404 | 409), "{answer:?}");
        about_outside.push(answer.json());
    }
    let nobody = of(shown.clone(), json!(0));
    let put = confirmed(&test, &mut anna, "PUT", outside, nobody).await;
    let mut calls_outside = vec![newest_entry(&test, &mut anna).await];
    let hidden = json!({"numbers": [shown]});
    for (method, path, body) in [
        ("DELETE", NUMBERS, hidden),
        ("PUT", outside, of(Value::Null, json!(90))),
    ] {
        let answer = anna.call(&test, method, path, body).await;
        assert!(matches!(answer.status, 403 | 409), "{answer:?}");
        about_outside.push(answer.json());
    }
    let shown_by = read(&test, &mut anna, "numbers").await;
    let extensions = read(&test, &mut anna, "extensions").await;
    confirmed(
        &test,
        &mut anna,
        "PUT",
        outside,
        of(Value::Null, Value::Null),
    )
    .await;
    calls_outside.push(newest_entry(&test, &mut anna).await);
    // A new one, which can call outside as long as everybody, and a phone for it.
    let new = json!({"number": "103", "name": "Kitchen", "minutes_a_day": null});
    let kitchen = confirmed(&test, &mut anna, "POST", "/api/v1/extensions", new).await;
    let mut newcomers = vec![newest_entry(&test, &mut anna).await];
    let devices = "/api/v1/extensions/103/devices";
    confirmed(&test, &mut anna, "POST", devices, json!({})).await;
    newcomers.push(newest_entry(&test, &mut anna).await);
    vec![
        ("POST extensions, one that calls outside", kitchen),
        (
            "audit entries of phones that call outside",
            newcomers.into(),
        ),
        ("PUT extensions/101/outside", put),
        ("GET numbers, one is shown", shown_by),
        ("GET extensions, one shows a number", extensions),
        ("errors about calls to the outside", about_outside.into()),
        (
            "audit entries of calls to the outside",
            calls_outside.into(),
        ),
        ("GET numbers", all),
        ("POST numbers", added),
        ("PATCH numbers", changed),
        ("PUT numbers/+61755501235/name", renamed),
        ("DELETE numbers", removed),
        ("errors about numbers", refused.into()),
        ("audit entries of numbers", entries.into()),
    ]
}

/// Always open, so that the answer is the same at any time.
async fn about_hours() -> Answers {
    let test = TestServer::with(with_lines).await;
    for number in ["101", "102"] {
        test.create(number).await;
    }
    let mut anna = Person::first(&test, "anna").await;
    confirmed(&test, &mut anna, "POST", LINES, first()).await;
    let added = good(anna.call(&test, "POST", HOURS, always("Office")).await);
    let mut entries = vec![newest_entry(&test, &mut anna).await];
    let path = format!("{HOURS}/{}", added["id"]);
    let mut office = always("Office");
    office["special"] = never("Office")["special"].clone();
    // A change says which hours it has read.
    let was = read(&test, &mut anna, "hours").await;
    let mut as_read = office.clone();
    as_read["version"] = was["items"][0]["version"].clone();
    let changed = good(anna.call(&test, "PUT", &path, as_read.clone()).await);
    entries.push(newest_entry(&test, &mut anna).await);
    let all = read(&test, &mut anna, "hours").await;

    let messages = json!({"kind": "messages", "extension": "102"});
    let when_closed = json!({"hours": added["id"], "target": messages});
    let main = json!(["+61755501234"]);
    let body = json!({"numbers": main, "when_closed": when_closed});
    confirmed(&test, &mut anna, "PATCH", "/api/v1/numbers", body).await;
    entries.push(newest_entry(&test, &mut anna).await);
    let numbers = read(&test, &mut anna, "numbers").await;

    let mut overlaps = as_read.clone();
    let again = json!({"day": "monday", "from": "08:00", "to": "09:00"});
    overlaps["week"].as_array_mut().unwrap().push(again);
    let mut twice = as_read.clone();
    let day = office["special"][0].clone();
    twice["special"].as_array_mut().unwrap().push(day);
    let mut refused = Vec::new();
    for (method, path, body) in [
        ("POST", HOURS, office),
        ("PUT", &path, overlaps),
        ("PUT", &path, twice),
        // Read before the change above.
        ("PUT", &path, as_read),
        ("DELETE", &path, Value::Null),
    ] {
        let answer = anna.call(&test, method, path, body).await;
        assert!(matches!(answer.status, 400 | 409), "{answer:?}");
        refused.push(answer.json());
    }
    let always = json!({"numbers": main, "when_closed": null});
    confirmed(&test, &mut anna, "PATCH", "/api/v1/numbers", always).await;
    let removed = good(anna.call(&test, "DELETE", &path, Value::Null).await);
    entries.push(newest_entry(&test, &mut anna).await);
    vec![
        ("GET hours", all),
        ("POST hours", added),
        ("PUT hours/1", changed),
        ("DELETE hours/1", removed),
        ("GET numbers, one with hours", numbers),
        ("errors about hours", refused.into()),
        ("audit entries of hours", entries.into()),
    ]
}

/// Every way in which a call to emergency services can end, one from a time that is still to come,
/// and one that this server cannot read.
async fn about_calls_for_help() -> Value {
    let test = TestServer::start().await;
    let phone = username(&test.create("101").await);
    let line = Tried {
        trunk: TrunkId(1),
        shown: FullNumber::parse("+61733334444").unwrap(),
    };
    let phone = || Caller::Device(phone.clone());
    let stranger = || Caller::Stranger(WayIn::LocalNetwork);
    let before = Timestamp::UNIX_EPOCH;
    let ahead = "2100-01-01T00:00:00Z".parse().unwrap();
    for (at, by, tried, connected, (more, more_tried, more_connected)) in [
        (before, phone(), Some(line.clone()), false, (3, 1, 0)),
        (before, phone(), Some(line), true, (0, 0, 1)),
        (before, stranger(), None, false, (0, 0, 0)),
        (ahead, stranger(), None, false, (0, 0, 0)),
    ] {
        let call = Entry::Emergency {
            record: RecordId::parse(&"a".repeat(32)).unwrap(),
            by,
            address: Where::Direct([192, 0, 2, 7].into()),
            dialled: Dialled::parse("000").unwrap(),
            office: Some(OfficeId(1)),
            tried,
            connected,
            more,
            more_tried,
            more_connected,
            waited: 0,
        };
        test.engine.writes_at(at, Store::Emergency, call);
    }
    test.engine
        .writes_something_new(Store::Emergency, r#"{"New":{}}"#);
    until(async || test.engine.unconfirmed() == 0).await;
    get(&test, "audit").await
}

/// How it can be, and what can keep a change from it.
async fn about_the_engine() -> Answers {
    let test = TestServer::with(|config| {
        config.url = SITE.parse().ok();
        // What the engine warned of before is soon forgotten.
        config.timing.engine.ask_every = Duration::from_millis(50);
        config.mail = MailSettings {
            is_wanted: true,
            server: "127.0.0.1:1".parse().ok(),
            from: MailAddress::parse("voicemail@office.example").ok(),
            ..MailSettings::default()
        };
    })
    .await;
    test.create("101").await;
    let fine = status(&test, |now| now["voicemail"]["state"] == "ready").await;
    let short = short_of_memory(test.engine.site().unwrap().revision);
    let busy = status(&test, |now| {
        test.engine.says(&short);
        now["emergency"][3].is_object()
    });
    let busy = busy.await;

    test.engine.stop();
    until(async || get(&test, "status").await["engine"] == "unreachable").await;
    assert!(!rename_101(&test, "Front desk").await);
    let unreachable = get(&test, "status").await;
    // The engine lets in only one user, and that is not the one who runs this.
    test.engine.goes_wrong(Fault::DiesAtOnce);
    test.engine.start_again();
    let wrong_user = status(&test, |now| has_trouble(now, Some("wrong_user"))).await;
    test.engine.goes_wrong(Fault::CannotSave);
    let unsaved = status(&test, |now| now["pending"]["state"] == "not_saved").await;
    test.engine.goes_wrong(Fault::None);
    assert!(rename_101(&test, "Reception").await);
    test.until_status("connected", false).await;

    // It does not like either, and says so of one at a time.
    test.engine.dislikes(&["extension 103", "extension 104"]);
    test.engine.names(1);
    test.create("103").await;
    let left_out = status(&test, |now| {
        now["problems"][0].is_object() && now["engine_status"]["warnings"] == json!([])
    });
    let left_out = left_out.await;
    assert_eq!(test.create("104").await["applied"], false);
    let not_taken = status(&test, |now| {
        let said = now["pending"]["reason"].as_str();
        said.is_some_and(|said| said.contains("refused the changes"))
    });
    let not_taken = not_taken.await;
    vec![
        ("fine", fine),
        ("busy", busy),
        ("unreachable", unreachable),
        ("wrong_user", wrong_user),
        ("unsaved", unsaved),
        ("left_out", left_out),
        ("not_taken", not_taken),
    ]
}

/// With an office for everything that it can say about calls for help, and the words of the real
/// one.
fn short_of_memory(revision: u64) -> Event {
    let states = [
        EmergencyState::LineAnswers,
        EmergencyState::OtherOffice,
        EmergencyState::NoTrunkAnswers,
        EmergencyState::NoRoute,
    ];
    let offices = states.into_iter().zip(1..);
    let warning = "The engine is short of memory. It refuses new calls, but not those for help, \
                   and starts again as soon as it can.";
    Event::Status(Box::new(EngineStatus {
        version: "0.1.0".into(),
        revision,
        saved: true,
        takes_apps: true,
        takes_messages: true,
        legs: 2,
        emergency_legs: 0,
        memory_kb: 300_000,
        processor_ms: 5_000,
        phones: Vec::new(),
        lines: Vec::new(),
        offices: offices
            .map(|(emergency, office)| OfficeStatus {
                office: OfficeId(office),
                emergency,
            })
            .collect(),
        minutes: 0,
        overseas_minutes: 0,
        dropped: Vec::new(),
        warnings: vec![warning.into()],
    }))
}

/// What can be wrong between the two while the engine runs.
async fn about_the_connection() -> Answers {
    let mut test = TestServer::without_engine(|config| {
        config.timing.engine.silent_after = Duration::from_secs(2);
    })
    .await;
    test.stop().await;
    test.engine.goes_wrong(Fault::SaysNothing);
    test.engine.start_again();
    test.start_again().await;
    let not_known_yet = status(&test, |now| has_trouble(now, None)).await;
    let silent = status(&test, |now| has_trouble(now, Some("silent"))).await;
    test.engine.goes_wrong(Fault::TalksNonsense);
    test.engine.start_again();
    let nonsense = status(&test, |now| has_trouble(now, Some("unknown"))).await;

    // These two are connected all the same.
    test.engine.goes_wrong(Fault::None);
    test.engine.reads(&[]);
    test.engine.start_again();
    let other_version = status(&test, |now| has_trouble(now, Some("other_version"))).await;
    let another = TestServer::start().await;
    another.create("101").await;
    let test = TestServer::start().await;
    test.engine.stop();
    test.engine.has(another.engine.site());
    test.engine.start_again();
    let other_database = status(&test, |now| has_trouble(now, Some("other_database"))).await;
    vec![
        ("not_known_yet", not_known_yet),
        ("silent", silent),
        ("nonsense", nonsense),
        ("other_version", other_version),
        ("other_database", other_database),
    ]
}

/// A change waits for the engine, which comes back while another program copies the database.
async fn about_a_held_database() -> Value {
    let test = TestServer::start().await;
    test.create("101").await;
    status(&test, |now| has_trouble(now, None)).await;
    test.engine.stop();
    until(async || get(&test, "status").await["engine"] == "unreachable").await;
    assert!(!rename_101(&test, "Front desk").await);
    let mut other = people::database(&test).await;
    let begin = sqlx::raw_sql("BEGIN IMMEDIATE").execute(&mut other);
    begin.await.unwrap();
    test.engine.start_again();
    status(&test, |now| {
        let reason = now["pending"]["reason"].as_str();
        let is_held = reason.is_some_and(|reason| reason.starts_with("Another program"));
        is_held && has_trouble(now, None)
    })
    .await
}

/// For a moment, before the server starts anew and shuts the pages.
async fn about_an_older_copy() -> Value {
    let test = TestServer::start().await;
    test.create("101").await;
    people::change(&test, "UPDATE site SET older_since = 1000").await;
    let now = status(&test, |now| has_trouble(now, None)).await;
    assert!(now["older_copy"].is_object());
    now
}

/// Three desk phones sign in from two places, two of them from the same two.
async fn about_second_places() -> Value {
    let test = TestServer::with(|config| {
        config.timing.engine.ask_every = Duration::from_millis(50);
    })
    .await;
    let mut phones = Vec::new();
    for (number, address, also_at) in [
        ("101", "203.0.113.9", "198.51.100.7"),
        ("102", "198.51.100.7", "203.0.113.9"),
        ("103", "192.0.2.20", "2001:db8::7"),
    ] {
        let mut phone = fake_engine::phone(&username(&test.create(number).await));
        phone.address = Where::Direct(address.parse().unwrap());
        phone.also_at = also_at.parse().ok();
        phones.push(phone);
    }
    test.engine.has_phones(phones);
    let has_all = |now: &Value| has_trouble(now, None) && now["second_places"][2].is_object();
    status(&test, has_all).await
}

async fn about_failures_of_the_engine() -> Answers {
    let test = TestServer::start().await;
    test.create("101").await;
    let stolen = ["102", "103"];
    let mut phones = Vec::new();
    for number in stolen {
        phones.push(username(&test.create(number).await));
    }
    let before = test.engine.site().unwrap();
    test.engine.has_signed_in(&phones);
    for number in stolen {
        let path = format!("/api/v1/extensions/{number}");
        assert!(test.admin("DELETE", &path, Value::Null).await.applied());
    }
    // As when the record has become too long.
    people::change(&test, "DELETE FROM audit WHERE extension = '103'").await;
    test.engine.sets_its_site_aside(before);
    test.engine.start_again();
    let previous = status(&test, |now| {
        now["removed_phones"][1].is_object() && now["set_aside"].is_object()
    });
    let previous = previous.await;
    test.engine.has_signed_in(&[]);
    assert_eq!(post(&test, "engine/try-again").await["applied"], true);

    let small = test.engine.site().unwrap().for_emergency();
    test.engine.sets_its_site_aside(small);
    test.engine.start_again();
    let emergency_only = status(&test, |now| now["set_aside"].is_object()).await;

    let test = TestServer::start().await;
    test.create("101").await;
    let before = test.engine.site().unwrap();
    test.create("102").await;
    for _ in 0..2 {
        test.engine.until(|site| *site != before).await;
        test.until_status("connected", false).await;
        test.engine.stop();
        test.engine.has(Some(before.clone()));
        test.engine.start_again();
    }
    let goes_back = status(&test, |now| now["set_aside"].is_object()).await;
    vec![
        ("previous", previous),
        ("emergency_only", emergency_only),
        ("goes_back", goes_back),
    ]
}

/// With everything wrong that has nothing to do with the engine.
async fn about_the_server() -> Answers {
    let test = TestServer::with(|config| {
        config.push.apns_key_id = Some("ABC123DEFG".into());
        config.push.fcm_key_file = Some("/does/not/exist".into());
        config.mail.is_wanted = true;
        config.voicemail.free_to_record = u64::MAX;
        let settings = Config::from_lookup(|name| {
            let is_wrong = name == "RUSTERISK_WS_URL";
            is_wrong.then(|| "http://pbx.example/ws".to_owned())
        });
        config.ignored = settings.unwrap().ignored;
    })
    .await;
    let no_room = "CREATE TRIGGER no_room BEFORE INSERT ON journal \
                   BEGIN SELECT RAISE(ABORT, 'no room'); END";
    let mut database = people::database(&test).await;
    sqlx::query(no_room).execute(&mut database).await.unwrap();
    test.engine.writes(Store::Lines, Entry::Started);
    let failing = status(&test, |now| {
        now["journal"] == "failing" && now["voicemail"]["state"] == "full"
    });
    let failing = failing.await;

    let test = TestServer::with(|config| {
        config.voicemail.dir = config.data_dir.join("not-mounted");
    })
    .await;
    let unreadable = status(&test, |now| now["voicemail"]["state"] == "unreadable").await;
    let test = TestServer::start().await;
    test.engine.takes_messages(false);
    let no_voicemail = status(&test, |now| now["voicemail"]["state"] == "off").await;
    vec![
        ("failing", failing),
        ("unreadable", unreadable),
        ("no_voicemail", no_voicemail),
    ]
}

fn username(answer: &Value) -> DeviceId {
    DeviceId::parse(answer["device"]["username"].as_str().unwrap()).unwrap()
}

/// Whether this is wrong with the connection, once the server has looked at its voicemail too.
fn has_trouble(now: &Value, kind: Option<&str>) -> bool {
    let has_looked = now["voicemail"]["state"] == "ready";
    has_looked && now["engine_trouble"]["kind"].as_str() == kind
}

/// Whether the engine has the new name now.
async fn rename_101(test: &TestServer, name: &str) -> bool {
    let body = json!({"name": name});
    let renamed = test.admin("PATCH", "/api/v1/extensions/101", body).await;
    renamed.applied()
}

async fn session(test: &TestServer, browser: &mut Browser) -> Value {
    let session = browser.call(test, "GET", "/api/v1/session", Value::Null);
    good(session.await)
}

fn good(response: Response) -> Value {
    assert!(matches!(response.status, 200 | 201), "{response:?}");
    response.json()
}

async fn get(test: &TestServer, path: &str) -> Value {
    let path = format!("/api/v1/{path}");
    good(test.admin("GET", &path, Value::Null).await)
}

async fn post(test: &TestServer, path: &str) -> Value {
    let path = format!("/api/v1/{path}");
    good(test.admin("POST", &path, Value::Null).await)
}

/// The first one that is like this, once the engine has said how it is.
async fn status(test: &TestServer, is_so: impl Fn(&Value) -> bool) -> Value {
    let found = RefCell::default();
    until(async || {
        let now = get(test, "status").await;
        let is_known = now["engine"] == "unreachable" || now["engine_status"].is_object();
        let is_it = is_known && is_so(&now);
        found.replace(now);
        is_it
    })
    .await;
    found.into_inner()
}
