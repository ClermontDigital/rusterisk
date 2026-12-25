//! New extensions, phones and people, once somebody can call people outside with them.

use serde_json::{Value, json};

use crate::{
    lines::{LINES, confirmed, first, office},
    people::Person,
    support::TestServer,
};

const EXTENSIONS: &str = "/api/v1/extensions";

/// The extensions, each with its minutes and how many phones it has.
async fn list(test: &TestServer, person: &mut Person) -> Vec<Value> {
    let list = person.call(test, "GET", EXTENSIONS, Value::Null).await;
    let list = list.json();
    let one = |it: &Value| {
        json!([
            it["number"],
            it["name"],
            it["minutes_a_day"],
            it["devices"].as_array().unwrap().len()
        ])
    };
    list.as_array().unwrap().iter().map(one).collect()
}

fn new(number: &str) -> Value {
    json!({"number": number, "name": "Hall"})
}

fn with_minutes(number: &str, minutes: Value) -> Value {
    json!({"number": number, "name": "Kitchen", "minutes_a_day": minutes})
}

#[tokio::test]
async fn a_phone_that_can_call_outside_needs_the_password_and_a_code() {
    let (test, mut alice) = office().await;
    let of = |number: &str, what: &str| format!("{EXTENSIONS}/{number}/{what}");
    let kim = json!({"name": "Kim"});
    for (path, body, status) in [
        (EXTENSIONS.to_owned(), new("103"), 201),
        (of("102", "devices"), Value::Null, 201),
        (of("102", "pairing"), Value::Null, 201),
        (of("102", "new-person"), kim.clone(), 200),
    ] {
        let done = alice.call(&test, "POST", &path, body).await;
        assert_eq!(done.status, status, "{path}: {done:?}");
    }
    confirmed(&test, &mut alice, "POST", LINES, &first()).await;

    // One that is new now calls nobody outside, and so its phones need nothing.
    for (path, body, status) in [
        (EXTENSIONS.to_owned(), new("104"), 201),
        (of("104", "devices"), Value::Null, 201),
        (of("104", "pairing"), json!({}), 201),
        (of("104", "new-person"), json!({"name": "Alex"}), 200),
    ] {
        let done = alice.call(&test, "POST", &path, body).await;
        assert_eq!(done.status, status, "{path}: {done:?}");
    }
    let before = [
        json!(["101", "Reception", null, 1]),
        json!(["102", "Kim", null, 2]),
        json!(["103", "Hall", null, 1]),
        json!(["104", "Alex", 0, 2]),
    ];
    assert_eq!(list(&test, &mut alice).await, before);

    let asked = [
        (of("102", "devices"), Value::Null, 201),
        (of("102", "pairing"), Value::Null, 201),
        (of("102", "new-person"), json!({"name": "Sam"}), 200),
        (EXTENSIONS.to_owned(), with_minutes("105", Value::Null), 201),
        (EXTENSIONS.to_owned(), with_minutes("106", json!(30)), 201),
    ];
    for (path, body, _) in &asked {
        let refused = alice.call(&test, "POST", path, body.clone()).await;
        let expected = json!({"code": "confirm_needed"});
        assert_eq!(refused.refusal(), (403, expected), "{path}");
    }
    assert_eq!(list(&test, &mut alice).await, before);
    let mut wrong = json!({"confirm": alice.confirm()});
    wrong["confirm"]["password"] = json!("not the password");
    let refused = alice.call(&test, "POST", &of("102", "devices"), wrong);
    let refused = refused.await;
    assert_eq!(
        (refused.status, refused.error().as_str()),
        (403, "confirm_failed")
    );
    assert_eq!(list(&test, &mut alice).await, before);

    for (path, body, status) in &asked {
        let done = confirmed(&test, &mut alice, "POST", path, body).await;
        assert_eq!(done.status, *status, "{path}: {done:?}");
    }
    let after = [
        json!(["101", "Reception", null, 1]),
        json!(["102", "Sam", null, 3]),
        json!(["103", "Hall", null, 1]),
        json!(["104", "Alex", 0, 2]),
        json!(["105", "Kitchen", null, 1]),
        json!(["106", "Kitchen", 30, 1]),
    ];
    assert_eq!(list(&test, &mut alice).await, after);
}

#[tokio::test]
async fn a_mistake_about_a_new_extension_costs_no_code() {
    let (test, mut alice) = office().await;
    confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    for (body, status, expected) in [
        (
            with_minutes("103", json!(-1)),
            400,
            json!({"code": "invalid_minutes", "field": "minutes_a_day"}),
        ),
        (
            with_minutes("103", json!(2_001)),
            409,
            json!({"code": "too_many_minutes", "field": "minutes_a_day", "most": 2_000}),
        ),
        (
            with_minutes("101", Value::Null),
            409,
            json!({"code": "extension_exists", "field": "number"}),
        ),
        (
            json!({"number": "103", "name": "Hall", "minutes": 5}),
            400,
            json!({"code": "invalid_body"}),
        ),
    ] {
        let refused = alice.call(&test, "POST", EXTENSIONS, body.clone()).await;
        assert_eq!(refused.refusal(), (status, expected), "{body}");
    }
    // Nobody looks at a confirmation that is not needed.
    let mut body = new("103");
    body["confirm"] = json!({"password": "not the password", "totp": "000000"});
    let done = alice.call(&test, "POST", EXTENSIONS, body).await;
    assert_eq!(done.status, 201, "{done:?}");
}
