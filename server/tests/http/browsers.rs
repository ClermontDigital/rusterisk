//! Calls in a browser: who can call with a page, and where such pages are from.

use ::types::DeviceKind;
use serde_json::{Value, json};

use crate::{
    lines::{LINES, confirmed, first, office, with_lines},
    people::Person,
    support::TestServer,
};

const EXTENSIONS: &str = "/api/v1/extensions";
const BROWSER: &str = "/api/v1/extensions/101/browser";
const ORIGINS: &str = "/api/v1/origins";
const PAGES: &str = "https://office.example.com";

/// The page of this extension, as the list of extensions has it.
async fn page(test: &TestServer, number: &str) -> Option<Value> {
    let list = test.admin("GET", EXTENSIONS, Value::Null).await.json();
    let mut extensions = list.as_array().unwrap().iter();
    let extension = extensions.find(|it| it["number"] == number).unwrap();
    let mut devices = extension["devices"].as_array().unwrap().iter();
    devices.find(|it| it["kind"] == "browser").cloned()
}

/// The same as the engine has it.
fn page_of_the_engine(test: &TestServer, number: &str) -> Option<link::Device> {
    let devices = test.extension(number).unwrap().devices.into_iter();
    let mut pages = devices.filter(|it| it.kind == DeviceKind::Browser);
    let page = pages.next();
    assert!(pages.next().is_none());
    page
}

/// What the record says about pages, the newest first.
async fn recorded(test: &TestServer) -> Vec<Value> {
    let record = test.admin("GET", "/api/v1/audit", Value::Null).await.json();
    let entries = record["entries"].as_array().unwrap().iter();
    let about_pages = entries.filter(|it| {
        let action = it["action"].as_str().unwrap();
        action.ends_with("_browser") || action.ends_with("_origin") || action == "delete_device"
    });
    about_pages
        .map(|it| json!([it["action"], it["extension"], it["device"]]))
        .collect()
}

#[tokio::test]
async fn a_page_in_a_browser_is_one_of_the_phones_of_its_extension() {
    let test = TestServer::start().await;
    test.create("101").await;
    assert_eq!(page(&test, "101").await, None);
    assert!(page_of_the_engine(&test, "101").is_none());
    let done = (200, json!({"applied": true}));
    let ask = async |method: &str, path: &str| {
        let answer = test.admin(method, path, Value::Null).await;
        (answer.status, answer.json())
    };

    assert_eq!(ask("PUT", BROWSER).await, done);
    let first = page(&test, "101").await.unwrap();
    let name = first["username"].as_str().unwrap().to_owned();
    let expected = json!({
        "username": name,
        "kind": "browser",
        "name": null,
        "platform": null,
        "office": null,
        "created_at": first["created_at"],
    });
    assert_eq!(first, expected);
    // It has no password, and nothing else that only a phone has.
    let known = page_of_the_engine(&test, "101").unwrap();
    assert_eq!(known.id.as_str(), name);
    assert_eq!((known.digest, known.connection_key), (None, None));
    assert_eq!((known.can_wake, known.office), (false, None));
    assert_eq!(test.extension("101").unwrap().devices.len(), 2);

    // Whoever has one keeps it.
    assert_eq!(ask("PUT", BROWSER).await, done);
    assert_eq!(page(&test, "101").await, Some(first));
    assert_eq!(
        recorded(&test).await,
        [json!(["allow_browser", "101", name])]
    );

    assert_eq!(ask("DELETE", BROWSER).await, done);
    assert_eq!(page(&test, "101").await, None);
    assert!(page_of_the_engine(&test, "101").is_none());
    // There is none, and that is no mistake.
    assert_eq!(ask("DELETE", BROWSER).await, done);
    assert_eq!(recorded(&test).await.len(), 2);
    assert_eq!(
        recorded(&test).await[0],
        json!(["end_browser", "101", name])
    );

    // The next one is another one, so nothing that knew the first one fits.
    assert_eq!(ask("PUT", BROWSER).await, done);
    let second = page(&test, "101").await.unwrap();
    let second = second["username"].as_str().unwrap();
    assert_ne!(second, name);
    assert_eq!(
        page_of_the_engine(&test, "101").unwrap().id.as_str(),
        second
    );
    // It goes like any phone as well.
    let path = format!("/api/v1/devices/{second}");
    assert_eq!(ask("DELETE", &path).await, done);
    assert_eq!(page(&test, "101").await, None);
    assert!(page_of_the_engine(&test, "101").is_none());
    assert_eq!(
        recorded(&test).await[0],
        json!(["delete_device", "101", second])
    );
    assert_eq!(ask("DELETE", &path).await.0, 404);

    let nobody = "/api/v1/extensions/199/browser";
    for method in ["PUT", "DELETE"] {
        let (status, error) = ask(method, nobody).await;
        assert_eq!(
            (status, &error["error"]["code"]),
            (404, &json!("not_found"))
        );
    }
}

#[tokio::test]
async fn a_new_person_has_no_page_and_a_page_counts_as_a_phone() {
    let test = TestServer::start().await;
    test.create("101").await;
    let put = async || test.admin("PUT", BROWSER, Value::Null).await;
    assert_eq!(put().await.status, 200);
    let kim = json!({"name": "Kim"});
    let path = format!("{EXTENSIONS}/101/new-person");
    assert_eq!(test.admin("POST", &path, kim).await.status, 200);
    assert_eq!(page(&test, "101").await, None);
    assert!(page_of_the_engine(&test, "101").is_none());

    // Ten phones are the most, with the page.
    assert_eq!(put().await.status, 200);
    let devices = format!("{EXTENSIONS}/101/devices");
    for _ in 2..10 {
        let added = test.admin("POST", &devices, Value::Null).await;
        assert_eq!(added.status, 201, "{added:?}");
    }
    let full = (409, json!({"code": "too_many_devices"}));
    let one_more = test.admin("POST", &devices, Value::Null).await;
    assert_eq!(one_more.refusal(), full);
    assert_eq!(test.extension("101").unwrap().devices.len(), 10);
    // And the other way round.
    assert_eq!(test.admin("DELETE", BROWSER, Value::Null).await.status, 200);
    let added = test.admin("POST", &devices, Value::Null).await;
    assert_eq!(added.status, 201, "{added:?}");
    assert_eq!(put().await.refusal(), full);
    assert_eq!(page(&test, "101").await, None);
}

#[tokio::test]
async fn whoever_can_call_outside_gets_a_page_only_with_the_password_and_a_code() {
    let (test, mut alice) = office().await;
    confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    let refused = alice.call(&test, "PUT", BROWSER, Value::Null).await;
    let expected = json!({"code": "confirm_needed"});
    assert_eq!(refused.refusal(), (403, expected));
    assert!(pages_seen_by(&test, &mut alice).await.is_empty());

    let done = confirmed(&test, &mut alice, "PUT", BROWSER, &json!({})).await;
    assert_eq!((done.status, done.json()), (200, json!({"applied": true})));
    assert!(page_of_the_engine(&test, "101").is_some());
    // Nothing is new the second time, so there is nothing to confirm.
    let again = alice.call(&test, "PUT", BROWSER, Value::Null).await;
    assert_eq!(
        (again.status, again.json()),
        (200, json!({"applied": true}))
    );
    // Taking it away makes nobody able to do more.
    let gone = alice.call(&test, "DELETE", BROWSER, Value::Null).await;
    assert_eq!((gone.status, gone.json()), (200, json!({"applied": true})));
    assert!(page_of_the_engine(&test, "101").is_none());
}

/// The pages of all extensions, as somebody with an account sees them.
async fn pages_seen_by(test: &TestServer, person: &mut Person) -> Vec<Value> {
    let list = person.call(test, "GET", EXTENSIONS, Value::Null).await;
    let list = list.json();
    let devices = list.as_array().unwrap().iter();
    let devices = devices.flat_map(|it| it["devices"].as_array().unwrap().clone());
    devices.filter(|it| it["kind"] == "browser").collect()
}

#[tokio::test]
async fn addresses_of_pages_are_added_and_removed_with_a_confirmation() {
    let (test, mut alice) = office().await;
    let list = async |alice: &mut Person| {
        let list = alice.call(&test, "GET", ORIGINS, Value::Null).await;
        assert_eq!(list.status, 200, "{list:?}");
        let list = list.json();
        let origins = list.as_array().unwrap().iter();
        let origins: Vec<_> = origins.map(|it| it["origin"].clone()).collect();
        origins
    };
    let of_the_engine = || {
        let origins = test.engine.site().unwrap().origins;
        let origins: Vec<_> = origins.iter().map(ToString::to_string).collect();
        origins
    };
    assert!(list(&mut alice).await.is_empty());
    assert!(of_the_engine().is_empty());

    // A mistake costs no code.
    for (body, status, expected) in [
        (
            json!({"origin": "http://office.example.com"}),
            400,
            json!({"code": "invalid_origin", "field": "origin"}),
        ),
        (
            json!({"origin": "https://office.example.com/phone"}),
            400,
            json!({"code": "invalid_origin", "field": "origin"}),
        ),
        (
            json!({"origin": "https://office.example.com:443"}),
            400,
            json!({"code": "invalid_origin", "field": "origin"}),
        ),
        (
            json!({"address": PAGES}),
            400,
            json!({"code": "invalid_body"}),
        ),
    ] {
        let refused = alice.call(&test, "POST", ORIGINS, body.clone()).await;
        assert_eq!(refused.refusal(), (status, expected), "{body}");
    }

    let one = json!({"origin": PAGES});
    let added = confirmed(&test, &mut alice, "POST", ORIGINS, &one).await;
    assert_eq!(
        (added.status, added.json()),
        (201, json!({"applied": true}))
    );
    assert_eq!(list(&mut alice).await, [json!(PAGES)]);
    assert_eq!(of_the_engine(), [PAGES]);
    let twice = alice.call(&test, "POST", ORIGINS, one.clone()).await;
    let expected = json!({"code": "origin_exists", "field": "origin"});
    assert_eq!(twice.refusal(), (409, expected));

    // Ten are the most.
    let other = |n: usize| json!({"origin": format!("https://office{n}.example.com:8443")});
    for n in 1..10 {
        let added = confirmed(&test, &mut alice, "POST", ORIGINS, &other(n)).await;
        assert_eq!(added.status, 201, "{n}: {added:?}");
    }
    let full = alice.call(&test, "POST", ORIGINS, other(10)).await;
    assert_eq!(full.refusal(), (409, json!({"code": "too_many_origins"})));
    assert_eq!(of_the_engine().len(), 10);

    let unknown = alice.call(&test, "DELETE", ORIGINS, other(10)).await;
    assert_eq!(unknown.refusal(), (404, json!({"code": "not_found"})));
    let no_address = json!({"origin": "office"});
    let unknown = alice.call(&test, "DELETE", ORIGINS, no_address).await;
    assert_eq!(unknown.refusal(), (404, json!({"code": "not_found"})));
    let removed = confirmed(&test, &mut alice, "DELETE", ORIGINS, &one).await;
    assert_eq!(
        (removed.status, removed.json()),
        (200, json!({"applied": true}))
    );
    assert_eq!(list(&mut alice).await.len(), 9);
    assert!(!of_the_engine().contains(&PAGES.to_owned()));

    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let record = record.json();
    let newest = &record["entries"][0];
    let changes = json!([{"what": "page_address", "from": PAGES, "to": null}]);
    assert_eq!(
        (&newest["action"], &newest["changes"]),
        (&json!("remove_origin"), &changes)
    );
}

#[tokio::test]
async fn only_an_administrator_reaches_any_of_this() {
    let test = TestServer::with(with_lines).await;
    test.create("101").await;
    for (method, path) in [
        ("PUT", BROWSER),
        ("DELETE", BROWSER),
        ("GET", ORIGINS),
        ("POST", ORIGINS),
        ("DELETE", ORIGINS),
    ] {
        let body = json!({"origin": PAGES});
        let refused = test.call(method, path, "not the token", body).await;
        assert_eq!(refused.status, 401, "{method} {path}");
    }
    // Whoever has only the token of the first day cannot confirm anything.
    for method in ["POST", "DELETE"] {
        let refused = test.admin(method, ORIGINS, json!({"origin": PAGES})).await;
        assert_eq!(refused.error(), "needs_account", "{method}");
    }
}
