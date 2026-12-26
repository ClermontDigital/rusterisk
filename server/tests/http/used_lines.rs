//! Lines with an engine that uses them: how they are, and who has found out that they work.

use std::time::{Duration, SystemTime};

use ::types::{Cause, Dialled, FullNumber, RecordId, Timestamp, TrunkId, TrunkState, UseId};
use link::{Entry, LineStatus, Store, Way};
use serde_json::{Value, json};

use crate::{
    fake_engine::line_that_is,
    lines::{LINES, confirmed, first, list, second, with_lines},
    people::Person,
    support::{TestServer, until},
};

/// A server whose engine uses lines, with one line, and its ID.
pub async fn office() -> (TestServer, Person, Value) {
    let test = TestServer::without_engine(|config| {
        with_lines(config);
        config.timing.engine.ask_every = Duration::from_millis(20);
    })
    .await;
    test.engine.uses_lines(true);
    test.engine.start_again();
    test.until_status("connected", false).await;
    for number in ["101", "102"] {
        test.create(number).await;
    }
    let mut alice = Person::first(&test, "alice").await;
    let added = confirmed(&test, &mut alice, "POST", LINES, &first()).await;
    assert_eq!(added.json()["lines"], "used", "{added:?}");
    let id = added.json()["id"].clone();
    (test, alice, id)
}

/// The first line, once it is in this state.
pub async fn once(test: &TestServer, alice: &mut Person, state: &Value) -> Value {
    let looks = async {
        loop {
            let line = list(test, alice).await["items"][0].clone();
            if line["state"] == *state {
                return line;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let found = tokio::time::timeout(crate::support::PATIENCE, looks).await;
    found.unwrap_or_else(|_| panic!("it never becomes {state}"))
}

pub fn ready() -> LineStatus {
    LineStatus {
        calls: 2,
        minutes: 31,
        ..line_that_is(TrunkState::Ready)
    }
}

/// With all that can be said of a line, though never of one and the same.
pub fn in_trouble() -> LineStatus {
    LineStatus {
        seen_at: "198.51.100.7".parse().ok(),
        seen_port: Some(5062),
        signed_in_elsewhere: true,
        held_back: true,
        why_failed: Some("The provider says 403.".into()),
        unlisted: vec!["192.0.2.77".parse().unwrap()],
        unknown: Dialled::parse("0755509999").into_iter().collect(),
        ..ready()
    }
}

/// Somebody calls a mobile phone over it, hears somebody there, and hangs up.
pub fn calls_a_mobile(test: &TestServer, id: &Value) {
    calls_a_mobile_as(test, id, "+61755501234");
}

/// The same over a line with this main number.
fn calls_a_mobile_as(test: &TestServer, id: &Value, ours: &str) {
    let call = UseId::parse(&"b".repeat(32)).unwrap();
    // A change counts for the engine from the next second on.
    let at = |seconds| {
        let at = SystemTime::now() + Duration::from_secs(seconds);
        Timestamp::try_from(at).unwrap()
    };
    let began = Entry::LineBegan {
        id: call,
        record: RecordId::parse(&"c".repeat(32)).unwrap(),
        trunk: TrunkId(u32::try_from(id.as_u64().unwrap()).unwrap()),
        way: Way::Out,
        outside: Dialled::parse("+61491570006"),
        ours: FullNumber::parse(ours).unwrap(),
        extension: None,
        emergency: false,
    };
    let ended = Entry::LineEnded {
        id: call,
        extension: None,
        answered: Some(at(2)),
        seconds: 9,
        heard: true,
        why: Cause::HungUp,
        code: None,
        unlisted: None,
    };
    test.engine.writes_at(at(1), Store::Lines, began);
    test.engine.writes_at(at(11), Store::Lines, ended);
}

#[tokio::test]
async fn a_line_that_is_used_says_how_it_is() {
    let (test, mut alice, _) = office().await;
    let line = once(&test, &mut alice, &json!("no_reply")).await;
    assert_eq!(line["emergency_missing"], json!(["no_answer", "proof"]));
    let now = json!({
        "since": "1970-01-01T00:00:00Z",
        "calls": 0,
        "minutes": 0,
        "seen_at": null,
        "seen_port": null,
        "signed_in_elsewhere": false,
        "held_back": false,
        "why_failed": null,
        "unlisted": [],
        "unknown": [],
    });
    assert_eq!(line["now"], now);

    test.engine.has_line("Reception", in_trouble());
    let line = once(&test, &mut alice, &json!("ready")).await;
    let missing = json!(["held_back", "signed_in_elsewhere", "proof"]);
    assert_eq!(line["emergency_missing"], missing);
    let now = json!({
        "since": "1970-01-01T00:00:00Z",
        "calls": 2,
        "minutes": 31,
        "seen_at": "198.51.100.7",
        "seen_port": 5062,
        "signed_in_elsewhere": true,
        "held_back": true,
        "why_failed": "The provider says 403.",
        "unlisted": ["192.0.2.77"],
        "unknown": ["0755509999"],
    });
    assert_eq!(line["now"], now);
    assert_eq!(list(&test, &mut alice).await["minutes_used"], 31);

    for (state, word) in [
        (TrunkState::SignInFailed, "sign_in_failed"),
        (TrunkState::NoAddress, "no_address"),
    ] {
        test.engine.has_line("Reception", line_that_is(state));
        let line = once(&test, &mut alice, &json!(word)).await;
        assert_eq!(line["emergency_missing"], json!(["no_answer", "proof"]));
    }

    // Now nobody knows, and that is neither "no" nor 0.
    test.engine.stop();
    let line = once(&test, &mut alice, &Value::Null).await;
    assert_eq!(line["now"], Value::Null);
    assert_eq!(line["emergency_missing"], json!(["not_known", "proof"]));
    let now = list(&test, &mut alice).await;
    assert_eq!(
        (&now["lines"], &now["minutes_used"]),
        (&Value::Null, &Value::Null)
    );
}

/// A call to emergency services takes the first line of its office that has a route and answers.
/// As long as something is missing on that one, a later line on which nothing is missing helps
/// nobody.
#[tokio::test]
async fn a_later_line_does_not_make_an_office_ready() {
    let (test, mut alice, _) = office().await;
    let added = confirmed(&test, &mut alice, "POST", LINES, &second()).await;
    let later = added.json()["id"].clone();
    test.engine.has_line("Reception", ready());
    test.engine.has_line("Sales", ready());
    once(&test, &mut alice, &json!("ready")).await;
    calls_a_mobile_as(&test, &later, "+61491570156");
    until(async || test.engine.unconfirmed() == 0).await;
    let right = json!({"both_heard": true, "number_shown": true, "address_right": true});
    let proof = format!("{LINES}/{later}/proof");
    let done = confirmed(&test, &mut alice, "PUT", &proof, &right).await;
    assert_eq!(done.json(), json!({"applied": true, "lines": "used"}));
    let looks = async {
        loop {
            let lines = list(&test, &mut alice).await["items"].clone();
            if lines[1]["state"] == "ready" {
                return lines;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let lines = tokio::time::timeout(crate::support::PATIENCE, looks).await;
    let lines = lines.expect("the later line never becomes ready");
    assert_eq!(lines[0]["name"], "Reception");
    assert_eq!(lines[0]["emergency_missing"], json!(["proof"]));
    assert_eq!(lines[1]["emergency_missing"], json!([]));
    let status = alice.call(&test, "GET", "/api/v1/status", Value::Null);
    let office = status.await.json()["emergency"][0].clone();
    assert_eq!(office["ready"], json!(false), "{office}");
}

/// Only then do the pages say that an office is ready for calls to emergency services.
#[tokio::test]
async fn an_office_is_ready_once_somebody_has_tried_its_line_as_it_is() {
    let (test, mut alice, id) = office().await;
    let line = format!("{LINES}/{id}");
    let proof = format!("{line}/proof");
    test.engine.has_line("Reception", ready());
    once(&test, &mut alice, &json!("ready")).await;
    let office = async |alice: &mut Person| {
        let status = alice.call(&test, "GET", "/api/v1/status", Value::Null);
        let office = status.await.json()["emergency"][0].clone();
        (office["state"].clone(), office["ready"].clone())
    };
    assert_eq!(
        office(&mut alice).await,
        (json!("line_answers"), json!(false))
    );

    let right = json!({"both_heard": true, "number_shown": true, "address_right": true});
    let body = json!({"code": "invalid_body"});
    let mut wrong = right.clone();
    wrong["address_right"] = json!("yes");
    for sent in [
        json!({}),
        json!({"both_heard": true, "number_shown": true}),
        wrong,
    ] {
        let refused = alice.call(&test, "PUT", &proof, sent).await;
        assert_eq!(refused.refusal(), (400, body.clone()));
    }
    for field in ["both_heard", "number_shown", "address_right"] {
        let mut sent = right.clone();
        sent[field] = json!(false);
        let refused = alice.call(&test, "PUT", &proof, sent).await;
        assert_eq!(refused.refusal(), (400, json!({"code": "not_proven"})));
    }
    // Nobody has called over it, whatever somebody says.
    let refused = alice.call(&test, "PUT", &proof, right.clone()).await;
    assert_eq!(refused.refusal(), (409, json!({"code": "no_test_call"})));
    let nowhere = format!("{LINES}/7/proof");
    let refused = alice.call(&test, "PUT", &nowhere, right.clone()).await;
    assert_eq!(refused.refusal(), (404, json!({"code": "not_found"})));

    calls_a_mobile(&test, &id);
    until(async || test.engine.unconfirmed() == 0).await;
    let prove = async |alice: &mut Person| {
        let done = confirmed(&test, alice, "PUT", &proof, &right).await;
        assert_eq!(done.json(), json!({"applied": true, "lines": "used"}));
        let item = once(&test, alice, &json!("ready")).await;
        assert_eq!(item["proof"]["by"], "alice");
        assert_eq!(item["proof"]["at"].as_str().unwrap().len(), 20);
        assert_eq!(item["emergency_missing"], json!([]));
        assert_eq!(office(alice).await, (json!("line_answers"), json!(true)));
    };
    prove(&mut alice).await;

    // It was not right after all. That needs no confirmation.
    let done = alice.call(&test, "DELETE", &proof, Value::Null).await;
    assert_eq!((done.status, &done.json()["lines"]), (200, &json!("used")));
    let item = once(&test, &mut alice, &json!("ready")).await;
    assert_eq!(item["proof"], Value::Null);
    assert_eq!(
        office(&mut alice).await,
        (json!("line_answers"), json!(false))
    );
    prove(&mut alice).await;

    // Another provider ends its calls, and somebody has to try it anew. The call above was written
    // down as of one second later, so this has to come after that.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let other = json!({"server": "sip.another.example"});
    let asked = alice.call(&test, "PATCH", &line, other.clone()).await;
    let expected = json!({
        "code": "confirm_needed",
        "ends_calls": 2,
        "emergency": {
            "lines": ["Reception"], "offices": [], "phones": [], "proofs": ["Reception"],
        },
    });
    assert_eq!(asked.refusal(), (403, expected));
    confirmed(&test, &mut alice, "PATCH", &line, &other).await;
    let item = once(&test, &mut alice, &json!("ready")).await;
    assert_eq!(item["proof"], Value::Null);
    let refused = alice.call(&test, "PUT", &proof, right).await;
    assert_eq!(refused.refusal(), (409, json!({"code": "no_test_call"})));

    let record = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let record = record.json()["entries"].clone();
    let actions: Vec<_> = (1..4).map(|n| record[n]["action"].clone()).collect();
    assert_eq!(actions, ["prove_line", "take_back_proof", "prove_line"]);
    assert_eq!(record[1]["line"], "Reception");

    let sql = "SELECT subject, text FROM mail_notices WHERE about_lines = 1 ORDER BY id";
    let mut database = crate::people::database(&test).await;
    let mails: Vec<(String, String)> = sqlx::query_as(sql).fetch_all(&mut database).await.unwrap();
    let subjects: Vec<_> = mails.iter().map(|(subject, _)| subject.as_str()).collect();
    let tried = "A phone line was tried for calls to emergency services: Reception";
    let new = "A phone line has a new provider: Reception";
    assert_eq!(subjects[1..], [tried, tried, new]);
    for (mail, parts) in [
        (
            1,
            &[
                "alice has said that somebody tried the phone line Reception with a call to a mobile",
                "the mobile phone showed the main number of the line",
                "goes to sip.provider.example, and its main number is +61755501234.",
            ][..],
        ),
        (
            3,
            &[
                "So many calls were on it, and ended with this: 2. A call to emergency services",
                "Somebody had tried these phone lines with a call to a mobile phone: Reception.",
            ],
        ),
    ] {
        for part in parts {
            let text = &mails[mail].1;
            assert!(text.contains(part), "{part:?} is not in {text}");
        }
    }
}
