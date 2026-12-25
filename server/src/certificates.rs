//! What the fronts say about their certificates. A front ends TLS, so it sees that a certificate is
//! refused or about to end, and can tell nobody. It writes a file, and this server reads that and
//! sends the mails.
//!
//! What clients do is in that file as well. So it is read like something from a stranger: up to a
//! limit, never through a link, and without trust in any number.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use preface::problem::{self, LONGEST, Problems};
use tokio::task::spawn_blocking;
use tracing::warn;

use crate::{
    config::Config,
    db::{Db, unix_seconds},
    files,
    types::{DeviceId, DeviceKind, ExtensionNumber},
};

/// In the folder of each front.
const FILE: &str = "problem";

// All times here are in seconds.
const DAY: u64 = 24 * 60 * 60;

/// From so long before the end of a certificate on, there are mails.
const ENDS_SOON: u64 = 14 * DAY;

/// At the first look after a start, a refusal counts as new if it is younger.
const NEW_AT_FIRST: u64 = 60 * 60;

/// A phone that starts anew, or that the engine has to hear from again, is back sooner. After a
/// day, one that is gone has another reason, such as a plug that was pulled.
const A_WHILE: u64 = 5 * 60;

/// Each has a certificate of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Front {
    Web,
    /// For desk phones over the internet.
    Phones,
}

impl Front {
    const ALL: [Self; 2] = [Self::Web, Self::Phones];

    /// Of its container, and of its folders.
    pub fn name(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Phones => "phones",
        }
    }
}

/// Why clients have refused a certificate, as far as they say so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    UnknownRoot,
    Ended,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// The front has none that it could use, and refuses everybody.
    Missing,
    /// The newest one does not pass.
    Refused,
    /// Soon, or it has done so already.
    Ends(SystemTime),
    /// Somebody refuses it, and these extensions have a desk phone that is gone.
    RefusedByPhones {
        why: Vec<Refusal>,
        gone: Vec<ExtensionNumber>,
    },
}

/// Phones with an encrypted connection. With each comes the second since which the engine does not
/// name it any more, if that is so.
#[derive(Default)]
struct Phones(HashMap<DeviceId, Option<u64>>);

impl Phones {
    fn are(&mut self, signed_in: Vec<DeviceId>, now: u64) {
        for gone in self.0.values_mut() {
            gone.get_or_insert(now);
        }
        let signed_in = signed_in.into_iter().map(|phone| (phone, None));
        self.0.extend(signed_in);
        self.0
            .retain(|_, gone| gone.is_none_or(|since| now.saturating_sub(since) < DAY));
    }

    fn is_gone(&self, phone: &DeviceId, now: u64) -> bool {
        let gone = self.0.get(phone).copied().flatten();
        gone.is_some_and(|since| now.saturating_sub(since) >= A_WHILE)
    }
}

/// Looks at what both of them say.
pub struct Fronts {
    dir: PathBuf,
    /// When the log has said last that the file of this one is wrong.
    complained: HashMap<&'static str, u64>,
    /// The second of the last refusal by a desk phone that was looked at.
    refused_until: Option<u64>,
    phones: Phones,
}

impl Fronts {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            complained: HashMap::new(),
            refused_until: None,
            phones: Phones::default(),
        }
    }

    /// The phones are those with an encrypted connection, as far as anybody knows them.
    pub async fn look(
        &mut self,
        now: SystemTime,
        signed_in: Option<Vec<DeviceId>>,
        db: &Db,
    ) -> Vec<(Front, Trouble)> {
        let now = u64::try_from(unix_seconds(now)).unwrap_or_default();
        if let Some(signed_in) = signed_in {
            self.phones.are(signed_in, now);
        }
        let mut found = Vec::new();
        for front in Front::ALL {
            let Some(problems) = self.read(front, now).await else {
                continue;
            };
            found.extend(troubles(&problems, now).map(|trouble| (front, trouble)));
            if front == Front::Phones {
                let why = self.new_refusals(&problems, now);
                let gone = match why.is_empty() {
                    true => Vec::new(),
                    false => self.gone_desk_phones(db, now).await,
                };
                if !gone.is_empty() {
                    found.push((front, Trouble::RefusedByPhones { why, gone }));
                }
            }
        }
        found
    }

    /// `None` as well if there is no file: a front that never ran has written none.
    async fn read(&mut self, front: Front, now: u64) -> Option<Problems> {
        let file = self.dir.join(front.name()).join(FILE);
        let read = spawn_blocking(move || read(&file)).await;
        match read.unwrap_or_else(|error| Err(io::Error::other(error))) {
            Ok(problems) => problems,
            Err(error) => {
                let last = self.complained.get(front.name());
                if last.is_none_or(|last| now.saturating_sub(*last) >= DAY) {
                    self.complained.insert(front.name(), now);
                    let front = front.name();
                    warn!(
                        front,
                        "what it says about its certificate cannot be read: {error}"
                    );
                }
                None
            }
        }
    }

    /// Since the last look.
    fn new_refusals(&mut self, problems: &Problems, now: u64) -> Vec<Refusal> {
        // One in the future is from a clock that was wrong.
        let last = self.refused_until.filter(|last| *last <= now);
        let last = last.unwrap_or(now.saturating_sub(NEW_AT_FIRST));
        let mut newest = last;
        let mut why = Vec::new();
        for (entry, refusal) in [
            (problems.phone_unknown_root, Refusal::UnknownRoot),
            (problems.phone_expired, Refusal::Ended),
            (problems.phone_bad_certificate, Refusal::Other),
        ] {
            let second = entry.map(|entry| entry.second);
            if let Some(second) = second.filter(|second| *second > last && *second <= now) {
                newest = newest.max(second);
                why.push(refusal);
            }
        }
        self.refused_until = Some(newest);
        why
    }

    /// Any stranger can refuse a certificate, so that alone says nothing.
    async fn gone_desk_phones(&self, db: &Db, now: u64) -> Vec<ExtensionNumber> {
        if !self
            .phones
            .0
            .keys()
            .any(|phone| self.phones.is_gone(phone, now))
        {
            return Vec::new();
        }
        let Ok(stored) = db.extensions().await else {
            // Whoever is refused tries again, so it is noticed at a later look.
            return Vec::new();
        };
        let mut extensions = stored.extensions;
        extensions.retain(|extension| {
            let mut devices = extension.devices.iter();
            devices.any(|it| it.kind == DeviceKind::Desk && self.phones.is_gone(&it.username, now))
        });
        extensions.into_iter().map(|it| it.number).collect()
    }
}

/// What holds as long as the file says so.
fn troubles(problems: &Problems, now: u64) -> impl Iterator<Item = Trouble> {
    let certificate = if problems.no_certificate.is_some() {
        // Then nothing more is to be said about a new one that does not pass.
        Some(Trouble::Missing)
    } else {
        problems.current_refused.map(|_| Trouble::Refused)
    };
    let ends = problems.ends.map(|entry| entry.second);
    let ends = ends.filter(|second| *second <= now.saturating_add(ENDS_SOON));
    // This is not far from now, or before it.
    let ends =
        ends.map(|second| Trouble::Ends(SystemTime::UNIX_EPOCH + Duration::from_secs(second)));
    certificate.into_iter().chain(ends)
}

fn read(file: &Path) -> io::Result<Option<Problems>> {
    match files::read_foreign(file, LONGEST) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        bytes => problem::read(&bytes?).map(Some).map_err(io::Error::other),
    }
}

/// For the log, at every start. In development there is no front.
pub fn say(config: &Config) {
    let folder = config.problem_dir.join(Front::Web.name());
    if config.listen.is_none() && !folder.is_dir() {
        warn!(
            "there is no folder {}, so nobody gets a mail before the certificate of the web pages \
             ends. The compose file lacks the line for it",
            folder.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::symlink, process::Command};

    use tempfile::TempDir;

    use super::*;
    use crate::{
        db::{Caller, NewDevice, NewMobile},
        test_log::capture,
        types::{
            ConnectionKey, DeviceName, DisplayName, Platform, SecretHash, SipDigest, new_device_id,
            new_password,
        },
    };

    /// 24 December 2026.
    const NOW: u64 = 1_798_065_060;

    struct Site {
        dir: TempDir,
        db: Db,
        fronts: Fronts,
    }

    impl Site {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Db::open(&dir.path().join("test.db")).await.unwrap();
            for front in Front::ALL {
                fs::create_dir(dir.path().join(front.name())).unwrap();
            }
            let fronts = Fronts::new(dir.path().into());
            Self { dir, db, fronts }
        }

        fn file(&self, front: Front) -> PathBuf {
            self.dir.path().join(front.name()).join("problem")
        }

        fn says(&self, front: Front, text: impl AsRef<[u8]>) {
            fs::write(self.file(front), text).unwrap();
        }

        /// While nobody knows which phones are signed in.
        async fn finds(&mut self) -> Vec<(Front, Trouble)> {
            self.finds_at(NOW, None).await
        }

        async fn finds_at(
            &mut self,
            now: u64,
            signed_in: Option<&[&DeviceId]>,
        ) -> Vec<(Front, Trouble)> {
            let now = SystemTime::UNIX_EPOCH + Duration::from_secs(now);
            let signed_in = signed_in.map(|phones| phones.iter().copied().cloned().collect());
            self.fronts.look(now, signed_in, &self.db).await
        }

        async fn add_desk_phone(&self, number: &str) -> DeviceId {
            let username = new_device_id();
            let digest = SipDigest::new(&username, &new_password());
            let desk = NewDevice {
                username: &username,
                digest: &digest,
            };
            let name = DisplayName::parse("Reception").unwrap();
            let (by, number) = (Caller::admin(), ExtensionNumber::parse(number).unwrap());
            let added = self.db.create_extension(&by, &number, &name, desk);
            added.await.unwrap();
            username
        }

        async fn add_app(&self, number: &str) -> DeviceId {
            let (by, number) = (Caller::admin(), ExtensionNumber::parse(number).unwrap());
            let username = new_device_id();
            let code = SecretHash::of("code");
            let later = SystemTime::now() + Duration::from_secs(600);
            let offered = self.db.create_pairing_code(&by, &number, &code, later);
            offered.await.unwrap();
            let app = NewMobile {
                device: NewDevice {
                    username: &username,
                    digest: &SipDigest::new(&username, &new_password()),
                },
                name: &DeviceName::parse("Phone").unwrap(),
                platform: Platform::Ios,
                token_hash: &SecretHash::of(username.as_str()),
                connection_key: ConnectionKey::generate().hash(),
            };
            self.db.pair(&by, &code, app).await.unwrap();
            username
        }
    }

    fn ends(second: u64) -> Trouble {
        Trouble::Ends(SystemTime::UNIX_EPOCH + Duration::from_secs(second))
    }

    #[tokio::test]
    async fn each_front_says_what_is_wrong_for_as_long_as_it_is() {
        let mut site = Site::new().await;
        assert_eq!(site.finds().await, [], "no front has ever run");
        site.says(Front::Web, "");
        assert_eq!(site.finds().await, []);
        site.says(Front::Web, "current_refused 2 100\n");
        site.says(Front::Phones, "no_certificate 1 100\n");
        let both = [
            (Front::Web, Trouble::Refused),
            (Front::Phones, Trouble::Missing),
        ];
        for _ in 0..2 {
            assert_eq!(site.finds().await, both);
        }
        // A new one that does not pass is no second thing while there is none at all. What a later
        // front says as well changes nothing.
        let text = "no_certificate 1 100\ncurrent_refused 1 100\nlater_word 1 100\n";
        site.says(Front::Web, text);
        site.says(Front::Phones, "");
        assert_eq!(site.finds().await, [(Front::Web, Trouble::Missing)]);
    }

    #[tokio::test]
    async fn a_certificate_ends_soon_from_14_days_before_on() {
        let mut site = Site::new().await;
        let days = 14 * 24 * 60 * 60;
        for (second, is_soon) in [
            (0, true),
            (NOW - 1, true),
            (NOW + days, true),
            (NOW + days + 1, false),
            (u64::MAX, false),
        ] {
            site.says(Front::Web, format!("ends 1 {second}\n"));
            let expected: Vec<_> = is_soon
                .then(|| (Front::Web, ends(second)))
                .into_iter()
                .collect();
            assert_eq!(site.finds().await, expected, "{second}");
        }
    }

    /// A front reads what strangers send, so it can be the first to be taken over.
    #[tokio::test]
    async fn what_is_no_file_of_a_front_is_not_used_and_the_log_says_so_once_a_day() {
        let (logged, _guard) = capture(tracing::Level::WARN);
        let mut site = Site::new().await;
        let good = "no_certificate 1 100\n";
        let elsewhere = site.dir.path().join("elsewhere");
        fs::write(&elsewhere, good).unwrap();
        let file = site.file(Front::Web);
        let long = format!("{good}{}", "later_word 1 100\n".repeat(300));
        assert!(long.len() > LONGEST);
        for text in [
            "no_certificate 1 100",
            "no_certificate 1\n",
            "\u{1b}[2J\n",
            &long,
        ] {
            site.says(Front::Web, text);
            assert_eq!(site.finds().await, [], "{text:?}");
        }
        fs::remove_file(&file).unwrap();
        symlink(&elsewhere, &file).unwrap();
        assert_eq!(site.finds().await, [], "a link");
        fs::remove_file(&file).unwrap();
        assert!(
            Command::new("mkfifo")
                .arg(&file)
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(site.finds().await, [], "a pipe");
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert_eq!(site.finds().await, [], "a folder");
        let lines = || logged.text().lines().count();
        assert_eq!(lines(), 1, "{}", logged.text());
        assert!(!logged.text().contains("no_certificate"));
        assert_eq!(site.finds_at(NOW + 24 * 60 * 60, None).await, []);
        assert_eq!(lines(), 2);
        // The other one has its own.
        site.says(Front::Phones, "what is this");
        assert_eq!(site.finds().await, []);
        assert_eq!(lines(), 3);
        fs::remove_dir(&file).unwrap();
        site.says(Front::Web, good);
        assert_eq!(site.finds().await, [(Front::Web, Trouble::Missing)]);
    }

    /// Any stranger can refuse a certificate, and phones are gone for many reasons.
    #[tokio::test]
    async fn refused_and_gone_together_are_a_sign() {
        const A_WHILE: u64 = 5 * 60;
        let mut site = Site::new().await;
        let first = site.add_desk_phone("101").await;
        let second = site.add_desk_phone("102").await;
        let refused = |second: u64| format!("phone_unknown_root 7 {second}\n");
        let sign = |why: &[Refusal], numbers: &[&str]| {
            let gone = numbers.iter().map(|it| ExtensionNumber::parse(it).unwrap());
            let (why, gone) = (why.to_vec(), gone.collect());
            [(Front::Phones, Trouble::RefusedByPhones { why, gone })]
        };
        let mut now = NOW;
        site.says(Front::Phones, refused(now));
        assert_eq!(site.finds_at(now, Some(&[&first, &second])).await, []);
        now += 1;
        site.says(Front::Phones, refused(now));
        assert_eq!(site.finds_at(now, Some(&[&second])).await, []);
        // It may come back at once.
        now += A_WHILE - 1;
        site.says(Front::Phones, refused(now));
        assert_eq!(site.finds_at(now, Some(&[&second])).await, []);
        now += 1;
        assert_eq!(
            site.finds_at(now, Some(&[&second])).await,
            [],
            "nothing new"
        );
        // Also while nobody knows who is there.
        site.says(Front::Phones, refused(now));
        let found = site.finds_at(now, None).await;
        assert_eq!(found, sign(&[Refusal::UnknownRoot], &["101"]));
        assert_eq!(site.finds_at(now + 1, None).await, [], "each counts once");

        // Pages have other clients.
        now += 10;
        site.says(Front::Phones, "");
        site.says(Front::Web, refused(now));
        assert_eq!(site.finds_at(now, None).await, []);
        site.says(Front::Web, "");
        now += A_WHILE;
        assert_eq!(site.finds_at(now, Some(&[])).await, []);
        now += A_WHILE;
        let both = format!("phone_expired 1 {now}\nphone_bad_certificate 1 {now}\n");
        site.says(Front::Phones, both);
        let found = site.finds_at(now, Some(&[])).await;
        assert_eq!(
            found,
            sign(&[Refusal::Ended, Refusal::Other], &["101", "102"])
        );

        // One is back, and the other one was removed.
        now += 1;
        site.says(Front::Phones, refused(now));
        let by = Caller::admin();
        site.db.delete_device(&by, &second).await.unwrap();
        assert_eq!(site.finds_at(now, Some(&[&first])).await, []);
        // A phone that has been gone for a day has another reason.
        assert_eq!(site.finds_at(now + 1, Some(&[])).await, []);
        now += 24 * 60 * 60;
        site.says(Front::Phones, refused(now));
        let found = site.finds_at(now, Some(&[])).await;
        assert_eq!(found, sign(&[Refusal::UnknownRoot], &["101"]));
        now += 1;
        site.says(Front::Phones, refused(now));
        assert_eq!(site.finds_at(now, Some(&[])).await, []);
    }

    /// Whoever goes home takes it along.
    #[tokio::test]
    async fn an_app_that_is_gone_is_no_sign() {
        let mut site = Site::new().await;
        let desk = site.add_desk_phone("101").await;
        let app = site.add_app("101").await;
        site.finds_at(NOW - 1_000, Some(&[&desk, &app])).await;
        site.finds_at(NOW - 999, Some(&[&desk])).await;
        site.says(Front::Phones, format!("phone_unknown_root 1 {NOW}\n"));
        assert_eq!(site.finds_at(NOW, Some(&[&desk])).await, []);
    }

    #[tokio::test]
    async fn no_number_in_the_file_hides_a_later_refusal() {
        let mut site = Site::new().await;
        let phone = site.add_desk_phone("101").await;
        site.finds_at(NOW - 1_000, Some(&[&phone])).await;
        site.finds_at(NOW - 999, Some(&[])).await;
        let mut finds = async |second: u64, now: u64| {
            site.says(Front::Phones, format!("phone_bad_certificate 1 {second}\n"));
            site.finds_at(now, None).await.len()
        };
        // The first look goes back for an hour.
        assert_eq!(finds(NOW - 3_600, NOW).await, 0);
        assert_eq!(finds(u64::MAX, NOW).await, 0);
        assert_eq!(finds(NOW + 1, NOW).await, 0);
        assert_eq!(finds(NOW - 3_599, NOW).await, 1);
        // The clock was wrong, and is right again.
        assert_eq!(finds(NOW + 10_000, NOW + 10_000).await, 1);
        assert_eq!(finds(NOW + 1, NOW + 2).await, 1);
    }

    #[test]
    fn the_log_says_when_nobody_mounts_the_folder() {
        let (logged, _guard) = capture(tracing::Level::WARN);
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config {
            problem_dir: dir.path().into(),
            ..Config::default()
        };
        let lines = || logged.text().matches("there is no folder").count();
        say(&config);
        assert_eq!(lines(), 1);
        fs::create_dir(dir.path().join("web")).unwrap();
        say(&config);
        assert_eq!(lines(), 1);
        fs::remove_dir(dir.path().join("web")).unwrap();
        config.listen = Some(([127, 0, 0, 1], 0).into());
        say(&config);
        assert_eq!(lines(), 1);
    }
}
