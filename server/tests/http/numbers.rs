//! Our numbers in the public network, and where a call to each of them goes.

use serde_json::{Value, json};

use crate::{
    lines::{LINES, changed, confirmed, first, office},
    people::{Person, database},
    support::TestServer,
};

const NUMBERS: &str = "/api/v1/numbers";

/// An office with a line, whose main number is +61755501234.
async fn with_a_line() -> (TestServer, Person, Value) {
    let (test, mut alice) = office().await;
    let added = confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    let line = added.json()["id"].clone();
    (test, alice, line)
}

async fn list(test: &TestServer, person: &mut Person) -> Value {
    let list = person.call(test, "GET", NUMBERS, Value::Null).await;
    assert_eq!(list.status, 200, "{list:?}");
    list.json()
}

fn to(extension: &str) -> Value {
    json!({"kind": "extension", "extension": extension})
}

fn new(number: &str, target: Value) -> Value {
    json!({"number": number, "name": null, "target": target, "when_closed": null})
}

#[tokio::test]
async fn numbers_are_added_changed_and_removed() {
    let (test, mut alice, line) = with_a_line().await;
    let is = |number: &str, name: Value, target: Value| {
        let is_main = number == "+61755501234";
        json!({
            "number": number, "name": name, "line": line, "is_main": is_main, "target": target,
            "when_closed": null, "shown_by": [],
        })
    };
    let main = is("+61755501234", Value::Null, to("101"));
    assert_eq!(list(&test, &mut alice).await, json!([main]));

    let body = json!({
        "line": line,
        "numbers": [
            {
                "number": "5550 1236",
                "name": "Repairs",
                "target": to("102"),
                "when_closed": null,
            },
            new("07 5550 1235", json!({"kind": "closed"})),
        ],
    });
    // Without a confirmation nothing has happened. The question says how they were read: the first
    // one with the area code of the office of its line.
    let asked = alice.call(&test, "POST", NUMBERS, body.clone()).await;
    let read = json!(["+61755501236", "+61755501235"]);
    let needed = json!({"code": "confirm_needed", "numbers": read});
    assert_eq!(asked.refusal(), (403, needed));
    assert_eq!(list(&test, &mut alice).await, json!([main]));
    let done = confirmed(&test, &mut alice, "POST", NUMBERS, &body).await;
    assert_eq!((done.status, done.json()), (201, changed()));
    let closed = json!({"kind": "closed"});
    let all = json!([
        main,
        is("+61755501235", Value::Null, closed),
        is("+61755501236", json!("Repairs"), to("102")),
    ]);
    assert_eq!(list(&test, &mut alice).await, all);

    let not_in_use = json!({"kind": "not_in_use"});
    let both = json!(["+61755501235", "+61755501236"]);
    let body = json!({"numbers": both, "target": not_in_use});
    let done = confirmed(&test, &mut alice, "PATCH", NUMBERS, &body).await;
    assert_eq!((done.status, done.json()), (200, changed()));
    let path = format!("{NUMBERS}/+61755501236/name");
    let named = json!({"name": "Workshop"});
    assert!(alice.call(&test, "PUT", &path, named).await.applied());
    let all = json!([
        main,
        is("+61755501235", Value::Null, not_in_use.clone()),
        is("+61755501236", json!("Workshop"), not_in_use),
    ]);
    assert_eq!(list(&test, &mut alice).await, all);

    let body = json!({"numbers": both});
    let done = confirmed(&test, &mut alice, "DELETE", NUMBERS, &body).await;
    assert_eq!((done.status, done.json()), (200, changed()));
    assert_eq!(list(&test, &mut alice).await, json!([main]));

    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let record = record.json()["entries"].clone();
    let entry = |n: usize| {
        let entry = &record[n];
        ["action", "line", "numbers", "changes"].map(|name| entry[name].clone())
    };
    let text = |text: &str| json!(text);
    let both = "+61755501235, +61755501236";
    let gone = |what: &str, from: &str| json!({"what": what, "from": from, "to": null});
    assert_eq!(
        entry(0),
        [
            text("remove_numbers"),
            text("Reception"),
            text(both),
            json!([gone("line", "Reception"), gone("target", "not in use")]),
        ]
    );
    assert_eq!(
        entry(1),
        [
            text("rename_number"),
            Value::Null,
            text("+61755501236"),
            Value::Null,
        ]
    );
    let from = "closed, extension 102";
    assert_eq!(
        entry(2),
        [
            text("change_numbers"),
            text("Reception"),
            text(both),
            json!([{"what": "target", "from": from, "to": "not in use"}]),
        ]
    );
    let to = "extension 102, closed";
    assert_eq!(
        entry(3),
        [
            text("add_numbers"),
            text("Reception"),
            text("+61755501236, +61755501235"),
            json!([{"what": "target", "from": null, "to": to}]),
        ]
    );
    // A person can call an emergency number, and nobody can have one.
    assert_eq!(record[0]["number"], Value::Null);
}

/// Each mistake says where it is, and nobody has to confirm anything to hear of it.
#[tokio::test]
async fn whatever_is_wrong_with_a_number_is_named() {
    let (test, mut alice, line) = with_a_line().await;
    let before = list(&test, &mut alice).await;
    let good = || new("07 5550 1235", to("101"));
    let at = |code: &str, field: &str, at: usize| json!({"code": code, "field": field, "at": at});
    let one = |code: &str, field: &str| json!({"code": code, "field": field});
    let body = || json!({"code": "invalid_body"});
    let many = |many: usize| Value::Array(vec![good(); many]);
    for (numbers, status, expected) in [
        (json!([]), 400, one("invalid_numbers", "numbers")),
        (many(101), 400, one("invalid_numbers", "numbers")),
        (many(2), 400, at("invalid_numbers", "numbers.number", 1)),
        (
            json!([good(), new("abc", to("101"))]),
            400,
            at("invalid_number", "numbers.number", 1),
        ),
        (
            json!([new("000", to("101"))]),
            400,
            at("invalid_number", "numbers.number", 0),
        ),
        (
            json!([good(), new("+61 7 5550 1234", to("101"))]),
            409,
            at("number_exists", "numbers.number", 1),
        ),
        (
            json!([good(), {
                "number": "07 5550 1236",
                "name": "",
                "target": to("101"),
                "when_closed": null,
            }]),
            400,
            at("invalid_name", "numbers.name", 1),
        ),
        (
            json!([new("07 5550 1235", to("109"))]),
            400,
            at("invalid_target", "numbers.target", 0),
        ),
        (
            json!([new(
                "07 5550 1235",
                json!({"kind": "closed", "extension": "101"})
            )]),
            400,
            at("invalid_target", "numbers.target", 0),
        ),
        (json!(["07 5550 1235"]), 400, body()),
        (
            json!([{"number": "07 5550 1235", "target": to("101"), "when_closed": null}]),
            400,
            body(),
        ),
        (
            json!([{"number": "07 5550 1235", "name": null, "target": to("101")}]),
            400,
            body(),
        ),
        (
            json!([good(), {
                "number": "07 5550 1236",
                "name": null,
                "target": to("101"),
                "when_closed": {"hours": 7, "target": to("101")},
            }]),
            400,
            at("invalid_hours", "numbers.when_closed.hours", 1),
        ),
    ] {
        let asked = json!({"line": line, "numbers": numbers});
        let refused = alice.call(&test, "POST", NUMBERS, asked).await;
        assert_eq!(refused.refusal(), (status, expected), "{numbers}");
    }
    let asked = json!({"line": 7, "numbers": [good()]});
    let refused = alice.call(&test, "POST", NUMBERS, asked).await;
    assert_eq!(refused.refusal(), (400, one("invalid_line", "line")));

    let not_found = |place| at("number_not_found", "numbers", place);
    let main = "+61755501234";
    let used = json!({"kind": "line", "id": line, "name": "Reception", "why": "main_number"});
    let in_use = json!({"code": "in_use", "used_by": [used], "more": 0});
    for (method, asked, status, expected) in [
        (
            "PATCH",
            json!({"numbers": []}),
            400,
            one("invalid_numbers", "numbers"),
        ),
        (
            "PATCH",
            json!({"numbers": [main, main]}),
            400,
            at("invalid_numbers", "numbers", 1),
        ),
        (
            "PATCH",
            json!({"numbers": [main, "+61755501235"]}),
            404,
            not_found(1),
        ),
        // Only as the list has it.
        (
            "PATCH",
            json!({"numbers": ["07 5550 1234"]}),
            404,
            not_found(0),
        ),
        (
            "PATCH",
            json!({"numbers": [main], "target": {"kind": "group", "group": 7}}),
            400,
            one("invalid_target", "target"),
        ),
        (
            "PATCH",
            json!({"numbers": [main], "line": 7}),
            400,
            one("invalid_line", "line"),
        ),
        (
            "PATCH",
            json!({"numbers": [main], "name": "x"}),
            400,
            body(),
        ),
        (
            "DELETE",
            json!({"numbers": ["+61755501235"]}),
            404,
            not_found(0),
        ),
        ("DELETE", json!({"numbers": [main]}), 409, in_use),
        ("DELETE", json!({}), 400, body()),
    ] {
        let refused = alice.call(&test, method, NUMBERS, asked.clone()).await;
        assert_eq!(refused.refusal(), (status, expected), "{method} {asked}");
    }

    for (number, name, status, expected) in [
        (main, json!({"name": ""}), 400, one("invalid_name", "name")),
        (main, json!({}), 400, body()),
        (
            "+61755501235",
            json!({"name": null}),
            404,
            json!({"code": "not_found"}),
        ),
        (
            "x",
            json!({"name": null}),
            404,
            json!({"code": "not_found"}),
        ),
    ] {
        let path = format!("{NUMBERS}/{number}/name");
        let refused = alice.call(&test, "PUT", &path, name).await;
        assert_eq!(refused.refusal(), (status, expected), "{number}");
    }
    assert_eq!(list(&test, &mut alice).await, before);
}

/// Whoever looks after the site hears of each change that brings calls to somewhere else.
#[tokio::test]
async fn whoever_looks_after_the_site_reads_of_a_number() {
    let (test, mut alice, line) = with_a_line().await;
    let numbers: Vec<_> = (1235..1242)
        .map(|n| new(&format!("07 5550 {n}"), to("101")))
        .collect();
    let both = json!(["+61755501235", "+61755501236"]);
    for (method, body) in [
        ("POST", json!({"line": line, "numbers": numbers})),
        (
            "PATCH",
            json!({"numbers": both, "target": {"kind": "closed"}}),
        ),
        ("DELETE", json!({"numbers": both})),
    ] {
        let done = confirmed(&test, &mut alice, method, NUMBERS, &body).await;
        assert!([200, 201].contains(&done.status), "{done:?}");
    }
    let sql = "SELECT subject, text FROM mail_notices WHERE about_lines = 1 ORDER BY id";
    let mut database = database(&test).await;
    let mails: Vec<(String, String)> = sqlx::query_as(sql).fetch_all(&mut database).await.unwrap();
    for (at, subject, parts) in [
        (
            1,
            "Phone numbers were added: Reception",
            &[
                "alice has added phone numbers to the phone line Reception on ",
                "These are new:\n\n\
                 - Numbers: +61755501235, +61755501236, +61755501237, +61755501238, \
                 +61755501239 and 2 more\n\
                 - Calls to them go to: extension 101\n",
            ][..],
        ),
        (
            2,
            "Calls to phone numbers go somewhere else",
            &["- Numbers: +61755501235, +61755501236\n\
                 - Calls to them go to: closed. Before: extension 101\n"],
        ),
        (
            3,
            "Phone numbers were removed",
            &["This is gone:\n\n- Numbers: +61755501235, +61755501236\n- Line: Reception\n"],
        ),
    ] {
        let (has, text) = &mails[at];
        assert_eq!(has, subject);
        for part in parts {
            assert!(text.contains(part), "{part:?} is not in {text}");
        }
    }
}

/// What people see whom an extension calls, and for how long it can call them.
#[tokio::test]
async fn an_extension_calls_outside_as_somebody_has_said() {
    let (test, mut alice, line) = with_a_line().await;
    let path = "/api/v1/extensions/101/outside";
    let repairs = "+61755501235";
    let numbers = json!([
        new("07 5550 1235", to("101")),
        new("1300 975 707", to("101"))
    ]);
    let add = json!({"line": line, "numbers": numbers});
    confirmed(&test, &mut alice, "POST", NUMBERS, &add).await;
    let of = |shows: Value, minutes: Value| json!({"shows": shows, "minutes_a_day": minutes});
    let now = async |alice: &mut Person| {
        let list = alice.call(&test, "GET", "/api/v1/extensions", Value::Null);
        let list = list.await.json();
        let told = [0, 1].map(|n| of(list[n]["shows"].clone(), list[n]["minutes_a_day"].clone()));
        told.to_vec()
    };
    let as_everybody = of(Value::Null, Value::Null);
    let nobody_yet = vec![as_everybody.clone(); 2];
    assert_eq!(now(&mut alice).await, nobody_yet);

    let one = |code: &str, field: &str| json!({"code": code, "field": field});
    for (body, status, expected) in [
        (
            of(json!("+61755501299"), Value::Null),
            404,
            one("number_not_found", "shows"),
        ),
        // Only as the list has it.
        (
            of(json!("07 5550 1235"), Value::Null),
            404,
            one("number_not_found", "shows"),
        ),
        (
            of(json!("+611300975707"), Value::Null),
            400,
            one("invalid_number", "shows"),
        ),
        (
            of(Value::Null, json!(-1)),
            400,
            one("invalid_minutes", "minutes_a_day"),
        ),
        (
            of(Value::Null, json!(2001)),
            409,
            json!({"code": "too_many_minutes", "field": "minutes_a_day", "most": 2000}),
        ),
        (json!({"shows": null}), 400, json!({"code": "invalid_body"})),
        (
            json!({"minutes_a_day": 5}),
            400,
            json!({"code": "invalid_body"}),
        ),
    ] {
        let refused = alice.call(&test, "PUT", path, body.clone()).await;
        assert_eq!(refused.refusal(), (status, expected), "{body}");
    }
    for unknown in ["999", "x"] {
        let path = format!("/api/v1/extensions/{unknown}/outside");
        let refused = alice.call(&test, "PUT", &path, as_everybody.clone()).await;
        assert_eq!(refused.refusal(), (404, json!({"code": "not_found"})));
    }

    let shows = of(json!(repairs), json!(0));
    let asked = alice.call(&test, "PUT", path, shows.clone()).await;
    assert_eq!(asked.refusal(), (403, json!({"code": "confirm_needed"})));
    assert_eq!(now(&mut alice).await, nobody_yet);
    let done = confirmed(&test, &mut alice, "PUT", path, &shows).await;
    assert_eq!((done.status, done.json()), (200, changed()));
    assert_eq!(now(&mut alice).await, [shows, as_everybody.clone()]);
    for number in list(&test, &mut alice).await.as_array().unwrap() {
        let expected = if number["number"] == repairs {
            json!(["101"])
        } else {
            json!([])
        };
        assert_eq!(number["shown_by"], expected, "{number}");
    }

    let body = json!({"numbers": [repairs]});
    let refused = alice.call(&test, "DELETE", NUMBERS, body).await;
    let used = json!({"kind": "extension", "id": "101", "name": "Reception", "why": "shown"});
    let in_use = json!({"code": "in_use", "used_by": [used], "more": 0});
    assert_eq!(refused.refusal(), (409, in_use));

    // Until now it could call nobody, so its phones are news.
    for (minutes, news) in [(json!(150), true), (json!(151), false), (json!(3), false)] {
        let body = of(Value::Null, minutes);
        let asked = alice.call(&test, "PUT", path, body.clone()).await;
        let mut expected = json!({"code": "confirm_needed"});
        if news {
            expected["can_call_outside"] = json!({"extensions": 1, "phones": 1});
        }
        assert_eq!(asked.refusal(), (403, expected));
        confirmed(&test, &mut alice, "PUT", path, &body).await;
    }

    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let entry = &record.json()["entries"][2];
    let entry = ["action", "extension", "changes", "line"].map(|name| entry[name].clone());
    let minutes = json!({"what": "own_minutes_a_day", "from": "0", "to": "150"});
    let shown = json!({"what": "shows", "from": repairs, "to": null});
    assert_eq!(
        entry,
        [
            json!("change_outside"),
            json!("101"),
            json!([shown, minutes]),
            Value::Null,
        ]
    );

    let sql = "SELECT subject, text FROM mail_notices WHERE about_lines = 1 ORDER BY id";
    let mut database = database(&test).await;
    let mails: Vec<(String, String)> = sqlx::query_as(sql).fetch_all(&mut database).await.unwrap();
    let subjects: Vec<_> = mails[2..].iter().map(|(subject, _)| &**subject).collect();
    assert_eq!(
        subjects,
        [
            "Calls of an extension to the outside were changed: 101 Reception",
            "An extension can call outside now: 101 Reception",
            "An extension can call outside for longer: 101 Reception",
            "Calls of an extension to the outside were changed: 101 Reception",
        ]
    );
    for part in [
        "alice has changed how the extension 101 Reception calls outside on ",
        "- Number that people see who are called: the main number of the line. \
         Before: +61755501235\n\
         - Minutes a day for calls to the outside: 150. Before: 0\n",
        "who could not before: extensions: 1, phones: 1. Look through them,",
    ] {
        assert!(
            mails[3].1.contains(part),
            "{part:?} is not in {}",
            mails[3].1
        );
    }
}
