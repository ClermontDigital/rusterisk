//! Messages from the files of Asterisk to the people they are for, and back.

use std::{fs, time::Duration};

use rusterisk_server::{mail::MailSettings, types::MailAddress, voicemail::VoicemailTiming};
use serde_json::{Value, json};
use tokio::{net::TcpListener, time::sleep};

use crate::{
    sample::{Sample, recording},
    support::{TestServer, ago, until},
};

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

async fn state(test: &TestServer) -> Value {
    let status = test.admin("GET", "/api/v1/status", Value::Null).await;
    status.json()["voicemail"]["state"].clone()
}

/// The lines below the head of the list of mailboxes.
fn boxes(test: &TestServer) -> String {
    let text = test.read("generated/voicemail_boxes.conf");
    text.split_once("[boxes]\n").unwrap().1.to_owned()
}

#[tokio::test]
async fn a_message_is_heard_and_deleted_on_a_phone() {
    let test = TestServer::start().await;
    let token = with_phone(&test).await;
    let mailbox = test.mailbox("101");
    let id = test.leave("101", &Sample::new(ago(60), 1)).await;

    let shown = messages(&test, &token).await;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0]["id"], json!(id));
    assert_eq!(
        shown[0]["from"],
        json!({"number": "61299990000", "name": null})
    );
    let status = test
        .admin("GET", "/api/v1/status", Value::Null)
        .await
        .json();
    assert_eq!(status["mail"], "not_configured");
    assert_eq!(status["voicemail"]["state"], "ready");
    assert_eq!(status["voicemail"]["limit"], 2_000_000_000u64);
    assert!(status["voicemail"]["bytes"].as_u64().unwrap() >= 144_044);

    let message = format!("{LIST}/{id}");
    let audio = test
        .call("GET", &format!("{message}/audio"), &token, Value::Null)
        .await;
    assert_eq!(audio.status, 200);
    assert!(
        audio.head.contains("content-type: audio/wav"),
        "{}",
        audio.head
    );
    assert!(
        audio.head.contains("content-length: 144044"),
        "{}",
        audio.head
    );
    assert!(
        audio.head.contains("cache-control: no-store"),
        "{}",
        audio.head
    );
    // Playing it is not enough.
    assert_eq!(messages(&test, &token).await[0]["heard"], false);
    let heard = test
        .call("PUT", &format!("{message}/heard"), &token, Value::Null)
        .await;
    assert_eq!(heard.status, 204);
    assert_eq!(messages(&test, &token).await[0]["heard"], true);
    let old = test.asterisk.folder(&mailbox, "Old").join("msg0000.wav");
    until(async || old.exists()).await;
    assert_eq!(fs::read(&old).unwrap(), recording(9));
    // It is still the same message.
    let shown = messages(&test, &token).await;
    assert_eq!(
        (&shown[0]["id"], &shown[0]["heard"]),
        (&json!(id), &json!(true))
    );

    let deleted = test.call("DELETE", &message, &token, Value::Null).await;
    assert_eq!(deleted.status, 204);
    assert!(messages(&test, &token).await.is_empty());
    until(async || !old.exists()).await;
    assert_eq!(
        record(&test).await,
        [
            "play_voicemail device",
            "mark_voicemail device",
            "delete_voicemail device"
        ]
    );
}

/// Asterisk goes by positions while someone listens, so a change would hit another message.
#[tokio::test]
async fn nothing_is_changed_while_someone_listens() {
    let test = TestServer::start().await;
    let token = with_phone(&test).await;
    let mailbox = test.mailbox("101");
    let id = test.leave("101", &Sample::new(ago(60), 1)).await;
    test.asterisk
        .shared
        .listening
        .lock()
        .unwrap()
        .push(mailbox.clone());
    let deleted = test
        .call("DELETE", &format!("{LIST}/{id}"), &token, Value::Null)
        .await;
    assert_eq!(deleted.status, 204);
    // For the person, it is gone.
    assert!(messages(&test, &token).await.is_empty());
    until(async || test.asterisk.count("CoreShowChannels") > 0).await;
    sleep(Duration::from_millis(100)).await;
    assert_eq!(test.asterisk.count("VoicemailRemove"), 0);
    let file = test.asterisk.folder(&mailbox, "INBOX").join("msg0000.txt");
    assert!(file.exists());

    test.asterisk.shared.listening.lock().unwrap().clear();
    let device = test.create_device("101").await;
    let fields = [
        ("Mailbox", mailbox.as_str()),
        ("Reason", "listened"),
        ("Endpoint", device.as_str()),
    ];
    test.asterisk.event("MailboxChanged", &fields);
    until(async || !file.exists()).await;
    until(async || {
        record(&test)
            .await
            .contains(&"listen_voicemail device".to_owned())
    })
    .await;
}

#[tokio::test]
async fn what_someone_wants_is_done_when_asterisk_is_back() {
    let mut test = TestServer::start().await;
    let token = with_phone(&test).await;
    let mailbox = test.mailbox("101");
    let id = test.leave("101", &Sample::new(ago(60), 1)).await;
    test.asterisk.stop().await;
    test.until_status("unreachable", false).await;
    let heard = test
        .call("PUT", &format!("{LIST}/{id}/heard"), &token, Value::Null)
        .await;
    assert_eq!(heard.status, 204);
    assert_eq!(messages(&test, &token).await[0]["heard"], true);
    // Nor is it forgotten when this service starts again.
    test.stop().await;
    test.start_again().await;
    assert_eq!(messages(&test, &token).await[0]["heard"], true);
    test.asterisk.start();
    let old = test.asterisk.folder(&mailbox, "Old").join("msg0000.txt");
    until(async || old.exists()).await;
}

/// A volume that is gone, and one that nobody may read.
#[tokio::test]
async fn trouble_with_the_messages_is_no_trouble_for_the_phones() {
    let test = TestServer::with(|config| {
        config.timing.voicemail = VoicemailTiming {
            look_every: Duration::from_millis(20),
            pause: Duration::from_millis(1),
        };
    })
    .await;
    let token = with_phone(&test).await;
    let id = test.leave("101", &Sample::new(ago(60), 1)).await;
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
        test.until_status("connected", false).await;
        // Nobody can know that the message is gone, so it stays in the list.
        assert_eq!(messages(&test, &token).await[0]["id"], json!(id), "{name}");
        if name == "gone" {
            let heard = format!("{LIST}/{id}/heard");
            let heard = test.call("PUT", &heard, &token, Value::Null).await;
            assert_eq!(heard.status, 204);
            sleep(Duration::from_millis(100)).await;
            // Asterisk would try, and on a disk that hangs it would hold up everything else that
            // this service asks for, such as a reload to remove a phone.
            assert_eq!(test.asterisk.count("VoicemailMove"), 0);
        }
        if name == "empty" {
            fs::remove_dir(&volume).unwrap();
        }
        fs::rename(&away, &volume).unwrap();
        until(async || state(&test).await == "ready").await;
        assert_eq!(messages(&test, &token).await[0]["id"], json!(id), "{name}");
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
    let status = test.admin("GET", "/api/v1/status", Value::Null).await;
    assert_eq!(status.json()["mail"], "failing");
}

/// When there is no space left, the status says so, and everything else carries on.
#[tokio::test]
async fn a_full_disk() {
    let test = TestServer::with(|config| {
        config.voicemail.free_to_record = u64::MAX;
        config.voicemail.free_to_move = u64::MAX;
    })
    .await;
    let token = with_phone(&test).await;
    let id = test.leave("101", &Sample::new(ago(60), 1)).await;
    until(async || state(&test).await == "full").await;
    let heard = test
        .call("PUT", &format!("{LIST}/{id}/heard"), &token, Value::Null)
        .await;
    assert_eq!(heard.status, 204);
    let audio = test
        .call("GET", &format!("{LIST}/{id}/audio"), &token, Value::Null)
        .await;
    assert_eq!(audio.status, 200);
    sleep(Duration::from_millis(100)).await;
    // Asterisk would lose the message, because it cannot copy it.
    assert_eq!(test.asterisk.count("VoicemailMove"), 0);
    assert_eq!(test.create("102").await["applied"], true);
}

#[tokio::test]
async fn the_dialplan_learns_of_every_setting() {
    let test = TestServer::start().await;
    test.create("101").await;
    let mailbox = test.mailbox("101");
    assert_eq!(boxes(&test), format!("{mailbox}=-\n"));
    let path = "/api/v1/extensions/101/voicemail";
    let voicemail = format!("voicemail={mailbox}\n");
    for on in [false, true] {
        let changed = test.admin("PATCH", path, json!({"on": on})).await;
        assert!(changed.applied());
        let directory = test.read("generated/directory.conf");
        assert_eq!(directory.contains(&voicemail), on, "{directory}");
        // Older messages can be heard even so.
        assert_eq!(boxes(&test), format!("{mailbox}=-\n"));
    }

    let path = "/api/v1/extensions/101/new-person";
    let changed = test.admin("POST", path, json!({"name": "Alex"})).await;
    assert!(changed.applied());
    let new = test.mailbox("101");
    assert_ne!(new, mailbox);
    assert_eq!(boxes(&test), format!("{new}=-\n"));
    assert_eq!(
        test.read("generated/voicemail_erase"),
        format!("{mailbox}\n")
    );
    assert!(!test.read("generated/directory.conf").contains(&mailbox));
}

/// Before the update that brought voicemail, this service was allowed less.
#[tokio::test]
async fn an_asterisk_that_was_not_restarted_learns_of_the_new_rights() {
    let mut test = TestServer::start().await;
    let token = with_phone(&test).await;
    test.stop().await;
    test.asterisk.stop().await;
    let users = test.path("generated/manager_users.conf");
    let new = fs::read_to_string(&users).unwrap();
    let old = new.replace("write=config,reporting,user", "write=config");
    assert_ne!(new, old);
    fs::write(&users, old).unwrap();
    test.asterisk.start();

    test.start_again().await;
    test.until_status("connected", false).await;
    assert_eq!(fs::read_to_string(&users).unwrap(), new);
    let mailbox = test.mailbox("101");
    let id = test.leave("101", &Sample::new(ago(60), 1)).await;
    let heard = test
        .call("PUT", &format!("{LIST}/{id}/heard"), &token, Value::Null)
        .await;
    assert_eq!(heard.status, 204);
    let old = test.asterisk.folder(&mailbox, "Old").join("msg0000.txt");
    until(async || old.exists()).await;
}

/// Anyone who calls can choose these. Asterisk writes them into the file as they are.
#[tokio::test]
async fn a_caller_can_put_nothing_into_the_list_or_the_files() {
    let test = TestServer::start().await;
    let token = with_phone(&test).await;
    let mailbox = test.mailbox("101");
    let names = [
        "directory.conf",
        "pjsip_devices.conf",
        "voicemail_boxes.conf",
    ];
    let read = || names.map(|name| test.read(&format!("generated/{name}")));
    let before = read();
    let hostile = [
        "\"evil\" <102>",
        "\"<script>evil</script>\" <+61412345678>",
        "evil\nmsg_id=1-evil",
        "x\n[evil]\norigtime=1",
        "\"evil\u{1b}[2J\" <x>",
        "../../evil",
        "${SHELL(evil)}",
        "x\r\nBcc: evil@office.example",
    ];
    for (counter, callerid) in (1u32..).zip(hostile) {
        let sample = Sample {
            callerid: callerid.into(),
            ..Sample::new(ago(600) + u64::from(counter), counter)
        };
        test.asterisk.leave(&mailbox, &sample);
    }
    // When this one is there, all of the others have been looked at.
    test.leave("101", &Sample::new(ago(60), 99)).await;
    let shown = messages(&test, &token).await;
    assert!(shown.len() > 1);
    let numbers = [
        Value::Null,
        json!("102"),
        json!("+61412345678"),
        json!("61299990000"),
    ];
    for message in &shown {
        assert_eq!(message["from"]["name"], Value::Null);
        assert!(numbers.contains(&message["from"]["number"]), "{message}");
        assert!(!message.to_string().contains("evil"), "{message}");
    }
    assert_eq!(read(), before);
}
