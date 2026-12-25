//! Extensions that ring together, and where a call goes that nobody takes.

use serde_json::{Value, json};

use crate::support::{Response, TestServer};

const GROUPS: &str = "/api/v1/groups";

/// A server with the extensions 101, 102 and 103.
async fn office() -> TestServer {
    let test = TestServer::start().await;
    for number in ["101", "102", "103"] {
        test.create(number).await;
    }
    test
}

fn sales() -> Value {
    json!({
        "name": "Sales",
        "number": "200",
        "members": ["103", "101"],
        "seconds": 20,
        "then": {"kind": "extension", "extension": "102"},
    })
}

async fn add(test: &TestServer, group: Value) -> Value {
    let added = test.admin("POST", GROUPS, group).await;
    assert_eq!(added.status, 201, "{added:?}");
    let added = added.json();
    assert_eq!(added["applied"], true);
    added["id"].clone()
}

async fn list(test: &TestServer) -> Value {
    let list = test.admin("GET", GROUPS, Value::Null).await;
    assert_eq!(list.status, 200, "{list:?}");
    list.json()
}

/// The code of an error, with what stands beside it.
fn error(refused: &Response) -> (u16, Value) {
    let mut error = refused.json()["error"].clone();
    let message = error.as_object_mut().unwrap().remove("message").unwrap();
    assert!(message.as_str().unwrap().ends_with('.'), "{message}");
    (refused.status, error)
}

#[tokio::test]
async fn a_group_rings_as_somebody_has_set_it_up() {
    let test = office().await;
    assert_eq!(list(&test).await, json!([]));
    let id = add(&test, sales()).await;
    let mut expected = sales();
    expected["id"] = id.clone();
    assert_eq!(list(&test).await, json!([expected]));
    let told = test.engine.site().unwrap().groups.remove(0);
    let members = ["103", "101"].map(|number| test.engine.id_of(number));
    assert_eq!(
        (json!(told.id.0), told.members),
        (id.clone(), members.into())
    );
    assert_eq!((told.name.as_str(), told.seconds), ("Sales", 20));

    let path = format!("{GROUPS}/{id}");
    for (body, field) in [
        (json!({"name": "Shop"}), "name"),
        (json!({"seconds": 40}), "seconds"),
        (json!({"members": ["102"]}), "members"),
        (json!({"number": null}), "number"),
        (json!({"number": "201"}), "number"),
        (json!({"then": null}), "then"),
    ] {
        let changed = test.admin("PATCH", &path, body.clone()).await;
        let answer = (changed.status, changed.json());
        assert_eq!(answer, (200, json!({"applied": true})), "{body}");
        expected[field] = body[field].clone();
        assert_eq!(list(&test).await, json!([expected]));
    }
    let told = test.engine.site().unwrap().groups.remove(0);
    assert_eq!((told.name.as_str(), told.then), ("Shop", None));

    let gone = test.admin("DELETE", &path, Value::Null).await;
    assert_eq!((gone.status, gone.json()), (200, json!({"applied": true})));
    assert_eq!(list(&test).await, json!([]));
    assert_eq!(test.engine.site().unwrap().groups, []);

    let record = test.admin("GET", "/api/v1/audit", Value::Null).await;
    let record = record.json()["entries"].clone();
    let record = record.as_array().unwrap();
    let (last, first) = (&record[0], &record[7]);
    assert_eq!(
        (&last["action"], &last["group"], &last["group_id"]),
        (&json!("remove_group"), &json!("Shop"), &id)
    );
    assert_eq!(
        (&first["action"], &first["group"], &first["group_id"]),
        (&json!("add_group"), &json!("Sales"), &id)
    );
}

#[tokio::test]
async fn whatever_is_wrong_with_a_group_is_named() {
    let test = office().await;
    let id = add(&test, sales()).await;
    let path = format!("{GROUPS}/{id}");
    let field = |code: &str, field: &str| json!({"code": code, "field": field});
    let member = |at: u32| json!({"code": "invalid_member", "field": "members", "at": at});
    let many: Vec<_> = (0..33).map(|n| (100 + n).to_string()).collect();
    // All of these are wrong in a new group and in a change.
    for (name, value, status, expected) in [
        ("name", json!(""), 400, field("invalid_name", "name")),
        ("number", json!("0"), 400, field("invalid_number", "number")),
        (
            "number",
            json!("000"),
            400,
            field("invalid_number", "number"),
        ),
        (
            "number",
            json!("112"),
            400,
            field("emergency_number", "number"),
        ),
        (
            "number",
            json!("131313"),
            400,
            field("outside_number", "number"),
        ),
        (
            "number",
            json!("102"),
            409,
            field("extension_exists", "number"),
        ),
        (
            "number",
            json!("300"),
            409,
            field("number_exists", "number"),
        ),
        ("name", json!("Other"), 409, field("name_exists", "name")),
        (
            "members",
            json!([]),
            400,
            field("invalid_members", "members"),
        ),
        (
            "members",
            json!(many),
            400,
            field("invalid_members", "members"),
        ),
        (
            "members",
            json!(["101", "101"]),
            400,
            field("invalid_members", "members"),
        ),
        ("members", json!(["101", "109"]), 400, member(1)),
        ("members", json!(["x", "101"]), 400, member(0)),
        // A group is no member.
        ("members", json!(["101", "102", "300"]), 400, member(2)),
        (
            "seconds",
            json!(4),
            400,
            field("invalid_seconds", "seconds"),
        ),
        (
            "seconds",
            json!(276),
            400,
            field("invalid_seconds", "seconds"),
        ),
        ("then", json!("101"), 400, field("invalid_target", "then")),
        ("then", json!({}), 400, field("invalid_target", "then")),
        (
            "then",
            json!({"kind": "messages", "extension": "101"}),
            400,
            field("invalid_target", "then"),
        ),
        (
            "then",
            json!({"kind": "extension", "extension": "109"}),
            400,
            field("invalid_target", "then"),
        ),
        (
            "then",
            json!({"kind": "extension", "extension": "101", "group": 7}),
            400,
            field("invalid_target", "then"),
        ),
        (
            "then",
            json!({"kind": "group", "group": 7}),
            400,
            field("invalid_target", "then"),
        ),
        (
            "then",
            json!({"kind": "group", "group": -1}),
            400,
            field("invalid_target", "then"),
        ),
        ("seconds", json!("20"), 400, json!({"code": "invalid_body"})),
        ("seconds", json!(20.5), 400, json!({"code": "invalid_body"})),
        (
            "members",
            json!("101"),
            400,
            json!({"code": "invalid_body"}),
        ),
        ("rings", json!(true), 400, json!({"code": "invalid_body"})),
    ] {
        if list(&test).await.as_array().unwrap().len() == 1 {
            let mut other = sales();
            (other["name"], other["number"]) = (json!("Other"), json!("300"));
            add(&test, other).await;
        }
        let before = list(&test).await;
        let mut new = sales();
        (new["name"], new["number"]) = (json!("Kitchen"), Value::Null);
        new[name] = value.clone();
        let refused = test.admin("POST", GROUPS, new).await;
        assert_eq!(
            error(&refused),
            (status, expected.clone()),
            "{name} {value}"
        );
        let refused = test
            .admin("PATCH", &path, json!({name: value.clone()}))
            .await;
        assert_eq!(error(&refused), (status, expected), "{name} {value}");
        assert_eq!(list(&test).await, before);
    }
    // In a new one, nothing can be missing.
    for name in ["name", "number", "members", "seconds", "then"] {
        let mut new = sales();
        new.as_object_mut().unwrap().remove(name);
        let refused = test.admin("POST", GROUPS, new).await;
        assert_eq!(error(&refused), (400, json!({"code": "invalid_body"})));
    }
    for (method, body) in [("PATCH", json!({"seconds": 20})), ("DELETE", Value::Null)] {
        for unknown in ["7", "x", "-1", "4294967296"] {
            let path = format!("{GROUPS}/{unknown}");
            let refused = test.admin(method, &path, body.clone()).await;
            assert_eq!(error(&refused), (404, json!({"code": "not_found"})));
        }
    }
}

#[tokio::test]
async fn an_extension_hands_its_calls_on() {
    let test = office().await;
    let id = add(&test, sales()).await;
    let path = "/api/v1/extensions/101/unanswered";
    for then in [
        json!({"kind": "extension", "extension": "102"}),
        json!({"kind": "group", "group": id}),
        Value::Null,
    ] {
        let body = json!({"seconds": 12, "then": then});
        let changed = test.admin("PUT", path, body).await;
        let answer = (changed.status, changed.json());
        assert_eq!(answer, (200, json!({"applied": true})));
        let extensions = test.admin("GET", "/api/v1/extensions", Value::Null).await;
        let first = extensions.json()[0].clone();
        assert_eq!((&first["seconds"], &first["then"]), (&json!(12), &then));
        let told = test.extension("101").unwrap();
        assert_eq!((told.seconds, told.then.is_some()), (12, !then.is_null()));
    }
    for (path, body, status, expected) in [
        (
            path,
            json!({"seconds": 12}),
            400,
            json!({"code": "invalid_body"}),
        ),
        (
            path,
            json!({"then": null}),
            400,
            json!({"code": "invalid_body"}),
        ),
        (
            path,
            json!({"seconds": 121, "then": null}),
            400,
            json!({"code": "invalid_seconds", "field": "seconds"}),
        ),
        (
            path,
            json!({"seconds": 12, "then": {"kind": "extension", "extension": "109"}}),
            400,
            json!({"code": "invalid_target", "field": "then"}),
        ),
        (
            "/api/v1/extensions/109/unanswered",
            json!({"seconds": 12, "then": null}),
            404,
            json!({"code": "not_found"}),
        ),
    ] {
        let refused = test.admin("PUT", path, body).await;
        assert_eq!(error(&refused), (status, expected));
    }
}

/// Otherwise a call would never end.
#[tokio::test]
async fn a_circle_is_refused_and_says_where() {
    let test = office().await;
    let id = add(&test, sales()).await;
    let to_itself = json!({"then": {"kind": "group", "group": id}});
    let refused = test
        .admin("PATCH", &format!("{GROUPS}/{id}"), to_itself)
        .await;
    let (status, error) = error(&refused);
    assert_eq!((status, &error["code"]), (409, &json!("breaks_rule")));
    assert_eq!(error["row"], "then of group Sales");
    let rule = "A call can take at most 5 steps, and cannot come back to where it was.";
    assert_eq!(error["rule"], rule);
}

#[tokio::test]
async fn whoever_is_still_needed_stays() {
    let test = office().await;
    let id = add(&test, sales()).await;
    let used = |why: &str| {
        let by = json!({"kind": "group", "id": id, "name": "Sales", "why": why});
        json!({"code": "in_use", "used_by": [by], "more": 0})
    };
    for (number, why) in [("101", "member"), ("102", "then")] {
        let path = format!("/api/v1/extensions/{number}");
        let refused = test.admin("DELETE", &path, Value::Null).await;
        assert_eq!(error(&refused), (409, used(why)));
    }
    let to_sales = json!({"seconds": 12, "then": {"kind": "group", "group": id}});
    test.admin("PUT", "/api/v1/extensions/103/unanswered", to_sales)
        .await;
    let path = format!("{GROUPS}/{id}");
    let refused = test.admin("DELETE", &path, Value::Null).await;
    let by = json!({"kind": "extension", "id": "103", "name": "Reception", "why": "then"});
    let expected = json!({"code": "in_use", "used_by": [by], "more": 0});
    assert_eq!(error(&refused), (409, expected));

    // A stolen phone goes all the same.
    let extensions = test.admin("GET", "/api/v1/extensions", Value::Null).await;
    let phone = extensions.json()[0]["devices"][0]["username"].clone();
    let path = format!("/api/v1/devices/{}", phone.as_str().unwrap());
    let gone = test.admin("DELETE", &path, Value::Null).await;
    assert_eq!((gone.status, gone.json()), (200, json!({"applied": true})));

    // An extension cannot get the number of a group.
    let body = json!({"number": "200", "name": "Kitchen"});
    let refused = test.admin("POST", "/api/v1/extensions", body).await;
    assert_eq!(error(&refused), (409, json!({"code": "number_exists"})));
}

/// It would not ring, so nobody may believe that it does.
#[tokio::test]
async fn a_group_that_the_engine_does_not_like_is_not_in_use() {
    let test = office().await;
    let id = add(&test, sales()).await;
    let path = format!("{GROUPS}/{id}");
    for (row, name) in [("group", "Shop"), ("then of group", "Store")] {
        test.engine.dislikes(&[&format!("{row} {id}")]);
        let changed = test.admin("PATCH", &path, json!({"name": name})).await;
        let answer = (changed.status, changed.json());
        assert_eq!(answer, (200, json!({"applied": false})), "{row}");
        let status = test.admin("GET", "/api/v1/status", Value::Null).await;
        let problems = status.json()["problems"].clone();
        assert_eq!(problems[0]["row"], format!("{row} {name}"));
        // Another group has nothing to do with that.
        let mut other = sales();
        (other["name"], other["number"]) = (json!(format!("Not {name}")), Value::Null);
        add(&test, other).await;
    }
}
