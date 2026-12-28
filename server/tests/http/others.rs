//! Other systems: their connections, the extensions that are their own, and the tickets with which
//! their pages become phones.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ::types::{DeviceKind, KeyHash};
use serde_json::{Value, json};
use tokio::time::sleep;

use crate::{
    connections::{finish, let_in},
    lines::{LINES, confirmed, first, office},
    people::{Browser, Person, change, database},
    support::{Response, TestServer},
};

pub const CONNECTIONS: &str = "/api/v1/connections";
pub const EXTENSIONS: &str = "/api/v1/extensions";

/// Adds a connection, and gives its ID and its secret.
pub async fn add(test: &TestServer, alice: &mut Person, connection: Value) -> (u64, String) {
    let added = confirmed(test, alice, "POST", CONNECTIONS, &connection).await;
    assert_eq!(added.status, 201, "{added:?}");
    let added = added.json();
    let secret = added["secret"].as_str().unwrap().to_owned();
    // 256 bits behind the mark.
    assert!(secret.starts_with("rsk_") && secret.len() == 68, "{secret}");
    assert_eq!(added.as_object().unwrap().len(), 2);
    (added["id"].as_u64().unwrap(), secret)
}

/// One that can give out the numbers 200 to 299.
fn platform() -> Value {
    json!({
        "name": "Platform",
        "rights": ["people"],
        "first_number": "200",
        "last_number": "299",
    })
}

/// The numbers of the extensions that somebody sees, each with the ID of its connection.
fn numbers(list: &Response) -> Vec<Value> {
    assert_eq!(list.status, 200, "{list:?}");
    let list = list.json();
    let extensions = list.as_array().unwrap().iter();
    extensions
        .map(|it| json!([it["number"], it["connection"]]))
        .collect()
}

/// The page in a browser of this extension, as the engine has it.
fn page(test: &TestServer, number: &str) -> Option<link::Device> {
    let devices = test.extension(number)?.devices.into_iter();
    devices
        .into_iter()
        .find(|it| it.kind == DeviceKind::Browser)
}

/// Waits until the server says this of the engine. An office with an account has no token of the
/// first hour any more, so somebody who is signed in has to ask.
async fn until_engine(test: &TestServer, alice: &mut Person, engine: &str) {
    for _ in 0..2_000 {
        let status = alice.call(test, "GET", "/api/v1/status", Value::Null);
        if status.await.json()["engine"] == engine {
            return;
        }
        sleep(Duration::from_millis(5)).await;
    }
    panic!("the engine never was {engine}");
}

pub fn ticket_path(number: &str) -> String {
    format!("{EXTENSIONS}/{number}/browser/tickets")
}

pub fn browser_path(number: &str) -> String {
    format!("{EXTENSIONS}/{number}/browser")
}

#[tokio::test]
async fn another_system_makes_its_people_and_gets_tickets_for_their_pages() {
    let (test, mut alice) = office().await;
    let (id, secret) = add(&test, &mut alice, platform()).await;
    let ask =
        async |method: &str, path: &str, body: Value| test.call(method, path, &secret, body).await;

    let list = alice.call(&test, "GET", CONNECTIONS, Value::Null).await;
    let list = list.json();
    let expected = json!([{
        "id": id,
        "name": "Platform",
        "rights": ["people"],
        "first_number": "200",
        "last_number": "299",
        "networks": [],
        "has_secret": true,
        "extensions": 0,
        "created_at": list[0]["created_at"],
        "last_used_at": null,
    }]);
    assert_eq!(list, expected);

    // It has none yet, and those of the office are not there for it.
    let own = ask("GET", EXTENSIONS, Value::Null).await;
    assert!(numbers(&own).is_empty());

    let kim = json!({"number": "201", "name": "Kim"});
    let made = ask("POST", EXTENSIONS, kim.clone()).await;
    let expected = json!({"number": "201", "name": "Kim", "device": null, "applied": true});
    assert_eq!((made.status, made.json()), (201, expected));
    assert!(test.extension("201").unwrap().devices.is_empty());
    let twice = ask("POST", EXTENSIONS, kim).await;
    assert_eq!(twice.status, 409, "{twice:?}");
    assert_eq!(twice.error(), "extension_exists");
    for (body, status, code) in [
        (json!({"number": "300", "name": "Lee"}), 409, "not_in_range"),
        (json!({"number": "20", "name": "Lee"}), 409, "not_in_range"),
        (
            json!({"number": "2000", "name": "Lee"}),
            409,
            "not_in_range",
        ),
        (
            json!({"number": "202", "name": "Lee", "desk_phone": true}),
            403,
            "no_right",
        ),
        (
            json!({"number": "202", "name": "Lee", "minutes_a_day": 60}),
            403,
            "no_right",
        ),
    ] {
        let refused = ask("POST", EXTENSIONS, body.clone()).await;
        assert_eq!(refused.status, status, "{body}");
        assert_eq!(refused.error(), code, "{body}");
    }
    let own = ask("GET", EXTENSIONS, Value::Null).await;
    assert_eq!(numbers(&own), [json!(["201", id])]);
    let all = alice.call(&test, "GET", EXTENSIONS, Value::Null).await;
    let expected = [
        json!(["101", null]),
        json!(["102", null]),
        json!(["201", id]),
    ];
    assert_eq!(numbers(&all), expected);

    // No page, no ticket.
    let none = ask("POST", &ticket_path("201"), Value::Null).await;
    assert_eq!(none.refusal(), (409, json!({"code": "no_browser"})));
    let done = (200, json!({"applied": true}));
    let allowed = ask("PUT", &browser_path("201"), Value::Null).await;
    assert_eq!((allowed.status, allowed.json()), done);
    let known = page(&test, "201").unwrap();

    let got = ask("POST", &ticket_path("201"), Value::Null).await;
    assert_eq!(got.status, 200, "{got:?}");
    let got = got.json();
    let ticket = got["ticket"].as_str().unwrap();
    assert_eq!(ticket.len(), 43, "{ticket}");
    let expected = json!({
        "ticket": ticket,
        "expires_at": got["expires_at"],
        "ws_url": "wss://pbx.example/ws",
        "device": known.id.as_str(),
        "extension": "201",
        "name": "Kim",
    });
    assert_eq!(got, expected);
    // The engine has its hash, for that page.
    assert_eq!(
        test.engine.tickets(),
        [(known.id.clone(), KeyHash::of(ticket))]
    );
    let again = ask("POST", &ticket_path("201"), Value::Null).await;
    assert_ne!(again.json()["ticket"], got["ticket"]);
    assert_eq!(test.engine.tickets().len(), 2);

    // The extensions of the office are not there for it, whatever it asks.
    for (method, path) in [
        ("PUT", browser_path("101")),
        ("DELETE", browser_path("101")),
        ("POST", ticket_path("101")),
        ("POST", ticket_path("199")),
    ] {
        let refused = ask(method, &path, Value::Null).await;
        assert_eq!(
            refused.refusal(),
            (404, json!({"code": "not_found"})),
            "{method} {path}"
        );
    }
    assert!(page(&test, "101").is_none());
    // And an administrator gets no ticket.
    let refused = alice
        .call(&test, "POST", &ticket_path("201"), Value::Null)
        .await;
    assert_eq!(refused.status, 401, "{refused:?}");

    let ended = ask("DELETE", &browser_path("201"), Value::Null).await;
    assert_eq!((ended.status, ended.json()), done);
    assert!(page(&test, "201").is_none());
    let none = ask("POST", &ticket_path("201"), Value::Null).await;
    assert_eq!(none.refusal(), (409, json!({"code": "no_browser"})));

    // The record says who it was.
    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let record = record.json();
    let entries = record["entries"].as_array().unwrap().iter();
    let by_it = entries.filter(|it| it["who"]["kind"] == "connection");
    let by_it: Vec<_> = by_it
        .map(|it| json!([it["action"], it["who"]["name"], it["extension"]]))
        .collect();
    let expected = [
        json!(["end_browser", "Platform", "201"]),
        json!(["allow_browser", "Platform", "201"]),
        json!(["create_extension", "Platform", "201"]),
    ];
    assert_eq!(by_it, expected);
    let list = alice.call(&test, "GET", CONNECTIONS, Value::Null).await;
    let list = list.json();
    assert_eq!(list[0]["extensions"], 1);
    assert!(list[0]["last_used_at"].is_string(), "{list}");
}

/// What another system makes calls nobody outside until an administrator gives it minutes. That
/// holds as well for one that was there before the office had its first line.
#[tokio::test]
async fn its_extensions_have_no_minutes_when_the_first_line_comes_later() {
    let (test, mut alice) = office().await;
    let (_, secret) = add(&test, &mut alice, platform()).await;
    let kim = json!({"number": "201", "name": "Kim"});
    let made = test.call("POST", EXTENSIONS, &secret, kim).await;
    assert_eq!(made.status, 201, "{made:?}");
    // Whoever adds the line is told of the two of the office, and of nobody else.
    let asked = alice.call(&test, "POST", LINES, first()).await;
    let (status, error) = asked.refusal();
    assert_eq!((status, &error["code"]), (403, &json!("confirm_needed")));
    assert_eq!(error["can_call_outside"]["extensions"], 2, "{error}");
    let added = confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    assert_eq!(added.status, 201, "{added:?}");
    // The engine of this test uses no line, so the server is asked and not what it was sent.
    let list = alice.call(&test, "GET", EXTENSIONS, Value::Null).await;
    let list = list.json();
    let minutes = |number: &str| {
        let all = list.as_array().unwrap().iter();
        let theirs = all.filter(|it| it["number"] == number);
        let theirs = theirs.map(|it| it["minutes_a_day"].clone());
        theirs.collect::<Vec<_>>()
    };
    assert_eq!(minutes("201"), [json!(0)]);
    assert_eq!(minutes("101"), [Value::Null]);
}

#[tokio::test]
async fn nothing_else_is_open_to_another_system() {
    let (test, mut alice) = office().await;
    let (id, secret) = add(&test, &mut alice, platform()).await;
    let connection = format!("{CONNECTIONS}/{id}");
    for (method, path) in [
        ("GET", CONNECTIONS),
        ("POST", CONNECTIONS),
        ("DELETE", &*connection),
        ("POST", &*format!("{connection}/secret")),
        ("PUT", "/api/v1/extensions/101/connection"),
        ("GET", "/api/v1/audit"),
        ("GET", "/api/v1/status"),
        ("GET", "/api/v1/lines"),
        ("GET", "/api/v1/origins"),
        ("DELETE", "/api/v1/extensions/101"),
        ("PATCH", "/api/v1/extensions/101"),
        ("POST", "/api/v1/extensions/101/pairing"),
        ("POST", "/api/v1/extensions/101/devices"),
    ] {
        let refused = test.call(method, path, &secret, json!({})).await;
        assert_eq!(refused.status, 401, "{method} {path}: {refused:?}");
    }
    assert_eq!(test.engine.site().unwrap().extensions.len(), 2);

    // A secret that nobody has, and one together with a session.
    let wrong = format!("rsk_{}", "0".repeat(64));
    for path in [EXTENSIONS, &*ticket_path("101")] {
        let method = if path == EXTENSIONS { "GET" } else { "POST" };
        let refused = test.call(method, path, &wrong, Value::Null).await;
        assert_eq!(refused.status, 401, "{path}");
        let headers = format!("Authorization: Bearer {secret}\r\n");
        let both = alice
            .browser
            .send(&test, method, path, &headers, Value::Null);
        let expected = json!({"code": "secret_and_cookie"});
        assert_eq!(both.await.refusal(), (400, expected), "{path}");
    }
    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let record = record.json();
    let mut entries = record["entries"].as_array().unwrap().iter();
    assert!(entries.any(|it| it["action"] == "connection_sign_in" && it["refused"] == true));
}

#[tokio::test]
async fn it_comes_only_from_its_networks_and_does_only_what_it_may() {
    let (test, mut alice) = office().await;
    let from_there = json!({
        "name": "Platform",
        "rights": ["people", "messages"],
        "networks": ["192.0.2.0/24"],
    });
    let (_, secret) = add(&test, &mut alice, from_there).await;
    let reads = json!({"name": "Reports", "rights": ["calls"]});
    let (_, of_reports) = add(&test, &mut alice, reads).await;

    let from = async |address: &str, secret: &str| {
        let mut server = Browser {
            address: Some(address.to_owned()),
            ..Browser::default()
        };
        let headers = format!("Authorization: Bearer {secret}\r\n");
        let asked = server.send(&test, "GET", EXTENSIONS, &headers, Value::Null);
        asked.await
    };
    assert_eq!(from("192.0.2.7", &secret).await.status, 200);
    // From somewhere else it is like a wrong one.
    for address in ["127.0.0.1", "192.0.3.7", "198.51.100.1"] {
        let refused = from(address, &secret).await;
        assert_eq!(refused.status, 401, "{address}");
        assert_eq!(refused.error(), "unauthorized", "{address}");
    }
    // Reading calls is no right to see people.
    let refused = from("127.0.0.1", &of_reports).await;
    assert_eq!(refused.refusal(), (403, json!({"code": "no_right"})));
    // The record says whose secret came from somewhere else, once for each address, and what
    // strangers try is not among it.
    let wrong = format!("rsk_{}", "0".repeat(64));
    assert_eq!(from("198.51.100.200", &wrong).await.status, 401);
    // They are written after the answer, so they may come a moment later.
    let mut elsewhere = Vec::new();
    for _ in 0..2_000 {
        let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
        let record = record.json();
        let entries = record["entries"].as_array().unwrap().iter();
        let found = entries.filter(|it| it["action"] == "connection_elsewhere");
        elsewhere = found.cloned().collect::<Vec<Value>>();
        if elsewhere.len() >= 3 {
            break;
        }
        sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(elsewhere.len(), 3, "{elsewhere:?}");
    for entry in elsewhere {
        assert_eq!(entry["refused"], true, "{entry}");
        let platform = json!({"kind": "connection", "name": "Platform"});
        assert_eq!(entry["who"], platform, "{entry}");
    }

    for (body, field, code) in [
        (
            json!({"name": "", "rights": ["people"]}),
            "name",
            "invalid_name",
        ),
        (
            json!({"name": "A", "rights": []}),
            "rights",
            "invalid_rights",
        ),
        (
            json!({"name": "A", "rights": ["messages"]}),
            "rights",
            "invalid_rights",
        ),
        (
            json!({"name": "A", "rights": ["people", "dial"]}),
            "rights",
            "invalid_rights",
        ),
        (
            json!({"name": "A", "rights": ["people"], "first_number": "200"}),
            "last_number",
            "invalid_range",
        ),
        (
            json!({"name": "A", "rights": ["people"], "first_number": "299", "last_number": "200"}),
            "last_number",
            "invalid_range",
        ),
        (
            json!({"name": "A", "rights": ["people"], "first_number": "20", "last_number": "299"}),
            "last_number",
            "invalid_range",
        ),
        (
            json!({"name": "A", "rights": ["people"], "networks": ["office"]}),
            "networks",
            "invalid_network",
        ),
        (
            json!({"name": "A", "rights": ["people"], "networks": [
                "192.0.2.1", "192.0.2.2", "192.0.2.3", "192.0.2.4", "192.0.2.5", "192.0.2.6",
            ]}),
            "networks",
            "too_many_networks",
        ),
    ] {
        // A mistake costs no code.
        let refused = alice.call(&test, "POST", CONNECTIONS, body.clone()).await;
        let (status, error) = refused.refusal();
        assert_eq!(status, 400, "{body}");
        let expected = json!({"code": code, "field": field});
        if field == "name" {
            assert_eq!(error["field"], "name", "{body}");
        } else {
            assert_eq!(error, expected, "{body}");
        }
    }
    let twice = alice.call(&test, "POST", CONNECTIONS, platform()).await;
    let expected = json!({"code": "connection_exists", "field": "name"});
    assert_eq!(twice.refusal(), (409, expected));
}

#[tokio::test]
async fn an_administrator_hands_an_extension_over_and_takes_it_back() {
    let (test, mut alice) = office().await;
    let no_numbers = json!({"name": "Platform", "rights": ["people"]});
    let (id, secret) = add(&test, &mut alice, no_numbers).await;
    let ask = async |method: &str, path: &str| test.call(method, path, &secret, Value::Null).await;
    let hand_over = "/api/v1/extensions/101/connection";
    let done = (200, json!({"applied": true}));

    // It can give out no numbers.
    let kim = json!({"number": "201", "name": "Kim"});
    let refused = test.call("POST", EXTENSIONS, &secret, kim).await;
    assert_eq!(refused.refusal(), (409, json!({"code": "not_in_range"})));

    let to_it = json!({"connection": id});
    let handed = confirmed(&test, &mut alice, "PUT", hand_over, &to_it).await;
    assert_eq!((handed.status, handed.json()), done);
    // Nothing is new the second time, so there is nothing to confirm.
    let again = alice.call(&test, "PUT", hand_over, to_it).await;
    assert_eq!((again.status, again.json()), done);
    assert_eq!(numbers(&ask("GET", EXTENSIONS).await), [json!(["101", id])]);
    let allowed = ask("PUT", &browser_path("101")).await;
    assert_eq!((allowed.status, allowed.json()), done);
    assert!(page(&test, "101").is_some());
    assert_eq!(ask("POST", &ticket_path("101")).await.status, 200);
    // The desk phone of the extension is none of its business.
    assert_eq!(test.extension("101").unwrap().devices.len(), 2);

    for (path, body) in [
        (hand_over, json!({"connection": 99})),
        (
            "/api/v1/extensions/199/connection",
            json!({"connection": id}),
        ),
    ] {
        let unknown = alice.call(&test, "PUT", path, body).await;
        assert_eq!(
            unknown.refusal(),
            (404, json!({"code": "not_found"})),
            "{path}"
        );
    }

    // A request that does not say to whom takes nothing back.
    for nothing in [Value::Null, json!({})] {
        let unsaid = alice.call(&test, "PUT", hand_over, nothing).await;
        assert_eq!(unsaid.status, 400);
        assert!(page(&test, "101").is_some());
    }
    assert_eq!(numbers(&ask("GET", EXTENSIONS).await), [json!(["101", id])]);

    // Taking it back makes nobody able to do more, and the page goes with it.
    let to_nobody = json!({"connection": null});
    let back = alice.call(&test, "PUT", hand_over, to_nobody).await;
    assert_eq!((back.status, back.json()), done);
    assert!(page(&test, "101").is_none());
    assert!(numbers(&ask("GET", EXTENSIONS).await).is_empty());
    assert_eq!(ask("POST", &ticket_path("101")).await.status, 404);

    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let record = record.json();
    let newest = &record["entries"][0];
    let changes = json!([{"what": "connection", "from": "Platform", "to": null}]);
    assert_eq!(
        (&newest["action"], &newest["extension"], &newest["changes"]),
        (&json!("hand_over"), &json!("101"), &changes)
    );

    // A connection that is taken back leaves its extensions to nobody, without their pages.
    let handed = confirmed(
        &test,
        &mut alice,
        "PUT",
        hand_over,
        &json!({"connection": id}),
    )
    .await;
    assert_eq!(handed.status, 200);
    assert_eq!(ask("PUT", &browser_path("101")).await.status, 200);
    let path = format!("{CONNECTIONS}/{id}");
    let removed = alice.call(&test, "DELETE", &path, Value::Null).await;
    assert_eq!((removed.status, removed.json()), done);
    assert!(page(&test, "101").is_none());
    assert_eq!(ask("GET", EXTENSIONS).await.status, 401);
    let all = alice.call(&test, "GET", EXTENSIONS, Value::Null).await;
    assert_eq!(numbers(&all), [json!(["101", null]), json!(["102", null])]);
    let list = alice.call(&test, "GET", CONNECTIONS, Value::Null).await;
    assert_eq!(list.json(), json!([]));
    let gone = alice.call(&test, "DELETE", &path, Value::Null).await;
    assert_eq!(gone.refusal(), (404, json!({"code": "not_found"})));
}

/// Where the calls of its own extension go next is shown to it only if that is its own as well.
#[tokio::test]
async fn where_calls_go_next_names_nothing_that_is_not_its_own() {
    let (test, mut alice) = office().await;
    let platform = json!({"name": "Platform", "rights": ["people"]});
    let (id, secret) = add(&test, &mut alice, platform).await;
    let to_it = json!({"connection": id});
    let hand_over = |number: &str| format!("{EXTENSIONS}/{number}/connection");
    let handed = confirmed(&test, &mut alice, "PUT", &hand_over("101"), &to_it).await;
    assert_eq!(handed.status, 200);
    let sales = json!({
        "name": "Sales",
        "number": "200",
        "members": ["102"],
        "seconds": 20,
        "next": null,
    });
    let added = alice.call(&test, "POST", "/api/v1/groups", sales).await;
    assert_eq!(added.status, 201, "{added:?}");
    let group = json!({"kind": "group", "group": added.json()["id"]});
    let other = json!({"kind": "extension", "extension": "102"});

    let unanswered = format!("{EXTENSIONS}/101/unanswered");
    // What the administrator and the other system see for 101.
    let seen = async |alice: &mut Person| {
        let all = alice
            .call(&test, "GET", EXTENSIONS, Value::Null)
            .await
            .json();
        let own = test.call("GET", EXTENSIONS, &secret, Value::Null).await;
        assert_eq!(own.status, 200, "{own:?}");
        let own = own.json();
        let of = |list: &Value| {
            let list = list.as_array().unwrap().iter();
            let first = list.clone().find(|it| it["number"] == "101").unwrap();
            (list.count(), first["next"].clone())
        };
        (of(&all), of(&own))
    };
    for next in [&group, &other] {
        let body = json!({"seconds": 12, "next": next});
        let changed = alice.call(&test, "PUT", &unanswered, body).await;
        assert!(changed.applied(), "{next}");
        let (all, own) = seen(&mut alice).await;
        assert_eq!(all, (2, next.clone()));
        assert_eq!(own, (1, Value::Null), "{next}");
    }
    // Once the other one is its own too, it is named.
    let handed = confirmed(&test, &mut alice, "PUT", &hand_over("102"), &to_it).await;
    assert_eq!(handed.status, 200);
    let (all, own) = seen(&mut alice).await;
    assert_eq!(all, (2, other.clone()));
    assert_eq!(own, (2, other));
}

/// Five requests of one system are on their way at once, and nobody else waits for them.
#[tokio::test]
async fn so_many_requests_of_one_system_are_on_their_way_at_once() {
    let (test, mut alice) = office().await;
    let (_, secret) = add(&test, &mut alice, platform()).await;
    let reports = json!({"name": "Reports", "rights": ["people"]});
    let (_, other) = add(&test, &mut alice, reports).await;
    // Five that are still arriving.
    let kim = |n: u32| json!({"number": (201 + n).to_string(), "name": "Kim"}).to_string();
    let route = format!("POST {EXTENSIONS}");
    let mut arriving = Vec::new();
    for n in 0..5 {
        arriving.push(let_in(&test, &route, &secret, &kim(n)).await);
    }
    let refused = test.call("GET", EXTENSIONS, &secret, Value::Null).await;
    let too_many = json!({"code": "too_many_requests"});
    assert_eq!(refused.refusal(), (429, too_many));
    assert!(refused.head.contains("retry-after: 1"), "{refused:?}");
    // Another system and the administrators have their own room.
    let others = test.call("GET", EXTENSIONS, &other, Value::Null).await;
    assert_eq!(others.status, 200, "{others:?}");
    let all = alice.call(&test, "GET", EXTENSIONS, Value::Null).await;
    assert_eq!(numbers(&all).len(), 2);
    // Each of the five is answered once it is all there, and then there is room again.
    for (n, request) in (0..).zip(arriving) {
        let answer = finish(request, &kim(n)).await;
        assert!(answer.starts_with("HTTP/1.1 201"), "{answer}");
    }
    let own = test.call("GET", EXTENSIONS, &secret, Value::Null).await;
    assert_eq!(numbers(&own).len(), 5);
}

#[tokio::test]
async fn the_secret_before_works_for_a_day_and_no_longer() {
    let (test, mut alice) = office().await;
    let (id, first) = add(&test, &mut alice, platform()).await;
    let works = async |secret: &str| {
        let asked = test.call("GET", EXTENSIONS, secret, Value::Null).await;
        asked.status == 200
    };
    let path = format!("{CONNECTIONS}/{id}/secret");
    let renewed = confirmed(&test, &mut alice, "POST", &path, &json!({})).await;
    assert_eq!(renewed.status, 200, "{renewed:?}");
    let second = renewed.json()["secret"].as_str().unwrap().to_owned();
    assert!(works(&first).await && works(&second).await);

    // It is written down until when: a day from the moment at which the new one was made.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let now = i64::try_from(now.as_secs()).unwrap();
    let day = 24 * 60 * 60;
    let mut db = database(&test).await;
    let until = "SELECT old_secret_until FROM connections";
    let until: i64 = sqlx::query_scalar(until).fetch_one(&mut db).await.unwrap();
    assert!((now + day - 60..=now + day).contains(&until), "{until}");

    // A second before that it still works, and from that second on it does not.
    let set = async |to: i64| {
        let sql = format!("UPDATE connections SET old_secret_until = {to}");
        change(&test, &sql).await;
    };
    set(now + 30).await;
    assert!(works(&first).await);
    set(now - 1).await;
    assert!(!works(&first).await);
    assert!(works(&second).await);
}

#[tokio::test]
async fn a_new_secret_ends_the_one_before_in_a_day_or_at_once() {
    let (test, mut alice) = office().await;
    let (id, first) = add(&test, &mut alice, platform()).await;
    let works = async |secret: &str| {
        let asked = test.call("GET", EXTENSIONS, secret, Value::Null).await;
        asked.status == 200
    };
    let kim = json!({"number": "201", "name": "Kim"});
    assert_eq!(test.call("POST", EXTENSIONS, &first, kim).await.status, 201);
    let allowed = test
        .call("PUT", &browser_path("201"), &first, Value::Null)
        .await;
    assert_eq!(allowed.status, 200);
    let page_before = page(&test, "201").unwrap().id;

    let path = format!("{CONNECTIONS}/{id}/secret");
    let renewed = confirmed(&test, &mut alice, "POST", &path, &json!({})).await;
    assert_eq!(renewed.status, 200, "{renewed:?}");
    let second = renewed.json()["secret"].as_str().unwrap().to_owned();
    assert_ne!(second, first);
    // There is a day to bring the new one to the other system.
    assert!(works(&first).await && works(&second).await);
    assert_eq!(page(&test, "201").unwrap().id, page_before);

    let stolen = json!({"stolen": true});
    let renewed = confirmed(&test, &mut alice, "POST", &path, &stolen).await;
    assert_eq!(renewed.status, 200, "{renewed:?}");
    let third = renewed.json()["secret"].as_str().unwrap().to_owned();
    assert_eq!(renewed.json()["applied"], true);
    assert!(works(&third).await);
    assert!(!works(&first).await && !works(&second).await);
    // Whoever came in with the stolen one is no phone any more.
    assert_ne!(page(&test, "201").unwrap().id, page_before);

    let unknown = format!("{CONNECTIONS}/99/secret");
    let refused = alice.call(&test, "POST", &unknown, json!({})).await;
    assert_eq!(refused.refusal(), (404, json!({"code": "not_found"})));
    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let record = record.json();
    // A secret that works no more leaves a note when it is tried, some time after its answer.
    let mut entries = record["entries"].as_array().unwrap().iter();
    let newest = entries.find(|it| it["action"] != "connection_sign_in");
    let newest = newest.unwrap();
    let changes = json!([
        {"what": "connection", "from": null, "to": "Platform"},
        {"what": "old_secret", "from": null, "to": "ended at once"},
    ]);
    assert_eq!(
        (&newest["action"], &newest["changes"]),
        (&json!("new_connection_secret"), &changes)
    );
}

#[tokio::test]
async fn without_the_engine_there_is_no_ticket_and_there_are_only_so_many() {
    let (test, mut alice) = office().await;
    let (_, secret) = add(&test, &mut alice, platform()).await;
    let kim = json!({"number": "201", "name": "Kim"});
    assert_eq!(
        test.call("POST", EXTENSIONS, &secret, kim).await.status,
        201
    );
    let allowed = test
        .call("PUT", &browser_path("201"), &secret, Value::Null)
        .await;
    assert_eq!(allowed.status, 200);
    let ask = async || {
        test.call("POST", &ticket_path("201"), &secret, Value::Null)
            .await
    };

    test.engine.stop();
    until_engine(&test, &mut alice, "unreachable").await;
    let refused = ask().await;
    assert_eq!(
        refused.refusal(),
        (503, json!({"code": "engine_unreachable"}))
    );
    test.engine.start_again();
    until_engine(&test, &mut alice, "connected").await;

    // A hundred in a minute, and the one that was refused has counted.
    for n in 1..100 {
        assert_eq!(ask().await.status, 200, "{n}");
    }
    let refused = ask().await;
    assert_eq!(
        refused.refusal(),
        (429, json!({"code": "too_many_tickets"}))
    );
    assert_eq!(test.engine.tickets().len(), 99);
}
