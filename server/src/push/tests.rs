//! Pushes from end to end, to servers that stand in for Apple and Google.

use std::{
    net::SocketAddr,
    sync::{Arc, atomic::AtomicBool},
};

use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    task::JoinSet,
    time::timeout,
};

use super::{
    fake::{APPLE, APPLE_SANDBOX, Fakes, GOOGLE, GOOGLE_TOKENS, Reply, apple_says},
    *,
};
// `fake_ami` leaves the samples in mailboxes.
use crate::{config::Config, server::Server, test_log::capture, voicemail::sample};

const CALL: &str = "5f0c1d1e-8a39-4b56-9d1c-0123456789ab";
const APPLE_TOKEN: &str = "00fc13adff785122b4ad28809a3420982341241421348097878e577c991de8f0";
const GOOGLE_TOKEN: &str = "fSecretToken:APA91b-Secret_Token";

/// Fast, and still long enough for a busy machine where something is waited for.
fn quick() -> PushTiming {
    PushTiming {
        apple_answer: Duration::from_millis(300),
        google_answer: Duration::from_millis(300),
        reconnect: Duration::from_millis(10),
        google_again: Duration::from_millis(50),
        check_again: Duration::from_millis(50),
        ..PushTiming::default()
    }
}

/// For tests in which nothing should have to wait.
fn patient() -> PushTiming {
    PushTiming {
        apple_answer: Duration::from_secs(15),
        google_answer: Duration::from_secs(15),
        ..quick()
    }
}

/// The real timings, in a tenth of the time.
fn real_but_faster() -> PushTiming {
    let real = PushTiming::default();
    PushTiming {
        useful: real.useful / 10,
        apple_answer: real.apple_answer / 10,
        google_answer: real.google_answer / 10,
        reconnect: real.reconnect / 10,
        google_again: real.google_again / 10,
        check_again: real.check_again / 10,
    }
}

fn apple_phone() -> PushTarget {
    PushTarget::parse("apns", APPLE_TOKEN, "production").unwrap()
}

fn google_phone() -> PushTarget {
    PushTarget::parse("fcm", GOOGLE_TOKEN, "production").unwrap()
}

fn call() -> CallId {
    CallId::parse(CALL).unwrap()
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

/// Wakes a phone that has not been woken before.
async fn wake(pusher: &Pusher, target: &PushTarget) -> Option<Dead> {
    let device = DeviceUsername::generate();
    pusher.wake(&device, target, &call(), soon(), || true).await
}

#[tokio::test]
async fn a_push_through_apple_is_as_documented() {
    let fakes = Fakes::start().await;
    let pusher = Pusher::new(&fakes.settings, patient(), fakes.network());
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    assert_eq!(wake(&pusher, &apple_phone()).await, None);
    assert_eq!(pusher.apple(), PushState::Ready);

    let received = fakes.host(APPLE).all();
    assert_eq!(received.len(), 1);
    let push = &received[0];
    assert_eq!(push.path, format!("/3/device/{APPLE_TOKEN}"));
    assert_eq!(push.header("apns-topic"), "com.example.phone.voip");
    assert_eq!(push.header("apns-push-type"), "voip");
    assert_eq!(push.header("apns-priority"), "10");
    let expires: u64 = push.header("apns-expiration").parse().unwrap();
    assert!((now + 18..=now + 40).contains(&expires));
    // Nothing about the caller, and nothing else.
    assert_eq!(push.json(), json!({"call_id": CALL}));

    // A phone with a development version of the app.
    let sandbox = PushTarget::parse("apns", APPLE_TOKEN, "sandbox").unwrap();
    wake(&pusher, &sandbox).await;
    assert_eq!(fakes.host(APPLE_SANDBOX).count(), 1);
    assert_eq!(fakes.host(APPLE).count(), 1);
}

#[tokio::test]
async fn a_push_through_google_is_as_documented() {
    let fakes = Fakes::start().await;
    let pusher = Pusher::new(&fakes.settings, patient(), fakes.network());
    assert_eq!(wake(&pusher, &google_phone()).await, None);
    assert_eq!(pusher.google(), PushState::Ready);

    let received = fakes.host(GOOGLE).all();
    assert_eq!(received.len(), 1);
    let push = &received[0];
    assert_eq!(push.path, "/v1/projects/example-phones/messages:send");
    assert_eq!(push.header("content-type"), "application/json");
    let mut message = push.json();
    let ttl = message["message"]["android"]["ttl"].take();
    let ttl = ttl.as_str().unwrap().strip_suffix('s').unwrap();
    assert!((1..=20).contains(&ttl.parse::<u64>().unwrap()));
    let expected = json!({"message": {
        "token": GOOGLE_TOKEN,
        "data": {"call_id": CALL},
        "android": {"priority": "HIGH", "ttl": null},
    }});
    assert_eq!(message, expected);
}

#[tokio::test]
async fn ten_phones_share_one_connection_and_one_token() {
    let fakes = Fakes::start().await;
    let pusher = Pusher::new(&fakes.settings, patient(), fakes.network());
    let pusher = Arc::new(pusher);
    for _ in 0..2 {
        let mut pushes = JoinSet::new();
        for target in [apple_phone(), google_phone()] {
            for _ in 0..10 {
                let (pusher, target) = (pusher.clone(), target.clone());
                pushes.spawn(async move { wake(&pusher, &target).await });
            }
        }
        pushes.join_all().await;
    }
    for (host, requests) in [(APPLE, 20), (GOOGLE, 20), (GOOGLE_TOKENS, 1)] {
        assert_eq!(fakes.host(host).count(), requests, "{host}");
        assert_eq!(fakes.host(host).connections(), 1, "{host}");
    }
    let received = fakes.host(APPLE).all();
    let first = received[0].header("authorization");
    assert!(received.iter().all(|r| r.header("authorization") == first));
}

#[tokio::test]
async fn dead_tokens_are_reported_and_working_ones_are_not() {
    let fakes = Fakes::start().await;
    let pusher = Pusher::new(&fakes.settings, patient(), fakes.network());
    let dead = json!({"reason": "Unregistered", "timestamp": 1_800_000_000_123_u64});
    let since = std::time::UNIX_EPOCH + Duration::from_millis(1_800_000_000_123);
    let apple = fakes.host(APPLE);
    apple.next([
        Reply::Answer(410, dead.to_string()),
        apple_says(400, "BadDeviceToken"),
        apple_says(400, "BadTopic"),
    ]);
    let answers = [
        Some(Dead { since: Some(since) }),
        Some(Dead { since: None }),
        None,
    ];
    for expected in answers {
        assert_eq!(wake(&pusher, &apple_phone()).await, expected);
    }
    // The last one is a mistake in the settings, not a dead phone. None was tried again.
    assert_eq!(pusher.apple(), PushState::Failing);
    assert_eq!(apple.count(), 3);

    let fcm = "type.googleapis.com/google.firebase.fcm.v1.FcmError";
    let details = json!([{"@type": fcm, "errorCode": "UNREGISTERED"}]);
    let gone = json!({"error": {"code": 404, "details": details}});
    let google = fakes.host(GOOGLE);
    google.next([
        Reply::Answer(404, gone.to_string()),
        Reply::Answer(404, "not here".into()),
    ]);
    for expected in [Some(Dead { since: None }), None] {
        assert_eq!(wake(&pusher, &google_phone()).await, expected);
    }
    assert_eq!(google.count(), 2);
}

#[tokio::test]
async fn a_push_is_tried_again_once() {
    let fakes = Fakes::start().await;
    let pusher = Pusher::new(&fakes.settings, quick(), fakes.network());
    let busy = || Reply::Answer(503, String::new());
    for (host, target, reply, tries_again) in [
        (APPLE, apple_phone(), Reply::HangUp, true),
        (APPLE, apple_phone(), Reply::Silence, true),
        (APPLE, apple_phone(), apple_says(503, "Shutdown"), true),
        // Apple wants to be left alone for a quarter of an hour.
        (
            APPLE,
            apple_phone(),
            apple_says(503, "ServiceUnavailable"),
            false,
        ),
        (GOOGLE, google_phone(), Reply::HangUp, true),
        (GOOGLE, google_phone(), Reply::Silence, true),
        (GOOGLE, google_phone(), busy(), true),
        // Google wants a minute.
        (
            GOOGLE,
            google_phone(),
            Reply::Answer(429, String::new()),
            false,
        ),
        (GOOGLE_TOKENS, google_phone(), busy(), true),
    ] {
        let state = || match host {
            APPLE => pusher.apple(),
            _ => pusher.google(),
        };
        let fake = fakes.host(host);
        // So that the next push needs a new one.
        if let Provider::Configured { sender, .. } = &pusher.google {
            sender.forget_access().await;
        }
        let before = fake.count();
        fake.next([reply.clone()]);
        wake(&pusher, &target).await;
        assert_eq!(fake.count() - before, if tries_again { 2 } else { 1 });
        let expected = if tries_again {
            PushState::Ready
        } else {
            PushState::Failing
        };
        assert_eq!(state(), expected);
        if tries_again {
            if let Provider::Configured { sender, .. } = &pusher.google {
                sender.forget_access().await;
            }
            // Never a third time.
            let before = fake.count();
            fake.next([reply.clone(), reply]);
            wake(&pusher, &target).await;
            assert_eq!(fake.count() - before, 2);
            assert_eq!(state(), PushState::Failing);
        }
    }
}

/// One phone could otherwise make it look as if no phone can be woken.
#[tokio::test]
async fn a_phone_with_another_app_says_nothing_about_the_others() {
    let fakes = Fakes::start().await;
    let pusher = Pusher::new(&fakes.settings, quick(), fakes.network());
    let google_says = |status, code: &str| {
        let fcm = "type.googleapis.com/google.firebase.fcm.v1.FcmError";
        let details = json!([{"@type": fcm, "errorCode": code}]);
        Reply::Answer(status, json!({"error": {"details": details}}).to_string())
    };
    let states = || (pusher.apple(), pusher.google());
    for expected in [PushState::Ready, PushState::Failing] {
        for (host, target, reply) in [
            (
                APPLE,
                apple_phone(),
                apple_says(400, "DeviceTokenNotForTopic"),
            ),
            (APPLE, apple_phone(), apple_says(429, "TooManyRequests")),
            (
                GOOGLE,
                google_phone(),
                google_says(403, "SENDER_ID_MISMATCH"),
            ),
            (
                GOOGLE,
                google_phone(),
                google_says(401, "THIRD_PARTY_AUTH_ERROR"),
            ),
        ] {
            let fake = fakes.host(host);
            let before = fake.count();
            fake.next([reply]);
            // The token is kept, because a wrong setting would look the same.
            assert_eq!(wake(&pusher, &target).await, None);
            assert_eq!(fake.count(), before + 1);
            assert_eq!(states(), (expected, expected));
        }
        // It does not make trouble that everyone has go away either.
        fakes.host(APPLE).next([apple_says(400, "BadTopic")]);
        fakes.host(GOOGLE).next([Reply::Answer(403, String::new())]);
        wake(&pusher, &apple_phone()).await;
        wake(&pusher, &google_phone()).await;
    }
}

/// With the pause that Google wants after the full wait for its answer, the call would be over.
#[tokio::test]
async fn there_is_time_for_a_second_attempt_after_silence() {
    for (host, target) in [
        (APPLE, apple_phone()),
        (GOOGLE, google_phone()),
        (GOOGLE_TOKENS, google_phone()),
    ] {
        let fakes = Fakes::start().await;
        let pusher = Pusher::new(&fakes.settings, real_but_faster(), fakes.network());
        let fake = fakes.host(host);
        fake.next([Reply::Silence]);
        let device = DeviceUsername::generate();
        let until = Instant::now() + pusher.useful();
        pusher.wake(&device, &target, &call(), until, || true).await;
        assert_eq!(fake.count(), 2, "{host}");
        assert_eq!(fake.connections(), 2, "{host}: the old one is dead");
        assert_eq!(pusher.apple(), PushState::Ready);
        assert_eq!(pusher.google(), PushState::Ready);
    }
}

#[tokio::test]
async fn nothing_is_sent_when_it_is_too_late() {
    let fakes = Fakes::start().await;
    let pusher = Pusher::new(&fakes.settings, quick(), fakes.network());
    let apple = fakes.host(APPLE);
    let device = DeviceUsername::generate();
    let target = apple_phone();
    let (now, call) = (Instant::now(), call());
    pusher.wake(&device, &target, &call, now, || true).await;
    pusher.wake(&device, &target, &call, soon(), || false).await;
    assert_eq!(apple.count(), 0);
    assert_eq!(pusher.apple(), PushState::Ready);
    // The caller hangs up before the second attempt.
    apple.next([Reply::HangUp]);
    let rings = AtomicBool::new(true);
    let once = || rings.swap(false, Ordering::Relaxed);
    pusher.wake(&device, &target, &call, soon(), once).await;
    assert_eq!(apple.count(), 1);
    // The second attempt would come after the end, or after the end of time.
    let started = Instant::now();
    for (count, wait) in [
        (1, "retry-after: 60"),
        (2, "retry-after: 18446744073709551615"),
    ] {
        let google = fakes.host(GOOGLE);
        google.next([Reply::With(503, wait, String::new())]);
        wake(&pusher, &google_phone()).await;
        assert_eq!(google.count(), count);
    }
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// The phones of one call ask for the same access token. They must not wait for each other's
/// failures, one after the other.
#[tokio::test]
async fn phones_do_not_queue_for_an_answer_that_does_not_come() {
    let fakes = Fakes::start().await;
    let timing = PushTiming {
        reconnect: Duration::from_secs(60),
        ..quick()
    };
    let pusher = Pusher::new(&fakes.settings, timing, fakes.network());
    let pusher = Arc::new(pusher);
    fakes.host(GOOGLE_TOKENS).next(vec![Reply::Silence; 20]);
    let started = Instant::now();
    let mut pushes = JoinSet::new();
    for _ in 0..20 {
        let pusher = pusher.clone();
        pushes.spawn(async move { wake(&pusher, &google_phone()).await });
    }
    pushes.join_all().await;
    // One after the other would take 20 times 0.3 seconds.
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn a_phone_gets_ten_pushes_a_minute() {
    let fakes = Fakes::start().await;
    let pusher = Pusher::new(&fakes.settings, quick(), fakes.network());
    let (device, target) = (DeviceUsername::generate(), apple_phone());
    // A second attempt counts as well.
    fakes.host(APPLE).next([apple_says(503, "Shutdown")]);
    let (logged, guard) = capture(tracing::Level::INFO);
    for _ in 0..20 {
        pusher
            .wake(&device, &target, &call(), soon(), || true)
            .await;
    }
    drop(guard);
    assert_eq!(fakes.host(APPLE).count(), 10);
    // Someone who calls again and again does not fill the log.
    let log = logged.text();
    assert_eq!(log.matches("was not woken again").count(), 1, "{log}");
    // Another phone is not affected.
    wake(&pusher, &target).await;
    assert_eq!(fakes.host(APPLE).count(), 11);
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let fakes = Fakes::start().await;
    let pusher = Pusher::new(&fakes.settings, quick(), fakes.network());
    for status in [301, 302, 307, 308] {
        let to_sandbox = "location: https://api.sandbox.push.apple.com/3/device/1";
        let reply = Reply::With(status, to_sandbox, String::new());
        fakes.host(APPLE).next([reply]);
        wake(&pusher, &apple_phone()).await;
        assert_eq!(pusher.apple(), PushState::Failing);
        let reply = Reply::With(
            status,
            "location: https://fcm.googleapis.com/",
            String::new(),
        );
        fakes.host(GOOGLE_TOKENS).next([reply]);
        wake(&pusher, &google_phone()).await;
    }
    assert_eq!(fakes.host(APPLE).count(), 4);
    assert_eq!(fakes.host(GOOGLE_TOKENS).count(), 4);
    assert_eq!(fakes.host(APPLE_SANDBOX).count(), 0);
    assert_eq!(fakes.host(GOOGLE).count(), 0);
}

#[tokio::test]
async fn an_impostor_gets_nothing() {
    let fakes = Fakes::start().await;
    for network in [
        // A certificate for another name, and one from an authority that nobody knows.
        fakes.network_with_impostor(APPLE, GOOGLE),
        fakes.network_with_real_trust(),
    ] {
        let pusher = Pusher::new(&fakes.settings, quick(), network);
        assert_eq!(wake(&pusher, &apple_phone()).await, None);
        assert_eq!(pusher.apple(), PushState::Failing);
    }
    assert!(fakes.host(GOOGLE).connections() > 0);
    assert!(fakes.host(APPLE).connections() > 0);
    for host in [APPLE, GOOGLE] {
        assert_eq!(fakes.host(host).count(), 0, "{host}");
    }
}

#[tokio::test]
async fn a_token_of_ours_that_is_refused_is_renewed_with_care() {
    let fakes = Fakes::start().await;
    // Long enough for a busy machine to do what comes before the second half.
    let again = Duration::from_secs(1);
    let timing = PushTiming {
        google_again: again,
        ..quick()
    };
    let pusher = Pusher::new(&fakes.settings, timing, fakes.network());
    let apple = fakes.host(APPLE);
    // It is new, so another one would not help, and Apple does not want many.
    apple.next([apple_says(403, "ExpiredProviderToken")]);
    wake(&pusher, &apple_phone()).await;
    assert_eq!(apple.count(), 1);
    assert_eq!(pusher.apple(), PushState::Failing);

    let google = fakes.host(GOOGLE);
    let refused = || Reply::Answer(401, String::new());
    google.next([refused()]);
    wake(&pusher, &google_phone()).await;
    assert_eq!(google.count(), 1);
    // The refused one is not used again. After a while, a new one is asked for at once.
    wake(&pusher, &google_phone()).await;
    assert_eq!(pusher.google(), PushState::Ready);
    sleep(again).await;
    google.next([refused()]);
    wake(&pusher, &google_phone()).await;
    assert_eq!(google.count(), 4);
    assert_eq!(fakes.host(GOOGLE_TOKENS).count(), 3);
    assert_eq!(pusher.google(), PushState::Ready);
}

#[tokio::test]
async fn a_key_that_google_refuses_is_found_before_the_first_call() {
    let fakes = Fakes::start().await;
    let pusher = Pusher::new(&fakes.settings, quick(), fakes.network());
    let pusher = Arc::new(pusher);
    let refusal = json!({"error": "invalid_grant"}).to_string();
    let tokens = fakes.host(GOOGLE_TOKENS);
    tokens.next([Reply::Answer(400, refusal), Reply::HangUp]);
    let checking = pusher.clone();
    let check = tokio::spawn(async move { checking.check().await });
    while pusher.google() != PushState::Failing {
        sleep(Duration::from_millis(1)).await;
    }
    // It works in the end, and then the first push needs no new token.
    check.await.unwrap();
    assert_eq!(pusher.google(), PushState::Ready);
    assert_eq!(tokens.count(), 3);
    wake(&pusher, &google_phone()).await;
    assert_eq!(tokens.count(), 3);
    assert_eq!(fakes.host(GOOGLE).count(), 1);
}

#[tokio::test]
async fn wrong_settings_are_reported_and_send_nothing() {
    let fakes = Fakes::start().await;
    let good = &fakes.settings;
    let none = PushSettings::default();
    let pusher = Pusher::new(&none, quick(), fakes.network());
    assert_eq!(pusher.apple(), PushState::NotConfigured);
    assert_eq!(pusher.google(), PushState::NotConfigured);
    pusher.check().await;
    wake(&pusher, &apple_phone()).await;
    wake(&pusher, &google_phone()).await;

    let secret = "SECRET-PASTED-HERE";
    std::fs::write(fakes.path("other"), secret).unwrap();
    // Whoever opens it waits for someone who writes to it.
    let pipe = std::process::Command::new("mkfifo")
        .arg(fakes.path("pipe"))
        .status();
    assert!(pipe.unwrap().success());
    // A key of the wrong kind.
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap();
    std::fs::write(fakes.path("other.p8"), key.serialize_pem()).unwrap();
    let account = std::fs::read_to_string(fakes.path("google.json")).unwrap();
    let mut other = 0;
    let mut account_with = |field: &str, value: &str| {
        let mut account: serde_json::Value = serde_json::from_str(&account).unwrap();
        account[field] = value.into();
        other += 1;
        let path = fakes.path(&format!("{other}.json"));
        std::fs::write(&path, account.to_string()).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let file = |name| Some(fakes.path(name).to_str().unwrap().to_owned());
    type Change<'a> = Box<dyn FnOnce(&mut PushSettings) + 'a>;
    let changes: Vec<(&str, Change)> = vec![
        (APNS_KEY_FILE, Box::new(|s| s.apns_key_file = None)),
        (
            APNS_KEY_FILE,
            Box::new(|s| s.apns_key_file = Some(secret.into())),
        ),
        (APNS_KEY_FILE, Box::new(|s| s.apns_key_file = file("other"))),
        (
            APNS_KEY_FILE,
            Box::new(|s| s.apns_key_file = file("other.p8")),
        ),
        (APNS_KEY_FILE, Box::new(|s| s.apns_key_file = file(""))),
        (APNS_KEY_FILE, Box::new(|s| s.apns_key_file = file("pipe"))),
        (APNS_KEY_ID, Box::new(|s| s.apns_key_id = None)),
        (
            APNS_KEY_ID,
            Box::new(|s| s.apns_key_id = Some(secret.into())),
        ),
        (APNS_TEAM_ID, Box::new(|s| s.apns_team_id = None)),
        (
            APNS_TEAM_ID,
            Box::new(|s| s.apns_team_id = Some("abc\"\n1234".into())),
        ),
        (APNS_APP_ID, Box::new(|s| s.apns_app_id = None)),
        (
            APNS_APP_ID,
            Box::new(|s| s.apns_app_id = Some("com.example.phone.voip".into())),
        ),
        (
            APNS_APP_ID,
            Box::new(|s| s.apns_app_id = Some("a\r\nb: c".into())),
        ),
        (
            FCM_KEY_FILE,
            Box::new(|s| s.fcm_key_file = Some(secret.into())),
        ),
        (FCM_KEY_FILE, Box::new(|s| s.fcm_key_file = file("other"))),
        (FCM_KEY_FILE, Box::new(|s| s.fcm_key_file = file("pipe"))),
        (
            FCM_KEY_FILE,
            Box::new(|s| s.fcm_key_file = file("apple.p8")),
        ),
        (FCM_KEY_FILE, {
            let path = account_with("project_id", "../../other");
            Box::new(|s| s.fcm_key_file = Some(path))
        }),
        (FCM_KEY_FILE, {
            let path = account_with("private_key", secret);
            Box::new(|s| s.fcm_key_file = Some(path))
        }),
        (FCM_KEY_FILE, {
            let path = account_with("type", "authorized_user");
            Box::new(|s| s.fcm_key_file = Some(path))
        }),
    ];
    for (name, change) in changes {
        let mut settings = good.clone();
        change(&mut settings);
        let (logged, _guard) = capture(tracing::Level::INFO);
        let pusher = Pusher::new(&settings, quick(), fakes.network());
        let log = logged.text();
        assert!(log.contains(name), "{name}: {log}");
        assert!(!log.contains(secret), "{log}");
        assert_eq!(log.lines().count(), 1, "{log}");
        let states = (pusher.apple(), pusher.google());
        let is_apple = name != FCM_KEY_FILE;
        let expected = match (is_apple, settings.fcm_key_file.is_some()) {
            (true, _) => (PushState::Failing, PushState::Ready),
            (false, _) => (PushState::Ready, PushState::Failing),
        };
        assert_eq!(states, expected, "{name}");
        let target = if is_apple {
            apple_phone()
        } else {
            google_phone()
        };
        assert_eq!(wake(&pusher, &target).await, None);
    }
    for host in [APPLE, GOOGLE, GOOGLE_TOKENS] {
        assert_eq!(fakes.host(host).connections(), 0, "{host}");
    }
}

/// Programs that make keys do not agree on what is optional in the file.
#[tokio::test]
async fn a_key_works_however_it_was_written() {
    let fakes = Fakes::start().await;
    let written = std::fs::read(fakes.path("apple.p8")).unwrap();
    let written = key_in_pem(&written).unwrap();
    let id_of_curve: &[u8] = &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
    let head = &written[3..27];
    assert!(head.ends_with(id_of_curve));
    let private = &written[36..68];
    let public = &written[written.len() - 65..];
    let wrap = |tag: u8, parts: &[&[u8]]| {
        let inside = parts.concat();
        let mut whole = vec![tag];
        if inside.len() > 127 {
            whole.push(0x81);
        }
        whole.push(u8::try_from(inside.len()).unwrap());
        [whole, inside].concat()
    };
    let version: &[u8] = &[0x02, 0x01, 0x01];
    let private = wrap(0x04, &[private]);
    let curve = wrap(0xa0, &[id_of_curve]);
    let public = wrap(0xa1, &[&wrap(0x03, &[&[0], public])]);
    for key in [
        wrap(0x30, &[version, &private, &curve, &public]),
        wrap(0x30, &[version, &private, &public]),
        wrap(0x30, &[version, &private, &curve]),
        wrap(0x30, &[version, &private]),
    ] {
        let key = wrap(0x30, &[head, &wrap(0x04, &[&key])]);
        let text = base64::engine::general_purpose::STANDARD.encode(key);
        let label = "PRIVATE KEY";
        // Files from Apple do not end with a new line.
        let text = format!("-----BEGIN {label}-----\n{text}\n-----END {label}-----");
        std::fs::write(fakes.path("other.p8"), text).unwrap();
        let mut settings = fakes.settings.clone();
        settings.apns_key_file = Some(fakes.path("other.p8").to_str().unwrap().into());
        let pusher = Pusher::new(&settings, patient(), fakes.network());
        wake(&pusher, &apple_phone()).await;
        assert_eq!(pusher.apple(), PushState::Ready);
    }
    assert_eq!(fakes.host(APPLE).count(), 4);
}

/// Not even with the most talkative setting, and not by the libraries either.
#[tokio::test]
async fn no_secret_is_logged() {
    let fakes = Fakes::start().await;
    let (logged, _guard) = capture(tracing::Level::TRACE);
    let pusher = Pusher::new(&fakes.settings, quick(), fakes.network());
    let forged = json!({"reason": format!("{APPLE_TOKEN} {CALL}")}).to_string();
    fakes.host(APPLE).next([
        Reply::HangUp,
        Reply::Answer(400, forged.clone()),
        Reply::Answer(410, forged.clone()),
    ]);
    fakes.host(GOOGLE).next([
        Reply::HangUp,
        Reply::Answer(400, forged.clone()),
        Reply::Answer(403, forged),
    ]);
    for _ in 0..3 {
        wake(&pusher, &apple_phone()).await;
        wake(&pusher, &google_phone()).await;
    }
    let log = logged.text();
    assert!(log.contains("a phone was not woken"));
    assert!(log.contains(" h2::"), "the libraries say something too");
    let bearer = {
        let received = fakes.host(APPLE).all();
        received[0].header("authorization")["bearer ".len()..].to_owned()
    };
    for secret in [APPLE_TOKEN, GOOGLE_TOKEN, CALL, "fake-access-", &bearer] {
        let line = log.lines().find(|line| line.contains(secret));
        assert_eq!(line, None);
    }
}

/// The same stand-in for Asterisk that the tests of the whole service use.
#[path = "../../tests/http/fake_ami.rs"]
#[allow(dead_code)]
mod fake_ami;

async fn http(addr: SocketAddr, token: &str, request: &str, body: &serde_json::Value) -> String {
    let body = body.to_string();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "{request} HTTP/1.1\r\nHost: test\r\nConnection: close\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 2"), "{request}: {answer}");
    body.to_owned()
}

async fn until(condition: impl AsyncFn() -> bool) {
    let wait = async {
        while !condition().await {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(Duration::from_secs(20), wait).await.unwrap();
}

/// The whole service, with stand-ins for Asterisk, Apple and Google.
struct Site {
    dir: tempfile::TempDir,
    asterisk: fake_ami::FakeAmi,
    server: Server,
    admin: String,
}

struct Phone {
    username: String,
    token: String,
}

impl Site {
    async fn start(fakes: &Fakes) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut asterisk = fake_ami::FakeAmi::stopped(dir.path().join("generated"));
        let mut config = Config {
            data_dir: dir.path().join("data"),
            generated_dir: dir.path().join("generated"),
            ami_addr: asterisk.addr.to_string(),
            listen: SocketAddr::from(([127, 0, 0, 1], 0)),
            ws_url: Some("wss://pbx.example/ws".into()),
            push: fakes.settings.clone(),
            ..Config::default()
        };
        config.timing.push = patient();
        config.timing.ami.retry_first = Duration::from_millis(10);
        config.timing.apply.retry_first = Duration::from_millis(10);
        let server = Server::start_on(config, fakes.network()).await.unwrap();
        asterisk.start();
        let admin = std::fs::read_to_string(dir.path().join("data/admin-token")).unwrap();
        let site = Self {
            dir,
            asterisk,
            server,
            admin: admin.trim().to_owned(),
        };
        until(async || site.status().await["asterisk"] == "connected").await;
        for number in ["101", "102"] {
            let new = json!({"number": number, "name": "Reception"});
            site.ask("POST /api/v1/extensions", &new).await;
        }
        site
    }

    async fn ask(&self, request: &str, body: &serde_json::Value) -> serde_json::Value {
        let answer = http(self.server.addr(), &self.admin, request, body).await;
        serde_json::from_str(&answer).unwrap()
    }

    async fn status(&self) -> serde_json::Value {
        self.ask("GET /api/v1/status", &serde_json::Value::Null)
            .await
    }

    async fn pair(&self, number: &str) -> Phone {
        let offer = format!("POST /api/v1/extensions/{number}/pairing");
        let offer = self.ask(&offer, &serde_json::Value::Null).await;
        let pair = json!({"code": offer["code"], "device_name": "Phone", "platform": "ios"});
        let paired = self.ask("POST /api/v1/pair", &pair).await;
        let text = |value: &serde_json::Value| value.as_str().unwrap().to_owned();
        Phone {
            username: text(&paired["sip"]["username"]),
            token: text(&paired["device_token"]),
        }
    }

    async fn send_token(&self, phone: &Phone, provider: &str, token: &str) {
        let push = json!({"provider": provider, "token": token, "environment": "production"});
        let request = "PUT /api/v1/device/push";
        http(self.server.addr(), &phone.token, request, &push).await;
    }

    fn ring(&self, call: &str, extension: &str) {
        let fields = [("CallID", call), ("Extension", extension)];
        self.asterisk.event("WakePhones", &fields);
    }

    /// Whether the dialplan waits for this phone to wake.
    fn is_waited_for(&self, phone: &Phone) -> bool {
        let directory = self.dir.path().join("generated/directory.conf");
        let directory = std::fs::read_to_string(directory).unwrap_or_default();
        let section = format!("[{}]\n", phone.username);
        let (_, section) = directory.split_once(&section).unwrap_or_default();
        let mut section = section.lines().take_while(|line| !line.starts_with('['));
        section.any(|line| line == "wake=yes")
    }

    async fn stop(self) {
        timeout(Duration::from_secs(20), self.server.shutdown())
            .await
            .unwrap();
    }
}

/// From the event of the dialplan to the servers of Apple and Google.
#[tokio::test]
async fn a_call_wakes_the_phones_of_its_extension() {
    let fakes = Fakes::start().await;
    let site = Site::start(&fakes).await;
    assert_eq!(
        site.status().await["push"],
        json!({"apns": "ready", "fcm": "ready"})
    );
    let other = APPLE_TOKEN.replace('0', "1");
    let phone = site.pair("101").await;
    site.send_token(&phone, "apns", APPLE_TOKEN).await;
    site.send_token(&site.pair("101").await, "fcm", GOOGLE_TOKEN)
        .await;
    site.send_token(&site.pair("102").await, "apns", &other)
        .await;

    let (apple, google) = (fakes.host(APPLE), fakes.host(GOOGLE));
    let dead = json!({"reason": "Unregistered", "timestamp": 4_000_000_000_000_u64});
    apple.next([Reply::Answer(410, dead.to_string())]);
    site.ring(CALL, "101");
    until(async || apple.count() == 1 && google.count() == 1).await;
    assert_eq!(apple.all()[0].json(), json!({"call_id": CALL}));
    // The dead token is forgotten.
    until(async || !site.is_waited_for(&phone)).await;

    // The same call again is no news, and the dead token is not used any more.
    site.ring(CALL, "101");
    site.ring(&CALL.replace('5', "6"), "101");
    until(async || google.count() == 2).await;
    site.ring(&CALL.replace('5', "7"), "102");
    until(async || apple.count() == 2).await;
    assert_eq!(google.count(), 2);
    let received = apple.all();
    assert_eq!(received[1].path, format!("/3/device/{other}"));
    site.stop().await;
}

/// It waits only for phones that a push can wake, and rings the others at once.
#[tokio::test]
async fn the_dialplan_is_told_which_phones_to_wait_for() {
    let mut fakes = Fakes::start().await;
    // The files are written before anyone knows that this does not work.
    fakes.settings.fcm_key_file = Some("/nowhere".into());
    assert!(fakes.settings.reach().fcm);
    let site = Site::start(&fakes).await;
    let (first, second) = (site.pair("101").await, site.pair("102").await);
    let android = site.pair("102").await;
    let reloads = site.asterisk.count("Reload");
    let waited_for = async |phones: [bool; 3]| {
        until(async || [&first, &second, &android].map(|p| site.is_waited_for(p)) == phones).await;
    };
    waited_for([false, false, false]).await;
    site.send_token(&first, "apns", APPLE_TOKEN).await;
    waited_for([true, false, false]).await;
    // The server has no key for this one.
    site.send_token(&android, "fcm", GOOGLE_TOKEN).await;
    // The same telephone, paired again, whichever way it writes its token.
    let again = APPLE_TOKEN.to_ascii_uppercase();
    site.send_token(&second, "apns", &again).await;
    waited_for([false, true, false]).await;

    // Trouble with Apple may be over at the next call.
    let apple = fakes.host(APPLE);
    apple.next([apple_says(403, "InvalidProviderToken")]);
    site.ring(CALL, "102");
    until(async || site.status().await["push"]["apns"] == "failing").await;
    site.send_token(&first, "apns", &APPLE_TOKEN.replace('0', "1"))
        .await;
    waited_for([true, true, false]).await;

    // The phone is answered even when the file cannot be written, which is made up for later.
    let generated = site.dir.path().join("generated");
    let away = site.dir.path().join("away");
    std::fs::rename(&generated, &away).unwrap();
    site.send_token(&first, "fcm", GOOGLE_TOKEN).await;
    std::fs::rename(&away, &generated).unwrap();
    waited_for([false, true, false]).await;

    apple.next([apple_says(410, "Unregistered")]);
    site.ring(&CALL.replace('5', "6"), "102");
    waited_for([false, false, false]).await;
    // Asterisk reads the directory on every call, so it was never told to read anything. The one
    // time that something could not be written, it was, to be sure.
    assert!(site.asterisk.count("Reload") <= reloads + 1);
    site.stop().await;
}

#[tokio::test]
async fn only_settings_that_can_work_make_the_dialplan_wait() {
    let fakes = Fakes::start().await;
    let reach = |settings: &PushSettings| {
        let pusher = Pusher::new(settings, quick(), fakes.network());
        (pusher.reach().covers("apns"), pusher.reach().covers("fcm"))
    };
    assert_eq!(reach(&fakes.settings), (true, true));
    assert_eq!(reach(&PushSettings::default()), (false, false));
    // Wrong ones count as none: they stay wrong until the next start.
    let mut settings = fakes.settings.clone();
    settings.apns_team_id = None;
    settings.fcm_key_file = Some("/nowhere".into());
    assert_eq!(reach(&settings), (false, false));

    let pusher = Pusher::new(&fakes.settings, quick(), fakes.network());
    fakes.host(APPLE).next([apple_says(400, "BadTopic")]);
    wake(&pusher, &apple_phone()).await;
    assert_eq!(pusher.apple(), PushState::Failing);
    assert!(pusher.reach().apns);
}
