//! Lines to the outside, most of them with an engine from before it knew of lines. Nothing here may
//! say that one works.

use rusterisk_server::{
    config::{Config, MOST_MINUTES},
    mail::settings::{MailSettings, SMTP_SERVER, WARNING_MAIL},
    types::MailAddress,
};
use serde_json::{Value, json};

use crate::{
    people::{Person, SITE, wait_for_the_next_code},
    support::{Response, TestServer},
};

pub const LINES: &str = "/api/v1/lines";
const LIMITS: &str = "/api/v1/limits";

/// All that somebody has to set on the machine before there can be a line.
pub fn with_lines(config: &mut Config) {
    config.url = SITE.parse().ok();
    config.most_minutes_a_day = Some(2_000);
    config.external_address = "198.51.100.7".parse().ok();
    config.mail = MailSettings {
        is_wanted: true,
        server: "127.0.0.1:1".parse().ok(),
        from: MailAddress::parse("voicemail@office.example").ok(),
        warnings: MailAddress::parse("sam@office.example").ok(),
        ..MailSettings::default()
    };
}

/// A server with the extensions 101 and 102, and somebody who can confirm what they do.
pub async fn office() -> (TestServer, Person) {
    let test = TestServer::with(with_lines).await;
    // The token of the first day works until there is an account.
    for number in ["101", "102"] {
        test.create(number).await;
    }
    let alice = Person::first(&test, "alice").await;
    (test, alice)
}

pub fn first() -> Value {
    json!({
        "name": "Reception",
        "office": 1,
        "server": "sip.provider.example",
        "port": null,
        "networks": ["203.0.113.0/24", "198.51.100.20"],
        "inside": false,
        "domain": null,
        "from_user": null,
        "shown_in": "asserted_identity",
        "sends": "national",
        "calls": 4,
        "minutes_a_day": 500,
        "sign_in": null,
        "main_number": "07 5550 1234",
        "target": {"kind": "extension", "extension": "101"},
        "callback": "102",
        "limits": {
            "minutes_a_day": 1000,
            "extension_minutes_a_day": 200,
            "allowed": ["landline", "mobile"],
        },
    })
}

/// One that comes after it.
pub fn second() -> Value {
    let mut line = first();
    line.as_object_mut().unwrap().remove("limits");
    line["name"] = json!("Sales");
    line["main_number"] = json!("0491 570 156");
    line
}

/// Asks, and then asks again with a confirmation.
pub async fn confirmed(
    test: &TestServer,
    person: &mut Person,
    method: &str,
    path: &str,
    body: &Value,
) -> Response {
    let asked = person.call(test, method, path, body.clone()).await;
    let (status, error) = asked.refusal();
    assert_eq!((status, &error["code"]), (403, &json!("confirm_needed")));
    let mut body = body.clone();
    body["confirm"] = person.confirm();
    let done = person.call(test, method, path, body).await;
    wait_for_the_next_code(test).await;
    done
}

pub async fn list(test: &TestServer, person: &mut Person) -> Value {
    let list = person.call(test, "GET", LINES, Value::Null).await;
    assert_eq!(list.status, 200, "{list:?}");
    list.json()
}

pub fn changed() -> Value {
    json!({"applied": true, "lines": "not_used_yet"})
}

#[tokio::test]
async fn a_line_is_added_changed_and_removed() {
    let (test, mut alice) = office().await;
    let empty = json!({
        "lines": "not_used_yet",
        "settings_missing": [],
        "most_minutes_a_day": 2000,
        "our_address": "198.51.100.7",
        "next_port": 5062,
        "minutes_used": null,
        "items": [],
    });
    assert_eq!(list(&test, &mut alice).await, empty);
    let limits = alice.call(&test, "GET", LIMITS, Value::Null).await;
    assert_eq!((limits.status, limits.json()), (200, Value::Null));

    // Without a confirmation, it only says what would happen.
    let asked = alice.call(&test, "POST", LINES, first()).await;
    let expected = json!({
        "code": "confirm_needed",
        "can_call_outside": {"extensions": 2, "phones": 2},
        "emergency": {"lines": ["Reception"], "offices": [], "phones": [], "proofs": []},
    });
    assert_eq!(asked.refusal(), (403, expected));
    assert_eq!(list(&test, &mut alice).await, empty);

    let added = confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    assert_eq!(added.status, 201, "{added:?}");
    let id = added.json()["id"].clone();
    let expected = json!({
        "id": id, "our_port": 5062, "applied": true, "lines": "not_used_yet",
    });
    assert_eq!(added.json(), expected);

    let mut line = first();
    let fields = line.as_object_mut().unwrap();
    let limits = fields.remove("limits").unwrap();
    for (name, value) in [
        ("id", id.clone()),
        ("place", json!(1)),
        ("our_port", json!(5062)),
        ("main_number", json!("+61755501234")),
        ("networks", json!(["203.0.113.0/24", "198.51.100.20/32"])),
        ("state", json!("not_used_yet")),
        ("now", Value::Null),
        ("proof", Value::Null),
        ("emergency_missing", json!(["not_used_yet", "proof"])),
    ] {
        fields.insert(name.into(), value);
    }
    let now = list(&test, &mut alice).await;
    assert_eq!(
        (&now["items"], &now["next_port"]),
        (&json!([line]), &json!(5063))
    );
    let stored = alice.call(&test, "GET", LIMITS, Value::Null).await;
    assert_eq!(stored.json(), limits);
    let offices = alice
        .call(&test, "GET", "/api/v1/offices", Value::Null)
        .await;
    let home = json!({
        "id": 1, "name": "Office", "area_code": "07", "networks": [], "lines": [id],
        "desk_phones": 0,
    });
    assert_eq!(offices.json(), json!([home]));
    // An engine that uses no lines hears nothing of one.
    let site = test.engine.site().unwrap();
    assert!(site.trunks.is_empty() && site.numbers.is_empty() && site.emergency.is_empty());
    assert_eq!((site.allowed, site.spending), (Vec::new(), None));

    let path = format!("{LINES}/{id}");
    for (field, value) in [
        ("server", json!("192.0.2.9")),
        ("port", json!(5080)),
        ("port", Value::Null),
        ("networks", json!(["192.0.2.0/24"])),
        ("domain", json!("office.example")),
        ("from_user", json!("0755501234")),
        ("shown_in", json!("from")),
        ("sends", json!("international_with_plus")),
        ("calls", json!(30)),
        ("minutes_a_day", json!(2000)),
    ] {
        let body = json!({field: value});
        let done = confirmed(&test, &mut alice, "PATCH", &path, &body).await;
        assert_eq!((done.status, done.json()), (200, changed()), "{body}");
        line[field] = value;
        assert_eq!(list(&test, &mut alice).await["items"], json!([line]));
    }

    let name = json!({"name": "Front desk"});
    let renamed = alice
        .call(&test, "PUT", &format!("{path}/name"), name)
        .await;
    assert!(renamed.applied());
    line["name"] = json!("Front desk");
    assert_eq!(list(&test, &mut alice).await["items"], json!([line]));

    let meant = json!({"without_emergency": true});
    let done = confirmed(&test, &mut alice, "DELETE", &path, &meant).await;
    assert_eq!((done.status, done.json()), (200, changed()));
    assert_eq!(list(&test, &mut alice).await, empty);

    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let record = record.json()["entries"].clone();
    let entry = |n: usize| ["action", "line", "line_id"].map(|name| record[n][name].clone());
    assert_eq!(
        entry(0),
        [json!("remove_line"), json!("Front desk"), id.clone()]
    );
    assert_eq!(
        entry(1),
        [json!("rename_line"), json!("Reception"), id.clone()]
    );
    assert_eq!(
        entry(2),
        [json!("change_line"), json!("Reception"), id.clone()]
    );
    let minutes = json!([{"what": "minutes_a_day", "from": "500", "to": "2000"}]);
    assert_eq!(record[2]["changes"], minutes);
    assert_eq!(entry(12), [json!("add_line"), json!("Reception"), id]);
}

/// Each mistake says where it is, and nobody has to confirm anything to hear of it.
#[tokio::test]
async fn whatever_is_wrong_with_a_line_is_named() {
    let (test, mut alice) = office().await;
    let added = confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    let path = format!("{LINES}/{}", added.json()["id"]);
    let one = |code: &str, field: &str| json!({"code": code, "field": field});
    let at = |code: &str, at: u32| json!({"code": code, "field": "networks", "at": at});
    let body = || json!({"code": "invalid_body"});
    let many = |many: usize| json!(vec!["203.0.113.7"; many]);
    let target = || one("invalid_target", "target");
    let too_many = json!({"code": "too_many_minutes", "field": "minutes_a_day", "most": 2000});
    let before = list(&test, &mut alice).await;
    // Whether a change can have this field as well.
    for (field, value, in_both, status, expected) in [
        ("name", json!(""), false, 400, one("invalid_name", "name")),
        (
            "name",
            json!("Reception"),
            false,
            409,
            one("name_exists", "name"),
        ),
        (
            "office",
            json!(2),
            true,
            400,
            one("invalid_office", "office"),
        ),
        ("office", json!("Office"), true, 400, body()),
        (
            "area_code",
            json!("04"),
            false,
            400,
            one("invalid_area_code", "area_code"),
        ),
        (
            "area_code",
            json!("03"),
            false,
            400,
            one("invalid_area_code", "area_code"),
        ),
        (
            "server",
            json!("a b"),
            true,
            400,
            one("invalid_host", "server"),
        ),
        (
            "server",
            json!("sip:provider.example"),
            true,
            400,
            one("invalid_host", "server"),
        ),
        (
            "server",
            json!("provider.local"),
            true,
            400,
            one("invalid_host", "server"),
        ),
        (
            "server",
            json!("127.0.0.1"),
            true,
            400,
            one("invalid_host", "server"),
        ),
        (
            "server",
            json!("10.0.0.1"),
            true,
            400,
            one("private_network", "server"),
        ),
        (
            "inside",
            json!(true),
            true,
            400,
            one("invalid_host", "server"),
        ),
        ("port", json!(0), true, 400, one("invalid_port", "port")),
        ("port", json!(65536), true, 400, one("invalid_port", "port")),
        (
            "networks",
            json!([]),
            true,
            400,
            one("invalid_networks", "networks"),
        ),
        (
            "networks",
            many(51),
            true,
            400,
            one("invalid_networks", "networks"),
        ),
        (
            "networks",
            json!(["203.0.0.0/7"]),
            true,
            400,
            one("invalid_networks", "networks"),
        ),
        (
            "networks",
            json!(["203.0.113.7", "x"]),
            true,
            400,
            at("invalid_network", 1),
        ),
        (
            "networks",
            json!(["169.254.1.1"]),
            true,
            400,
            at("invalid_network", 0),
        ),
        (
            "networks",
            json!(["203.0.113.7", "10.0.0.0/8"]),
            true,
            400,
            at("private_network", 1),
        ),
        ("networks", json!("203.0.113.7"), true, 400, body()),
        ("inside", json!("yes"), true, 400, body()),
        (
            "domain",
            json!("a@b"),
            true,
            400,
            one("invalid_host", "domain"),
        ),
        (
            "from_user",
            json!("a b"),
            true,
            400,
            one("invalid_user", "from_user"),
        ),
        (
            "shown_in",
            json!("From"),
            true,
            400,
            one("invalid_choice", "shown_in"),
        ),
        (
            "sends",
            json!(""),
            true,
            400,
            one("invalid_choice", "sends"),
        ),
        ("calls", json!(0), true, 400, one("invalid_calls", "calls")),
        (
            "calls",
            json!(65537),
            true,
            400,
            one("invalid_calls", "calls"),
        ),
        (
            "minutes_a_day",
            json!(0),
            true,
            400,
            one("invalid_minutes", "minutes_a_day"),
        ),
        (
            "minutes_a_day",
            json!(-1),
            true,
            400,
            one("invalid_minutes", "minutes_a_day"),
        ),
        ("minutes_a_day", json!(2001), true, 409, too_many),
        ("sign_in", json!("x"), true, 400, body()),
        ("sign_in", json!({"user": "x"}), true, 400, body()),
        (
            "sign_in",
            json!({"user": "x", "password": "y", "register": true, "realm": "z"}),
            true,
            400,
            body(),
        ),
        (
            "sign_in",
            json!({"user": "a b", "password": "y", "register": true}),
            true,
            400,
            one("invalid_user", "sign_in.user"),
        ),
        (
            "sign_in",
            json!({"user": "x", "password": "", "register": true}),
            true,
            400,
            one("invalid_secret", "sign_in.password"),
        ),
        (
            "sign_in",
            json!({"user": "x", "register": true}),
            true,
            400,
            one("password_needed", "sign_in.password"),
        ),
        (
            "main_number",
            json!("abc"),
            true,
            400,
            one("invalid_number", "main_number"),
        ),
        (
            "main_number",
            json!("000"),
            true,
            400,
            one("invalid_number", "main_number"),
        ),
        (
            "main_number",
            json!("1300 555 012"),
            true,
            400,
            one("invalid_number", "main_number"),
        ),
        (
            "target",
            json!({"kind": "extension", "extension": "109"}),
            false,
            400,
            target(),
        ),
        (
            "target",
            json!({"kind": "messages", "extension": "x"}),
            false,
            400,
            target(),
        ),
        (
            "target",
            json!({"kind": "group", "group": 7}),
            false,
            400,
            target(),
        ),
        ("target", json!({"kind": "hours"}), false, 400, target()),
        (
            "target",
            json!({"kind": "closed", "extension": "101"}),
            false,
            400,
            target(),
        ),
        ("target", json!("101"), false, 400, target()),
        (
            "callback",
            json!("109"),
            false,
            400,
            one("invalid_callback", "callback"),
        ),
        (
            "callback",
            json!("x"),
            false,
            400,
            one("invalid_callback", "callback"),
        ),
        (
            "limits",
            first()["limits"].clone(),
            false,
            400,
            one("invalid_limit", "limits"),
        ),
        ("minutes", json!(5), true, 400, body()),
    ] {
        let check = |refused: &Response| {
            assert_eq!(
                refused.refusal(),
                (status, expected.clone()),
                "{field} {value}"
            );
        };
        let mut new = second();
        new[field] = value.clone();
        // Also with a confirmation that nobody would take: it is not even looked at.
        for confirm in [Value::Null, json!({"password": "x", "totp": "000000"})] {
            new["confirm"] = confirm;
            check(&alice.call(&test, "POST", LINES, new.clone()).await);
        }
        let refused = alice
            .call(&test, "PATCH", &path, json!({field: value}))
            .await;
        if in_both {
            check(&refused);
        } else {
            assert_eq!(refused.refusal(), (400, body()), "{field} {value}");
        }
        assert_eq!(list(&test, &mut alice).await, before);
    }
    // The line that is there has this number, so only a new one cannot have it.
    let mut new = second();
    new["main_number"] = json!("5550 1234");
    let refused = alice.call(&test, "POST", LINES, new).await;
    let expected = one("number_exists", "main_number");
    assert_eq!(refused.refusal(), (409, expected));
    // In a new one, only what most do not need can be missing.
    for name in second().as_object().unwrap().keys() {
        let mut new = second();
        new.as_object_mut().unwrap().remove(name);
        let refused = alice.call(&test, "POST", LINES, new).await;
        assert_eq!(refused.refusal(), (400, body()), "{name}");
    }
    let nothing = || json!({"with_numbers": true});
    for unknown in ["7", "x", "-1", "4294967296"] {
        for (method, path, body) in [
            ("PATCH", format!("{LINES}/{unknown}"), json!({"calls": 2})),
            ("DELETE", format!("{LINES}/{unknown}"), nothing()),
            (
                "PUT",
                format!("{LINES}/{unknown}/emergency"),
                json!({"callback": "101"}),
            ),
            (
                "DELETE",
                format!("{LINES}/{unknown}/emergency"),
                json!({"without_emergency": true}),
            ),
            (
                "PUT",
                format!("{LINES}/{unknown}/name"),
                json!({"name": "x"}),
            ),
        ] {
            let refused = alice.call(&test, method, &path, body).await;
            assert_eq!(refused.refusal(), (404, json!({"code": "not_found"})));
        }
    }
}

/// Whoever wants to know it has to ask the provider.
#[tokio::test]
async fn what_a_line_signs_in_with_is_written_and_never_read() {
    const PASSWORDS: [&str; 3] = [
        "Not for anybody 1",
        "Not for anybody 2",
        "Not for anybody 3",
    ];
    let (mut test, mut alice) = office().await;
    let mut line = first();
    line["sign_in"] = json!({"user": "0755501234", "password": PASSWORDS[0], "register": true});
    let added = confirmed(&test, &mut alice, "POST", LINES, &line).await;
    assert_eq!(added.status, 201, "{added:?}");
    let id = added.json()["id"].clone();
    let path = format!("{LINES}/{id}");
    let mut seen = added.body.clone();
    let now = list(&test, &mut alice).await["items"][0]["sign_in"].clone();
    let since = &now["password_since"];
    assert!(since.is_string());
    let expected = |user, register, password| {
        json!({
            "user": user, "register": register, "password": password, "password_since": since,
        })
    };
    assert_eq!(now, expected("0755501234", true, "set"));

    let other = json!({"server": "sip.another.example"});
    let refused = alice.call(&test, "PATCH", &path, other.clone()).await;
    let needed = json!({"code": "password_needed", "field": "sign_in.password"});
    assert_eq!(refused.refusal(), (400, needed));
    let mut other = other;
    other["sign_in"] = json!({"user": "a", "password": PASSWORDS[1], "register": false});
    for (body, changes) in [
        (
            json!({"sign_in": {"user": "0755501235", "register": false}}),
            json!([
                {"what": "register", "from": "yes", "to": "no"},
                {"what": "user", "from": null, "to": null},
            ]),
        ),
        (
            json!({
                "sign_in": {"user": "0755501235", "password": PASSWORDS[2], "register": false},
            }),
            json!([{"what": "password", "from": null, "to": null}]),
        ),
        (
            other,
            json!([
                {"what": "server", "from": "sip.provider.example", "to": "sip.another.example"},
                {"what": "user", "from": null, "to": null},
                {"what": "password", "from": null, "to": null},
            ]),
        ),
    ] {
        let done = confirmed(&test, &mut alice, "PATCH", &path, &body).await;
        assert_eq!((done.status, done.json()), (200, changed()), "{body}");
        let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
        assert_eq!(record.json()["entries"][0]["changes"], changes, "{body}");
        seen += &record.body;
        seen += &alice.call(&test, "GET", LINES, Value::Null).await.body;
    }

    // Another key, as after the file was lost.
    let status = "/api/v1/status";
    let now = alice.call(&test, "GET", status, Value::Null).await.json();
    assert_eq!(now["line_password"], json!([]));
    let key = test.read("data/totp-key");
    for (key, password) in [("0".repeat(64), "unreadable"), (key, "set")] {
        test.stop().await;
        std::fs::write(test.path("data/totp-key"), key).unwrap();
        test.start_again().await;
        let now = list(&test, &mut alice).await["items"][0]["sign_in"].clone();
        assert_eq!(now["password"], password);
        let lost = match password {
            "set" => json!([]),
            _ => json!([{"id": id, "name": "Reception"}]),
        };
        let now = alice.call(&test, "GET", status, Value::Null).await;
        assert_eq!(now.json()["line_password"], lost);
    }

    let sql = "SELECT group_concat(subject || text, ' ') FROM mail_notices";
    let mut database = crate::people::database(&test).await;
    let mails: String = sqlx::query_scalar(sql)
        .fetch_one(&mut database)
        .await
        .unwrap();
    let hidden = "- Password for signing in: a new one, which is not shown here\n";
    assert!(mails.contains(hidden), "{mails}");
    test.stop().await;
    for file in std::fs::read_dir(test.path("data")).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            seen += &String::from_utf8_lossy(&std::fs::read(path).unwrap());
        }
    }
    seen += &mails;
    for password in PASSWORDS {
        assert!(!seen.contains(password), "{password}");
    }
    // The name is no secret for those who can sign in, but it has no business in a mail.
    assert!(!mails.contains("0755501235"), "{mails}");
}

#[tokio::test]
async fn lines_have_an_order_and_the_site_has_limits() {
    let (test, mut alice) = office().await;
    let a = confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    let b = confirmed(&test, &mut alice, "POST", LINES, &second()).await;
    let (a, b) = (a.json()["id"].clone(), b.json()["id"].clone());
    let order = format!("{LINES}/order");
    let wrong = json!({"code": "invalid_order", "field": "lines"});
    for lines in [json!([a]), json!([a, b, a]), json!([b, 7])] {
        let refused = alice
            .call(&test, "PUT", &order, json!({"lines": lines}))
            .await;
        assert_eq!(refused.refusal(), (400, wrong.clone()));
    }
    let body = json!({"lines": [b, a]});
    let done = confirmed(&test, &mut alice, "PUT", &order, &body).await;
    assert_eq!((done.status, done.json()), (200, changed()));
    let items = list(&test, &mut alice).await["items"].clone();
    let places = [0, 1].map(|n: usize| (items[n]["id"].clone(), items[n]["place"].clone()));
    assert_eq!(places, [(b.clone(), json!(1)), (a.clone(), json!(2))]);

    let limits = json!({
        "minutes_a_day": 2000, "extension_minutes_a_day": 0, "allowed": ["free", "shared"],
    });
    let done = confirmed(&test, &mut alice, "PUT", LIMITS, &limits).await;
    assert_eq!((done.status, done.json()), (200, changed()));
    let stored = alice.call(&test, "GET", LIMITS, Value::Null).await;
    assert_eq!(stored.json(), limits);
    let minutes = |code: &str, field: &str| json!({"code": code, "field": field});
    let mut too_many = minutes("too_many_minutes", "extension_minutes_a_day");
    too_many["most"] = json!(2000);
    let choice = |at: u32| json!({"code": "invalid_choice", "field": "allowed", "at": at});
    let negative = minutes("invalid_minutes", "minutes_a_day");
    for (field, value, status, expected) in [
        ("extension_minutes_a_day", json!(2001), 409, too_many),
        ("minutes_a_day", json!(-1), 400, negative),
        ("allowed", json!(["landline", "overseas"]), 400, choice(1)),
        ("allowed", json!(["free", "mobile", "free"]), 400, choice(2)),
        ("overseas", json!([]), 400, json!({"code": "invalid_body"})),
    ] {
        let mut body = limits.clone();
        body[field] = value;
        let refused = alice.call(&test, "PUT", LIMITS, body).await;
        assert_eq!(refused.refusal(), (status, expected));
    }

    // Whoever is needed cannot go, and who needs them is named.
    let used = |kind: &str, id: Value, name: &str, why: &str| json!({"kind": kind, "id": id, "name": name, "why": why});
    let gone = alice
        .call(&test, "DELETE", "/api/v1/extensions/102", Value::Null)
        .await;
    let by = json!([
        used("line", a.clone(), "Reception", "callback"),
        used("line", b.clone(), "Sales", "callback"),
    ]);
    let expected = json!({"code": "in_use", "used_by": by, "more": 0});
    assert_eq!(gone.refusal(), (409, expected));
}

/// Nobody ever hears here that such a call gets through.
#[tokio::test]
async fn somebody_is_rung_when_emergency_services_call_back() {
    let (test, mut alice) = office().await;
    let mut line = first();
    line["callback"] = Value::Null;
    let id = confirmed(&test, &mut alice, "POST", LINES, &line)
        .await
        .json()["id"]
        .clone();
    let line = format!("{LINES}/{id}");
    let route = format!("{line}/emergency");
    let now = async |alice: &mut Person| {
        let item = list(&test, alice).await["items"][0].clone();
        (item["callback"].clone(), item["emergency_missing"].clone())
    };
    let status = async |alice: &mut Person| {
        let status = alice.call(&test, "GET", "/api/v1/status", Value::Null);
        status.await.json()["callback_without_phone"].clone()
    };
    let missing = |what: &[&str]| json!([&["not_used_yet"], what, &["proof"]].concat());
    assert_eq!(now(&mut alice).await, (Value::Null, missing(&["route"])));

    let unknown = json!({"code": "invalid_callback", "field": "callback"});
    let body = || json!({"code": "invalid_body"});
    for (method, sent, expected) in [
        ("PUT", json!({"callback": "999"}), unknown.clone()),
        ("PUT", json!({"callback": "x"}), unknown),
        ("PUT", json!({"callback": null}), body()),
        ("PUT", json!({}), body()),
        ("PUT", json!({"callback": "101", "name": "x"}), body()),
        ("DELETE", json!({"without_emergency": "yes"}), body()),
        ("DELETE", json!({"callback": "101"}), body()),
    ] {
        let refused = alice.call(&test, method, &route, sent.clone()).await;
        assert_eq!(refused.refusal(), (400, expected), "{method} {sent}");
    }

    let to = |callback: &str| json!({"callback": callback});
    let asked = alice.call(&test, "PUT", &route, to("102")).await;
    let expected = json!({
        "code": "confirm_needed", "emergency": {"lines": ["Reception"], "offices": [], "phones": [], "proofs": []},
    });
    assert_eq!(asked.refusal(), (403, expected));
    assert_eq!(now(&mut alice).await.0, Value::Null);
    let done = confirmed(&test, &mut alice, "PUT", &route, &to("102")).await;
    assert_eq!((done.status, done.json()), (200, changed()));
    assert_eq!(now(&mut alice).await, (json!("102"), missing(&[])));

    // It may be stolen, so it can go all the same.
    assert_eq!(status(&mut alice).await, json!([]));
    let extensions = alice
        .call(&test, "GET", "/api/v1/extensions", Value::Null)
        .await;
    let phone = extensions.json()[1]["devices"][0]["username"].clone();
    let phone = format!("/api/v1/devices/{}", phone.as_str().unwrap());
    let gone = alice.call(&test, "DELETE", &phone, Value::Null).await;
    assert!(gone.applied());
    let expected = (json!("102"), missing(&["callback_has_no_phone"]));
    assert_eq!(now(&mut alice).await, expected);
    let nobody = json!([{"id": id, "name": "Reception", "extension": "102"}]);
    assert_eq!(status(&mut alice).await, nobody);
    let done = confirmed(&test, &mut alice, "PUT", &route, &to("101")).await;
    assert_eq!(done.status, 200, "{done:?}");
    assert_eq!(status(&mut alice).await, json!([]));

    let home = json!({"id": 1, "name": "Office"});
    let lost = |why: &str, shown: &Value| {
        json!({
            "code": "last_route",
            "offices": [
                {"kind": "office", "id": 1, "name": "Office", "why": why, "shown": shown},
            ],
        })
    };
    for (path, why, shown) in [
        (&route, "route_removed", &home),
        (&line, "line_removed", &Value::Null),
    ] {
        for sent in [json!({}), json!({"without_emergency": false})] {
            let refused = alice.call(&test, "DELETE", path, sent).await;
            assert_eq!(refused.refusal(), (409, lost(why, shown)));
        }
        let meant = json!({"without_emergency": true});
        let asked = alice.call(&test, "DELETE", path, meant).await;
        let offices = json!([{"id": 1, "name": "Office", "shown": shown}]);
        let expected = json!({
            "code": "confirm_needed", "emergency": {"lines": ["Reception"], "offices": offices, "phones": [], "proofs": []},
        });
        assert_eq!(asked.refusal(), (403, expected));
    }
    let meant = json!({"without_emergency": true});
    let done = confirmed(&test, &mut alice, "DELETE", &route, &meant).await;
    assert_eq!((done.status, done.json()), (200, changed()));
    assert_eq!(now(&mut alice).await, (Value::Null, missing(&["route"])));
    // Now there is no route left that the line could take with it.
    let done = confirmed(&test, &mut alice, "DELETE", &line, &json!({})).await;
    assert_eq!(done.status, 200, "{done:?}");

    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let record = record.json()["entries"].clone();
    let entry = |n: usize| ["action", "line", "office", "changes"].map(|it| record[n][it].clone());
    let callback = |from: Value, to: Value| json!({"what": "callback", "from": from, "to": to});
    let without = json!({"what": "emergency_offices", "from": "Office", "to": null});
    let expected = [
        json!("remove_emergency_route"),
        json!("Reception"),
        json!("Office"),
        json!([callback(json!("101"), Value::Null), without]),
    ];
    assert_eq!(entry(1), expected);
    let expected = [
        json!("set_emergency_route"),
        json!("Reception"),
        json!("Office"),
        json!([callback(json!("102"), json!("101"))]),
    ];
    assert_eq!(entry(2), expected);

    let sql = "SELECT subject FROM mail_notices WHERE about_lines = 1 ORDER BY id";
    let mut database = crate::people::database(&test).await;
    let subjects: Vec<String> = sqlx::query_scalar(sql)
        .fetch_all(&mut database)
        .await
        .unwrap();
    assert_eq!(
        subjects[1..],
        [
            "Who is rung when emergency services call back is new: Reception",
            "Who is rung when emergency services call back is new: Reception",
            "An office has no route for calls to emergency services: Office",
            "A phone line was removed: Reception",
        ]
    );
}

/// Whoever has only a session, or the token of the first day, opens nothing.
#[tokio::test]
async fn nobody_adds_a_line_without_the_settings_or_without_an_account() {
    let test = TestServer::with(|config| {
        with_lines(config);
        config.mail = MailSettings::default();
        config.most_minutes_a_day = None;
        config.external_address = None;
    })
    .await;
    for (method, path) in [
        ("POST", LINES),
        ("PATCH", "/api/v1/lines/1"),
        ("DELETE", "/api/v1/lines/1"),
        ("PUT", "/api/v1/lines/1/emergency"),
        ("DELETE", "/api/v1/lines/1/emergency"),
        ("PUT", "/api/v1/lines/1/proof"),
        ("PUT", "/api/v1/lines/order"),
        ("PUT", LIMITS),
        ("PUT", "/api/v1/extensions/101/outside"),
    ] {
        let refused = test.admin(method, path, first()).await;
        assert_eq!(refused.refusal(), (403, json!({"code": "needs_account"})));
    }
    test.create("101").await;
    let mut alice = Person::first(&test, "alice").await;
    let now = list(&test, &mut alice).await;
    let settings = json!([WARNING_MAIL, SMTP_SERVER, MOST_MINUTES]);
    assert_eq!(now["settings_missing"], settings);
    assert_eq!(now["most_minutes_a_day"], Value::Null);
    assert_eq!(now["our_address"], Value::Null);
    let mut line = first();
    line["callback"] = Value::Null;
    let refused = alice.call(&test, "POST", LINES, line).await;
    let expected = json!({"code": "setting_missing", "settings": settings});
    assert_eq!(refused.refusal(), (409, expected));
}

/// It says what can cost money now, and to whom that would be news.
#[tokio::test]
async fn whoever_looks_after_the_site_reads_of_a_line() {
    let (test, mut alice) = office().await;
    let added = confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    let id = added.json()["id"].clone();
    let path = format!("{LINES}/{id}");
    for body in [
        json!({"minutes_a_day": 501}),
        json!({"minutes_a_day": 400}),
        json!({"server": "sip.another.example", "minutes_a_day": 500}),
    ] {
        let done = confirmed(&test, &mut alice, "PATCH", &path, &body).await;
        assert_eq!(done.status, 200, "{done:?}");
    }
    for (minutes, allowed) in [(1500, json!([])), (900, json!(["mobile"]))] {
        let body = json!({
            "minutes_a_day": minutes, "extension_minutes_a_day": 200, "allowed": allowed,
        });
        assert_eq!(
            confirmed(&test, &mut alice, "PUT", LIMITS, &body)
                .await
                .status,
            200
        );
    }
    let meant = json!({"without_emergency": true});
    confirmed(&test, &mut alice, "DELETE", &path, &meant).await;

    let sql = "SELECT subject, text FROM mail_notices WHERE about_lines = 1 ORDER BY id";
    let mut database = crate::people::database(&test).await;
    let mails: Vec<(String, String)> = sqlx::query_as(sql).fetch_all(&mut database).await.unwrap();
    let subjects: Vec<_> = mails.iter().map(|(subject, _)| subject.as_str()).collect();
    assert_eq!(
        subjects,
        [
            "A phone line was added: Reception",
            "A phone line can be used for more minutes: Reception",
            "A phone line was changed: Reception",
            "A phone line has a new provider: Reception",
            "Calls to the outside can take more minutes",
            "The limits for calls to the outside were changed",
            "An office has no route for calls to emergency services: Office",
        ]
    );
    for (mail, parts) in [
        (
            0,
            &[
                "alice has added the phone line Reception for the office Office on ",
                "- Server of the provider: sip.provider.example\n",
                "- Minutes a day on this line: 500\n",
                "- Calls to the main number go to: extension 101\n",
                "extensions: 2, phones: 2",
                "Calls to emergency services are to go over these phone lines first: Reception.",
            ][..],
        ),
        (
            1,
            &[
                "- Minutes a day on this line: 501. Before: 500\n",
                "The line goes to sip.provider.example, and its main number is +61755501234.",
            ],
        ),
        (
            3,
            &["- Server of the provider: sip.another.example. Before: sip.provider.example\n"],
        ),
        (
            6,
            &[
                "alice has removed the phone line Reception on ",
                "This is gone:\n\n- Server of the provider: sip.another.example\n",
                "There is no phone line any more for calls to emergency services from Office.",
            ],
        ),
    ] {
        for part in parts {
            let text = &mails[mail].1;
            assert!(text.contains(part), "{part:?} is not in {text}");
        }
    }
}
