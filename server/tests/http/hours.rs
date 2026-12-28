//! When somebody is there, and where calls to a number go at all other times.

use jiff::{Timestamp, tz::TimeZone};
use serde_json::{Value, json};

use crate::{
    lines::{LINES, changed, confirmed, first, office},
    support::TestServer,
};

pub const HOURS: &str = "/api/v1/hours";
const NUMBERS: &str = "/api/v1/numbers";

/// Open on every day of the week, all day long.
pub fn always(name: &str) -> Value {
    let days = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    let week = days.map(|day| json!({"day": day, "from": "00:00", "to": "24:00"}));
    json!({"name": name, "zone": null, "week": week, "special": []})
}

/// Never open but on one day that is over.
pub fn never(name: &str) -> Value {
    let open = json!([{"from": "09:00", "to": "12:00"}]);
    json!({
        "name": name,
        "zone": "Australia/Perth",
        "week": [],
        "special": [{"date": "2026-01-26", "name": "Australia Day", "open": open}],
    })
}

/// As the list has it. Its version is another thing each time, and has tests of its own.
fn listed(mut plan: Value, id: &Value, is_open: bool) -> Value {
    plan["id"] = id.clone();
    plan["is_open"] = json!(is_open);
    plan
}

/// The list without the versions, and the versions.
fn apart(mut list: Value) -> (Value, Vec<String>) {
    let items = list["items"].as_array_mut().unwrap().iter_mut();
    let version = |item: &mut Value| item.as_object_mut().unwrap().remove("version");
    let versions = items.map(|item| version(item).unwrap().as_str().unwrap().to_owned());
    let versions = versions.collect();
    (list, versions)
}

/// A change of these hours, by somebody who has read them as they are now.
pub async fn as_read(test: &TestServer, id: &Value, mut plan: Value) -> Value {
    let list = test.admin("GET", HOURS, Value::Null).await.json();
    let mut items = list["items"].as_array().unwrap().iter();
    let item = items.find(|item| item["id"] == *id);
    plan["version"] = item.map_or(json!("none"), |item| item["version"].clone());
    plan
}

#[tokio::test]
async fn hours_are_added_changed_and_removed() {
    let test = TestServer::start().await;
    let ask = async |method: &str, path: &str, body: Value| {
        let answer = test.admin(method, path, body).await;
        (answer.status, answer.json())
    };
    let list = async || {
        let (status, list) = ask("GET", HOURS, Value::Null).await;
        (status, apart(list).0)
    };
    let version = async || apart(ask("GET", HOURS, Value::Null).await.1).1.pop();
    let is = |items: Value| (200, json!({"zone": "UTC", "items": items}));
    assert_eq!(list().await, is(json!([])));

    let (status, added) = ask("POST", HOURS, always("Office")).await;
    assert_eq!((status, &added["applied"]), (201, &json!(true)));
    let office = added["id"].clone();
    assert_eq!(
        list().await,
        is(json!([listed(always("Office"), &office, true)]))
    );

    let path = format!("{HOURS}/{office}");
    let done = (200, json!({"applied": true}));
    // A change says which hours it has read, and hears what to say the next time.
    let first = version().await.unwrap();
    let mut shop = never("Shop");
    assert_eq!(ask("PUT", &path, shop.clone()).await.0, 400);
    shop["version"] = json!(first);
    let (status, changed) = ask("PUT", &path, shop.clone()).await;
    let second = version().await.unwrap();
    assert_eq!(
        (status, changed),
        (200, json!({"applied": true, "version": second}))
    );
    assert_ne!(first, second);
    assert_eq!(
        list().await,
        is(json!([listed(never("Shop"), &office, false)]))
    );
    // Somebody who read them before that would put back what is gone, and takes a day away
    // that they have never seen. Nothing of that happens.
    let mut late = always("Office");
    late["version"] = json!(first);
    let refused = test.admin("PUT", &path, late).await;
    assert_eq!(
        refused.refusal(),
        (409, json!({"code": "changed_elsewhere"}))
    );
    assert_eq!(version().await.unwrap(), second);
    assert_eq!(ask("DELETE", &path, Value::Null).await, done);
    assert_eq!(list().await, is(json!([])));

    let (_, record) = ask("GET", "/api/v1/audit", Value::Null).await;
    let entries = record["entries"].as_array().unwrap().iter();
    let entries: Vec<_> = entries
        .take(3)
        .map(|it| json!([it["action"], it["hours"], it["hours_id"]]))
        .collect();
    let expected = json!([
        ["remove_hours", "Shop", office],
        ["change_hours", "Office", office],
        ["add_hours", "Office", office],
    ]);
    assert_eq!(Value::from(entries), expected);
}

/// The list names the time zone of the site, and hours that name none are open by its clock.
#[tokio::test]
async fn hours_without_a_zone_go_by_the_clock_of_the_site() {
    // Fourteen hours ahead of UTC, so the two clocks never show the same hour.
    let name = "Pacific/Kiritimati";
    let zone = TimeZone::get(name).unwrap();
    let test = TestServer::with(|config| config.voicemail.zone = zone.clone()).await;
    let there = Timestamp::now().to_zoned(zone);
    let days = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    let day = days[usize::try_from(there.weekday().to_monday_zero_offset()).unwrap()];
    // Open from the hour before this one to the end of the next one, as far as that is today.
    let (from, to) = ((there.hour() - 1).max(0), (there.hour() + 2).min(24));
    let (from, to) = (format!("{from:02}:00"), format!("{to:02}:00"));
    let week = json!([{"day": day, "from": from, "to": to}]);
    let plan = json!({"name": "Desk", "zone": null, "week": week, "special": []});
    let added = test.admin("POST", HOURS, plan).await;
    assert_eq!(added.status, 201, "{added:?}");
    let list = test.admin("GET", HOURS, Value::Null).await.json();
    assert_eq!(list["zone"], name);
    assert_eq!(list["items"][0]["is_open"], true);
}

#[tokio::test]
async fn whatever_is_wrong_with_hours_is_named() {
    let test = TestServer::start().await;
    let added = test.admin("POST", HOURS, always("Office")).await.json();
    let other = test.admin("POST", HOURS, never("Shop")).await;
    assert_eq!(other.status, 201, "{other:?}");
    let path = format!("{HOURS}/{}", added["id"]);
    let field = |code: &str, field: &str| json!({"code": code, "field": field});
    let at = |code: &str, field: &str, at: usize| json!({"code": code, "field": field, "at": at});
    let body = || json!({"code": "invalid_body"});
    let day = |date: &str| json!({"date": date, "name": null, "open": []});
    let opening = |from: &str, to: &str| json!({"day": "monday", "from": from, "to": to});
    let many: Vec<_> = (1..=4)
        .map(|n| opening(&format!("0{n}:00"), &format!("0{n}:30")))
        .collect();
    // Two months are more than there is room for.
    let months = [("01", 31), ("03", 31)];
    let days = months.map(|(month, days)| (1..=days).map(move |day| (month, day)));
    let days: Vec<_> = days.into_iter().flatten().collect();
    let days: Vec<_> = days
        .iter()
        .map(|(month, of)| day(&format!("2027-{month}-{of:02}")))
        .collect();
    for (name, value, status, expected) in [
        ("name", json!(""), 400, field("invalid_name", "name")),
        ("name", json!("Shop"), 409, field("name_exists", "name")),
        (
            "zone",
            json!("Melbourne"),
            400,
            field("invalid_zone", "zone"),
        ),
        (
            "week",
            json!([opening("08:00", "12:00"), opening("11:00", "13:00")]),
            400,
            at("invalid_opening", "week", 1),
        ),
        ("week", json!(many), 400, at("too_many_openings", "week", 3)),
        ("week", json!([opening("8:00", "12:00")]), 400, body()),
        ("week", json!([opening("08:00", "24:01")]), 400, body()),
        ("week", json!(null), 400, body()),
        (
            "special",
            json!([day("2027-01-01"), day("2027-01-01")]),
            400,
            at("day_twice", "special", 1),
        ),
        (
            "special",
            json!(days),
            400,
            field("too_many_days", "special"),
        ),
        ("special", json!([day("2027-02-29")]), 400, body()),
        ("open", json!(true), 400, body()),
    ] {
        let mut hours = always("Office");
        // Its own name is free for it, and nobody else can have it.
        hours[name] = value.clone();
        let read = as_read(&test, &added["id"], hours.clone()).await;
        let changed = test.admin("PUT", &path, read).await;
        let context = format!("{name} {value}");
        assert_eq!(
            changed.refusal(),
            (status, expected.clone()),
            "PUT {context}"
        );
        if name != "name" {
            hours["name"] = json!("Another");
        }
        let added = test.admin("POST", HOURS, hours).await;
        assert_eq!(added.refusal(), (status, expected), "POST {context}");
    }
    let mut short = always("Another");
    short.as_object_mut().unwrap().remove("special");
    let refused = test.admin("POST", HOURS, short).await;
    assert_eq!(refused.refusal(), (400, body()));
    for path in ["7", "x"].map(|id| format!("{HOURS}/{id}")) {
        let not_found = (404, json!({"code": "not_found"}));
        let mut another = always("Another");
        another["version"] = json!("0123456789abcdef");
        let changed = test.admin("PUT", &path, another).await;
        assert_eq!(changed.refusal(), not_found);
        let gone = test.admin("DELETE", &path, Value::Null).await;
        assert_eq!(gone.refusal(), not_found);
    }
}

/// The hours themselves need no confirmation, and where calls go then does, as with every number.
#[tokio::test]
async fn calls_to_a_number_go_somewhere_else_after_hours() {
    let (test, mut alice) = office().await;
    confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    let added = alice.call(&test, "POST", HOURS, never("Office")).await;
    assert_eq!(added.status, 201, "{added:?}");
    let hours = added.json()["id"].clone();
    let main = json!(["+61755501234"]);
    let messages = json!({"kind": "messages", "extension": "102"});
    let when_closed = json!({"hours": hours, "target": messages});

    let list = alice.call(&test, "GET", NUMBERS, Value::Null).await.json();
    assert_eq!(list[0]["when_closed"], Value::Null);
    let body = json!({"numbers": main, "when_closed": when_closed});
    let asked = alice.call(&test, "PATCH", NUMBERS, body.clone()).await;
    assert_eq!(asked.refusal(), (403, json!({"code": "confirm_needed"})));
    let done = confirmed(&test, &mut alice, "PATCH", NUMBERS, &body).await;
    assert_eq!((done.status, done.json()), (200, changed()));
    let mut expected = list;
    expected[0]["when_closed"] = when_closed;
    let list = alice.call(&test, "GET", NUMBERS, Value::Null).await.json();
    assert_eq!(list, expected);

    let path = format!("{HOURS}/{hours}");
    let used = json!({
        "kind": "number",
        "id": "+61755501234",
        "name": "+61755501234",
        "why": "hours",
    });
    let in_use = json!({"code": "in_use", "used_by": [used], "more": 0});
    let refused = alice.call(&test, "DELETE", &path, Value::Null).await;
    assert_eq!(refused.refusal(), (409, in_use));

    for (when_closed, code, field) in [
        (
            json!({"hours": 7, "target": {"kind": "closed"}}),
            "invalid_hours",
            "when_closed.hours",
        ),
        (
            json!({"hours": hours, "target": {"kind": "extension", "extension": "109"}}),
            "invalid_target",
            "when_closed.target",
        ),
        (
            json!({"hours": hours, "target": {"kind": "hours"}}),
            "invalid_target",
            "when_closed.target",
        ),
    ] {
        let body = json!({"numbers": main, "when_closed": when_closed});
        let refused = alice.call(&test, "PATCH", NUMBERS, body).await;
        let expected = json!({"code": code, "field": field});
        assert_eq!(refused.refusal(), (400, expected), "{when_closed}");
    }

    // Whatever is not named stays.
    let closed = json!({"numbers": main, "target": {"kind": "closed"}});
    confirmed(&test, &mut alice, "PATCH", NUMBERS, &closed).await;
    let list = alice.call(&test, "GET", NUMBERS, Value::Null).await.json();
    assert_eq!(list[0]["when_closed"], expected[0]["when_closed"]);
    let always = json!({"numbers": main, "when_closed": null});
    confirmed(&test, &mut alice, "PATCH", NUMBERS, &always).await;
    let gone = alice.call(&test, "DELETE", &path, Value::Null).await;
    assert_eq!(gone.status, 200, "{gone:?}");
}
