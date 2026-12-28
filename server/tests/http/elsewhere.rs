//! Messages for the people of another system: its server fetches them with its secret, for its own
//! extensions and no others, and only where the person may call with a page.

use std::{fs, time::Duration};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::sleep,
};

use crate::{
    connections::{finish, let_in},
    lines::{confirmed, office},
    others::{CONNECTIONS, EXTENSIONS, add, browser_path, ticket_path},
    people::{Browser, Person},
    support::{HERE, Message, RECORDING, Response, TestServer, exchange, until},
};

/// One that can give out the numbers 200 to 299 and hear the messages of its people. Its server
/// is on this machine.
fn platform() -> Value {
    json!({
        "name": "Platform",
        "rights": ["people", "messages"],
        "first_number": "200",
        "last_number": "299",
        "networks": ["127.0.0.0/8"],
    })
}

fn list_path(number: &str) -> String {
    format!("{EXTENSIONS}/{number}/voicemail/messages")
}

fn message_path(number: &str, message: &Message) -> String {
    format!("{}/{}", list_path(number), message.id)
}

fn audio_path(number: &str, message: &Message) -> String {
    format!("{}/audio", message_path(number, message))
}

fn heard_path(number: &str, message: &Message) -> String {
    format!("{}/heard", message_path(number, message))
}

/// The four things that can be asked about a message.
fn all_four(number: &str, message: &Message) -> [(&'static str, String); 4] {
    [
        ("GET", list_path(number)),
        ("GET", audio_path(number, message)),
        ("PUT", heard_path(number, message)),
        ("DELETE", message_path(number, message)),
    ]
}

/// The token of the first hour is an administrator's for as long as there is no account, and it
/// opens these ways no more than an administrator does.
#[tokio::test]
async fn the_token_of_the_first_hour_opens_no_messages_for_another_system() {
    let test = TestServer::start().await;
    test.create("201").await;
    let first_hour = test.admin_token();
    for (method, path) in all_four("201", &Message::new(1, 5)) {
        let nobody = test.call(method, &path, &first_hour, Value::Null).await;
        assert_eq!(nobody.status, 401, "{method} {path}");
    }
    // It is one that works.
    let all = test.call("GET", EXTENSIONS, &first_hour, Value::Null).await;
    assert_eq!(all.status, 200);
}

/// Makes an extension with this secret, and lets its person call with a page.
async fn person(test: &TestServer, secret: &str, number: &str) {
    let new = json!({"number": number, "name": "Kim"});
    let made = test.call("POST", EXTENSIONS, secret, new).await;
    assert_eq!(made.status, 201, "{made:?}");
    let path = browser_path(number);
    let allowed = test.call("PUT", &path, secret, Value::Null).await;
    assert_eq!(allowed.status, 200);
}

/// The messages that this secret is shown for an extension.
async fn shown(test: &TestServer, secret: &str, number: &str) -> Vec<Value> {
    let path = list_path(number);
    let list = test.call("GET", &path, secret, Value::Null).await;
    assert_eq!(list.status, 200, "{list:?}");
    let list = list.json();
    assert_eq!(list.as_object().unwrap().len(), 1);
    list["messages"].as_array().unwrap().clone()
}

/// Someone leaves a message. Comes back once this secret is shown it.
async fn leave(test: &TestServer, secret: &str, number: &str, message: &Message) {
    message.put(&test.folder(number));
    let path = list_path(number);
    // Not too often: what is asked about messages has a limit, and a test may be about it.
    for _ in 0..400 {
        let list = test.call("GET", &path, secret, Value::Null).await;
        // A list that is refused for a moment says nothing yet.
        let list = (list.status == 200).then(|| list.json());
        let messages = list.as_ref().and_then(|list| list["messages"].as_array());
        if messages.is_some_and(|all| all.iter().any(|shown| shown["id"] == message.id)) {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("the message is not shown");
}

/// The same with headers of one's own, from an address of one's own.
async fn with_headers(
    test: &TestServer,
    method: &str,
    path: &str,
    headers: &str,
    address: &str,
) -> Response {
    let mut server = Browser {
        address: Some(address.to_owned()),
        ..Browser::default()
    };
    server.send(test, method, path, headers, Value::Null).await
}

fn bearer(secret: &str) -> String {
    format!("Authorization: Bearer {secret}\r\n")
}

/// What the list of extensions says of this one to whoever has this secret.
async fn listed(test: &TestServer, secret: &str, number: &str) -> Value {
    let list = test.call("GET", EXTENSIONS, secret, Value::Null).await;
    let list = list.json();
    let mut extensions = list.as_array().unwrap().iter();
    extensions
        .find(|it| it["number"] == number)
        .unwrap()
        .clone()
}

/// The actions in the audit record that are about messages and people, oldest first, with who did
/// them.
async fn record(test: &TestServer, alice: &mut Person) -> Vec<String> {
    let record = alice.call(test, "GET", "/api/v1/audit", Value::Null).await;
    let record = record.json();
    let entries = record["entries"].as_array().unwrap().iter().rev();
    let shown = entries.map(|entry| {
        let (who, action) = (&entry["who"], entry["action"].as_str().unwrap());
        let kind = who["kind"].as_str().unwrap();
        let name = who["name"].as_str().unwrap_or_default();
        let extension = entry["extension"].as_str().unwrap_or_default();
        format!("{action} {extension} {kind} {name}")
    });
    shown
        .filter(|entry| entry.contains("voicemail") || entry.starts_with("new_person"))
        .collect()
}

#[tokio::test]
async fn the_people_of_another_system_hear_their_messages_there() {
    let (test, mut alice) = office().await;
    let (_, secret) = add(&test, &mut alice, platform()).await;
    person(&test, &secret, "201").await;
    assert_eq!(listed(&test, &secret, "201").await["new_messages"], 0);
    // One of its own without a page has no list, and so no count either.
    let lee = json!({"number": "209", "name": "Lee"});
    assert_eq!(
        test.call("POST", EXTENSIONS, &secret, lee).await.status,
        201
    );
    let without_page = listed(&test, &secret, "209").await;
    assert!(without_page.get("new_messages").is_none(), "{without_page}");
    let message = Message::new(1, 5);
    leave(&test, &secret, "201", &message).await;

    let messages = shown(&test, &secret, "201").await;
    assert_eq!(messages.len(), 1);
    let expected = json!({
        "id": message.id,
        "left_at": messages[0]["left_at"],
        "seconds": 2,
        "from": {"number": "0299990000", "name": null},
        "heard": false,
        "delete_on": messages[0]["delete_on"],
    });
    assert_eq!(messages[0], expected);
    // One request says how many wait for each of its people. Nobody else is told that way.
    assert_eq!(listed(&test, &secret, "201").await["new_messages"], 1);
    let all = alice.call(&test, "GET", EXTENSIONS, Value::Null).await;
    let all = all.json();
    assert!(
        all.as_array()
            .unwrap()
            .iter()
            .all(|it| it.get("new_messages").is_none())
    );

    // The recording, whole and in parts, and never for anybody to keep.
    let audio = audio_path("201", &message);
    let whole = test.call("GET", &audio, &secret, Value::Null).await;
    assert_eq!(whole.status, 200);
    assert_eq!(whole.body.len(), RECORDING);
    for header in [
        "content-type: audio/wav",
        "cache-control: no-store",
        "accept-ranges: bytes",
        &format!("content-length: {RECORDING}"),
    ] {
        assert!(whole.head.contains(header), "{}", whole.head);
    }
    assert!(!whole.head.contains("access-control"), "{}", whole.head);
    let part = format!("{}Range: bytes=0-1\r\n", bearer(&secret));
    let part = with_headers(&test, "GET", &audio, &part, HERE).await;
    assert_eq!((part.status, part.body.len()), (206, 2));
    let range = format!("content-range: bytes 0-1/{RECORDING}");
    assert!(part.head.contains(&range), "{}", part.head);
    assert!(
        part.head.contains("cache-control: no-store"),
        "{}",
        part.head
    );
    let beyond = format!("{}Range: bytes={RECORDING}-\r\n", bearer(&secret));
    let beyond = with_headers(&test, "GET", &audio, &beyond, HERE).await;
    assert_eq!(beyond.status, 416);
    assert!(
        beyond.head.contains("cache-control: no-store"),
        "{}",
        beyond.head
    );
    let head = test.call("HEAD", &audio, &secret, Value::Null).await;
    assert_eq!((head.status, head.body.len()), (200, 0));
    assert!(
        head.head.contains("content-type: audio/wav"),
        "{}",
        head.head
    );

    // Playing it is not enough. Marking it twice is done once.
    assert_eq!(shown(&test, &secret, "201").await[0]["heard"], false);
    let heard = heard_path("201", &message);
    for _ in 0..2 {
        let marked = test.call("PUT", &heard, &secret, Value::Null).await;
        assert_eq!((marked.status, marked.body.as_str()), (204, ""));
    }
    assert_eq!(shown(&test, &secret, "201").await[0]["heard"], true);
    assert_eq!(listed(&test, &secret, "201").await["new_messages"], 0);

    let path = message_path("201", &message);
    let deleted = test.call("DELETE", &path, &secret, Value::Null).await;
    assert_eq!(deleted.status, 204);
    assert!(shown(&test, &secret, "201").await.is_empty());
    // What is gone is gone for everything, also for a second request to delete it.
    for (method, path) in all_four("201", &message).into_iter().skip(1) {
        let gone = test.call(method, &path, &secret, Value::Null).await;
        let expected = (404, json!({"code": "message_not_found"}));
        assert_eq!(gone.refusal(), expected, "{method} {path}");
    }

    // Who did it is written down: once for each listener of a message, and for each change.
    let expected = [
        "play_voicemail 201 connection Platform",
        "mark_voicemail 201 connection Platform",
        "delete_voicemail 201 connection Platform",
    ];
    assert_eq!(record(&test, &mut alice).await, expected);
}

/// Such as on a full disk. Another system hears what is not its own, so never without a trace.
#[tokio::test]
async fn a_play_that_cannot_be_written_down_is_not_sent() {
    let (test, mut alice) = office().await;
    let (_, secret) = add(&test, &mut alice, platform()).await;
    person(&test, &secret, "201").await;
    let message = Message::new(1, 5);
    leave(&test, &secret, "201", &message).await;
    let audio = audio_path("201", &message);
    let mut database = crate::people::database(&test).await;
    let away = sqlx::query("ALTER TABLE audit RENAME TO away");
    away.execute(&mut database).await.unwrap();
    let refused = test.call("GET", &audio, &secret, Value::Null).await;
    assert_eq!(refused.refusal(), (500, json!({"code": "internal"})));
    // What was not written down is written down the next time.
    let back = sqlx::query("ALTER TABLE away RENAME TO audit");
    back.execute(&mut database).await.unwrap();
    let whole = test.call("GET", &audio, &secret, Value::Null).await;
    assert_eq!((whole.status, whole.body.len()), (200, RECORDING));
    let record = record(&test, &mut alice).await;
    let plays = record.iter().filter(|it| it.starts_with("play_voicemail"));
    assert_eq!(plays.count(), 1);
}

#[tokio::test]
async fn a_listener_somewhere_else_is_another_listener() {
    let (test, mut alice) = office().await;
    let from_two = json!({
        "name": "Platform",
        "rights": ["people", "messages"],
        "first_number": "200",
        "last_number": "299",
        "networks": ["127.0.0.0/8", "192.0.2.0/24"],
    });
    let (_, secret) = add(&test, &mut alice, from_two).await;
    person(&test, &secret, "201").await;
    let message = Message::new(1, 5);
    leave(&test, &secret, "201", &message).await;

    let audio = audio_path("201", &message);
    for address in [HERE, HERE, "192.0.2.7", "192.0.2.7", "192.0.2.8"] {
        let played = with_headers(&test, "GET", &audio, &bearer(&secret), address).await;
        assert_eq!(played.status, 200, "{address}");
    }
    // The same secret from another address may be in other hands.
    let plays = record(&test, &mut alice).await;
    assert_eq!(plays, ["play_voicemail 201 connection Platform"; 3]);
}

#[tokio::test]
async fn it_hears_only_its_own_people_and_each_only_their_own() {
    let (test, mut alice) = office().await;
    let (_, secret) = add(&test, &mut alice, platform()).await;
    let other = json!({
        "name": "Other",
        "rights": ["people", "messages"],
        "first_number": "300",
        "last_number": "399",
        "networks": ["127.0.0.0/8"],
    });
    let (_, of_other) = add(&test, &mut alice, other).await;
    for (secret, number) in [(&secret, "201"), (&secret, "202"), (&of_other, "301")] {
        person(&test, secret, number).await;
    }
    let (kim, lee, theirs, office) = (
        Message::new(1, 5),
        Message::new(2, 5),
        Message::new(3, 5),
        Message::new(4, 5),
    );
    leave(&test, &secret, "201", &kim).await;
    leave(&test, &secret, "202", &lee).await;
    leave(&test, &of_other, "301", &theirs).await;
    office.put(&test.folder("101"));

    // A colleague's message is not there under one's own number, whatever a page sends as its ID.
    for (method, path) in all_four("201", &lee).into_iter().skip(1) {
        let refused = test.call(method, &path, &secret, Value::Null).await;
        let expected = (404, json!({"code": "message_not_found"}));
        assert_eq!(refused.refusal(), expected, "{method} {path}");
    }
    // Nor does an address that climbs out of its number lead to one.
    let id = &lee.id;
    for odd in [
        format!(
            "{}/../../../202/voicemail/messages/{id}/audio",
            list_path("201")
        ),
        format!(
            "{}/..%2F..%2F..%2F202%2Fvoicemail%2Fmessages%2F{id}/audio",
            list_path("201")
        ),
        format!("{}/%2e%2e/audio", list_path("201")),
        format!("{}/../audio", list_path("201")),
        format!("{EXTENSIONS}/201%2F..%2F202/voicemail/messages/{id}/audio"),
        format!("{EXTENSIONS}/x/voicemail/messages/{id}/audio"),
        format!("{}/{id}x/audio", list_path("202")),
    ] {
        let refused = test.call("GET", &odd, &secret, Value::Null).await;
        assert_eq!(refused.status, 404, "{odd}");
    }
    let untouched = shown(&test, &secret, "202").await;
    assert_eq!(
        (untouched.len(), &untouched[0]["heard"]),
        (1, &json!(false))
    );

    // An extension of the office, of another system, and one that is not there are the same
    // nothing, word for word.
    let mut answers = Vec::new();
    for (number, message) in [("101", &office), ("301", &theirs), ("999", &kim)] {
        for (method, path) in all_four(number, message) {
            let refused = test.call(method, &path, &secret, Value::Null).await;
            let expected = (404, json!({"code": "not_found"}));
            assert_eq!(refused.refusal(), expected, "{method} {path}");
            answers.push(refused.body);
        }
    }
    assert!(answers.iter().all(|answer| answer == &answers[0]));
    assert_eq!(shown(&test, &of_other, "301").await.len(), 1);

    // Nobody else comes in here: no administrator, nobody without a secret, no phone of the
    // person with its own token, no secret together with a session, and no secret from somewhere
    // else.
    let pairing = format!("{EXTENSIONS}/201/pairing");
    let offered = alice.call(&test, "POST", &pairing, Value::Null).await;
    let code = offered.json()["code"].as_str().unwrap().to_owned();
    let phone = test.pair_with(&code).await.json();
    let phone = phone["device_token"].as_str().unwrap();
    let own = test.call("GET", "/api/v1/device/voicemail", phone, Value::Null);
    assert_eq!(own.await.status, 200, "its own way is another");
    for (method, path) in all_four("201", &kim) {
        let signed_in = alice.call(&test, method, &path, Value::Null).await;
        assert_eq!(signed_in.status, 401, "{method} {path}");
        for token in ["", phone] {
            let nobody = test.call(method, &path, token, Value::Null).await;
            assert_eq!(nobody.status, 401, "{method} {path} with {token:?}");
        }
        let header = bearer(&secret);
        let browser = &mut alice.browser;
        let both = browser.send(&test, method, &path, &header, Value::Null);
        let expected = (400, json!({"code": "secret_and_cookie"}));
        assert_eq!(both.await.refusal(), expected, "{method} {path}");
        let elsewhere = with_headers(&test, method, &path, &header, "192.0.2.7").await;
        assert_eq!(elsewhere.status, 401, "{method} {path}");
    }
    // And its secret opens none of the other ways to messages.
    for path in [
        format!("{EXTENSIONS}/201/voicemail"),
        format!("/api/v1/voicemail/{}/audio", kim.id),
        "/api/v1/device/voicemail".to_owned(),
        format!("/api/v1/device/voicemail/{}/audio", kim.id),
    ] {
        let refused = test.call("GET", &path, &secret, Value::Null).await;
        assert_eq!(refused.status, 401, "{path}");
    }
    assert_eq!(shown(&test, &secret, "201").await.len(), 1);
}

#[tokio::test]
async fn the_right_is_given_with_the_connection_or_never() {
    let (test, mut alice) = office().await;
    let callers = json!({
        "name": "Callers",
        "rights": ["people"],
        "first_number": "400",
        "last_number": "499",
        "networks": ["127.0.0.0/8"],
    });
    let (_, secret) = add(&test, &mut alice, callers).await;
    person(&test, &secret, "401").await;
    let message = Message::new(1, 5);
    message.put(&test.folder("401"));

    for (method, path) in all_four("401", &message) {
        let refused = test.call(method, &path, &secret, Value::Null).await;
        let expected = (403, json!({"code": "no_right"}));
        assert_eq!(refused.refusal(), expected, "{method} {path}");
    }
    // It is not told how many there are either.
    assert!(
        listed(&test, &secret, "401")
            .await
            .get("new_messages")
            .is_none()
    );
    // One that reads calls has no people, and so nobody to hear.
    let reads = json!({"name": "Reports", "rights": ["calls"], "networks": ["127.0.0.0/8"]});
    let (_, of_reports) = add(&test, &mut alice, reads).await;
    for (method, path) in all_four("401", &message) {
        let refused = test.call(method, &path, &of_reports, Value::Null).await;
        let expected = (403, json!({"code": "no_right"}));
        assert_eq!(refused.refusal(), expected, "{method} {path}");
    }

    // With this right, a secret that is used from anywhere would be enough to hear what people
    // were told, and neither can be changed later.
    for everybody in [
        json!([]),
        json!(["0.0.0.0/0"]),
        json!(["192.0.2.0/24", "::/0"]),
    ] {
        let rights = json!(["people", "messages"]);
        let from_anywhere = json!({"name": "Open", "rights": rights, "networks": everybody});
        let asked = alice.call(&test, "POST", CONNECTIONS, from_anywhere).await;
        let expected = json!({"code": "messages_need_networks", "field": "networks"});
        assert_eq!(asked.refusal(), (400, expected));
    }
}

#[tokio::test]
async fn whoever_may_get_a_ticket_may_listen_and_nobody_else() {
    let (test, mut alice) = office().await;
    let (id, secret) = add(&test, &mut alice, platform()).await;
    let ask = async |method: &str, path: &str| test.call(method, path, &secret, Value::Null).await;
    let no_page = (409, json!({"code": "no_browser"}));

    // Without a page for its person, an extension has nothing to hear for another system.
    let new = json!({"number": "201", "name": "Kim"});
    assert_eq!(
        test.call("POST", EXTENSIONS, &secret, new).await.status,
        201
    );
    let message = Message::new(1, 5);
    message.put(&test.folder("201"));
    for (method, path) in all_four("201", &message) {
        assert_eq!(
            ask(method, &path).await.refusal(),
            no_page,
            "{method} {path}"
        );
    }
    assert_eq!(ask("PUT", &browser_path("201")).await.status, 200);
    leave(&test, &secret, "201", &message).await;
    assert_eq!(ask("DELETE", &browser_path("201")).await.status, 200);
    assert_eq!(ask("GET", &list_path("201")).await.refusal(), no_page);
    assert_eq!(ask("PUT", &browser_path("201")).await.status, 200);
    assert_eq!(shown(&test, &secret, "201").await.len(), 1);

    // The number goes to somebody else: nothing of the person before is left, and the new one is
    // let in on purpose.
    let new_person = format!("{EXTENSIONS}/201/new-person");
    let lee = json!({"name": "Lee"});
    let came = test.call("POST", &new_person, &secret, lee.clone()).await;
    assert_eq!((came.status, came.json()), (200, json!({"applied": true})));
    assert_eq!(ask("GET", &list_path("201")).await.refusal(), no_page);
    assert_eq!(ask("POST", &ticket_path("201")).await.refusal(), no_page);
    assert_eq!(ask("PUT", &browser_path("201")).await.status, 200);
    assert!(shown(&test, &secret, "201").await.is_empty());
    let gone = ask("GET", &audio_path("201", &message)).await;
    assert_eq!(gone.refusal(), (404, json!({"code": "message_not_found"})));
    assert_eq!(listed(&test, &secret, "201").await["name"], "Lee");
    // It brings new persons only to its own extensions.
    let office = format!("{EXTENSIONS}/101/new-person");
    let refused = test.call("POST", &office, &secret, lee).await;
    assert_eq!(refused.refusal(), (404, json!({"code": "not_found"})));
    let all = alice.call(&test, "GET", EXTENSIONS, Value::Null).await;
    assert_eq!(all.json()[0]["name"], "Reception");
    let expected = ["new_person 201 connection Platform"];
    assert_eq!(record(&test, &mut alice).await, expected);

    // An extension of the office that is handed over comes with its messages, and whoever
    // confirms that is told so.
    let old = Message::new(2, 5);
    old.put(&test.folder("101"));
    let hand_over = format!("{EXTENSIONS}/101/connection");
    let to_it = json!({"connection": id});
    let asked = alice.call(&test, "PUT", &hand_over, to_it.clone()).await;
    let (status, error) = asked.refusal();
    assert_eq!((status, &error["code"]), (403, &json!("confirm_needed")));
    let handed = confirmed(&test, &mut alice, "PUT", &hand_over, &to_it).await;
    assert_eq!(handed.status, 200, "{handed:?}");
    let entries = alice.call(&test, "GET", "/api/v1/audit", Value::Null).await;
    let entries = entries.json();
    let newest = &entries["entries"][0];
    let to = "Platform, where its messages can be heard";
    let changes = json!([{"what": "connection", "from": null, "to": to}]);
    assert_eq!(
        (&newest["action"], &newest["changes"]),
        (&json!("hand_over"), &changes)
    );
    assert_eq!(ask("GET", &list_path("101")).await.refusal(), no_page);
    assert_eq!(ask("PUT", &browser_path("101")).await.status, 200);
    leave(&test, &secret, "101", &old).await;
    // Taken back, it is not there any more.
    let to_nobody = json!({"connection": null});
    let back = alice.call(&test, "PUT", &hand_over, to_nobody).await;
    assert_eq!(back.status, 200);
    for (method, path) in all_four("101", &old) {
        let expected = (404, json!({"code": "not_found"}));
        assert_eq!(
            ask(method, &path).await.refusal(),
            expected,
            "{method} {path}"
        );
    }

    // A secret that somebody else may have ends at once, also for messages.
    let path = format!("{CONNECTIONS}/{id}/secret");
    let stolen = json!({"stolen": true});
    let renewed = confirmed(&test, &mut alice, "POST", &path, &stolen).await;
    let new_secret = renewed.json()["secret"].as_str().unwrap().to_owned();
    assert_eq!(ask("GET", &list_path("201")).await.status, 401);
    assert!(shown(&test, &new_secret, "201").await.is_empty());
    // And a connection that is taken back hears nothing.
    let path = format!("{CONNECTIONS}/{id}");
    assert_eq!(
        alice.call(&test, "DELETE", &path, Value::Null).await.status,
        200
    );
    let list = list_path("201");
    let refused = test.call("GET", &list, &new_secret, Value::Null).await;
    assert_eq!(refused.status, 401);
}

#[tokio::test]
async fn it_brings_only_so_many_new_persons_in_a_day() {
    let (test, mut alice) = office().await;
    let (_, secret) = add(&test, &mut alice, platform()).await;
    person(&test, &secret, "201").await;
    let path = format!("{EXTENSIONS}/201/new-person");
    for n in 0..20 {
        let came = test
            .call("POST", &path, &secret, json!({"name": "Lee"}))
            .await;
        assert_eq!(came.status, 200, "{n}: {came:?}");
    }
    let refused = test
        .call("POST", &path, &secret, json!({"name": "Lee"}))
        .await;
    assert_eq!(refused.error(), "too_many_requests");
    assert_eq!(refused.status, 429);
    assert!(refused.head.contains("retry-after: "), "{}", refused.head);
    // An administrator is not held up by that.
    let own = alice
        .call(&test, "POST", &path, json!({"name": "Sam"}))
        .await;
    assert_eq!(own.status, 200, "{own:?}");
}

#[tokio::test]
async fn listening_costs_no_ticket() {
    let (test, mut alice) = office().await;
    let (_, secret) = add(&test, &mut alice, platform()).await;
    person(&test, &secret, "201").await;
    let list = list_path("201");
    for n in 0..300 {
        let asked = test.call("GET", &list, &secret, Value::Null).await;
        assert_eq!(asked.status, 200, "{n}");
    }
    let refused = test.call("GET", &list, &secret, Value::Null).await;
    assert_eq!(refused.error(), "too_many_requests");
    assert_eq!(refused.status, 429);
    assert!(refused.head.contains("retry-after: "), "{}", refused.head);
    // The pages of its people still become phones, and it still sees its people.
    let tickets = ticket_path("201");
    let ticket = test.call("POST", &tickets, &secret, Value::Null).await;
    assert_eq!(ticket.status, 200);
    let people = test.call("GET", EXTENSIONS, &secret, Value::Null).await;
    assert_eq!(people.status, 200);
}

#[tokio::test]
async fn only_so_many_recordings_are_on_their_way_at_once() {
    let (test, mut alice) = office().await;
    let (_, secret) = add(&test, &mut alice, platform()).await;
    person(&test, &secret, "201").await;
    let message = Message::new(1, 5);
    leave(&test, &secret, "201", &message).await;
    // Long enough that nothing between the server and a listener who does not read can take all
    // of it.
    let sound = test.folder("201").join(format!("{}.wav", message.id));
    fs::write(sound, vec![0; 8 * 1024 * 1024]).unwrap();

    let audio = audio_path("201", &message);
    let request = format!(
        "GET {audio} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n{}\r\n",
        bearer(&secret)
    );
    let mut listeners = Vec::new();
    for _ in 0..10 {
        let mut stream = test.connect().await;
        stream.write_all(request.as_bytes()).await.unwrap();
        // One after the other, so that they do not wait for each other at the door. Each reads
        // its first line and then nothing more.
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            line.push(stream.read_u8().await.unwrap());
        }
        assert!(line.starts_with(b"HTTP/1.1 200"), "{line:?}");
        listeners.push(stream);
    }
    // Each of them is being sent the recording once the server has taken it up.
    until(async || {
        let one_more = exchange(test.connect().await, request.as_bytes()).await;
        one_more.status == 429
    })
    .await;
    let refused = exchange(test.connect().await, request.as_bytes()).await;
    assert_eq!(refused.error(), "too_many_requests");
    // Nothing else of the connection waits for them.
    assert_eq!(shown(&test, &secret, "201").await.len(), 1);
    let tickets = ticket_path("201");
    let ticket = test.call("POST", &tickets, &secret, Value::Null).await;
    assert_eq!(ticket.status, 200);
    // When they stop listening, there is room again.
    let mut held = listeners.pop().unwrap();
    drop(listeners);
    until(async || {
        let part = format!("{}Range: bytes=0-1\r\n", bearer(&secret));
        with_headers(&test, "GET", &audio, &part, HERE).await.status == 206
    })
    .await;

    // One that is being sent goes to its end, also when the message is deleted and the extension
    // is taken back meanwhile.
    let path = message_path("201", &message);
    let deleted = test.call("DELETE", &path, &secret, Value::Null).await;
    assert_eq!(deleted.status, 204);
    let to_nobody = json!({"connection": null});
    let whose = format!("{EXTENSIONS}/201/connection");
    let back = alice.call(&test, "PUT", &whose, to_nobody).await;
    assert_eq!(back.status, 200, "{back:?}");
    let gone = test.call("GET", &audio, &secret, Value::Null).await;
    assert_eq!(gone.status, 404);
    let mut rest = Vec::new();
    held.read_to_end(&mut rest).await.unwrap();
    let head = rest.windows(4).position(|it| it == b"\r\n\r\n").unwrap();
    assert_eq!(rest.len() - head - 4, 8 * 1024 * 1024);
}

/// What it asks about messages has a room of its own, beside what it asks about its people.
#[tokio::test]
async fn only_so_much_is_asked_about_messages_at_once() {
    let (test, mut alice) = office().await;
    let (_, secret) = add(&test, &mut alice, platform()).await;
    person(&test, &secret, "201").await;
    let message = Message::new(1, 5);
    leave(&test, &secret, "201", &message).await;
    // Five that are still arriving.
    let heard = format!("PUT {}", heard_path("201", &message));
    let mut arriving = Vec::new();
    for _ in 0..5 {
        arriving.push(let_in(&test, &heard, &secret, "{}").await);
    }
    let list = list_path("201");
    let refused = test.call("GET", &list, &secret, Value::Null).await;
    assert_eq!(refused.error(), "too_many_requests");
    assert_eq!(refused.status, 429);
    assert!(refused.head.contains("retry-after: 1"), "{refused:?}");
    // The pages of its people still become phones, and it still sees its people.
    let tickets = ticket_path("201");
    let ticket = test.call("POST", &tickets, &secret, Value::Null).await;
    assert_eq!(ticket.status, 200);
    let people = test.call("GET", EXTENSIONS, &secret, Value::Null).await;
    assert_eq!(people.status, 200);
    // Each of the five is answered once it is all there, and then there is room again.
    for request in arriving {
        let answer = finish(request, "{}").await;
        assert!(answer.starts_with("HTTP/1.1 204"), "{answer}");
    }
    assert_eq!(shown(&test, &secret, "201").await[0]["heard"], true);
}
