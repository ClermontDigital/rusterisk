//! The places with phones, and changes that are tried before anybody confirms them.

use rusterisk_server::types::MailAddress;
use serde_json::{Value, json};

use crate::{
    people::{PASSWORD, Person, SITE, site, wait_for_the_next_code},
    support::{Response, TestServer, until},
};

const HOME: &str = "/api/v1/offices/1";

async fn change(test: &TestServer, person: &mut Person, body: Value) -> Response {
    person.call(test, "PATCH", HOME, body).await
}

async fn area_code(test: &TestServer, person: &mut Person) -> Value {
    let offices = person.call(test, "GET", "/api/v1/offices", Value::Null);
    let offices = offices.await.json();
    assert_eq!(offices.as_array().unwrap().len(), 1);
    assert_eq!(
        (&offices[0]["id"], &offices[0]["name"]),
        (&json!(1), &json!("Office"))
    );
    offices[0]["area_code"].clone()
}

#[tokio::test]
async fn an_area_code_is_changed_with_a_confirmation() {
    let test = TestServer::with(|config| config.url = SITE.parse().ok()).await;
    let mut alice = Person::first(&test, "alice").await;
    assert_eq!(area_code(&test, &mut alice).await, Value::Null);

    // First without one: nothing is wrong with it but that.
    let asked = change(&test, &mut alice, json!({"area_code": "07"})).await;
    assert_eq!(
        (asked.status, asked.error()),
        (403, "confirm_needed".into())
    );
    assert_eq!(area_code(&test, &mut alice).await, Value::Null);

    for (to, expected) in [(json!("07"), Some("07")), (Value::Null, None)] {
        let body = json!({"area_code": to, "confirm": alice.confirm()});
        let changed = change(&test, &mut alice, body).await;
        assert_eq!(changed.status, 200, "{changed:?}");
        assert_eq!(
            changed.json(),
            json!({"applied": true, "lines": "not_used_yet"})
        );
        assert_eq!(area_code(&test, &mut alice).await, to);
        let site = test.engine.site().unwrap();
        if let Some(expected) = expected {
            assert_eq!(&*site.offices[0].area_code, expected);
        }
        wait_for_the_next_code(&test).await;
    }

    let entries = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let entries = entries.json()["entries"].clone();
    let changes = |n: usize| &entries[n]["changes"];
    assert_eq!(entries[0]["action"], "change_office");
    assert_eq!(
        (&entries[0]["office"], &entries[0]["office_id"]),
        (&json!("Office"), &json!(1))
    );
    assert_eq!(
        *changes(0),
        json!([{"what": "area_code", "from": "07", "to": null}])
    );
    assert_eq!(
        *changes(1),
        json!([{"what": "area_code", "from": null, "to": "07"}])
    );
    assert_eq!(*changes(2), Value::Null);

    test.engine.stop();
    until(async || {
        let body = json!({"area_code": "02", "confirm": alice.confirm()});
        let mut browser = alice.browser.clone();
        let changed = browser.call(&test, "PATCH", HOME, body).await;
        wait_for_the_next_code(&test).await;
        changed.json() == json!({"applied": false, "lines": null})
    })
    .await;
}

/// Whatever is wrong with the change is said first. So a mistake costs no code, and whoever guesses
/// hears nothing about a password or a code.
#[tokio::test]
async fn a_mistake_is_said_before_anybody_looks_at_the_confirmation() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    let right = alice.confirm();
    let wrong = json!({"password": "wrong password", "totp": "000000"});
    for (path, fields, status, code) in [
        (HOME, json!({"area_code": "7"}), 400, "invalid_area_code"),
        (HOME, json!({}), 400, "invalid_body"),
        (HOME, json!({"area_code": 7}), 400, "invalid_body"),
        (
            HOME,
            json!({"area_code": "07", "name": "x"}),
            400,
            "invalid_body",
        ),
        (
            "/api/v1/offices/2",
            json!({"area_code": "07"}),
            404,
            "not_found",
        ),
        (
            "/api/v1/offices/x",
            json!({"area_code": "07"}),
            404,
            "not_found",
        ),
        (
            "/api/v1/offices/-1",
            json!({"area_code": "07"}),
            404,
            "not_found",
        ),
    ] {
        // More often than anybody may be wrong.
        for confirm in [None, Some(&right), Some(&wrong), Some(&wrong), Some(&wrong)] {
            let mut body = fields.clone();
            if let Some(confirm) = confirm {
                body["confirm"] = confirm.clone();
            }
            let refused = alice.call(&test, "PATCH", path, body).await;
            let expected = (status, code.to_owned());
            assert_eq!(
                (refused.status, refused.error()),
                expected,
                "{path} {fields}"
            );
            let field = &refused.json()["error"]["field"];
            match code {
                "invalid_area_code" => assert_eq!(field, "area_code"),
                _ => assert!(field.is_null(), "{field}"),
            }
        }
    }
    let body = json!({"area_code": "07", "confirm": right});
    assert_eq!(change(&test, &mut alice, body).await.status, 200);
}

#[tokio::test]
async fn a_wrong_confirmation_changes_nothing_and_counts() {
    let test = site().await;
    let mut alice = Person::first(&test, "alice").await;
    for (field, wrong) in [("password", "wrong password"), ("totp", "000000")] {
        let mut body = json!({"area_code": "07", "confirm": alice.confirm()});
        body["confirm"][field] = json!(wrong);
        let refused = change(&test, &mut alice, body).await;
        assert_eq!(
            (refused.status, refused.error()),
            (403, "confirm_failed".into())
        );
    }
    let half = json!({"area_code": "07", "confirm": {"password": PASSWORD}});
    assert_eq!(
        change(&test, &mut alice, half).await.error(),
        "invalid_body"
    );
    assert_eq!(area_code(&test, &mut alice).await, Value::Null);

    // The same code in two requests at the same moment.
    let body = json!({"area_code": "07", "confirm": alice.confirm()});
    let mut again = alice.browser.clone();
    let both = tokio::join!(
        change(&test, &mut alice, body.clone()),
        again.call(&test, "PATCH", HOME, body)
    );
    let mut both = [both.0.status, both.1.status];
    both.sort_unstable();
    // The second one was tried at the same time as the first, or it came after it.
    assert!(matches!(both, [200, 403 | 429]), "{both:?}");
    assert_eq!(area_code(&test, &mut alice).await, "07");
}

#[tokio::test]
async fn the_admin_token_can_look_and_not_change() {
    let test = site().await;
    let offices = test.admin("GET", "/api/v1/offices", Value::Null).await;
    assert_eq!(
        offices.json(),
        json!([{"id": 1, "name": "Office", "area_code": null, "lines": []}])
    );
    for confirm in [Value::Null, json!({"password": PASSWORD, "totp": "000000"})] {
        let body = json!({"area_code": "07", "confirm": confirm});
        let refused = test.admin("PATCH", HOME, body).await;
        assert_eq!(
            (refused.status, refused.error()),
            (403, "needs_account".into())
        );
    }
}

/// The mail goes to whoever looks after the site, and not to the one who has made the change.
#[tokio::test]
async fn a_confirmed_change_is_told_by_mail() {
    let test = TestServer::without_engine(|config| {
        config.url = SITE.parse().ok();
        config.mail.warnings = MailAddress::parse("sam@office.example").ok();
    })
    .await;
    let mut alice = Person::first(&test, "alice").await;
    let waiting = async || {
        let sql = "SELECT text FROM mail_notices WHERE about_lines = 1";
        let mut database = crate::people::database(&test).await;
        let texts: Vec<(String,)> = sqlx::query_as(sql).fetch_all(&mut database).await.unwrap();
        texts
    };
    change(&test, &mut alice, json!({"area_code": "07"})).await;
    assert!(waiting().await.is_empty());
    let body = json!({"area_code": "07", "confirm": alice.confirm()});
    assert_eq!(change(&test, &mut alice, body).await.status, 200);
    let [(text,)] = &waiting().await[..] else {
        panic!("not one mail");
    };
    assert!(text.contains("- Area code: 07. Before: not set"), "{text}");
    assert!(text.contains(&format!("The pages: {SITE}")), "{text}");
}

/// A name costs nothing, and it is in the record as it was before.
#[tokio::test]
async fn an_office_is_called_something_else() {
    let test = TestServer::start().await;
    let path = "/api/v1/offices/1/name";
    let renamed = test.admin("PUT", path, json!({"name": "Brisbane"})).await;
    assert!(renamed.applied());
    let offices = test.admin("GET", "/api/v1/offices", Value::Null).await;
    assert_eq!(offices.json()[0]["name"], "Brisbane");
    assert_eq!(
        test.engine.site().unwrap().offices[0].name.as_str(),
        "Brisbane"
    );
    let record = test.admin("GET", "/api/v1/audit", Value::Null).await.json();
    let entry = &record["entries"][0];
    assert_eq!(
        (&entry["action"], &entry["office"], &entry["office_id"]),
        (&json!("rename_office"), &json!("Office"), &json!(1))
    );
    let nowhere = "/api/v1/offices/2/name";
    let field = json!({"code": "invalid_name", "field": "name"});
    for (path, body, expected) in [
        (path, json!({"name": ""}), (400, field)),
        (path, json!({}), (400, json!({"code": "invalid_body"}))),
        (
            path,
            json!({"name": "Perth", "area_code": "08"}),
            (400, json!({"code": "invalid_body"})),
        ),
        (
            nowhere,
            json!({"name": "Perth"}),
            (404, json!({"code": "not_found"})),
        ),
    ] {
        let refused = test.admin("PUT", path, body).await;
        assert_eq!(refused.refusal(), expected);
    }
}
