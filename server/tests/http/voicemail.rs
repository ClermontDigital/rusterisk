//! Messages from the files of the call engine to the people they are for, and what these want back
//! to the engine.

use std::fs;

use link::Order;
use rusterisk_server::{mail::MailSettings, types::MailAddress};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::support::{Message, RECORDING, TestServer, until};

const LIST: &str = "/api/v1/device/voicemail";

/// Has the extension 101 with a mobile phone, whose token it returns.
async fn with_phone(test: &TestServer) -> String {
    test.create("101").await;
    with_phone_of(test, "101").await
}

async fn with_phone_of(test: &TestServer, number: &str) -> String {
    let phone = test.pair(number).await;
    phone["device_token"].as_str().unwrap().to_owned()
}

async fn messages(test: &TestServer, token: &str) -> Vec<Value> {
    let list = test.call("GET", LIST, token, Value::Null).await;
    assert_eq!(list.status, 200, "{list:?}");
    list.json()["messages"].as_array().unwrap().clone()
}

/// The actions in the audit record that are about messages, oldest first, and who did them.
async fn record(test: &TestServer) -> Vec<String> {
    let record = test.admin("GET", "/api/v1/audit", Value::Null).await.json();
    let entries = record["entries"].as_array().unwrap().iter().rev();
    let shown = entries.map(|entry| {
        let kind = entry["who"]["kind"].as_str().unwrap();
        format!("{} {kind}", entry["action"].as_str().unwrap())
    });
    shown.filter(|entry| entry.contains("voicemail")).collect()
}

async fn status(test: &TestServer) -> Value {
    let status = test.admin("GET", "/api/v1/status", Value::Null).await;
    status.json()
}

async fn state(test: &TestServer) -> Value {
    status(test).await["voicemail"]["state"].clone()
}

/// Marks a message as heard, and says what the answer is.
async fn mark(test: &TestServer, token: &str, message: &Message) -> u16 {
    let path = format!("{LIST}/{}/heard", message.id);
    test.call("PUT", &path, token, Value::Null).await.status
}

#[tokio::test]
async fn a_message_is_heard_and_deleted_on_a_phone() {
    let mut test = TestServer::start().await;
    let token = with_phone(&test).await;
    let message = Message::new(1, 5);
    test.leave("101", &message).await;

    let shown = messages(&test, &token).await;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0]["id"], json!(message.id));
    let from = json!({"number": "0299990000", "name": null});
    assert_eq!(shown[0]["from"], from);
    let status = status(&test).await;
    assert_eq!(status["mail"], "not_configured");
    assert_eq!(status["voicemail"]["state"], "ready");
    assert_eq!(status["voicemail"]["limit"], 2_000_000_000u64);
    let bytes = usize::try_from(status["voicemail"]["bytes"].as_u64().unwrap());
    assert!(bytes.unwrap() > RECORDING);

    let path = format!("{LIST}/{}", message.id);
    let play = format!("{path}/audio");
    let audio = test.call("GET", &play, &token, Value::Null).await;
    assert_eq!(audio.status, 200);
    for header in [
        "content-type: audio/wav",
        "cache-control: no-store",
        &format!("content-length: {RECORDING}"),
    ] {
        assert!(audio.head.contains(header), "{}", audio.head);
    }
    // Playing it is not enough.
    assert_eq!(messages(&test, &token).await[0]["heard"], false);
    assert_eq!(mark(&test, &token, &message).await, 204);
    assert_eq!(messages(&test, &token).await[0]["heard"], true);
    // The engine hears of it a moment later. A message that is deleted before that is only deleted.
    until(async || !test.engine.changes().is_empty()).await;
    // Nor is it forgotten when this service starts again.
    test.stop().await;
    test.start_again().await;
    assert_eq!(messages(&test, &token).await[0]["heard"], true);

    let deleted = test.call("DELETE", &path, &token, Value::Null).await;
    assert_eq!(deleted.status, 204);
    assert!(messages(&test, &token).await.is_empty());
    let gone = test.call("GET", &play, &token, Value::Null).await;
    assert_eq!(gone.status, 404);
    // Another one shows that the files have been looked at since.
    test.leave("101", &Message::new(2, 1)).await;
    assert_eq!(messages(&test, &token).await.len(), 1);
    // Only the engine changes files, and it has heard of both.
    let sheet = test.folder("101").join(format!("{}.json", message.id));
    until(async || !sheet.exists()).await;
    let changes = test.engine.changes();
    assert!(
        matches!(changes.first(), Some(Order::MarkHeard { .. })),
        "{changes:?}"
    );
    assert!(
        matches!(changes.last(), Some(Order::DeleteMessage { .. })),
        "{changes:?}"
    );
    let expected = ["play", "mark", "delete"].map(|what| format!("{what}_voicemail device"));
    assert_eq!(record(&test).await, expected);
}

/// The engine is the one that has the files, whatever this service has asked for.
#[tokio::test]
async fn what_has_happened_to_the_files_is_seen() {
    let test = TestServer::start().await;
    let token = with_phone(&test).await;
    let mut heard = Message::new(1, 5);
    let deleted = Message::new(2, 4);
    for message in [&heard, &deleted] {
        test.leave("101", message).await;
    }
    let folder = test.folder("101");
    heard.sheet["heard"] = json!(true);
    heard.write_sheet(&folder);
    for kind in ["json", "wav"] {
        fs::remove_file(folder.join(format!("{}.{kind}", deleted.id))).unwrap();
    }
    until(async || {
        let shown = messages(&test, &token).await;
        shown.len() == 1 && shown[0]["heard"] == true
    })
    .await;
    // Nobody has done that here.
    assert!(record(&test).await.is_empty());
}

/// It is from before it could, or cannot use its folder.
#[tokio::test]
async fn an_engine_that_takes_no_messages_is_asked_later() {
    let test = TestServer::start().await;
    let token = with_phone(&test).await;
    let message = Message::new(1, 5);
    test.leave("101", &message).await;
    test.engine.takes_messages(false);
    until(async || state(&test).await == "off").await;
    // Settings can be made even so, and what is there can be heard and marked.
    let path = "/api/v1/extensions/101/voicemail";
    let change = json!({"mail_to": "sam@office.example"});
    assert!(test.admin("PATCH", path, change).await.applied());
    assert_eq!(mark(&test, &token, &message).await, 204);
    assert_eq!(messages(&test, &token).await[0]["heard"], true);
    assert_eq!(test.engine.changes(), []);

    test.engine.takes_messages(true);
    until(async || !test.engine.changes().is_empty()).await;
    assert_eq!(state(&test).await, "ready");
}

/// What the person wants holds here at once, and in the files as soon as the engine can do it.
#[tokio::test]
async fn a_message_that_the_engine_cannot_delete_yet_is_gone_for_the_person() {
    let test = TestServer::start().await;
    let token = with_phone(&test).await;
    let message = Message::new(1, 5);
    test.leave("101", &message).await;
    test.engine.keeps_messages(true);
    let path = format!("{LIST}/{}", message.id);
    let deleted = test.call("DELETE", &path, &token, Value::Null).await;
    assert_eq!(deleted.status, 204);
    // It is asked again and again.
    until(async || test.engine.changes().len() > 2).await;
    let sheet = test.folder("101").join(format!("{}.json", message.id));
    assert!(sheet.exists());
    assert!(messages(&test, &token).await.is_empty());

    test.engine.keeps_messages(false);
    until(async || !sheet.exists()).await;
    assert!(messages(&test, &token).await.is_empty());
}

/// A volume that is gone, and one that is empty.
#[tokio::test]
async fn trouble_with_the_messages_is_no_trouble_for_the_phones() {
    let test = TestServer::start().await;
    let token = with_phone(&test).await;
    let message = Message::new(1, 5);
    test.leave("101", &message).await;
    until(async || state(&test).await == "ready").await;
    let (volume, away) = (test.path("voicemail"), test.path("away"));
    for (number, name) in [("102", "gone"), ("103", "empty")] {
        fs::rename(&volume, &away).unwrap();
        if name == "empty" {
            // Such as when another volume is mounted by mistake.
            fs::create_dir(&volume).unwrap();
        }
        until(async || state(&test).await == "unreadable").await;
        assert_eq!(test.create(number).await["applied"], true, "{name}");
        // Nobody can know that the message is gone, so it stays in the list.
        let shown = messages(&test, &token).await;
        assert_eq!(shown[0]["id"], json!(message.id), "{name}");
        assert_eq!(mark(&test, &token, &message).await, 204);
        if name == "empty" {
            fs::remove_dir(&volume).unwrap();
        }
        fs::rename(&away, &volume).unwrap();
        until(async || state(&test).await == "ready").await;
        let shown = messages(&test, &token).await;
        assert_eq!(shown[0]["id"], json!(message.id), "{name}");
        assert_eq!(shown[0]["heard"], true, "{name}");
    }
}

/// Both from the first moment on. The mail server takes the connection and never says a word.
#[tokio::test]
async fn neither_a_missing_volume_nor_a_silent_mail_server_holds_anything_up() {
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let test = TestServer::with(|config| {
        config.voicemail.dir = config.data_dir.join("not-mounted");
        config.url = "https://pbx.example".parse().ok();
        config.mail = MailSettings {
            is_wanted: true,
            server: format!("127.0.0.1:{port}").parse().ok(),
            from: MailAddress::parse("voicemail@office.example").ok(),
            ..MailSettings::default()
        };
    })
    .await;
    test.create("101").await;
    let settings = "/api/v1/extensions/101/voicemail";
    let change = json!({"mail_to": "sam@office.example"});
    assert!(test.admin("PATCH", settings, change).await.applied());

    let test_mail = format!("{settings}/test-mail");
    let mut mail = std::pin::pin!(test.admin("POST", &test_mail, Value::Null));
    let others = async {
        let (connection, _) = silent.accept().await.unwrap();
        assert_eq!(test.create("102").await["applied"], true);
        let token = with_phone_of(&test, "102").await;
        assert!(messages(&test, &token).await.is_empty());
        assert_eq!(state(&test).await, "unreadable");
        connection
    };
    let connection = tokio::select! {
        answer = &mut mail => panic!("nobody has taken the mail, and yet: {answer:?}"),
        connection = others => connection,
    };
    drop(connection);
    let answer = mail.await;
    assert_eq!(
        (answer.status, answer.error().as_str()),
        (502, "mail_failed")
    );
    assert_eq!(status(&test).await["mail"], "failing");
}

/// When there is no space left, the status says so, and everything else carries on.
#[tokio::test]
async fn a_full_disk() {
    let test = TestServer::with(|config| config.voicemail.free_to_record = u64::MAX).await;
    let token = with_phone(&test).await;
    let message = Message::new(1, 5);
    test.leave("101", &message).await;
    until(async || state(&test).await == "full").await;
    assert_eq!(mark(&test, &token, &message).await, 204);
    let play = format!("{LIST}/{}/audio", message.id);
    let audio = test.call("GET", &play, &token, Value::Null).await;
    assert_eq!(audio.status, 200);
    assert_eq!(test.create("102").await["applied"], true);
}

#[tokio::test]
async fn the_engine_learns_of_every_setting() {
    let test = TestServer::start().await;
    let token = with_phone(&test).await;
    let message = Message::new(1, 5);
    test.leave("101", &message).await;
    let (folder, before) = (test.folder("101"), test.extension("101").unwrap());
    let path = "/api/v1/extensions/101/voicemail";
    assert!(before.takes_messages);
    for is_on in [false, true] {
        let changed = test.admin("PATCH", path, json!({"on": is_on})).await;
        assert!(changed.applied());
        let extension = test.extension("101").unwrap();
        assert_eq!(extension.takes_messages, is_on);
        assert_eq!(extension.id, before.id);
        // Older messages can be heard even so.
        assert_eq!(messages(&test, &token).await.len(), 1);
    }

    // So that the files are looked at before the engine has deleted them.
    test.engine.keeps_messages(true);
    let new_person = "/api/v1/extensions/101/new-person";
    let changed = test
        .admin("POST", new_person, json!({"name": "Alex"}))
        .await;
    assert!(changed.applied());
    let after = test.extension("101").unwrap();
    // Nothing that is kept for the ID of the one before is found for the new one.
    assert_ne!(after.id, before.id);
    assert!(after.takes_messages);
    assert_eq!(after.name.as_str(), "Alex");
    // The desk phone stays, and whoever has left takes the app along.
    assert_eq!(after.devices, before.devices[..1]);
    assert_eq!(after.devices[0].kind, ::types::DeviceKind::Desk);
    // The files stay until the engine deletes them, but nobody finds the message any more.
    assert!(folder.join(format!("{}.wav", message.id)).exists());
    let shown = test.admin("GET", path, Value::Null).await.json();
    assert_eq!(shown["messages"], json!([]));
    test.engine.keeps_messages(false);
    until(async || !folder.exists()).await;
}

/// Anyone who calls can choose the number that is shown.
#[tokio::test]
async fn a_caller_can_put_nothing_into_the_list_or_the_site() {
    let test = TestServer::start().await;
    let token = with_phone(&test).await;
    let before = test.engine.site();
    let hostile = [
        "\"evil\" <102>",
        "<script>evil</script>",
        "evil\nheard=true",
        "x\n[evil]",
        "evil\u{1b}[2J",
        "../../evil",
        "${SHELL(evil)}",
        "x\r\nBcc: evil@office.example",
        "evil' OR '1'='1",
    ];
    for (n, number) in (1..).zip(hostile) {
        let mut message = Message::new(n, 5);
        message.sheet["number"] = json!(number);
        test.leave("101", &message).await;
    }
    let shown = messages(&test, &token).await;
    assert_eq!(shown.len(), hostile.len());
    for message in &shown {
        let from = json!({"number": null, "name": null});
        assert_eq!(message["from"], from, "{message}");
        assert!(!message.to_string().contains("evil"), "{message}");
    }
    assert_eq!(test.engine.site(), before);
}
