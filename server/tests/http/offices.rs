//! The places with phones, and changes that are tried before anybody confirms them.

use rusterisk_server::types::MailAddress;
use serde_json::{Value, json};

use crate::{
    fake_engine,
    lines::{LINES, confirmed, first, office as with_phones},
    people::{PASSWORD, Person, SITE, site, wait_for_the_next_code},
    support::{Response, TestServer, until},
};

const OFFICES: &str = "/api/v1/offices";
const HOME: &str = "/api/v1/offices/1";
const DESK_PHONES: &str = "/api/v1/desk-phones/office";

/// One with nothing in it.
fn office(id: u32, name: &str, area_code: impl Into<Value>) -> Value {
    json!({
        "id": id,
        "name": name,
        "area_code": area_code.into(),
        "networks": [],
        "lines": [],
        "desk_phones": 0,
    })
}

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
    assert_eq!(offices.json(), json!([office(1, "Office", Value::Null)]));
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

/// The desk phones, each with the extension that it belongs to and the office that it names.
async fn desk_phones(test: &TestServer, person: &mut Person) -> Vec<(String, String, Value)> {
    let extensions = "/api/v1/extensions";
    let extensions = person.call(test, "GET", extensions, Value::Null).await;
    let mut phones = Vec::new();
    for extension in extensions.json().as_array().unwrap() {
        for phone in extension["devices"].as_array().unwrap() {
            let text = |value: &Value| value.as_str().unwrap().to_owned();
            let number = text(&extension["number"]);
            phones.push((number, text(&phone["username"]), phone["office"].clone()));
        }
    }
    phones
}

#[tokio::test]
async fn a_second_office_comes_with_its_phones_and_goes() {
    let (test, mut alice) = with_phones().await;
    let north = json!({"name": "North", "area_code": "03", "networks": ["192.168.7.0/24"]});
    let first_say = alice.call(&test, "POST", OFFICES, north.clone()).await;
    let home = json!({"id": 1, "name": "Office"});
    let expected = json!({"code": "office_without_area_code", "office": home});
    assert_eq!(first_say.refusal(), (409, expected));
    let both = json!({"area_code": "07", "networks": ["192.168.1.0/24"]});
    let changed = confirmed(&test, &mut alice, "PATCH", HOME, &both).await;
    assert_eq!(changed.status, 200, "{changed:?}");
    let added = confirmed(&test, &mut alice, "POST", OFFICES, &north).await;
    let id = added.json()["id"].clone();
    let expected = json!({"id": id, "applied": true, "lines": "not_used_yet"});
    assert_eq!((added.status, added.json()), (201, expected));

    let phones = desk_phones(&test, &mut alice).await;
    let [(_, one, nowhere), (_, two, _)] = &phones[..] else {
        panic!("{phones:?}");
    };
    assert_eq!(*nowhere, Value::Null);
    let body = json!({"office": id, "phones": [one, two]});
    let placed = confirmed(&test, &mut alice, "PUT", DESK_PHONES, &body).await;
    assert_eq!(
        (placed.status, placed.json()),
        (200, json!({"applied": true, "lines": "not_used_yet"}))
    );
    let body = json!({"office": null, "phones": [two]});
    confirmed(&test, &mut alice, "PUT", DESK_PHONES, &body).await;
    let offices: Vec<_> = desk_phones(&test, &mut alice).await;
    let offices: Vec<_> = offices.into_iter().map(|(.., office)| office).collect();
    assert_eq!(offices, [id.clone(), Value::Null]);
    let list = alice.call(&test, "GET", OFFICES, Value::Null).await.json();
    let mut expected = [office(1, "Office", "07"), office(0, "North", "03")];
    expected[0]["networks"] = json!(["192.168.1.0/24"]);
    expected[1]["networks"] = json!(["192.168.7.0/24"]);
    expected[1]["id"] = id.clone();
    expected[1]["desk_phones"] = json!(1);
    assert_eq!(list, json!(expected));

    // The call engine hears of all this, also as long as it uses no lines.
    let site = test.engine.site().unwrap();
    assert_eq!(site.offices[1].name.as_str(), "North");
    assert_eq!(site.offices[1].networks[0].to_string(), "192.168.7.0/24");
    let named = |place: usize| site.extensions[place].devices[0].office;
    assert_eq!(named(0).map(|it| json!(it.0)), Some(id.clone()));
    assert_eq!(named(1), None);

    let path = format!("{OFFICES}/{id}");
    let refused = alice.call(&test, "DELETE", &path, json!({})).await;
    let used = json!({"kind": "extension", "id": "101", "name": "Reception", "why": "desk_phone"});
    let (status, error) = refused.refusal();
    assert_eq!((status, &error["code"]), (409, &json!("in_use")));
    assert_eq!(error["used_by"][0]["why"], used["why"]);
    assert_eq!(error["used_by"][0]["id"], used["id"]);
    let body = json!({"office": 1, "phones": [one]});
    confirmed(&test, &mut alice, "PUT", DESK_PHONES, &body).await;
    let gone = confirmed(&test, &mut alice, "DELETE", &path, &json!({})).await;
    assert_eq!(gone.status, 200, "{gone:?}");
    let last = alice.call(&test, "DELETE", HOME, json!({})).await;
    assert_eq!(last.refusal(), (409, json!({"code": "last_office"})));
}

#[tokio::test]
async fn what_is_wrong_with_an_office_is_said_at_its_place() {
    let (test, mut alice) = with_phones().await;
    let both = json!({"area_code": "07", "networks": ["192.168.1.0/24"]});
    confirmed(&test, &mut alice, "PATCH", HOME, &both).await;
    let north = json!({"name": "North", "area_code": "03", "networks": []});
    let with = |field: &str, value: Value| {
        let mut north = north.clone();
        north[field] = value;
        north
    };
    let network = |code: &str, at: u32| json!({"code": code, "field": "networks", "at": at});
    let mut taken = network("network_taken", 0);
    taken["office"] = json!({"id": 1, "name": "Office"});
    let field = |code: &str, field: &str| json!({"code": code, "field": field});
    let many = vec!["10.0.0.0/24"; 51];
    for (body, status, expected) in [
        (with("name", json!("")), 400, field("invalid_name", "name")),
        (
            with("name", json!("Office")),
            409,
            field("name_exists", "name"),
        ),
        (
            with("area_code", json!("04")),
            400,
            field("invalid_area_code", "area_code"),
        ),
        (
            with("area_code", Value::Null),
            400,
            json!({"code": "invalid_body"}),
        ),
        (
            with("networks", json!(["10.0.0.0/24", "10.0.0.0/33"])),
            400,
            network("invalid_network", 1),
        ),
        (
            with("networks", json!(["127.0.0.1"])),
            400,
            network("invalid_network", 0),
        ),
        (
            with("networks", json!(["203.0.113.7"])),
            400,
            network("public_network", 0),
        ),
        (with("networks", json!(["192.168.0.0/16"])), 409, taken),
        (
            with("networks", json!(many)),
            400,
            field("invalid_networks", "networks"),
        ),
        (
            with("lines", json!([])),
            400,
            json!({"code": "invalid_body"}),
        ),
    ] {
        let refused = alice.call(&test, "POST", OFFICES, body.clone()).await;
        assert_eq!(refused.refusal(), (status, expected), "{body}");
    }
    let phones = desk_phones(&test, &mut alice).await;
    let one = &phones[0].1;
    let phone = |at: u32| json!({"code": "invalid_phone", "field": "phones", "at": at});
    for (body, expected) in [
        (json!({"office": 1, "phones": [one, one]}), phone(1)),
        (json!({"office": 1, "phones": [one, "d1"]}), phone(1)),
        (json!({"office": 1, "phones": ["not a phone"]}), phone(0)),
        (
            json!({"office": 9, "phones": [one]}),
            field("invalid_office", "office"),
        ),
        (
            json!({"office": 1, "phones": [], "proofs": []}),
            field("invalid_phones", "phones"),
        ),
        (
            json!({"office": 1, "phones": vec![one; 201]}),
            field("invalid_phones", "phones"),
        ),
        (json!({"phones": [one]}), json!({"code": "invalid_body"})),
    ] {
        let refused = alice.call(&test, "PUT", DESK_PHONES, body.clone()).await;
        assert_eq!(refused.refusal(), (400, expected), "{body}");
    }
}

/// Whoever adds a phone knows where they put it.
#[tokio::test]
async fn a_new_desk_phone_can_say_where_it_stands() {
    let (test, mut alice) = with_phones().await;
    let kitchen = json!({"number": "103", "name": "Kitchen", "office": 1});
    let devices = "/api/v1/extensions/102/devices";
    let extensions = "/api/v1/extensions";
    for (path, body) in [(extensions, kitchen), (devices, json!({"office": 1}))] {
        let mut elsewhere = body.clone();
        elsewhere["office"] = json!(2);
        let refused = alice.call(&test, "POST", path, elsewhere).await;
        let expected = json!({"code": "invalid_office", "field": "office"});
        assert_eq!(refused.refusal(), (400, expected), "{path}");
        let added = alice.call(&test, "POST", path, body).await;
        assert_eq!(added.status, 201, "{added:?}");
    }
    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let changes = json!([{"what": "office", "from": null, "to": "Office"}]);
    assert_eq!(record.json()["entries"][0]["changes"], changes);
    let phones = desk_phones(&test, &mut alice).await;
    let named = phones
        .iter()
        .map(|(number, _, office)| (&**number, office.as_u64()));
    let mut named: Vec<_> = named.collect();
    named.sort_unstable();
    let expected = [
        ("101", None),
        ("102", None),
        ("102", Some(1)),
        ("103", Some(1)),
    ];
    assert_eq!(named, expected);
}

/// The call engine has said where the phones are, and whoever confirms the change reads it.
#[tokio::test]
async fn whoever_moves_phones_hears_what_emergency_services_see() {
    let (test, mut alice) = with_phones().await;
    confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    let north = json!({"name": "North", "area_code": "03", "networks": []});
    let id = confirmed(&test, &mut alice, "POST", OFFICES, &north)
        .await
        .json()["id"]
        .clone();
    let mut sales = first();
    sales.as_object_mut().unwrap().remove("limits");
    sales["name"] = json!("Sales");
    sales["office"] = id.clone();
    sales["main_number"] = json!("03 5550 0002");
    confirmed(&test, &mut alice, "POST", LINES, &sales).await;

    let phones = desk_phones(&test, &mut alice).await;
    let phones: Vec<_> = phones.into_iter().map(|(_, phone, _)| phone).collect();
    let mut there = fake_engine::phone(&id_of(&phones[0]));
    there.address = ::types::Where::Direct("192.168.7.20".parse().unwrap());
    let mut over_tls = fake_engine::phone(&id_of(&phones[1]));
    over_tls.address = ::types::Where::Front("192.168.7.21".parse().unwrap());
    test.engine.has_phones(vec![there, over_tls]);
    let path = format!("{OFFICES}/{id}");
    let body = json!({"networks": ["192.168.7.0/24"]});
    let moved = json!([{"id": id, "name": "North", "phones": 1}]);
    until(async || {
        let asked = alice
            .browser
            .clone()
            .call(&test, "PATCH", &path, body.clone())
            .await;
        let (status, error) = asked.refusal();
        assert_eq!((status, &error["code"]), (403, &json!("confirm_needed")));
        error["emergency"]["phones"] == moved
    })
    .await;
    confirmed(&test, &mut alice, "PATCH", &path, &body).await;
    let mails = mails(&test).await;
    let (subject, text) = mails.last().unwrap();
    assert_eq!(subject, "An office was changed: North");
    assert!(text.contains("- Networks of its phones: 192.168.7.0/24. Before: not set\n"));
    let whose = "a number of North after this, and not that of another office any more: 1.";
    assert!(text.contains(whose), "{text}");
}

/// Those about changes that somebody has confirmed, with their subjects.
async fn mails(test: &TestServer) -> Vec<(String, String)> {
    let sql = "SELECT subject, text FROM mail_notices WHERE about_lines = 1 ORDER BY id";
    let mut database = crate::people::database(test).await;
    sqlx::query_as(sql).fetch_all(&mut database).await.unwrap()
}

/// Emergency services can go to another address after any of these.
#[tokio::test]
async fn whoever_looks_after_the_site_reads_of_its_offices() {
    let (test, mut alice) = with_phones().await;
    let body = json!({"area_code": "07"});
    confirmed(&test, &mut alice, "PATCH", HOME, &body).await;
    let north = json!({"name": "North", "area_code": "03", "networks": ["192.168.7.0/24"]});
    let added = confirmed(&test, &mut alice, "POST", OFFICES, &north).await;
    let path = format!("{OFFICES}/{}", added.json()["id"]);
    let phones = desk_phones(&test, &mut alice).await;
    let phone = &phones[0].1;
    for office in [added.json()["id"].clone(), Value::Null] {
        let body = json!({"office": office, "phones": [phone]});
        confirmed(&test, &mut alice, "PUT", DESK_PHONES, &body).await;
    }
    confirmed(&test, &mut alice, "DELETE", &path, &json!({})).await;

    let mails = mails(&test).await;
    let subjects: Vec<_> = mails.iter().map(|(subject, _)| &**subject).collect();
    let expected = [
        "An office was changed: Office",
        "An office was added: North",
        "Desk phones stand in another office",
        "Desk phones stand in another office",
        "An office was removed: North",
    ];
    assert_eq!(subjects, expected);
    let there = format!("- Desk phones: 101 ({phone})\n");
    for (mail, part) in [
        (1, "- Networks of its phones: 192.168.7.0/24\n"),
        (2, &there),
        (2, "- Office where they stand: North. Before: not known\n"),
        (3, "- Office where they stand: not known. Before: North\n"),
        (4, "It had no line and no desk phone."),
    ] {
        assert!(mails[mail].1.contains(part), "{}", mails[mail].1);
    }
}

fn id_of(phone: &str) -> ::types::DeviceId {
    ::types::DeviceId::parse(phone).unwrap()
}
