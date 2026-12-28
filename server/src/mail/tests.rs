use std::fs;

use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::time::timeout;

use super::{
    fake::{FakeServer, Mood, Received, USER},
    *,
};
use crate::{
    db::{Caller, Owner, VoicemailChange, Wanted},
    engine::{InUse, Told},
    test_log::capture,
    types::DisplayName,
    voicemail::office::{Office, Sample, ago, message_id, number, recording, until},
};

const SAM: &str = "sam@office.example";
const ALEX: &str = "alex@office.example";

const QUICK: MailTiming = MailTiming {
    look_every: Duration::from_millis(10),
    connect: Duration::from_secs(1),
    send: Duration::from_secs(1),
    send_now: Duration::from_secs(1),
    try_again: Duration::from_millis(10),
};

struct Site {
    office: Office,
    server: FakeServer,
    mailer: Arc<Mailer>,
    extension: ExtensionId,
}

fn url() -> SiteUrl {
    "https://pbx.example".parse().unwrap()
}

impl Site {
    async fn new(server: FakeServer) -> Self {
        Self::with(server, QUICK).await
    }

    /// The extension 101 has mail about messages sent to Sam. Nothing is running yet.
    async fn with(server: FakeServer, timing: MailTiming) -> Self {
        let office = Office::new().await;
        let (extension, _) = office.add("101").await;
        office.mail_to("101", SAM, VoicemailChange::default()).await;
        let mailer = Arc::new(Mailer::new(
            &server.settings(),
            Some(&url()),
            TimeZone::UTC,
            office.db.clone(),
            office.voicemail.clone(),
            office.mail.clone(),
            timing,
        ));
        Self {
            office,
            server,
            mailer,
            extension,
        }
    }

    fn run(&self) {
        self.run_for(Receivers::Everyone);
    }

    fn run_for(&self, receivers: Receivers) {
        self.office.keep();
        tokio::spawn(self.mailer.clone().run(receivers));
    }

    fn leave(&self, n: u32) {
        let sample = Sample::new(ago(600) + u64::from(n), n);
        self.office.leave(self.extension, &sample);
        self.office.voicemail.look_soon();
    }

    /// What the API does.
    async fn change(&self, change: VoicemailChange) {
        let (by, number) = (Caller::admin(), number("101"));
        let changed = self.office.db.change_voicemail(&by, &number, &change);
        changed.await.unwrap();
        self.mailer.look_soon();
    }

    /// The mails that would still go out if there were time enough.
    async fn due(&self) -> Vec<DueMail> {
        let soon = SystemTime::now() + 2 * QUICK.send;
        let due = self.office.db.due_mails(soon, self.mailer.patience());
        due.await.unwrap()
    }

    async fn until_received(&self, count: usize) -> Vec<Received> {
        until(|| async {
            let received = self.server.received();
            (received.len() >= count).then_some(received)
        })
        .await
    }

    async fn until_state(&self, state: MailState) {
        until(|| async { (self.mailer.state() == state).then_some(()) }).await;
    }

    /// Long enough for mails that should not come.
    async fn wait_in_vain(&self) {
        sleep(Duration::from_millis(200)).await;
    }

    async fn opens(&self, key: &str) -> bool {
        let key = SecretHash::of(key);
        self.office.db.linked_message(&key, false).await.is_ok()
    }
}

#[tokio::test]
async fn a_message_is_mailed_once() {
    let site = Site::new(FakeServer::start().await).await;
    site.run();
    site.leave(1);
    let mail = site.until_received(1).await.remove(0);
    assert_eq!(mail.from, "voicemail@office.example");
    assert_eq!(mail.to, [SAM]);
    let password = fs::read_to_string(site.server.file("password")).unwrap();
    let user = (USER.to_owned(), password.trim_end().to_owned());
    assert_eq!(mail.user, Some(user));
    assert_eq!(
        mail.header("Subject"),
        "Voicemail for Reception (101) from 0299990000"
    );
    assert_eq!(mail.header("To"), SAM);
    assert_eq!(mail.header("Auto-Submitted"), "auto-generated");
    assert!(mail.header("Message-ID").ends_with("@office.example>"));
    assert!(!mail.header("Date").is_empty());
    assert!(mail.text.contains("Length: 0:02\r\n"));
    // The link in it works, and only for this message.
    let key = mail.key("key").unwrap();
    assert!(site.opens(&key).await);
    assert_eq!(site.server.heard_in_the_clear(), 0);
    assert_eq!(site.mailer.state(), MailState::Ready);

    site.wait_in_vain().await;
    assert_eq!(site.server.received().len(), 1);
}

#[tokio::test]
async fn a_server_that_starts_with_tls() {
    let server = FakeServer::with(Encryption::Tls, "localhost").await;
    let site = Site::new(server).await;
    site.run();
    site.leave(1);
    site.until_received(1).await;
}

#[tokio::test]
async fn the_recording_can_be_in_the_mail() {
    let site = Site::new(FakeServer::start().await).await;
    site.change(VoicemailChange {
        mail_recording: Some(true),
        mail_link: Some(false),
        ..VoicemailChange::default()
    })
    .await;
    site.run();
    site.leave(1);
    let mail = site.until_received(1).await.remove(0);
    assert_eq!(mail.key("key"), None);
    assert!(mail.text.contains("Content-Type: audio/wav\r\n"));
    let (_, file) = mail.text.split_once("filename=\"voicemail-101-").unwrap();
    let (_, file) = file.split_once("\r\n\r\n").unwrap();
    let (file, _) = file.split_once("\r\n--").unwrap();
    let file = STANDARD.decode(file.replace("\r\n", "")).unwrap();
    assert!(file == recording(2));
}

/// The mail is worth more than what is attached to it.
#[tokio::test]
async fn a_recording_that_cannot_be_read_is_left_out() {
    let site = Site::new(FakeServer::start().await).await;
    let change = VoicemailChange {
        mail_recording: Some(true),
        ..VoicemailChange::default()
    };
    site.change(change).await;
    let sample = Sample::new(ago(60), 1);
    site.office.leave(site.extension, &sample);
    let folder = site.office.folder(site.extension);
    fs::remove_file(folder.join(format!("{}.wav", sample.id))).unwrap();
    site.run();
    let mail = site.until_received(1).await.remove(0);
    assert!(!mail.text.contains("audio/wav"));
    assert!(mail.key("key").is_some());
}

/// So is one that is too large for a mail.
#[tokio::test]
async fn a_recording_that_is_too_large_is_left_out() {
    let site = Site::new(FakeServer::start().await).await;
    let change = VoicemailChange {
        mail_recording: Some(true),
        ..VoicemailChange::default()
    };
    site.change(change).await;
    let sample = Sample::new(ago(60), 1);
    site.office.leave(site.extension, &sample);
    let folder = site.office.folder(site.extension);
    let file = folder.join(format!("{}.wav", sample.id));
    let file = fs::OpenOptions::new().write(true).open(file).unwrap();
    file.set_len(LARGEST_RECORDING + 1).unwrap();
    site.run();
    let mail = site.until_received(1).await.remove(0);
    assert!(!mail.text.contains("audio/wav"));
    assert!(mail.key("key").is_some());
    // And nobody has tried to send it first.
    assert_eq!(site.server.connections(), 1);
}

/// Nothing that a caller sends gets into a mail, except for digits and a plus.
#[tokio::test]
async fn callers_cannot_write_into_a_mail() {
    let site = Site::new(FakeServer::start().await).await;
    let numbers = [
        "101",
        "eve@other.example",
        "101\r\nBcc: eve@other.example",
        "+61\u{202e}299990000",
        "https://evil.example",
        "<script>",
    ];
    for (n, number) in (1..).zip(numbers) {
        let sample = Sample {
            number: Some(number),
            ..Sample::new(ago(60) + u64::from(n), n)
        };
        site.office.leave(site.extension, &sample);
    }
    site.run();
    for mail in site.until_received(numbers.len()).await {
        assert_eq!(mail.to, [SAM]);
        let from = mail
            .header("Subject")
            .strip_prefix("Voicemail for Reception (101) from ");
        assert!(matches!(from, Some("101" | "a hidden number")), "{from:?}");
        for word in ["evil", "eve@", "Bcc", "script"] {
            assert!(!mail.text.contains(word), "{word}");
        }
    }
}

/// The name of an extension can have any letters. A mail header cannot.
#[tokio::test]
async fn names_are_encoded() {
    let site = Site::new(FakeServer::start().await).await;
    let (by, name) = (Caller::admin(), DisplayName::parse("Zoë Müller").unwrap());
    let db = &site.office.db;
    db.rename_extension(&by, &number("101"), &name)
        .await
        .unwrap();
    site.run();
    site.leave(1);
    let mail = site.until_received(1).await.remove(0);
    assert!(mail.text.is_ascii());
    assert!(mail.header("Subject").contains("=?utf-8?"));
}

/// A server that hangs is a normal case. Messages and the record do not notice.
#[tokio::test]
async fn a_mail_server_that_never_answers() {
    let server = FakeServer::start().await;
    server.is(Mood::Silent);
    let site = Site::new(server).await;
    site.run();
    site.leave(1);
    site.until_state(MailState::Failing).await;
    // While the next try hangs, a new message is there as quickly as always.
    site.leave(2);
    until(|| async { (site.office.messages("101").await.len() == 2).then_some(()) }).await;

    site.server.is(Mood::Good);
    site.until_received(2).await;
    site.until_state(MailState::Ready).await;
    until(|| async { site.due().await.is_empty().then_some(()) }).await;
}

/// The mail may have arrived each time. And whatever is wrong with this one, others get through.
#[tokio::test]
async fn a_mail_without_an_answer_holds_up_no_other_and_ends() {
    let server = FakeServer::start().await;
    server.is(Mood::SilentAbout("from 0411111111"));
    let site = Site::new(server).await;
    site.run();
    let hopeless = Sample {
        number: Some("0411111111"),
        ..Sample::new(ago(60), 1)
    };
    site.office.leave(site.extension, &hopeless);
    site.office.voicemail.look_soon();
    site.until_received(1).await;
    // It hangs now, and will do so for a second.
    site.leave(2);
    let received = site.until_received(2).await;
    let good = "Voicemail for Reception (101) from 0299990000";
    assert_eq!(received[1].header("Subject"), good);

    let times = usize::try_from(TIMEOUTS).unwrap();
    site.until_received(1 + times).await;
    until(|| async { site.due().await.is_empty().then_some(()) }).await;
    site.wait_in_vain().await;
    let subjects = site.server.subjects();
    assert_eq!(subjects.len(), 1 + times, "{subjects:?}");
    assert_eq!(subjects.iter().filter(|s| *s == good).count(), 1);
}

/// It may be the recording that the mail server looks into for too long.
#[tokio::test]
async fn after_no_answer_the_recording_stays_at_home() {
    let server = FakeServer::start().await;
    server.is(Mood::SilentAtTheEnd);
    let site = Site::new(server).await;
    let change = VoicemailChange {
        mail_recording: Some(true),
        ..VoicemailChange::default()
    };
    site.change(change).await;
    site.run();
    site.leave(1);
    let received = site.until_received(2).await;
    let has_recording = |mail: &Received| mail.text.contains("Content-Type: audio/wav");
    assert!(has_recording(&received[0]) && !has_recording(&received[1]));
    // Whichever of them arrived, the link in the newest one works.
    assert!(site.opens(&received[1].key("key").unwrap()).await);
}

/// It was chosen, and before it goes out, someone deletes the message.
#[tokio::test]
async fn a_mail_that_was_cancelled_is_not_sent() {
    let site = Site::new(FakeServer::start().await).await;
    site.office.keep();
    site.leave(1);
    let mail = until(|| async { site.due().await.pop() }).await;
    let left = || site.mailer.messages.left(site.extension, Instant::now());
    let job = site.mailer.choose(vec![mail]).unwrap();
    assert_eq!(left(), PER_EXTENSION - 1);
    let by = Caller::admin();
    site.office
        .db
        .want(&by, Owner::Everyone, &message_id(1), Wanted::Delete)
        .await
        .unwrap();
    let outcome = site.mailer.send(job).await;
    assert_eq!(outcome, Outcome::Gone);
    assert_eq!(site.server.connections(), 0);
    // It is no mail of this hour.
    assert_eq!(left(), PER_EXTENSION);
}

/// A mail that the server refuses is no mail of this hour either. One that it took before the
/// connection ended is: it may have arrived.
#[tokio::test]
async fn only_a_mail_that_cannot_have_arrived_is_not_counted() {
    for (mood, counted) in [(Mood::RefusesRecipients, 0), (Mood::HangsUpAtTheEnd, 1)] {
        let site = Site::new(FakeServer::start().await).await;
        site.server.is(mood);
        site.office.keep();
        site.leave(1);
        let mail = until(|| async { site.due().await.pop() }).await;
        let job = site.mailer.choose(vec![mail]).unwrap();
        assert_eq!(site.mailer.send(job).await, Outcome::Done);
        let left = site.mailer.messages.left(site.extension, Instant::now());
        assert_eq!(left, PER_EXTENSION - counted);
    }
}

/// It says how many messages it is for, and not how many there were when it was chosen.
#[tokio::test]
async fn the_mail_about_many_counts_those_that_are_still_there() {
    let site = Site::new(FakeServer::start().await).await;
    site.office.keep();
    for n in 1..=3 {
        site.leave(n);
    }
    let mails = until(|| async { Some(site.due().await).filter(|due| due.len() == 3) }).await;
    let by = Caller::admin();
    site.office
        .db
        .want(&by, Owner::Everyone, &message_id(2), Wanted::Delete)
        .await
        .unwrap();
    assert_eq!(site.mailer.send(Job::Many(mails)).await, Outcome::Done);
    let many = "2 more voicemail messages for Reception (101)";
    assert_eq!(site.server.subjects(), [many]);
}

#[tokio::test]
async fn only_one_mail_tries_a_server_that_takes_none() {
    let wait = Duration::from_secs(60);
    let mut line = Line {
        receivers: Receivers::Everyone,
        sending: JoinSet::new(),
        busy: HashMap::new(),
        backoff: Backoff::new(wait, wait),
        paused: None,
        gone: 0,
    };
    for _ in 0..AT_ONCE {
        assert!(line.has_room());
        line.sending.spawn(async { Outcome::General });
    }
    assert!(!line.has_room());
    while let Some(ended) = line.sending.join_next_with_id().await {
        line.end(ended, wait);
        assert!(!line.has_room());
    }
    // The minute is over.
    line.paused = Some(Instant::now());
    assert!(line.has_room());
    line.sending.spawn(async { Outcome::Done });
    assert!(!line.has_room());
    let ended = line.sending.join_next_with_id().await.unwrap();
    line.end(ended, wait);
    // A mail that somebody else was quicker with holds up no other, unless there is nothing
    // but such mails.
    for n in 1..=GONE_IN_A_ROW {
        assert!(line.paused.is_none(), "{n}");
        line.sending.spawn(async { Outcome::Gone });
        let ended = line.sending.join_next_with_id().await.unwrap();
        line.end(ended, wait);
    }
    assert!(line.paused.is_some());
    line.paused = None;
    line.sending.spawn(std::future::pending());
    assert!(line.has_room(), "mails get through again");
}

#[tokio::test]
async fn everything_that_can_be_wrong_with_a_mail_server() {
    let (logged, _guard) = capture(tracing::Level::TRACE);
    let elsewhere = FakeServer::with(Encryption::StartTls, "mail.example").await;
    let no_authority = FakeServer::start().await;
    let mut without = no_authority.settings();
    without.ca_file = None;
    let nobody = {
        let mut settings = no_authority.settings();
        // Nothing listens there.
        settings.server = Some("localhost:1".parse().unwrap());
        settings
    };
    let good = FakeServer::start().await;
    for (settings, mood, expected) in [
        (
            elsewhere.settings(),
            Mood::Good,
            "certificate: it is for another name",
        ),
        (
            without,
            Mood::Good,
            "certificate: nobody we know has issued it",
        ),
        (nobody, Mood::Good, "cannot be reached"),
        (good.settings(), Mood::HangsUp, "the mail server"),
        (good.settings(), Mood::WithoutTls, "does not offer TLS"),
        (good.settings(), Mood::Silent, "does not answer in time"),
        (good.settings(), Mood::Busy, "takes no mail now (code 421)"),
        (
            good.settings(),
            Mood::RefusesSignIns,
            "the password (code 535)",
        ),
        (
            good.settings(),
            Mood::RefusesRecipients,
            "refuses the mail (code 550)",
        ),
    ] {
        good.is(mood);
        let sender = Sender::new(&settings, Some(&url())).unwrap();
        let letter = Letter {
            subject: "Subject".into(),
            text: "Text".into(),
            recording: None,
        };
        let to = MailAddress::parse(SAM).unwrap();
        let error = sender.send(&to, letter, QUICK.connect, QUICK.send).await;
        let error = error.unwrap_err();
        let text = error.to_string();
        assert!(text.contains(expected), "{mood:?}: {text}");
        assert!(!text.contains('@'), "{text}");
        assert_eq!(error.is_general(), mood != Mood::RefusesRecipients);
    }
    // Not even the names of the two sides are sent without encryption.
    for server in [&elsewhere, &no_authority, &good] {
        assert_eq!(server.heard_in_the_clear(), 0);
        assert_eq!(server.received().len(), 0);
    }
    assert!(!logged.text().contains('@'), "{}", logged.text());
}

#[tokio::test]
async fn what_happens_to_one_mail_says_nothing_about_the_others() {
    let server = FakeServer::start().await;
    let sender = Sender::new(&server.settings(), Some(&url())).unwrap();
    let to = MailAddress::parse(SAM).unwrap();
    for (mood, expected) in [
        (Mood::SilentAtTheEnd, MailError::TimedOut),
        (Mood::HangsUpAtTheEnd, MailError::Broken),
    ] {
        server.is(mood);
        let letter = Letter {
            subject: "Subject".into(),
            text: "Text".into(),
            recording: None,
        };
        let sent = sender.send(&to, letter, QUICK.connect, QUICK.send).await;
        assert_eq!(sent, Err(expected));
        assert!(!expected.is_general());
    }
}

#[tokio::test]
async fn settings_that_are_not_enough() {
    let server = FakeServer::start().await;
    let good = server.settings();
    let empty = server.file("empty");
    fs::write(&empty, "\n").unwrap();
    let two_lines = server.file("two-lines");
    fs::write(&two_lines, "secret-one\nsecret-two\n").unwrap();
    let path = |path: &std::path::Path| Some(path.display().to_string());
    let with = |change: &dyn Fn(&mut MailSettings)| {
        let mut settings = good.clone();
        change(&mut settings);
        settings
    };
    let all = [
        (SMTP_SERVER, with(&|s| s.server = None)),
        (MAIL_FROM, with(&|s| s.from = None)),
        (SMTP_USER, with(&|s| s.user = None)),
        (SMTP_PASSWORD_FILE, with(&|s| s.password_file = None)),
        (
            SMTP_PASSWORD_FILE,
            with(&|s| s.password_file = Some("/missing".into())),
        ),
        (
            SMTP_PASSWORD_FILE,
            with(&|s| s.password_file = path(&empty)),
        ),
        (
            SMTP_PASSWORD_FILE,
            with(&|s| s.password_file = path(&two_lines)),
        ),
        (SMTP_CA_FILE, with(&|s| s.ca_file = path(&two_lines))),
    ];
    for (name, settings) in all {
        let problem = Sender::new(&settings, Some(&url())).err().unwrap();
        assert!(problem.starts_with(name), "{problem}");
        assert!(
            !problem.contains("secret-") && !problem.contains("/missing"),
            "{problem}"
        );
    }
    let problem = Sender::new(&good, None).err().unwrap();
    assert!(problem.starts_with("RUSTERISK_URL"), "{problem}");
    // Not every server asks who we are.
    let anonymous = with(&|s| (s.user, s.password_file) = (None, None));
    assert!(Sender::new(&anonymous, Some(&url())).is_ok());
}

#[tokio::test]
async fn the_state_says_what_the_settings_are_good_for() {
    let office = Office::new().await;
    let server = FakeServer::start().await;
    let state = |settings: &MailSettings| {
        let mailer = Mailer::new(
            settings,
            Some(&url()),
            TimeZone::UTC,
            office.db.clone(),
            office.voicemail.clone(),
            office.mail.clone(),
            QUICK,
        );
        mailer.state()
    };
    assert_eq!(state(&MailSettings::default()), MailState::NotConfigured);
    assert_eq!(state(&server.settings()), MailState::Ready);
    let mut wrong = server.settings();
    wrong.server = None;
    assert_eq!(state(&wrong), MailState::Failing);
}

#[tokio::test]
async fn many_messages_become_one_mail() {
    let site = Site::new(FakeServer::start().await).await;
    for n in 1..=14 {
        site.leave(n);
    }
    site.run();
    site.until_received(10).await;
    site.wait_in_vain().await;
    let subjects = site.server.subjects();
    assert_eq!(subjects.len(), 10);
    let one = "Voicemail for Reception (101) from 0299990000";
    // Several go out at once, so they can arrive in any order.
    assert_eq!(subjects.iter().filter(|s| *s == one).count(), 9);
    let many = "5 more voicemail messages for Reception (101)";
    assert!(subjects.iter().any(|subject| subject == many));
    // The next one waits until an hour has passed since the first.
    site.leave(20);
    site.wait_in_vain().await;
    assert_eq!(site.server.received().len(), 10);
    assert_eq!(site.due().await.len(), 1);
}

#[tokio::test]
async fn a_mail_that_is_refused_is_tried_again_and_does_not_hold_up_others() {
    let site = Site::new(FakeServer::start().await).await;
    site.server.is(Mood::RefusesRecipients);
    site.run();
    site.leave(1);
    site.until_state(MailState::Failing).await;
    site.server.is(Mood::Good);
    site.until_received(1).await;
    site.until_state(MailState::Ready).await;
    site.wait_in_vain().await;
    assert_eq!(site.server.received().len(), 1);
}

/// A no from the mail server is an answer. So it does not count towards the few times that a mail
/// may go without one.
#[tokio::test]
async fn a_mail_can_be_refused_more_often_than_it_can_go_without_an_answer() {
    let site = Site::new(FakeServer::start().await).await;
    site.server.is(Mood::RefusesRecipients);
    site.run();
    site.leave(1);
    until(|| async {
        let due = site.due().await;
        due.first().filter(|mail| mail.tries > TIMEOUTS).map(|_| ())
    })
    .await;
    site.server.is(Mood::Good);
    site.until_received(1).await;
}

#[tokio::test]
async fn it_is_tried_for_a_day() {
    let site = Site::with(FakeServer::start().await, MailTiming::default()).await;
    let waits = (0..TRIES - 1).map(|tries| site.mailer.wait_after(tries));
    let all: Duration = waits.sum();
    let hour = Duration::from_secs(60 * 60);
    assert!(all >= 24 * hour && all < 25 * hour, "{all:?}");
    // However often it was tried, this does not overflow.
    assert_eq!(site.mailer.wait_after(u32::MAX), hour);
}

#[tokio::test]
async fn whoever_has_heard_or_deleted_a_message_gets_no_mail() {
    let site = Site::new(FakeServer::start().await).await;
    site.office.keep();
    site.leave(1);
    site.leave(2);
    until(|| async { (site.office.messages("101").await.len() == 2).then_some(()) }).await;
    let messages = site.office.messages("101").await;
    for (message, wanted) in messages.iter().zip([Wanted::Heard, Wanted::Delete]) {
        let by = Caller::admin();
        let done = site
            .office
            .db
            .want(&by, Owner::Everyone, &message.id, wanted);
        done.await.unwrap();
    }
    tokio::spawn(site.mailer.clone().run(Receivers::Everyone));
    site.wait_in_vain().await;
    assert_eq!(site.server.connections(), 0);
}

#[tokio::test]
async fn nothing_goes_to_an_address_that_is_not_confirmed() {
    let site = Site::new(FakeServer::start().await).await;
    site.run();
    site.change(VoicemailChange {
        mail_to: Some(MailAddress::parse(ALEX).ok()),
        ..VoicemailChange::default()
    })
    .await;
    // The old one is told, because someone else may have done it.
    let mail = site.until_received(1).await.remove(0);
    assert_eq!(mail.to, [SAM]);
    assert_eq!(
        mail.header("Subject"),
        "No more mail about voicemail for Reception (101)"
    );
    site.leave(1);
    until(|| async { (site.office.messages("101").await.len() == 1).then_some(()) }).await;
    site.wait_in_vain().await;
    assert_eq!(site.server.received().len(), 1);

    site.mailer.send_test(&number("101")).await.unwrap();
    let mail = site.until_received(2).await.remove(1);
    assert_eq!(mail.to, [ALEX]);
    assert_eq!(
        mail.header("Subject"),
        "Confirm this address for voicemail of Reception (101)"
    );
    let key = mail.key("confirm").unwrap();
    // It is not a key to any message.
    assert!(!site.opens(&key).await);
    let key = SecretHash::of(&key);
    let by = Caller::admin();
    site.office.db.confirm_mail(&by, &key).await.unwrap();
    site.leave(2);
    let mail = site.until_received(3).await.remove(2);
    assert_eq!(mail.to, [ALEX]);

    // Now the test is only a test.
    site.mailer.send_test(&number("101")).await.unwrap();
    let mail = site.until_received(4).await.remove(3);
    assert_eq!(
        mail.header("Subject"),
        "Test mail for voicemail of Reception (101)"
    );
    assert_eq!(mail.key("confirm"), None);
}

#[tokio::test]
async fn a_notice_is_tried_again() {
    let site = Site::new(FakeServer::start().await).await;
    site.server.is(Mood::HangsUp);
    // Nobody sends anything yet, so it has to be in the database.
    let gone = VoicemailChange {
        mail_to: Some(None),
        ..VoicemailChange::default()
    };
    site.change(gone).await;
    site.run();
    site.until_state(MailState::Failing).await;
    site.server.is(Mood::Good);
    let mail = site.until_received(1).await.remove(0);
    assert_eq!(mail.to, [SAM]);
}

/// A notice goes before the messages, but not one that has failed more often than they have: it
/// must not keep them waiting.
#[tokio::test]
async fn a_notice_that_has_failed_waits_for_the_messages() {
    let site = Site::new(FakeServer::start().await).await;
    let (other, _) = site.office.add("102").await;
    let unchanged = VoicemailChange::default();
    site.office.mail_to("102", ALEX, unchanged).await;
    // Sam hears that mail for 101 does not come to them any more.
    let gone = VoicemailChange {
        mail_to: Some(None),
        ..VoicemailChange::default()
    };
    site.change(gone).await;
    site.office.keep();
    site.office.leave(other, &Sample::new(ago(600), 1));
    site.office.voicemail.look_soon();
    until(|| async { (site.due().await.len() == 1).then_some(()) }).await;
    let line = Line {
        receivers: Receivers::Everyone,
        sending: JoinSet::new(),
        busy: HashMap::new(),
        backoff: Backoff::new(QUICK.try_again, QUICK.try_again),
        paused: None,
        gone: 0,
    };
    let Some(Job::Notice(notice)) = site.mailer.next(&line).await.unwrap() else {
        panic!("the notice goes first");
    };
    // It fails once, and the message has not been tried.
    let (db, now) = (&site.office.db, SystemTime::now());
    assert!(db.claim_notice(notice.id, now).await.unwrap());
    db.notice_refused(notice.id, now).await.unwrap();
    let next = site.mailer.next(&line).await.unwrap();
    assert!(matches!(next, Some(Job::One(_))));
}

/// The data can be an older copy, with the address of somebody who has left.
#[tokio::test]
async fn while_the_data_waits_only_the_caretaker_gets_mail() {
    let site = Site::new(FakeServer::start().await).await;
    let caretaker = MailAddress::parse("casey@office.example").unwrap();
    let letter = |subject: &str| Letter {
        subject: subject.into(),
        text: "Text".into(),
        recording: None,
    };
    let db = &site.office.db;
    db.set_aside(5, InUse::Previous).await.unwrap();
    for (to, subject) in [(SAM, "For Sam"), ("casey@office.example", "For Casey")] {
        let (to, letter) = (MailAddress::parse(to).unwrap(), letter(subject));
        let told = db.tell_set_aside(5, Told::TheEvent, &to, &letter).await;
        assert!(told.unwrap());
    }
    site.leave(1);
    site.run_for(Receivers::Caretaker(Some(caretaker)));
    until(|| async { (site.due().await.len() == 1).then_some(()) }).await;
    site.until_received(1).await;
    site.wait_in_vain().await;
    assert_eq!(site.server.subjects(), ["For Casey"]);
    assert_eq!(site.due().await.len(), 1, "it waits");
    let nobody = Receivers::Caretaker(None);
    assert!(!nobody.has(&MailAddress::parse(SAM).unwrap()));

    // As after another start.
    site.run();
    site.until_received(3).await;
    let mut subjects = site.server.subjects();
    subjects.sort();
    let message = "Voicemail for Reception (101) from 0299990000";
    assert_eq!(subjects, ["For Casey", "For Sam", message]);
}

#[tokio::test]
async fn a_new_link_takes_the_place_of_the_old_one() {
    let site = Site::new(FakeServer::start().await).await;
    site.run();
    site.leave(1);
    let old = site.until_received(1).await[0].key("key").unwrap();
    // While it does not get through, the old one keeps working.
    site.server.is(Mood::RefusesRecipients);
    let failed = site.mailer.renew(&SecretHash::of(&old)).await;
    assert!(matches!(failed, Err(MailTrouble::Failed)));
    assert!(site.opens(&old).await);

    site.server.is(Mood::Good);
    site.mailer.renew(&SecretHash::of(&old)).await.unwrap();
    let mail = site.server.received().pop().unwrap();
    assert_eq!(mail.to, [SAM]);
    let new = mail.key("key").unwrap();
    assert!(site.opens(&new).await && !site.opens(&old).await);
    let again = site.mailer.renew(&SecretHash::of(&old)).await;
    assert!(matches!(again, Err(MailTrouble::Db(DbError::InvalidLink))));

    // Whoever has a link cannot fill the mailbox of its owner.
    let mut key = new;
    let refused = loop {
        match site.mailer.renew(&SecretHash::of(&key)).await {
            Ok(()) => key = site.server.received().pop().unwrap().key("key").unwrap(),
            Err(error) => break error,
        }
    };
    assert!(matches!(refused, MailTrouble::TooMany(_)), "{refused}");
    // Without the one that failed, and with the one about the message.
    assert_eq!(site.server.received().len(), ASKED_PER_EXTENSION);
}

#[tokio::test]
async fn a_test_mail_says_why_it_cannot_be_sent() {
    let site = Site::new(FakeServer::start().await).await;
    let nobody = site.mailer.send_test(&number("999")).await;
    assert!(matches!(nobody, Err(MailTrouble::Db(DbError::NotFound))));
    site.server.is(Mood::Silent);
    let limit = Duration::from_secs(5);
    let number = number("101");
    let silent = timeout(limit, site.mailer.send_test(&number))
        .await
        .unwrap();
    assert!(matches!(silent, Err(MailTrouble::Failed)));
    assert_eq!(site.mailer.state(), MailState::Failing);
    let gone = VoicemailChange {
        mail_to: Some(None),
        ..VoicemailChange::default()
    };
    site.change(gone).await;
    let nowhere = site.mailer.send_test(&number).await;
    assert!(matches!(nowhere, Err(MailTrouble::NoAddress)));
}

/// Addresses and keys say who people are and open their messages.
#[tokio::test]
async fn addresses_and_keys_are_not_logged() {
    let (logged, _guard) = capture(tracing::Level::TRACE);
    let site = Site::new(FakeServer::start().await).await;
    site.run();
    site.leave(1);
    let mail = site.until_received(1).await.remove(0);
    for mood in [Mood::RefusesRecipients, Mood::RefusesSignIns] {
        site.server.is(mood);
        assert!(site.mailer.send_test(&number("101")).await.is_err());
    }
    let password = fs::read_to_string(site.server.file("password")).unwrap();
    let log = logged.text();
    assert!(log.contains("a mail was not sent"), "{log}");
    for secret in [
        SAM,
        "voicemail@office.example",
        &mail.key("key").unwrap(),
        password.trim(),
    ] {
        assert!(!log.contains(secret), "{log}");
    }
}
