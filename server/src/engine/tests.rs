//! These run in real time, because the database does. So the times are short, and a test only
//! waits for something that comes.

use std::{fs, time::Duration};

use ::types::{Secret, TrunkId};
use jiff::tz::TimeZone;
use link::TrunkPassword;
use sqlx::{ConnectOptions, SqliteConnection, sqlite::SqliteConnectOptions};
use tempfile::TempDir;

use super::*;
use crate::{
    calls::{self, LastEmergency},
    db::{Caller, DueNotice, NewDevice, NewMobile, Patience},
    fake_engine::{FakeEngine, Fault, phone},
    random,
    signin::vault::Vault,
    test_log::capture,
    types::{
        ConnectionKey, DeviceId, DeviceName, DisplayName, Host, MailAddress, Platform, SecretHash,
        SipDigest, new_device_id, new_password,
    },
    voicemail::{
        VoicemailRules,
        office::{number, until},
    },
};

mod journal;
mod wishes;

const QUICK: EngineTiming = EngineTiming {
    wait: Duration::from_secs(20),
    retry_first: Duration::from_millis(10),
    retry_longest: Duration::from_millis(50),
    remind_every: Duration::from_secs(60),
    alive_every: Duration::from_millis(20),
    silent_after: Duration::from_millis(500),
    answer_within: Duration::from_millis(500),
    done_within: Duration::from_secs(20),
    ask_every: Duration::from_millis(20),
    settled_after: Duration::from_secs(60),
    relapse_first: Duration::from_secs(60),
    relapse_later: Duration::from_secs(60 * 60),
    journal_again: Duration::from_millis(100),
    warn_after: Duration::from_secs(60),
    warn_every: Duration::from_secs(60),
};

/// For a change that is not going to be applied.
const IMPATIENT: EngineTiming = EngineTiming {
    wait: Duration::from_millis(100),
    ..QUICK
};

struct Setup {
    dir: TempDir,
    db: Db,
    fake: FakeEngine,
    gate: Gate,
    messages: Arc<Voicemail>,
    engine: Engine,
    wakes: mpsc::Receiver<WakeEvent>,
    task: JoinHandle<()>,
}

fn own_user() -> u32 {
    let (one, _other) = UnixStream::pair().unwrap();
    one.peer_cred().unwrap().uid()
}

fn settings(fake: &FakeEngine, start_empty: bool) -> EngineSettings {
    EngineSettings {
        socket: fake.socket().into(),
        user: own_user(),
        facts: Facts {
            zone: "Australia/Brisbane".into(),
            reach: Reach::default(),
            uses_lines: false,
            most_minutes_a_day: None,
        },
        start_empty,
        caretaker: Some(Caretaker {
            address: MailAddress::parse("sam@office.example").unwrap(),
            url: None,
            zone: TimeZone::UTC,
        }),
        gate: Gate::for_tests(fake.socket().parent().unwrap(), None),
        messages: Arc::new(Voicemail::new(VoicemailRules::default())),
    }
}

impl Setup {
    /// The call engine is up, and has the extension 101 with one desk phone.
    async fn new() -> Self {
        let setup = Self::with(QUICK, false).await;
        setup.fake.start_again();
        assert!(setup.add("101").await);
        setup
    }

    /// The call engine was never started.
    async fn with(timing: EngineTiming, start_empty: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        fs::create_dir(dir.path().join("trial")).unwrap();
        let fake = FakeEngine::stopped(dir.path());
        let settings = settings(&fake, start_empty);
        let (gate, messages) = (settings.gate.clone(), settings.messages.clone());
        let (engine, wakes, task) = Engine::start(db.clone(), settings, timing);
        Self {
            dir,
            messages,
            db,
            fake,
            gate,
            engine,
            wakes,
            task,
        }
    }

    /// Adds an extension with a desk phone, and tells nobody.
    async fn store(&self, extension: &str) {
        let username = new_device_id();
        let digest = SipDigest::new(&username, &new_password());
        let desk = NewDevice {
            username: &username,
            digest: &digest,
        };
        let name = DisplayName::parse("Reception").unwrap();
        let (by, number) = (Caller::admin(), number(extension));
        let added = self.db.create_extension(&by, &number, &name, desk);
        added.await.unwrap();
    }

    /// The same as the API does it. Says whether the engine has it.
    async fn add(&self, extension: &str) -> bool {
        self.store(extension).await;
        self.engine.apply_to(&number(extension), None).await
    }

    /// Adds a line that signs in with the password `example`, and tells nobody.
    async fn store_line(&self, vault: &Vault) {
        let server = Host::parse("sip.provider.example").unwrap();
        let password = Secret::parse("example").unwrap();
        let sealed = vault.seal_password(TrunkId(7), &server, &password);
        let sealed = random::to_hex(sealed.as_bytes());
        self.sql(&format!(
            "BEGIN; \
             INSERT INTO lines (id, place, name, office, server, networks, inside, user, password, \
              password_since, register, shown_in, sends, our_port, main_number, calls, \
              minutes_a_day, as_it_is_since) \
             VALUES (7, 1, 'Reception', 1, '{server}', '203.0.113.0/24', 0, '0755501234', \
              x'{sealed}', 0, 1, 'from', 'national', 5062, '+61755501234', 4, 300, 0); \
             INSERT INTO numbers (number, line, goes_to) VALUES ('+61755501234', 7, 'closed'); \
             COMMIT"
        ))
        .await;
    }

    async fn pair(&self, extension: &str) -> DeviceId {
        let (by, code) = (Caller::admin(), SecretHash::of("code"));
        let later = SystemTime::now() + Duration::from_secs(600);
        let number = number(extension);
        let offered = self.db.create_pairing_code(&by, &number, &code, later);
        offered.await.unwrap();
        let username = new_device_id();
        let phone = NewMobile {
            device: NewDevice {
                username: &username,
                digest: &SipDigest::new(&username, &new_password()),
            },
            name: &DeviceName::parse("Phone").unwrap(),
            platform: Platform::Ios,
            token_hash: &SecretHash::of(username.as_str()),
            connection_key: ConnectionKey::generate().hash(),
        };
        self.db.pair(&by, &code, phone).await.unwrap();
        username
    }

    async fn remove(&self, device: &DeviceId) -> bool {
        let by = Caller::admin();
        self.db.delete_device(&by, device).await.unwrap();
        self.engine.apply().await
    }

    /// Changes the database behind the back of the service.
    async fn sql(&self, statement: &str) {
        let options = SqliteConnectOptions::new().filename(self.dir.path().join("test.db"));
        let mut database = options.connect().await.unwrap();
        let done = sqlx::raw_sql(statement).execute(&mut database);
        done.await.unwrap();
    }

    /// Another program has the database to itself until this is closed.
    async fn hold_database(&self) -> SqliteConnection {
        let options = SqliteConnectOptions::new().filename(self.dir.path().join("test.db"));
        let mut other = options.connect().await.unwrap();
        let begin = sqlx::raw_sql("BEGIN EXCLUSIVE");
        begin.execute(&mut other).await.unwrap();
        other
    }

    fn reason(&self) -> String {
        self.engine.pending().unwrap().reason.into_owned()
    }

    async fn until_reason(&self, reason: &str) {
        until(|| async {
            let pending = self.engine.pending();
            let found = pending.is_some_and(|pending| pending.reason.contains(reason));
            found.then_some(())
        })
        .await;
    }

    /// The engine fails with the site that it has, and starts with this one.
    async fn sets_aside(&self, goes_on_with: link::Site) {
        self.fake.sets_its_site_aside(goes_on_with);
        self.until_connected(false).await;
        self.fake.start_again();
        until(|| async { self.engine.set_aside() }).await;
        self.until_connected(true).await;
    }

    /// The engine comes back with a site that this database has never given. Says which number
    /// that has.
    async fn knows_a_newer_site(&self) -> u64 {
        let site = self.fake.site().unwrap();
        let with = |revision| link::Site {
            revision,
            ..site.clone()
        };
        let newest = site.revision + 1_000_000;
        self.fake.has(Some(with(newest)));
        self.fake.sets_its_site_aside(with(newest - 1));
        self.until_connected(false).await;
        self.fake.start_again();
        newest
    }

    /// This server starts anew.
    fn starts_anew(&mut self, waits: Option<Waits>) {
        self.task.abort();
        self.gate = Gate::for_tests(self.dir.path(), waits);
        let settings = EngineSettings {
            gate: self.gate.clone(),
            ..settings(&self.fake, false)
        };
        let (engine, wakes, task) = Engine::start(self.db.clone(), settings, QUICK);
        (self.engine, self.wakes, self.task) = (engine, wakes, task);
    }

    /// The engine fails with the site that it has, cannot write down which one that was, and starts
    /// with this one.
    async fn goes_back_to(&self, site: Option<&link::Site>) {
        self.until_nothing_waits().await;
        self.fake.stop();
        self.fake.has(site.cloned());
        self.fake.start_again();
    }

    /// Long enough for the engine to be asked many times how it is.
    async fn wait_in_vain(&self) {
        let alives = self.fake.alives() + 20;
        until(|| async { (self.fake.alives() > alives).then_some(()) }).await;
    }

    /// What the caretaker is going to read.
    async fn mails(&self) -> Vec<DueNotice> {
        let patience = Patience {
            tries: 1,
            timeouts: 1,
            longest_wait: Duration::from_secs(60),
        };
        let due = self.db.due_notices(SystemTime::now(), patience);
        due.await.unwrap()
    }

    /// Nothing else is mailed after a while.
    async fn mailed(&self, subjects: &[&str]) {
        until(|| async { (self.mails().await.len() >= subjects.len()).then_some(()) }).await;
        self.wait_in_vain().await;
        let mails = self.mails().await.into_iter().map(|mail| mail.subject);
        assert_eq!(mails.collect::<Vec<_>>(), subjects);
    }

    async fn until_nothing_waits(&self) {
        until(|| async { self.engine.pending().is_none().then_some(()) }).await;
    }

    async fn until_trouble(&self, kind: Option<&str>) {
        until(|| async {
            let trouble = self.engine.link_trouble();
            let found = trouble.as_ref().map(|trouble| trouble.kind) == kind;
            found.then_some(())
        })
        .await;
    }

    async fn until_connected(&self, is_connected: bool) {
        until(|| async { (self.engine.is_connected() == is_connected).then_some(()) }).await;
    }
}

fn has(site: &link::Site, extension: &str) -> bool {
    let mut extensions = site.extensions.iter();
    extensions.any(|e| e.number.as_str() == extension)
}

fn devices(site: &link::Site) -> Vec<&DeviceId> {
    let devices = site.extensions.iter().flat_map(|e| &e.devices);
    devices.map(|device| &device.id).collect()
}

#[tokio::test]
async fn the_engine_has_the_whole_site() {
    let setup = Setup::new().await;
    let phone = setup.pair("101").await;
    assert!(setup.engine.apply().await);
    let site = setup.fake.site().unwrap();
    assert_eq!(&*site.zone, "Australia/Brisbane");
    assert_eq!(site.extensions.len(), 1);
    assert_eq!(site.extensions[0].name.as_str(), "Reception");
    assert_eq!(devices(&site).len(), 2);
    assert!(devices(&site).contains(&&phone));
    assert_eq!(setup.engine.pending(), None);
    assert!(setup.engine.is_connected() && setup.engine.problems().is_empty());

    let before = site.revision;
    assert!(setup.add("102").await);
    let site = setup.fake.site().unwrap();
    assert!(has(&site, "101") && has(&site, "102"));
    assert!(site.revision > before);
}

#[tokio::test]
async fn a_change_waits_for_an_engine_that_is_away() {
    let setup = Setup::with(IMPATIENT, false).await;
    assert!(!setup.add("101").await);
    assert!(!setup.engine.is_connected());
    assert_eq!(setup.reason(), "The call engine cannot be reached.");
    let since = setup.engine.pending().unwrap().since;
    assert!(!setup.add("102").await);
    assert_eq!(setup.engine.pending().unwrap().since, since, "the oldest");

    setup.fake.start_again();
    let site = setup.fake.until(|site| has(site, "102")).await;
    assert!(has(&site, "101"));
    setup.until_nothing_waits().await;
    assert!(setup.engine.is_connected());
}

/// Wherever it stops, nobody hears that a phone is gone while it may still ring.
#[tokio::test]
async fn the_engine_can_fail_at_every_step() {
    for (fault, reason) in [
        (Fault::SaysNothing, "does not answer"),
        (Fault::DiesAtOnce, "does not let this server in"),
        (Fault::DiesAfterHello, "cannot be reached"),
        (Fault::Freezes, "does not answer"),
        (Fault::TalksNonsense, "log has the details"),
        (Fault::DiesBeforeSaving, "cannot be reached"),
        (Fault::DiesAfterSaving, "cannot be reached"),
        (Fault::NoAnswer, "does not answer"),
    ] {
        let setup = Setup::with(IMPATIENT, false).await;
        setup.fake.goes_wrong(fault);
        setup.fake.start_again();
        assert!(!setup.add("101").await, "{fault:?}");
        setup.until_reason(reason).await;
        setup.until_connected(false).await;

        setup.fake.goes_wrong(Fault::None);
        setup.until_nothing_waits().await;
        assert!(has(&setup.fake.site().unwrap(), "101"), "{fault:?}");
    }
}

/// The buffers between the two are full long before the whole site is written.
#[tokio::test]
async fn an_engine_that_does_not_listen_blocks_nothing() {
    let setup = Setup::with(IMPATIENT, false).await;
    for n in 200..320 {
        setup.store(&n.to_string()).await;
    }
    setup.fake.goes_wrong(Fault::Freezes);
    setup.fake.start_again();
    assert!(!setup.engine.apply().await);
    setup.until_reason("does not answer").await;
    setup.fake.goes_wrong(Fault::None);
    let site = setup.fake.until(|site| has(site, "319")).await;
    assert_eq!(site.extensions.len(), 120);
}

#[tokio::test]
async fn changes_at_the_same_time_are_sent_one_after_the_other() {
    let setup = Setup::new().await;
    let added = tokio::join!(
        setup.add("201"),
        setup.add("202"),
        setup.add("203"),
        setup.add("204"),
    );
    assert_eq!(added, (true, true, true, true));
    let site = setup.fake.site().unwrap();
    for extension in ["201", "202", "203", "204"] {
        assert!(has(&site, extension), "{extension}");
    }
    let asked = setup.fake.asked();
    let revisions = asked.iter().map(|(site, _)| site.revision);
    assert!(revisions.is_sorted());
    assert_eq!(setup.engine.pending(), None);
}

/// A phone was stolen, and something is wrong with another one.
#[tokio::test]
async fn a_row_that_breaks_a_rule_holds_up_nothing_else() {
    let setup = Setup::new().await;
    let stolen = setup.pair("101").await;
    let broken = setup.pair("101").await;
    assert!(setup.engine.apply().await);
    let no_key = "UPDATE devices SET connection_key = 'x' WHERE username =";
    setup.sql(&format!("{no_key} '{broken}'")).await;
    assert!(setup.remove(&stolen).await);
    let site = setup.fake.site().unwrap();
    assert!(!devices(&site).contains(&&stolen));
    assert!(!devices(&site).contains(&&broken));
    assert_eq!(devices(&site).len(), 1);
    let problems = setup.engine.problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(*problems[0].row, format!("device {broken}"));
    assert!(problems[0].rule.contains("connection key"), "{problems:?}");
    // Once it is gone, so is the problem.
    assert!(setup.remove(&broken).await);
    assert!(setup.engine.problems().is_empty());
}

/// An older engine can have a rule that this server does not know of.
#[tokio::test]
async fn a_row_that_the_engine_does_not_like_holds_up_nothing_else() {
    let setup = Setup::new().await;
    let stolen = setup.pair("101").await;
    assert!(setup.engine.apply().await);
    setup.fake.dislikes(&["extension 102", "extension 103"]);
    for extension in ["102", "103"] {
        assert!(!setup.add(extension).await, "{extension} is not in use");
    }
    assert!(setup.remove(&stolen).await);
    let site = setup.fake.site().unwrap();
    assert!(has(&site, "101") && !has(&site, "102") && !has(&site, "103"));
    assert!(!devices(&site).contains(&&stolen));
    let problems = setup.engine.problems();
    let rows: Vec<&str> = problems.iter().map(|problem| &*problem.row).collect();
    assert_eq!(rows, ["extension 102", "extension 103"]);

    // With the next change, it gets another chance.
    setup.fake.dislikes(&[]);
    assert!(setup.add("104").await);
    let site = setup.fake.site().unwrap();
    assert!(has(&site, "102") && has(&site, "103") && has(&site, "104"));
    assert!(setup.engine.problems().is_empty());

    // So does an engine that takes the place of this one.
    setup.fake.dislikes(&["extension 105"]);
    assert!(!setup.add("105").await);
    let site = setup.fake.site().unwrap();
    assert!(!has(&site, "105"));
    setup.fake.stop();
    setup.fake.dislikes(&[]);
    setup.fake.start_again();
    let whole = setup.fake.until(|site| has(site, "105")).await;
    // It is what the server wanted all the time.
    assert_eq!(whole.revision, site.revision);
    setup.until_nothing_waits().await;
    assert!(setup.engine.problems().is_empty());
}

/// Another version of the messages can mean something else with the same words.
#[tokio::test]
async fn an_engine_of_another_version_is_told_nothing() {
    let (logged, _guard) = capture(tracing::Level::WARN);
    let setup = Setup::with(IMPATIENT, false).await;
    setup.fake.speaks(PROTOCOL + 1);
    setup.fake.start_again();
    assert!(!setup.add("101").await);
    setup.until_reason("same release").await;
    setup.until_connected(false).await;
    assert_eq!((setup.fake.hellos(), setup.fake.alives()), (0, 0));
    let line = format!("it speaks version {} of the messages", PROTOCOL + 1);
    until(|| async { logged.text().contains(&line).then_some(()) }).await;

    setup.fake.speaks(PROTOCOL);
    setup.fake.until(|site| has(site, "101")).await;
    setup.until_nothing_waits().await;
}

/// Such as when somebody has started a second one by mistake.
#[tokio::test]
async fn the_engine_lets_only_one_server_in() {
    let (logged, _guard) = capture(tracing::Level::WARN);
    let setup = Setup::new().await;
    let other = settings(&setup.fake, false);
    let (second, _wakes, _task) = Engine::start(setup.db.clone(), other, QUICK);
    until(|| async {
        let reason = second.pending().unwrap().reason;
        reason.contains("does not let this server in").then_some(())
    })
    .await;
    assert!(!second.is_connected() && setup.fake.turned_away() > 0);
    assert!(logged.text().contains("only one server at a time"));
    assert_eq!(second.link_trouble().unwrap().kind, "another_server");
    // It could be the same for one that the engine never lets in.
    let stranger = EngineSettings {
        user: own_user() + 1,
        ..settings(&setup.fake, false)
    };
    let (third, _wakes, stranger) = Engine::start(setup.db.clone(), stranger, QUICK);
    let trouble = until(|| async { third.link_trouble() }).await;
    assert_eq!(trouble.kind, "wrong_user");
    assert_eq!(trouble.reason, second.pending().unwrap().reason);
    stranger.abort();
    // The first one goes on as if nothing had happened.
    assert!(setup.add("102").await);
    assert_eq!(setup.fake.hellos(), 1);

    setup.task.abort();
    until(|| async { second.pending().is_none().then_some(()) }).await;
    assert!(second.is_connected());
    assert_eq!(second.link_trouble(), None);
}

/// Otherwise the page can only say that somebody should look whether the engine runs. If they start
/// it again, all calls end.
#[tokio::test]
async fn why_the_two_do_not_work_together_is_known_without_a_change() {
    let setup = Setup::new().await;
    assert_eq!(setup.engine.link_trouble(), None);
    let restart = async |change: &dyn Fn()| {
        setup.fake.stop();
        setup.until_trouble(Some("unreachable")).await;
        change();
        setup.fake.start_again();
    };
    let site = setup.fake.site().unwrap();
    restart(&|| setup.fake.speaks(PROTOCOL + 1)).await;
    setup.until_trouble(Some("other_version")).await;
    assert_eq!(setup.engine.pending(), None);
    restart(&|| setup.fake.speaks(PROTOCOL)).await;
    setup.until_trouble(None).await;
    for (fault, kind) in [
        (Fault::SaysNothing, "silent"),
        (Fault::TalksNonsense, "unknown"),
    ] {
        restart(&|| setup.fake.goes_wrong(fault)).await;
        setup.until_trouble(Some(kind)).await;
        assert_eq!(setup.engine.pending(), None, "{kind}");
    }
    restart(&|| setup.fake.goes_wrong(Fault::None)).await;
    setup.until_trouble(None).await;
    assert!(setup.engine.is_connected());

    // The connection is good, and still they do not fit together.
    let theirs = link::Site {
        database: DatabaseId::parse(&"7".repeat(32)).unwrap(),
        ..site
    };
    restart(&|| setup.fake.has(Some(theirs.clone()))).await;
    setup.until_trouble(Some("other_database")).await;
    assert!(setup.engine.is_connected());
    // That is still so while the server cannot read its own database.
    setup.sql("ALTER TABLE site RENAME TO away").await;
    setup.until_reason("database could not be read").await;
    assert_eq!(setup.engine.link_trouble().unwrap().kind, "other_database");
    setup.sql("ALTER TABLE away RENAME TO site").await;
    // What the engine does not like about a change is something else.
    restart(&|| {
        setup.fake.has(None);
        setup.fake.goes_wrong(Fault::IsBusy);
    })
    .await;
    setup.until_reason("too much to do").await;
    assert_eq!(setup.engine.link_trouble(), None);
}

#[tokio::test]
async fn an_engine_that_has_no_time_is_asked_again() {
    let setup = Setup::new().await;
    setup.fake.goes_wrong(Fault::IsBusy);
    assert!(!setup.add("102").await);
    assert!(setup.reason().contains("too much to do"));
    let asked = setup.fake.asked().len();
    until(|| async { (setup.fake.asked().len() > asked).then_some(()) }).await;
    setup.fake.goes_wrong(Fault::None);
    setup.until_nothing_waits().await;
    assert!(has(&setup.fake.site().unwrap(), "102"));
    assert_eq!(
        setup.fake.hellos(),
        1,
        "the connection is as good as before"
    );
}

/// Nobody has to change anything for that, and the engine does not say when it is ready.
#[tokio::test]
async fn an_office_without_phones_waits_for_a_slow_disk() {
    let setup = Setup::with(QUICK, false).await;
    setup.fake.goes_wrong(Fault::HasNotRead);
    setup.fake.start_again();
    setup.until_reason("which site is on its disk").await;
    assert_eq!(setup.fake.site(), None);
    setup.fake.goes_wrong(Fault::None);
    until(|| async { setup.fake.site() }).await;
    setup.until_nothing_waits().await;
    assert_eq!(setup.fake.hellos(), 1);

    // One that may begin with nothing does not have to wait.
    let setup = Setup::with(QUICK, true).await;
    setup.fake.goes_wrong(Fault::HasNotRead);
    setup.fake.start_again();
    until(|| async { setup.fake.site() }).await;
}

/// It has answered each time, so nothing has ended because of the site.
#[tokio::test]
async fn a_site_that_the_engine_refuses_never_has_to_wait() {
    let (logged, _guard) = capture(tracing::Level::INFO);
    let setup = Setup::new().await;
    let settled = || logged.text().matches("has all changes again").count();
    let before = settled();
    setup.fake.goes_wrong(Fault::IsBusy);
    setup.store("102").await;
    setup.engine.update();
    for _ in 0..4 {
        setup.until_reason("too much to do").await;
        setup.fake.stop();
        setup.until_reason("cannot be reached").await;
        setup.fake.start_again();
    }
    setup.until_reason("too much to do").await;
    // The site before it is still in use and saved, and that is not what the log is about.
    setup.wait_in_vain().await;
    assert_eq!(settled(), before);
    assert_eq!(setup.engine.set_aside(), None);
    setup.fake.goes_wrong(Fault::None);
    setup.until_nothing_waits().await;
    assert_eq!(settled(), before + 1);
}

#[tokio::test]
async fn the_newest_format_that_both_know_is_used() {
    let setup = Setup::with(IMPATIENT, false).await;
    setup.fake.reads(&[7]);
    setup.fake.start_again();
    assert!(!setup.add("101").await);
    setup.until_reason("same release").await;
    assert!(setup.fake.asked().is_empty());
    // Phones can still be woken.
    assert!(setup.engine.is_connected());

    setup.fake.stop();
    setup.fake.reads(&[link::FORMAT, 7]);
    setup.fake.start_again();
    let site = setup.fake.until(|site| has(site, "101")).await;
    assert_eq!(site.format, link::FORMAT);
    setup.until_nothing_waits().await;
}

/// The volume with the database was lost, and the phones would go with it.
#[tokio::test]
async fn an_empty_database_takes_no_phones_away() {
    let before = Setup::new().await;
    let site = before.fake.site().unwrap();
    for start_empty in [false, true] {
        let setup = Setup::with(IMPATIENT, start_empty).await;
        setup.fake.has(Some(site.clone()));
        setup.fake.start_again();
        if start_empty {
            setup.fake.until(|site| site.extensions.is_empty()).await;
            setup.until_nothing_waits().await;
            assert_eq!(setup.db.older_copy().await.unwrap(), None);
        } else {
            setup.until_reason("another database").await;
            assert!(!setup.add("102").await);
            assert!(setup.reason().contains("RUSTERISK_START_EMPTY=yes"));
            assert!(setup.fake.asked().is_empty());
            assert_eq!(setup.fake.site(), Some(site.clone()));
        }
    }
}

#[tokio::test]
async fn an_engine_that_restarts_is_told_only_what_it_does_not_know() {
    let setup = Setup::new().await;
    let restart = async |site: Option<link::Site>| {
        setup.fake.stop();
        setup.until_connected(false).await;
        setup.fake.has(site);
        setup.fake.start_again();
        setup.until_connected(true).await;
        setup.until_nothing_waits().await;
        setup.fake.asked().len()
    };
    let old = setup.fake.site().unwrap();
    assert!(setup.add("102").await);
    let site = setup.fake.site().unwrap();
    let asked = setup.fake.asked().len();
    assert_eq!(restart(Some(site)).await, asked);
    // Its disk is older than what it said before, or empty.
    assert_eq!(restart(Some(old)).await, asked + 1);
    assert_eq!(restart(None).await, asked + 2);
    assert!(has(&setup.fake.site().unwrap(), "102"));
}

/// Whoever starts this service again may have restored another database.
#[tokio::test]
async fn a_server_that_starts_sends_everything() {
    let setup = Setup::new().await;
    let asked = setup.fake.asked().len();
    let again = settings(&setup.fake, false);
    setup.task.abort();
    let (engine, _wakes, _task) = Engine::start(setup.db.clone(), again, QUICK);
    assert!(engine.pending().is_some());
    until(|| async { engine.pending().is_none().then_some(()) }).await;
    let asked_again = setup.fake.asked();
    assert_eq!(asked_again.len(), asked + 1);
    // Nothing is new, and the number says so.
    assert_eq!(asked_again[asked], asked_again[asked - 1]);
}

#[tokio::test]
async fn all_phones_go_only_when_someone_removes_them() {
    let setup = Setup::with(QUICK, false).await;
    setup.fake.uses_lines(true);
    setup.fake.start_again();
    assert!(setup.add("101").await);
    let desk = devices(&setup.fake.site().unwrap())[0].clone();
    // They are all broken, which nobody has asked for.
    setup.sql("UPDATE devices SET digest = 'x'").await;
    setup.engine.update();
    setup.until_reason("remove every phone").await;
    assert_eq!(devices(&setup.fake.site().unwrap()), [&desk]);
    let (_, allow) = setup.fake.asked().pop().unwrap();
    assert_eq!(allow, Allow::default());

    assert!(setup.remove(&desk).await);
    assert!(devices(&setup.fake.site().unwrap()).is_empty());
    let (_, allow) = setup.fake.asked().pop().unwrap();
    assert!(allow.remove_all_phones && !allow.other_database && !allow.remove_emergency);
}

/// An older release can come back that has kept a site with a route. The lines are left out for it,
/// and that is no accident.
#[tokio::test]
async fn routes_go_only_from_an_engine_that_uses_no_lines() {
    let setup = Setup::new().await;
    for uses_lines in [false, true, false] {
        setup.fake.stop();
        setup.until_connected(false).await;
        setup.fake.uses_lines(uses_lines);
        let asked = setup.fake.asked().len();
        setup.fake.start_again();
        setup.until_connected(true).await;
        assert!(setup.engine.apply().await);
        let asked = setup.fake.asked().split_off(asked);
        assert!(!asked.is_empty());
        for (_, allow) in asked {
            assert_eq!(allow.remove_emergency, !uses_lines);
            assert!(!allow.remove_all_phones && !allow.other_database);
        }
    }
}

/// A site that has lost one by accident is refused, and the engine keeps its own.
#[tokio::test]
async fn an_office_loses_its_last_route_only_when_somebody_has_said_so() {
    const NOBODY: &str = "UPDATE lines SET callback = NULL";
    const SOMEBODY: &str =
        "UPDATE lines SET callback = (SELECT id FROM extensions WHERE number = '101')";
    const REFUSED: &str = "the last route to emergency services of office 1";
    let mut setup = Setup::with(QUICK, false).await;
    setup.fake.uses_lines(true);
    setup.fake.start_again();
    setup.store("101").await;
    setup.store_line(&Vault::new([1; 32])).await;
    setup
        .sql(
            "UPDATE lines SET user = NULL, password = NULL, password_since = NULL, register = NULL",
        )
        .await;
    setup.sql(SOMEBODY).await;
    assert!(setup.engine.apply().await);
    let with_route = setup.fake.site().unwrap();
    let routes = |setup: &Setup| setup.fake.site().unwrap().emergency.len();
    let allowed = |setup: &Setup| setup.fake.asked().pop().unwrap().1;
    assert_eq!((routes(&setup), allowed(&setup)), (1, Allow::default()));

    setup.sql(NOBODY).await;
    setup.engine.update();
    setup.until_reason(REFUSED).await;
    assert_eq!((routes(&setup), allowed(&setup)), (1, Allow::default()));
    // That the data waits says nothing about routes.
    setup.starts_anew(Some(Waits::NoMachine));
    setup.until_reason(REFUSED).await;
    assert!(!allowed(&setup).remove_emergency);
    assert_eq!(routes(&setup), 1);

    setup.starts_anew(None);
    setup.sql(SOMEBODY).await;
    assert!(setup.engine.apply().await);
    let mark = "UPDATE site SET route_removed = -1";
    setup.sql(&format!("{NOBODY}; {mark}")).await;
    assert!(setup.engine.apply().await);
    let meant = Allow {
        remove_emergency: true,
        ..Allow::default()
    };
    assert_eq!((routes(&setup), allowed(&setup)), (0, meant));
    // The engine has it now, so whatever comes next is an accident again.
    assert!(setup.add("102").await);
    assert_eq!(allowed(&setup), Allow::default());

    // It goes back to an older site, while this server is away as well.
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.has(Some(with_route));
    setup.starts_anew(None);
    setup.fake.start_again();
    until(|| async { (routes(&setup) == 0).then_some(()) }).await;
    assert_eq!(allowed(&setup), meant);

    setup.sql(SOMEBODY).await;
    assert!(setup.engine.apply().await);
    setup.sql(NOBODY).await;
    setup.engine.update();
    setup.until_reason(REFUSED).await;
    assert_eq!((routes(&setup), allowed(&setup)), (1, Allow::default()));
}

/// The key is read when this server starts. While it is gone, everything else goes on, and once it
/// is back, the engine gets the password without a change that somebody makes.
#[tokio::test]
async fn a_line_goes_without_its_password_only_while_nobody_can_read_it() {
    let vault = Arc::new(Vault::new([1; 32]));
    let mut setup = Setup::with(QUICK, false).await;
    setup.fake.uses_lines(true);
    setup.fake.start_again();
    setup.store("101").await;
    setup.store_line(&vault).await;
    assert!(setup.engine.apply().await);
    let told = |setup: &Setup| {
        let site = setup.fake.site().unwrap();
        let sign_in = site.trunks[0].sign_in.clone();
        (site.revision, sign_in.unwrap().password)
    };
    let real = TrunkPassword::This(Secret::parse("example").unwrap());

    let (first, password) = told(&setup);
    assert_eq!(password, TrunkPassword::Kept);
    assert_eq!(setup.engine.problems(), []);
    assert!(setup.add("102").await, "phones do not wait for it");
    let (second, _) = told(&setup);
    assert!(second > first);

    for (has_key, is_new) in [
        (false, false),
        (true, true),
        // Not again and again.
        (true, false),
        // The engine keeps the one that it has, so this is nothing new.
        (false, false),
        (true, true),
    ] {
        let (before, _) = told(&setup);
        let vault = has_key.then(|| vault.clone());
        setup.db = setup.db.clone().with_vault(vault);
        setup.starts_anew(None);
        setup.until_nothing_waits().await;
        let (after, password) = told(&setup);
        assert_eq!(after > before, is_new, "{has_key}");
        assert_eq!(password == real, has_key);
    }
}

/// Not with a site that lacks it, and not with one that the engine would refuse. It goes on by
/// itself once somebody has repaired the row.
#[tokio::test]
async fn with_an_office_that_is_broken_the_engine_gets_nothing() {
    let setup = Setup::new().await;
    let asked = setup.fake.asked().len();
    setup.sql("UPDATE offices SET name = ''").await;
    setup.store("102").await;
    setup.engine.update();
    setup.until_reason("because office 1 in the server's").await;
    let problems = setup.engine.problems();
    let rows: Vec<_> = problems.iter().map(|broken| &*broken.row).collect();
    assert_eq!(rows, ["office 1"]);
    assert_eq!(setup.fake.asked().len(), asked);
    assert!(setup.engine.is_connected() && setup.engine.link_trouble().is_none());

    setup.sql("UPDATE offices SET name = 'Office'").await;
    setup.until_nothing_waits().await;
    assert!(has(&setup.fake.site().unwrap(), "102"));
    assert_eq!(setup.engine.problems(), []);
}

/// The change is in use, and the engine goes on trying to save it.
#[tokio::test]
async fn the_engine_says_whether_the_changes_are_saved() {
    let setup = Setup::new().await;
    setup.fake.goes_wrong(Fault::CannotSave);
    let asked = setup.fake.asked().len();
    assert!(setup.add("102").await);
    let unsaved = setup.engine.pending().unwrap();
    assert_eq!(unsaved.reason, NOT_SAVED);
    // Another connection to the same engine changes nothing.
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.start_again();
    setup.until_connected(true).await;
    setup.wait_in_vain().await;
    assert_eq!(setup.engine.pending(), Some(unsaved));
    setup.fake.goes_wrong(Fault::None);
    setup.until_nothing_waits().await;
    assert_eq!(setup.fake.asked().len(), asked + 1);

    // It can also lose what it had saved.
    setup.fake.goes_wrong(Fault::CannotSave);
    setup.fake.has(setup.fake.site());
    setup.until_reason(NOT_SAVED).await;
    setup.fake.goes_wrong(Fault::None);
    setup.until_nothing_waits().await;
    assert_eq!(setup.fake.asked().len(), asked + 1);

    // What it says about another site says nothing about this one.
    setup.fake.goes_wrong(Fault::CannotSave);
    setup.fake.has(Some(link::Site {
        revision: 1,
        ..setup.fake.site().unwrap()
    }));
    let status = || async { setup.engine.status().filter(|now| now.revision == 1) };
    assert!(!until(status).await.saved);
    setup.wait_in_vain().await;
    assert_eq!(setup.engine.pending(), None);
}

/// That would end the calls that work with the site before it.
#[tokio::test]
async fn a_site_that_was_set_aside_is_not_sent_again() {
    let setup = Setup::new().await;
    let before = setup.fake.site().unwrap();
    assert!(setup.add("102").await);
    let asked = setup.fake.asked().len();
    setup.sets_aside(before.clone()).await;
    assert_eq!(setup.engine.set_aside().unwrap().in_use, InUse::Previous);
    setup.until_reason("uses what was set before").await;
    setup.wait_in_vain().await;
    // Not even when someone looks whether there is anything new.
    assert!(!setup.engine.apply().await);
    assert_eq!(setup.fake.asked().len(), asked);
    assert_eq!(setup.fake.site(), Some(before));

    assert!(setup.add("103").await, "a change is something else");
    let site = setup.fake.site().unwrap();
    assert!(has(&site, "102") && has(&site, "103"));
    assert_eq!(setup.engine.set_aside(), None);
    setup.until_nothing_waits().await;

    // The engine goes on saying which one it was for a while. That is not the one that it has now.
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.start_again();
    setup.until_connected(true).await;
    setup.wait_in_vain().await;
    assert_eq!(setup.engine.set_aside(), None);
    assert_eq!(setup.fake.asked().len(), asked + 1);
}

#[tokio::test]
async fn someone_can_have_a_site_tried_again() {
    let setup = Setup::new().await;
    let site = setup.fake.site().unwrap();
    let before = link::Site {
        revision: 1,
        ..site.clone()
    };
    setup.sets_aside(before).await;
    let by = Caller::admin();
    setup.db.try_site_again(&by).await.unwrap();
    assert!(setup.engine.apply().await);
    let again = setup.fake.site().unwrap();
    assert!(again.revision > site.revision);
    assert_eq!(again.extensions, site.extensions);
    assert_eq!(setup.engine.set_aside(), None);
}

/// The disk of the engine takes nothing, so it cannot say which site it has failed with.
#[tokio::test]
async fn a_site_that_the_engine_comes_back_without_has_to_wait() {
    let timing = EngineTiming {
        relapse_first: Duration::from_millis(300),
        relapse_later: Duration::from_secs(3),
        ..QUICK
    };
    let setup = Setup::with(timing.clone(), false).await;
    setup.fake.start_again();
    assert!(setup.add("101").await);
    let before = setup.fake.site().unwrap();
    assert!(setup.add("102").await);
    let newest = |site: &link::Site| has(site, "102");
    // Somebody may only have restarted it.
    setup.goes_back_to(Some(&before)).await;
    setup.fake.until(newest).await;
    setup.until_nothing_waits().await;
    assert_eq!(setup.engine.set_aside(), None);

    for wait in [timing.relapse_first, timing.relapse_later] {
        let start = SystemTime::now();
        setup.goes_back_to(Some(&before)).await;
        let aside = until(|| async { setup.engine.set_aside() }).await;
        assert_eq!(aside.in_use, InUse::Previous);
        let again_at = aside.again_at.unwrap();
        assert!(again_at >= start + wait, "{wait:?}");
        assert!(again_at < start + wait * 8, "{wait:?}");
        // Not even when someone looks whether there is anything new.
        setup.engine.update();
        setup.fake.until(newest).await;
        assert!(SystemTime::now() >= again_at, "{wait:?}");
    }
    setup.until_nothing_waits().await;
    assert_eq!(setup.engine.set_aside(), None);
    setup.mailed(&[CHANGE_FAILS]).await;
    let mail = setup.mails().await.remove(0).text;
    assert!(mail.contains("keeps going back to an older"), "{mail}");
}

/// Its disk takes nothing either, so it cannot say why it was gone. All calls end each time.
#[tokio::test]
async fn a_site_that_the_engine_never_answers_has_to_wait() {
    let timing = EngineTiming {
        retry_first: Duration::from_millis(100),
        retry_longest: Duration::from_secs(1),
        relapse_first: Duration::from_secs(3),
        ..QUICK
    };
    let setup = Setup::with(timing.clone(), false).await;
    setup.fake.start_again();
    assert!(setup.add("101").await);
    let before = setup.fake.site().unwrap();
    let asked = setup.fake.asked().len();
    setup.fake.goes_wrong(Fault::DiesBeforeSaving);
    let start = Instant::now();
    setup.store("102").await;
    setup.engine.update();
    let aside = until(|| async { setup.engine.set_aside() }).await;
    assert_eq!(aside.in_use, InUse::Previous);
    // It was tried once more at once. Then it had to wait, and after that for longer.
    assert!(start.elapsed() >= timing.retry_first * 3);
    setup.until_reason("keeps going back to an older").await;
    setup.wait_in_vain().await;
    assert_eq!(setup.fake.asked().len(), asked + 3);

    // After a while it gets it once.
    until(|| async { (setup.fake.asked().len() > asked + 3).then_some(()) }).await;
    assert!(SystemTime::now() >= aside.again_at.unwrap());
    let much_later = SystemTime::now() + Duration::from_secs(30 * 60);
    until(|| async {
        setup
            .engine
            .set_aside()?
            .again_at
            .filter(|at| *at > much_later)
    })
    .await;
    setup.wait_in_vain().await;
    assert_eq!(setup.fake.asked().len(), asked + 4);
    assert_eq!(setup.fake.site(), Some(before));

    // A change is something else.
    setup.fake.goes_wrong(Fault::None);
    assert!(setup.add("103").await);
    assert_eq!(setup.fake.asked().len(), asked + 5);
    assert_eq!(setup.engine.set_aside(), None);
}

/// It can be what repairs it, or the removal of a stolen phone.
#[tokio::test]
async fn a_change_never_waits_for_a_site_that_has_to() {
    let setup = Setup::new().await;
    let before = setup.fake.site().unwrap();
    assert!(setup.add("102").await);
    let failed = async || {
        setup.goes_back_to(Some(&before)).await;
        setup.fake.until(|site| *site != before).await;
        setup.goes_back_to(Some(&before)).await;
        setup.until_reason("keeps going back to an older").await;
        assert!(!setup.engine.apply().await, "nothing is new");
        assert_eq!(setup.fake.site().as_ref(), Some(&before));
    };
    failed().await;
    assert!(setup.add("103").await);
    let site = setup.fake.site().unwrap();
    assert!(has(&site, "102") && has(&site, "103"));

    // The new one is counted for itself.
    failed().await;
    setup.db.try_site_again(&Caller::admin()).await.unwrap();
    assert!(setup.engine.apply().await);
    assert_eq!(setup.fake.site().unwrap().extensions, site.extensions);
    assert_eq!(setup.engine.set_aside(), None);
}

/// Then the engine decides when to try again.
#[tokio::test]
async fn a_site_that_the_engine_names_is_not_tried_after_a_while() {
    let timing = EngineTiming {
        relapse_first: Duration::from_millis(50),
        relapse_later: Duration::from_millis(50),
        ..QUICK
    };
    let setup = Setup::with(timing, false).await;
    setup.fake.start_again();
    assert!(setup.add("101").await);
    let before = setup.fake.site().unwrap();
    assert!(setup.add("102").await);
    setup.goes_back_to(Some(&before)).await;
    setup.fake.until(|site| has(site, "102")).await;
    setup.until_nothing_waits().await;
    let asked = setup.fake.asked().len();
    setup.sets_aside(before).await;
    assert_eq!(setup.engine.set_aside().unwrap().again_at, None);
    setup.wait_in_vain().await;
    assert_eq!(setup.fake.asked().len(), asked);
}

/// It has no calls that could end, and all phones wait.
#[tokio::test]
async fn an_engine_without_any_site_gets_one_at_once() {
    let setup = Setup::new().await;
    for _ in 0..4 {
        setup.goes_back_to(None).await;
        setup.fake.until(|site| has(site, "101")).await;
    }
}

/// Somebody restarts it now and then, and its disk is still broken.
#[tokio::test]
async fn a_site_that_has_worked_for_long_does_not_wait() {
    let timing = EngineTiming {
        relapse_later: Duration::from_millis(400),
        ..QUICK
    };
    let setup = Setup::with(timing, false).await;
    setup.fake.start_again();
    assert!(setup.add("101").await);
    let before = setup.fake.site().unwrap();
    setup.fake.goes_wrong(Fault::CannotSave);
    assert!(setup.add("102").await);
    for _ in 0..4 {
        setup.until_reason("cannot save them to its disk").await;
        // Someone looks whether there is anything new, and that is no new beginning.
        sleep(Duration::from_millis(250)).await;
        assert!(setup.engine.apply().await);
        sleep(Duration::from_millis(250)).await;
        setup.fake.stop();
        setup.fake.has(Some(before.clone()));
        setup.fake.start_again();
        setup.fake.until(|site| has(site, "102")).await;
    }
}

const CHANGE_FAILS: &str = "The last change to the phones does not work";
const LITTLE_WORKS: &str = "Phones may not work";

/// For that it needs no server, and gets nothing from this one.
#[tokio::test]
async fn the_engine_tries_a_site_again_by_itself() {
    let setup = Setup::new().await;
    let site = setup.fake.site().unwrap();
    let asked = setup.fake.asked().len();
    setup.sets_aside(site.for_emergency()).await;
    let aside = setup.engine.set_aside().unwrap();
    assert_eq!(aside.in_use, InUse::EmergencyOnly);
    setup.until_reason("desk phones may not work").await;
    setup.mailed(&[LITTLE_WORKS]).await;

    setup.fake.has(Some(site.clone()));
    setup.until_nothing_waits().await;
    assert_eq!(setup.engine.set_aside(), None);
    // It fails at once, so all is as it was before.
    setup.sets_aside(site.for_emergency()).await;
    assert_eq!(setup.engine.set_aside(), Some(aside));
    setup.mailed(&[LITTLE_WORKS]).await;

    // The one before works at least.
    let before = link::Site {
        revision: 1,
        ..site.clone()
    };
    setup.fake.has(Some(before));
    setup.until_reason("uses what was set before").await;
    assert_eq!(setup.engine.set_aside().unwrap().in_use, InUse::Previous);
    setup.mailed(&[LITTLE_WORKS, CHANGE_FAILS]).await;

    // It has started again for the next try.
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.has(Some(site));
    setup.fake.start_again();
    setup.until_nothing_waits().await;
    assert_eq!(setup.engine.set_aside(), None);
    assert_eq!(setup.fake.asked().len(), asked);
}

/// One for each thing that has happened.
#[tokio::test]
async fn a_mail_says_that_a_change_does_not_work() {
    let timing = EngineTiming {
        settled_after: Duration::from_millis(50),
        ..QUICK
    };
    let setup = Setup::with(timing, false).await;
    setup.fake.start_again();
    assert!(setup.add("101").await);
    let first = setup.fake.site().unwrap();
    assert!(setup.add("102").await);
    let second = setup.fake.site().unwrap();
    setup.sets_aside(first.clone()).await;
    setup.mailed(&[CHANGE_FAILS]).await;
    // The connection ends and comes back, and nothing is new.
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.start_again();
    setup.until_connected(true).await;
    setup.mailed(&[CHANGE_FAILS]).await;

    // It works for a while, and then it does not.
    setup.fake.has(Some(second));
    setup.until_nothing_waits().await;
    setup.wait_in_vain().await;
    setup.sets_aside(first).await;
    setup.mailed(&[CHANGE_FAILS; 2]).await;
}

/// There are only a few such mails a day. The one that had to wait still comes.
#[tokio::test]
async fn a_mail_that_finds_no_room_today_comes_later() {
    let setup = Setup::new().await;
    let site = setup.fake.site().unwrap();
    assert!(setup.add("102").await);
    setup
        .sql(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 6) \
             INSERT INTO engine_mails (at) SELECT unixepoch() FROM n",
        )
        .await;
    setup.sets_aside(site).await;
    setup.wait_in_vain().await;
    setup.mailed(&[]).await;
    let a_day_goes_by = "UPDATE engine_mails SET at = at - 86401";
    setup.sql(a_day_goes_by).await;
    setup.mailed(&[CHANGE_FAILS]).await;
}

/// Whoever reads that can end it.
#[tokio::test]
async fn the_reason_names_a_program_that_holds_the_database() {
    let setup = Setup::new().await;
    setup.fake.stop();
    setup.until_connected(false).await;
    assert!(!setup.add("102").await);
    let other = setup.hold_database().await;
    setup.fake.start_again();
    setup.until_reason("Another program holds").await;
    drop(other);
    setup.until_nothing_waits().await;
}

/// The engine has the site from before a phone was stolen.
#[tokio::test]
async fn a_mail_names_the_removed_phones_that_work_again() {
    let setup = Setup::new().await;
    let stolen = setup.pair("101").await;
    assert!(setup.engine.apply().await);
    let before = setup.fake.site().unwrap();
    let phones: Vec<DeviceId> = devices(&before).into_iter().cloned().collect();
    assert_eq!(phones.len(), 2);
    assert!(setup.remove(&stolen).await);
    setup.fake.has_signed_in(&phones);
    setup.sets_aside(before).await;
    setup.mailed(&[CHANGE_FAILS]).await;
    let mail = setup.mails().await.remove(0);
    assert_eq!(mail.address.expose(), "sam@office.example");
    let named = format!("signed in again:\n- {stolen} of extension 101\n");
    assert!(mail.text.ends_with(&named), "{}", mail.text);
}

/// Hardly any phone is signed in when the engine has just started.
#[tokio::test]
async fn one_more_mail_comes_with_the_first_removed_phone() {
    let setup = Setup::new().await;
    let stolen = [setup.pair("101").await, setup.pair("101").await];
    assert!(setup.engine.apply().await);
    let before = setup.fake.site().unwrap();
    for phone in &stolen {
        assert!(setup.remove(phone).await);
    }
    setup.sets_aside(before.clone()).await;
    setup.mailed(&[CHANGE_FAILS]).await;
    let known: Vec<DeviceId> = devices(&setup.fake.asked().last().unwrap().0)
        .into_iter()
        .cloned()
        .collect();
    setup.fake.has_signed_in(&known);
    setup.mailed(&[CHANGE_FAILS]).await;

    let [first, second] = &stolen;
    setup.fake.has_signed_in(std::slice::from_ref(first));
    let both = [CHANGE_FAILS, "A removed phone works again"];
    setup.mailed(&both).await;
    let mail = setup.mails().await.remove(1);
    let named = format!("have done so:\n- {first} of extension 101\n\n");
    assert!(mail.text.contains(&named), "{}", mail.text);
    // The page names every one.
    setup.fake.has_signed_in(&[first.clone(), second.clone()]);
    setup.mailed(&both).await;
}

/// Then the engine can know numbers that this database has never given. What was removed since is
/// back, so somebody has to look first.
#[tokio::test]
async fn an_older_copy_gives_the_engine_nothing_until_the_server_starts_anew() {
    let (logged, _guard) = capture(tracing::Level::WARN);
    let mut setup = Setup::new().await;
    let phone = setup.pair("101").await;
    assert!(setup.engine.apply().await);
    assert_eq!(setup.db.older_copy().await.unwrap(), None);
    let asked = setup.fake.asked().len();
    let newest = setup.knows_a_newer_site().await;
    setup.until_reason("so it is an older copy").await;
    let changed = timeout(Duration::from_secs(20), setup.gate.clone().until_changed());
    changed.await.unwrap();
    assert!(setup.db.older_copy().await.unwrap().is_some());
    assert_eq!(setup.fake.asked().len(), asked);
    assert!(logged.text().contains("so the data is an older copy"));

    // Desk phones have to reach emergency services. Apps have to wait.
    let before = setup.fake.site().unwrap();
    assert!(devices(&before).contains(&&phone));
    setup.starts_anew(Some(Waits::OlderCopy));
    let new = setup.fake.until(|site| site.revision > newest).await;
    let mut wanted = before.extensions;
    wanted[0].devices.retain(|device| device.id != phone);
    assert_eq!(new.extensions, wanted);
    assert_eq!(new.extensions[0].devices.len(), 1);
    setup.until_nothing_waits().await;

    // An office can have only apps.
    let desk = new.extensions[0].devices[0].id.clone();
    assert!(setup.remove(&desk).await);
    assert!(devices(&setup.fake.site().unwrap()).is_empty());

    // Somebody has run the command.
    setup.sql("UPDATE site SET older_since = NULL").await;
    setup.starts_anew(None);
    setup.fake.until(|site| devices(site) == [&phone]).await;
}

/// The release before is back, and with it the data from before the trial. Nobody could change
/// anything in between.
#[tokio::test]
async fn while_an_update_is_tried_a_newer_site_says_nothing() {
    let setup = Setup::new().await;
    fs::write(setup.dir.path().join("trial/trial"), "").unwrap();
    let before = setup.fake.site().unwrap();
    let newest = setup.knows_a_newer_site().await;
    let new = setup.fake.until(|site| site.revision > newest).await;
    assert_eq!(new.extensions, before.extensions);
    setup.until_nothing_waits().await;
    assert_eq!(setup.engine.set_aside(), None);
    assert_eq!(setup.db.older_copy().await.unwrap(), None);
}

/// Nobody can say then which of the two it is, so nothing may hide it.
#[tokio::test]
async fn without_the_folder_a_newer_site_stays_as_it_is() {
    let mut setup = Setup::new().await;
    let folder = setup.dir.path().join("trial");
    fs::remove_dir(&folder).unwrap();
    // Nothing else is wrong with that.
    assert!(setup.add("102").await);
    let asked = setup.fake.asked().len();
    let newest = setup.knows_a_newer_site().await;
    for _ in 0..2 {
        setup
            .until_reason("The compose file lacks the line for it")
            .await;
        setup.wait_in_vain().await;
        assert_eq!(setup.fake.asked().len(), asked);
        assert!(!setup.db.has_given(newest).await.unwrap());
        assert_eq!(setup.db.older_copy().await.unwrap(), None);
        setup.starts_anew(None);
    }
    fs::create_dir(folder).unwrap();
    setup.until_reason("so it is an older copy").await;
}

/// Whoever has made it still waits for the answer.
#[tokio::test]
async fn a_change_is_sent_again_at_once_when_the_connection_ends() {
    let hour = Duration::from_secs(60 * 60);
    let timing = EngineTiming {
        retry_first: hour,
        retry_longest: hour,
        ..QUICK
    };
    let setup = Setup::with(timing, false).await;
    setup.fake.start_again();
    assert!(setup.add("101").await);
    setup.fake.goes_wrong(Fault::DropsOneSite);
    assert!(setup.add("102").await);
    assert_eq!(setup.fake.hellos(), 2);
}

/// Each of them is tried at once as well. One can be that a stolen phone was removed, which works
/// until the engine knows.
#[tokio::test]
async fn changes_do_not_put_off_the_next_try() {
    let timing = EngineTiming {
        retry_longest: Duration::from_secs(60 * 60),
        ..QUICK
    };
    let setup = Setup::with(timing, false).await;
    setup.fake.start_again();
    assert!(setup.add("101").await);
    setup.fake.stop();
    setup.until_connected(false).await;
    for number in 200..220 {
        assert!(!setup.add(&number.to_string()).await, "{number}");
    }
    setup.fake.start_again();
    setup.until_nothing_waits().await;

    // The same when the engine is there and takes none of them.
    setup.fake.goes_wrong(Fault::IsBusy);
    let before = setup.fake.asked().len();
    for number in 300..320 {
        assert!(!setup.add(&number.to_string()).await, "{number}");
    }
    setup.wait_in_vain().await;
    let asked = setup.fake.asked().len() - before;
    assert!(asked < 40, "each once, and a few more: {asked}");
    setup.fake.goes_wrong(Fault::None);
    setup.until_nothing_waits().await;
}

/// The pages say what a call to emergency services would find, so they cannot wait for the second
/// time that the engine is asked.
#[tokio::test]
async fn the_engine_is_asked_how_it_is_at_every_start() {
    let timing = EngineTiming {
        ask_every: Duration::from_secs(60 * 60),
        ..QUICK
    };
    let setup = Setup::with(timing, false).await;
    for _ in 0..20 {
        setup.fake.start_again();
        until(|| async { setup.engine.status() }).await;
        setup.fake.stop();
        setup.until_connected(false).await;
        assert!(setup.engine.status().is_none());
    }
}

/// It can only come from an engine whose data is damaged.
#[tokio::test]
async fn a_number_that_nothing_can_follow_is_told() {
    let setup = Setup::new().await;
    let last = link::Site {
        revision: limits::LAST_REVISION,
        ..setup.fake.site().unwrap()
    };
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.has(Some(last));
    setup.fake.start_again();
    setup.until_reason("no later one can follow").await;
    assert!(setup.engine.is_connected(), "phones can still be woken");
}

/// What was left out for the engine can be all that there is. That is an accident, so what the
/// server allows has to stay as it was.
#[tokio::test]
async fn phones_that_the_engine_refuses_are_not_removed() {
    let setup = Setup::with(QUICK, false).await;
    setup.fake.uses_lines(true);
    setup.fake.start_again();
    assert!(setup.add("101").await);
    let site = setup.fake.site().unwrap();
    setup.fake.dislikes(&["extension 101"]);
    let asked = setup.fake.asked().len();
    assert!(!setup.engine.apply().await);
    assert!(setup.reason().contains("remove every phone"));
    assert_eq!(setup.fake.site(), Some(site));
    let asked = setup.fake.asked().split_off(asked);
    assert!(asked.len() >= 2 && asked[1].0.extensions.is_empty());
    assert!(asked.iter().all(|(_, allow)| *allow == Allow::default()));
}

/// It would say no again, and somebody has to know.
#[tokio::test]
async fn a_change_that_the_engine_refuses_twice_is_not_sent_again() {
    let setup = Setup::new().await;
    setup.fake.dislikes(&["extension 102", "extension 103"]);
    setup.fake.names(1);
    let asked = setup.fake.asked().len();
    setup.store("102").await;
    assert!(!setup.add("103").await);
    let reason = "because of extension 103: This engine does not like it.";
    assert!(setup.reason().ends_with(reason), "{}", setup.reason());
    setup.wait_in_vain().await;
    assert_eq!(setup.fake.asked().len(), asked + 2);
    setup.fake.names(2);
    assert!(setup.add("104").await, "the next change gets two tries too");
    assert_eq!(setup.fake.asked().len(), asked + 4);
}

#[tokio::test]
async fn the_engine_says_how_it_is() {
    let setup = Setup::new().await;
    setup.fake.has_legs(3);
    let with_calls = || async { setup.engine.status().filter(|status| status.legs == 3) };
    let status = until(with_calls).await;
    assert_eq!(status.revision, setup.fake.site().unwrap().revision);
    // Nobody knows any more how it is.
    setup.fake.stop();
    setup.until_connected(false).await;
    assert_eq!(setup.engine.status(), None);
}

/// Otherwise it is asked, and looked for, only now and then.
#[tokio::test]
async fn whoever_looks_knows_more_a_moment_later() {
    let hour = Duration::from_secs(60 * 60);
    let rarely = EngineTiming {
        ask_every: hour,
        retry_first: hour,
        retry_longest: hour,
        ..QUICK
    };
    let setup = Setup::with(rarely, false).await;
    until(|| async { setup.engine.link_trouble() }).await;
    setup.fake.start_again();
    sleep(Duration::from_millis(50)).await;
    assert!(!setup.engine.is_connected());
    let gone = setup.engine.look();
    assert!(gone.away.is_some() && !gone.has_site && gone.legs.is_none());
    until(|| async { (setup.engine.pending().is_none()).then_some(()) }).await;

    until(|| async { setup.engine.status() }).await;
    setup.fake.has_legs(3);
    setup.fake.has_emergency_legs(1);
    setup.wait_in_vain().await;
    assert_eq!(setup.engine.status().unwrap().legs, 0);
    let now = Instant::now();
    let old = setup.engine.look();
    assert!(old.away.is_none() && old.has_site);
    assert!(old.legs.is_some_and(|legs| legs.asked < now));
    let with_calls = || async { setup.engine.status().filter(|status| status.legs == 3) };
    until(with_calls).await;
    let new = setup.engine.look().legs.unwrap();
    assert!(new.asked > now && new.asked < Instant::now());
    assert_eq!((new.ordinary, new.emergency), (3, 1));

    setup.fake.goes_wrong(Fault::IsSlow);
    setup.store("101").await;
    setup.engine.update();
    assert!(!setup.engine.look().has_site);
}

/// Another try does not begin the time anew.
#[tokio::test]
async fn it_counts_for_how_long_the_engine_has_been_gone() {
    let setup = Setup::with(QUICK, false).await;
    let away = || setup.engine.look().away;
    let first = away().unwrap();
    let a_while = Duration::from_millis(300);
    sleep(a_while).await;
    assert!(away().unwrap() >= first + a_while);
    setup.fake.start_again();
    setup.until_connected(true).await;
    assert_eq!(away(), None);
    let there = setup.engine.link();
    sleep(a_while).await;
    let still = setup.engine.link();
    assert!(there.is_up && still.is_up && still.since == there.since);
    assert!(still.lasts() >= a_while);
    let stopped = Instant::now();
    setup.fake.stop();
    setup.until_connected(false).await;
    assert!(away().unwrap() <= stopped.elapsed());
}

#[tokio::test]
async fn it_counts_how_often_the_engine_was_lost() {
    let setup = Setup::new().await;
    for is_third in [false, false, true] {
        assert!(!setup.engine.comes_and_goes());
        setup.fake.stop();
        setup.until_connected(false).await;
        // To try in vain is nothing new.
        setup.until_trouble(Some("unreachable")).await;
        sleep(QUICK.retry_longest * 3).await;
        assert_eq!(setup.engine.comes_and_goes(), is_third);
        setup.fake.start_again();
        setup.until_connected(true).await;
    }
    assert!(setup.engine.comes_and_goes(), "also when it is there");
}

/// Such as once a minute while its disk is full.
#[test]
fn a_connection_that_this_server_ends_is_not_lost() {
    let mut progress = Progress::new(Reach::default());
    for _ in 0..3 {
        progress.set_link(true);
        progress.end(&Trouble::JournalNotSaved);
        progress.end(&Trouble::Gone);
    }
    assert_eq!(progress.lost, [None; 3]);
    for trouble in [Trouble::Gone, Trouble::Silent] {
        progress.set_link(true);
        progress.end(&trouble);
    }
    let [newest, second, third] = progress.lost;
    assert!(newest >= second && second.is_some() && third.is_none());
}

/// Nobody knows how long it was on its way.
#[tokio::test]
async fn a_status_that_nobody_asked_for_is_old() {
    let timing = EngineTiming {
        ask_every: Duration::from_secs(60 * 60),
        ..QUICK
    };
    let setup = Setup::with(timing, false).await;
    setup.fake.start_again();
    let mut status = until(|| async { setup.engine.status() }).await;
    setup.until_nothing_waits().await;
    let now = Instant::now();
    status.legs = 5;
    setup.fake.says(&Event::Status(status));
    let with_calls = || async { setup.engine.status().filter(|status| status.legs == 5) };
    until(with_calls).await;
    let legs = setup.engine.look().legs.unwrap();
    assert!(legs.ordinary == 5 && legs.asked < now);
}

/// `rusterisk-server calls` has 3 seconds, and what the engine says matters more than the record.
#[tokio::test]
async fn whoever_holds_the_database_does_not_hide_calls() {
    let setup = Setup::new().await;
    setup.fake.has_emergency_legs(2);
    let in_calls = || async { (setup.engine.status()).filter(|status| status.emergency_legs == 2) };
    until(in_calls).await;
    let _other = setup.hold_database().await;
    let start = Instant::now();
    let answer = calls::look(&setup.engine, &setup.db).await;
    assert!(start.elapsed() < Duration::from_millis(2500));
    assert_eq!(answer.last_emergency, LastEmergency::Unknown);
    assert_eq!(answer.code(), 9);
}

/// It reads what strangers send, so one day somebody else may speak for it.
#[tokio::test]
async fn what_the_engine_says_has_a_limit() {
    let timing = EngineTiming {
        ask_every: Duration::from_secs(60 * 60),
        ..QUICK
    };
    let setup = Setup::with(timing, false).await;
    setup.fake.start_again();
    let mut status = until(|| async { setup.engine.status() }).await;
    status.phones = vec![phone(&new_device_id()); limits::DEVICES + 1];
    status.version = "1\n".repeat(500).into();
    setup.fake.says(&Event::Status(status));
    let said = || async { setup.engine.status().filter(|now| &*now.version != "0.1.0") };
    let status = until(said).await;
    assert_eq!(status.phones.len(), limits::DEVICES);
    assert_eq!(*status.version, "1 ".repeat(100));
}

#[tokio::test]
async fn the_engine_says_when_phones_have_to_be_woken() {
    let mut setup = Setup::new().await;
    let call = ::types::CallId::parse("00000000-0000-4000-8000-000000000001").unwrap();
    let (extension, answered) = (setup.fake.id_of("101"), true);
    setup.fake.says(&Event::Ring { call, extension });
    setup.fake.says(&Event::RingOver { call, answered });
    let started = WakeEvent::Started { call, extension };
    assert_eq!(setup.wakes.recv().await, Some(started));
    let ended = WakeEvent::Ended { call, answered };
    assert_eq!(setup.wakes.recv().await, Some(ended));
}

#[tokio::test]
async fn what_a_push_can_reach_is_part_of_the_site() {
    let setup = Setup::new().await;
    let phone = setup.pair("101").await;
    setup
        .sql(
            "UPDATE devices SET push_provider = 'fcm', push_token = 'x',
             push_environment = 'production' WHERE kind = 'mobile'",
        )
        .await;
    let can_wake = |site: &link::Site| {
        let mut devices = site.extensions.iter().flat_map(|e| &e.devices);
        devices.any(|device| device.id == phone && device.can_wake)
    };
    assert!(setup.engine.apply().await);
    assert!(!can_wake(&setup.fake.site().unwrap()));
    let asked = setup.fake.asked().len();
    setup.engine.set_reach(Reach::default());
    assert!(setup.engine.apply().await);
    assert_eq!(setup.fake.asked().len(), asked + 1, "that was nothing new");
    setup.engine.set_reach(Reach {
        apns: false,
        fcm: true,
    });
    setup.fake.until(can_wake).await;
}

#[tokio::test]
async fn both_sides_show_that_they_are_alive() {
    let setup = Setup::new().await;
    // For longer than the silence that counts.
    let alives = setup.fake.alives() + 40;
    until(|| async { (setup.fake.alives() > alives).then_some(()) }).await;
    assert_eq!(setup.fake.hellos(), 1, "it is still the same connection");
    assert!(setup.engine.is_connected());
}

#[tokio::test]
async fn the_log_says_once_that_a_phone_may_still_ring() {
    let (logged, _guard) = capture(tracing::Level::WARN);
    let setup = Setup::with(IMPATIENT, false).await;
    setup.add("101").await;
    setup.add("102").await;
    let text = "a removed phone may still ring. The call engine: ";
    assert_eq!(logged.text().matches(text).count(), 1, "{}", logged.text());
}
