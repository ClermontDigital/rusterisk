//! Tells whoever looks after the site what only somebody on the machine can repair: pages that are
//! shut, and a disk that is nearly full. These mails do not wait in the database, because its disk
//! can be what is wrong.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use tokio::{
    task::spawn_blocking,
    time::{Instant, sleep},
};
use tracing::{debug, warn};

use crate::{
    db::{Db, unix_seconds},
    files,
    mail::{Caretaker, Mailer},
    shut::{Gate, Shut, Trial, Waits},
};

#[derive(Debug, Clone)]
pub struct WarningRules {
    pub look_every: Duration,
    /// After a mail that could not be sent. Every further try waits for twice as long.
    pub try_again: Duration,
    /// How often somebody hears about the same thing.
    pub again: Duration,
    /// How many percent of the disk with the data have to be free.
    pub least_free: u8,
}

impl Default for WarningRules {
    fn default() -> Self {
        Self {
            look_every: Duration::from_secs(60),
            try_again: Duration::from_secs(10 * 60),
            again: Duration::from_secs(24 * 60 * 60),
            least_free: 10,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// An update that nobody has ended. The file has this time, and it is on trial since then.
    Trial {
        file: SystemTime,
        since: SystemTime,
    },
    NoFolder,
    Waits(Waits),
    /// Only so many percent are free.
    Disk(u8),
}

impl Warning {
    fn word(self) -> &'static str {
        match self {
            Self::Trial { .. } => "trial",
            Self::NoFolder => "no_folder",
            Self::Waits(Waits::NoMachine) => "no_machine",
            Self::Waits(Waits::OtherMachine) => "other_machine",
            Self::Waits(Waits::OlderCopy) => "older_copy",
            Self::Disk(_) => "disk",
        }
    }

    /// The next update is something new, also on the same day.
    fn about(self) -> i64 {
        match self {
            Self::Trial { file, .. } => unix_seconds(file),
            _ => 0,
        }
    }
}

pub struct Warnings {
    pub gate: Gate,
    pub db: Db,
    pub mailer: Arc<Mailer>,
    pub caretaker: Option<Caretaker>,
    pub data_dir: PathBuf,
    pub rules: WarningRules,
}

/// What is known about one word.
#[derive(Default)]
struct Known {
    /// What was mailed last, and when. This is in the database as well, unless its disk is full.
    said: Option<(i64, SystemTime)>,
    logged: Option<(i64, Instant)>,
    /// How long the next try waits, and until when, since the last one has failed.
    failing: Option<(Duration, Instant)>,
}

impl Warnings {
    /// Runs until it is stopped from outside.
    pub async fn run(self) {
        let mut known = HashMap::new();
        loop {
            // First, so that a server which ends again and again does not mail each time.
            sleep(self.rules.look_every).await;
            for warning in self.look().await {
                self.tell(warning, &mut known).await;
            }
        }
    }

    async fn look(&self) -> Vec<Warning> {
        let mut found = Vec::new();
        let trial = self.gate.trial().await;
        if self.gate.takes_long(trial)
            && let Some(since) = self.gate.since(trial)
        {
            found.push(match trial {
                Trial::On(file) => Warning::Trial { file, since },
                Trial::Off | Trial::NoFolder => Warning::NoFolder,
            });
        }
        found.extend(self.gate.waits().map(Warning::Waits));
        let free = free_percent(&self.data_dir).await;
        let is_low = |free: &u8| *free < self.rules.least_free;
        found.extend(free.filter(is_low).map(Warning::Disk));
        found
    }

    async fn tell(&self, warning: Warning, known: &mut HashMap<&'static str, Known>) {
        let (word, about) = (warning.word(), warning.about());
        if !known.contains_key(word) {
            // If this cannot be read, the mail comes once more, which is better than never.
            let said = self.db.warned(word).await.unwrap_or_default();
            let now = Known {
                said,
                ..Known::default()
            };
            known.insert(word, now);
        }
        let known = known.entry(word).or_default();
        let now = SystemTime::now();
        // A clock that was wrong must not keep it quiet for years.
        let is_recent = |at: SystemTime| {
            let ago = now.duration_since(at);
            ago.is_ok_and(|ago| ago < self.rules.again)
        };
        if known
            .said
            .is_some_and(|(it, at)| it == about && is_recent(at))
        {
            return;
        }
        let was_logged = known.logged.is_some_and(|(it, at)| {
            // Also when no mail gets through.
            it == about && at.elapsed() < self.rules.again
        });
        if !was_logged {
            warn!("{}", self.line(warning));
            known.logged = Some((about, Instant::now()));
        }
        let Some(caretaker) = &self.caretaker else {
            known.said = Some((about, now));
            return;
        };
        if (known.failing).is_some_and(|(_, until)| until > Instant::now()) {
            return;
        }
        let letter = caretaker.warning(warning);
        if self
            .mailer
            .send_letter(&caretaker.address, letter)
            .await
            .is_err()
        {
            let wait = known
                .failing
                .map_or(self.rules.try_again, |(wait, _)| wait * 2);
            let wait = wait.min(self.rules.again);
            known.failing = Some((wait, Instant::now() + wait));
            return;
        }
        known.failing = None;
        known.said = Some((about, now));
        if let Err(error) = self.db.set_warned(word, about, now).await {
            debug!(%error, "after a new start, the same mail comes again");
        }
    }

    fn line(&self, warning: Warning) -> String {
        match warning {
            Warning::Trial { file, .. } => self.gate.why(Shut::Trial(Trial::On(file))),
            Warning::NoFolder => self.gate.why(Shut::Trial(Trial::NoFolder)),
            Warning::Waits(waits) => self.gate.why(Shut::Data(waits)),
            Warning::Disk(free) => format!("only {free} % of the disk with the data is free"),
        }
    }
}

/// How much of the disk with this folder is free. `None` if nobody can say.
pub async fn free_percent(folder: &Path) -> Option<u8> {
    let folder = folder.to_owned();
    let free = spawn_blocking(move || files::free_percent(&folder)).await;
    free.ok()?.ok()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use jiff::tz::TimeZone;
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
    use tempfile::TempDir;

    use super::*;
    use crate::{
        mail::{
            MailTiming,
            fake::{FakeServer, Mood},
        },
        test_log::capture,
        types::MailAddress,
        voicemail::{Voicemail, VoicemailRules, office::until},
    };

    const QUICK: WarningRules = WarningRules {
        look_every: Duration::from_millis(5),
        try_again: Duration::from_millis(5),
        again: Duration::from_secs(24 * 60 * 60),
        least_free: 0,
    };

    struct Site {
        dir: TempDir,
        db: Db,
        mails: FakeServer,
    }

    impl Site {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Db::open(&dir.path().join("test.db")).await.unwrap();
            fs::create_dir(dir.path().join("trial")).unwrap();
            let mails = FakeServer::start().await;
            Self { dir, db, mails }
        }

        fn warnings(&self, waits: Option<Waits>, rules: WarningRules) -> Warnings {
            let mailer = Mailer::new(
                &self.mails.settings(),
                Some(&"https://pbx.example".parse().unwrap()),
                TimeZone::UTC,
                self.db.clone(),
                Arc::new(Voicemail::new(VoicemailRules::default())),
                Arc::default(),
                MailTiming::default(),
            );
            Warnings {
                gate: Gate::for_tests(self.dir.path(), waits),
                db: self.db.clone(),
                mailer: Arc::new(mailer),
                caretaker: Some(Caretaker {
                    address: MailAddress::parse("casey@office.example").unwrap(),
                    url: None,
                    zone: TimeZone::UTC,
                }),
                data_dir: self.dir.path().into(),
                rules,
            }
        }

        async fn sql(&self, statement: &str) {
            let options = SqliteConnectOptions::new().filename(self.dir.path().join("test.db"));
            let mut database = options.connect().await.unwrap();
            let done = sqlx::raw_sql(statement).execute(&mut database);
            done.await.unwrap();
        }

        /// Runs until there are so many mails and the database knows of these, and then for long
        /// enough to look many times.
        async fn after(&self, warnings: Warnings, mails: usize, known: &[&str]) -> Vec<String> {
            let running = tokio::spawn(warnings.run());
            until(|| async { (self.mails.received().len() >= mails).then_some(()) }).await;
            for word in known {
                let is_known = || async {
                    let (_, at) = self.db.warned(word).await.unwrap()?;
                    let minute = Duration::from_secs(60);
                    at.elapsed().is_ok_and(|ago| ago < minute).then_some(())
                };
                until(is_known).await;
            }
            sleep(QUICK.look_every * 40).await;
            running.abort();
            self.mails.subjects()
        }

        fn is_on_trial_since(&self, since: SystemTime) {
            let file = fs::File::create(self.dir.path().join("trial/trial")).unwrap();
            file.set_modified(since).unwrap();
        }
    }

    const OLDER: &str = "The server waits, because its data may be an older copy";
    const TRIAL: &str = "An update is still on trial";
    const DISK: &str = "The disk with the server's data is nearly full";

    #[test]
    fn the_rules_of_the_contract() {
        let rules = WarningRules::default();
        assert_eq!(rules.again, Duration::from_secs(86_400));
        assert_eq!(rules.least_free, 10);
    }

    #[tokio::test]
    async fn each_word_is_mailed_once_a_day() {
        let site = Site::new().await;
        assert_eq!(
            site.after(site.warnings(None, QUICK), 0, &[]).await,
            [""; 0]
        );
        let waits = Some(Waits::OlderCopy);
        let full = WarningRules {
            least_free: 101,
            ..QUICK
        };
        let both = ["older_copy", "disk"];
        let warnings = site.warnings(waits, full.clone());
        let mut subjects = site.after(warnings, 2, &both).await;
        subjects.sort();
        assert_eq!(subjects, [DISK, OLDER]);
        // Also after a new start.
        let warnings = site.warnings(waits, full.clone());
        let subjects = site.after(warnings, 2, &both).await;
        assert_eq!(subjects.len(), 2);

        // It is another word, so it comes at once.
        let warnings = site.warnings(Some(Waits::NoMachine), full);
        let subjects = site.after(warnings, 3, &["no_machine"]).await;
        assert_eq!(subjects[2..], ["The ID of this machine could not be read"]);
        for wrong in ["at - 86401", "at + 86401"] {
            // A day has gone by, or the clock was wrong.
            let before = site.mails.received().len();
            site.sql(&format!(
                "UPDATE warned SET at = {wrong} WHERE word = 'older_copy'"
            ))
            .await;
            let warnings = site.warnings(waits, QUICK);
            let subjects = site.after(warnings, before + 1, &["older_copy"]).await;
            assert_eq!(subjects[before..], [OLDER], "{wrong}");
        }
    }

    #[tokio::test]
    async fn an_update_that_nobody_ends_is_mailed() {
        let site = Site::new().await;
        let day = Duration::from_secs(24 * 60 * 60);
        site.is_on_trial_since(SystemTime::now());
        assert_eq!(
            site.after(site.warnings(None, QUICK), 0, &[]).await,
            [""; 0]
        );
        let first = SystemTime::UNIX_EPOCH + 20_000 * day;
        site.is_on_trial_since(first);
        let warnings = site.warnings(None, QUICK);
        assert_eq!(site.after(warnings, 1, &[]).await, [TRIAL]);
        let mail = site.mails.received().remove(0);
        assert_eq!(mail.to, ["casey@office.example"]);
        let text = mail.text.replace("=\r\n", "");
        assert!(text.contains("since 4 Oct 2024, 00:00."), "{text}");
        assert!(text.contains("The way back goes on 11 Oct 2024"), "{text}");
        // The next one.
        site.is_on_trial_since(first + day);
        let warnings = site.warnings(None, QUICK);
        assert_eq!(site.after(warnings, 2, &[]).await, [TRIAL; 2]);
    }

    /// Then this mail is what somebody needs most.
    #[tokio::test]
    async fn a_full_disk_keeps_no_mail_back_and_repeats_none() {
        let site = Site::new().await;
        site.sql(
            "CREATE TRIGGER full BEFORE INSERT ON warned \
             BEGIN SELECT RAISE(ABORT, 'no room'); END",
        )
        .await;
        let low = WarningRules {
            least_free: 101,
            ..QUICK
        };
        assert_eq!(site.after(site.warnings(None, low), 1, &[]).await, [DISK]);
    }

    #[tokio::test]
    async fn a_mail_that_fails_is_tried_again() {
        let (logged, _guard) = capture(tracing::Level::WARN);
        let site = Site::new().await;
        site.mails.is(Mood::HangsUp);
        let warnings = site.warnings(Some(Waits::OtherMachine), QUICK);
        let running = tokio::spawn(warnings.run());
        until(|| async { (site.mails.connections() >= 3).then_some(()) }).await;
        site.mails.is(Mood::Good);
        until(|| async { (!site.mails.received().is_empty()).then_some(()) }).await;
        running.abort();
        assert_eq!(site.mails.subjects(), [OLDER]);
        let says = "last used on another machine";
        assert_eq!(logged.text().matches(says).count(), 1);
    }

    #[tokio::test]
    async fn without_a_caretaker_the_log_says_it() {
        let (logged, _guard) = capture(tracing::Level::WARN);
        let site = Site::new().await;
        let low = WarningRules {
            least_free: 101,
            ..QUICK
        };
        let warnings = Warnings {
            caretaker: None,
            ..site.warnings(None, low)
        };
        assert_eq!(site.after(warnings, 0, &[]).await, [""; 0]);
        assert_eq!(
            logged
                .text()
                .matches("of the disk with the data is free")
                .count(),
            1
        );
    }
}
