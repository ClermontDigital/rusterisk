//! When nobody may change anything, and the web pages and the API are shut for it. Calls go on.
//!
//! Two files say so. A person or a script on the machine itself writes them, and no request gets
//! to them:
//!
//! - `trial` is there while a new release is tried. Going back brings the old data back, so
//!   nothing may be changed that would be lost then.
//! - `machine` has the ID of the machine on which the data was used last. On another one, it is a
//!   copy, and phones and people may be in it that were removed since it was made.

use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use jiff::tz::TimeZone;
use thiserror::Error;
use tokio::{sync::Notify, task::spawn_blocking, time::sleep};
use tracing::{info, warn};

use crate::{
    config::Config,
    db::{self, Db, DbError},
    files,
    time::local_minute,
};

/// Its name in the folder that only `root` writes to.
const TRIAL: &str = "trial";

/// Its name beside the database, and in the folder of the unit that reads the ID.
const MACHINE: &str = "machine";

/// What the unit writes on a machine without an ID.
const NO_ID: &str = "none";
const LONGEST_ID: usize = 128;
const LONGEST_FILE: u64 = 1024;

/// Somebody has put a new release in place, and kept an older compose file.
pub const NO_FOLDER: &str = "The server has no folder /trial, so it cannot know whether an update \
                             is being tried. The compose file lacks the line for it.";

/// For whoever is at the pages, when only somebody at the server can do something about it.
const ASK: &str = "These pages are shut until somebody has done something on the server itself. \
                   Ask whoever runs the server. Its log says what.";

/// Nobody knows here whether calls work, only that they do not end because of this.
const NO_CHANGES: &str = "Until then nobody can change anything here. This does not stop phones or \
                          calls.";
const NO_APPS: &str = "Until then nobody can change anything here, and nobody can call with the \
                       app or in a browser. This does not stop desk phones.";

/// How often to look whether the data still waits.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// Whether a new release is on trial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trial {
    Off,
    /// Since then, as the file says it.
    On(SystemTime),
    /// Nobody can know, because the folder is missing. That counts as one.
    NoFolder,
}

/// Why the data waits until somebody has run `restored`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waits {
    /// Nobody can know whether it is a copy, because the ID of this machine is missing.
    NoMachine,
    OtherMachine,
    /// The call engine knows a newer site than this data.
    OlderCopy,
}

#[derive(Debug, Error)]
pub enum CannotOpen {
    #[error("{}: {}", .0.display(), .1)]
    File(PathBuf, io::Error),
    #[error(
        "there is no database at {}, and none is made while an update is being tried",
        .0.display()
    )]
    OnTrial(PathBuf),
    #[error(
        "there is no database at {}, and none is made without the folder {}. This release needs \
         the compose.yaml that belongs to it",
        .0.display(), .1.display()
    )]
    NoFolder(PathBuf, PathBuf),
    #[error(
        "there is no database at {}, and none is made before the ID of this machine is in {}. \
         Repair the unit that writes it",
        .0.display(), .1.display()
    )]
    NoMachine(PathBuf, PathBuf),
    #[error("{0}")]
    Db(#[from] DbError),
}

/// Why a command changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MayNotChange {
    #[error("nothing was changed, because an update is being tried. Run this again after that")]
    OnTrial,
    #[error("nothing was changed. {}", NO_FOLDER)]
    NoFolder,
}

/// Where the two files are.
#[derive(Debug, Clone)]
pub struct Marks {
    trial: PathBuf,
    this_machine: PathBuf,
    of_data: PathBuf,
    /// Then there is neither a script nor a unit that would write them, so it is no fault if they
    /// are missing. If they are there, they count as always.
    in_development: bool,
}

/// Tells a file from one that takes its place later, also if both say the same.
type Written = (u64, i64, i64);

impl Marks {
    pub fn of(config: &Config) -> Self {
        Self {
            trial: config.trial_dir.clone(),
            this_machine: config.machine_dir.join(MACHINE),
            of_data: config.data_dir.join(MACHINE),
            in_development: config.listen.is_some(),
        }
    }

    pub fn trial(&self) -> Trial {
        // Whatever it is, and wherever it leads.
        match fs::symlink_metadata(self.trial.join(TRIAL)) {
            Ok(found) => Trial::On(found.modified().unwrap_or(SystemTime::UNIX_EPOCH)),
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && (self.in_development || self.trial.is_dir()) =>
            {
                Trial::Off
            }
            Err(_) => Trial::NoFolder,
        }
    }

    /// Asked by every command that changes something in the data.
    pub fn may_change(&self) -> Result<(), MayNotChange> {
        match self.trial() {
            Trial::Off => Ok(()),
            Trial::On(_) => Err(MayNotChange::OnTrial),
            Trial::NoFolder => Err(MayNotChange::NoFolder),
        }
    }

    /// The ID of this machine. `None` if the unit that writes it has failed.
    pub fn this_machine(&self) -> Option<String> {
        if self.needs_no_id() {
            return Some(NO_ID.into());
        }
        id_in(&self.this_machine)
    }

    fn needs_no_id(&self) -> bool {
        self.in_development && is_missing(&self.this_machine)
    }

    /// Whether the data is right for this machine.
    fn waits(&self) -> Option<Waits> {
        if self.needs_no_id() {
            return None;
        }
        let Some(this) = self.this_machine() else {
            return Some(Waits::NoMachine);
        };
        (id_in(&self.of_data) != Some(this)).then_some(Waits::OtherMachine)
    }

    /// Says that the data is right for the machine with this ID.
    pub fn write(&self, id: &str) -> Result<(), CannotOpen> {
        files::write_atomic(&self.of_data, &format!("{id}\n"), 0o600)
            .map_err(|error| CannotOpen::File(self.of_data.clone(), error))
    }

    /// From the next start on the data waits, until this is written again.
    pub fn remove(&self) -> Result<(), CannotOpen> {
        files::remove(&self.of_data)
            // A power cut must not bring it back.
            .and_then(|()| files::sync_folder(&self.of_data))
            .map_err(|error| CannotOpen::File(self.of_data.clone(), error))
    }

    fn written(&self) -> Option<Written> {
        let found = fs::symlink_metadata(&self.of_data).ok()?;
        Some((found.ino(), found.mtime(), found.mtime_nsec()))
    }
}

fn is_missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

/// `None` for whatever is not one word, as from a unit that has failed half way.
fn id_in(path: &Path) -> Option<String> {
    let text = files::read_regular(path, LONGEST_FILE).ok()?;
    let id = String::from_utf8(text).ok()?.trim().to_owned();
    let is_id = (1..=LONGEST_ID).contains(&id.len()) && id.bytes().all(|it| it.is_ascii_graphic());
    is_id.then_some(id)
}

/// Knows whether the pages are shut. All copies are the same one.
#[derive(Debug, Clone)]
pub struct Gate(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    marks: Marks,
    /// This stays as it is until the server starts anew.
    waits: Option<Waits>,
    /// The file `machine` beside the data, as it was at the start.
    written: Option<Written>,
    started: SystemTime,
    zone: TimeZone,
    trial_after: Duration,
    older_copy: Notify,
}

/// Why nobody gets in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shut {
    Trial(Trial),
    Data(Waits),
}

impl Gate {
    /// Opens the database, or makes it if there is none, as far as the two files allow it.
    pub async fn open(config: &Config) -> Result<(Self, Db), CannotOpen> {
        let marks = Marks::of(config);
        let path = config.data_dir.join(db::FILE);
        if !Db::exists(&path).await? {
            match marks.trial() {
                Trial::On(_) => return Err(CannotOpen::OnTrial(path)),
                Trial::NoFolder => return Err(CannotOpen::NoFolder(path, marks.trial)),
                Trial::Off => {}
            }
            let Some(id) = marks.this_machine() else {
                return Err(CannotOpen::NoMachine(path, marks.this_machine));
            };
            // First, or a stop in between would leave a new database that waits.
            marks.write(&id)?;
        }
        let db = Db::open(&path).await?;
        let waits = match marks.waits() {
            None if db.older_copy().await?.is_some() => Some(Waits::OlderCopy),
            waits => waits,
        };
        let gate = Self::new(marks, waits, config);
        gate.say();
        Ok((gate, db))
    }

    fn new(marks: Marks, waits: Option<Waits>, config: &Config) -> Self {
        Self(Arc::new(Inner {
            written: marks.written(),
            marks,
            waits,
            started: SystemTime::now(),
            zone: config.voicemail.zone.clone(),
            trial_after: config.timing.trial_after,
            older_copy: Notify::new(),
        }))
    }

    /// For tests of the parts, which need the folder `trial` in this one.
    #[cfg(test)]
    pub fn for_tests(dir: &Path, waits: Option<Waits>) -> Self {
        let config = Config {
            trial_dir: dir.join("trial"),
            machine_dir: dir.join("machine"),
            data_dir: dir.into(),
            ..Config::default()
        };
        Self::new(Marks::of(&config), waits, &config)
    }

    /// For the log, at every start.
    fn say(&self) {
        let marks = &self.0.marks;
        if marks.in_development && (!marks.trial.is_dir() || is_missing(&marks.this_machine)) {
            warn!(
                "RUSTERISK_DEV_LISTEN is set, which is only for development. No trial of an \
                 update and no older copy of the data is noticed"
            );
        } else if marks.this_machine().is_some_and(|id| id == NO_ID) {
            warn!(
                "this machine has no ID, so nobody notices if the data is a copy from another \
                 one. After a restore, run \"rusterisk-server restored\" by hand"
            );
        }
        let trial = Shut::of(marks.trial());
        for shut in [trial, self.0.waits.map(Shut::Data)].into_iter().flatten() {
            warn!("the web pages and the API are shut. {}", self.why(shut));
        }
    }

    /// Looks at the file each time, so whoever deletes it has nothing else to do.
    pub async fn trial(&self) -> Trial {
        let gate = self.clone();
        let looked = spawn_blocking(move || gate.0.marks.trial());
        looked.await.unwrap_or(Trial::NoFolder)
    }

    pub fn waits(&self) -> Option<Waits> {
        self.0.waits
    }

    pub async fn shut(&self) -> Option<Shut> {
        let trial = Shut::of(self.trial().await);
        trial.or(self.0.waits.map(Shut::Data))
    }

    /// Since when nobody can change anything. The file can have a time in the future, from a clock
    /// that was wrong.
    pub fn since(&self, trial: Trial) -> Option<SystemTime> {
        match trial {
            Trial::Off => None,
            Trial::On(since) if since <= SystemTime::now() => Some(since),
            Trial::On(_) | Trial::NoFolder => Some(self.0.started),
        }
    }

    /// Whether somebody should have ended it by now.
    pub fn takes_long(&self, trial: Trial) -> bool {
        let since = self.since(trial);
        // It is in the future if the clock was set back since the start.
        since.is_some_and(|since| since.elapsed().unwrap_or_default() >= self.0.trial_after)
    }

    /// The one word about it that anybody may know.
    pub async fn health(&self) -> &'static str {
        if self.takes_long(self.trial().await) {
            "trial"
        } else if self.0.waits.is_some() {
            "waits"
        } else {
            "ok"
        }
    }

    /// What is wrong, for the log and for whoever runs the server.
    pub fn why(&self, shut: Shut) -> String {
        match shut {
            Shut::Trial(Trial::NoFolder) => format!("{NO_FOLDER} {NO_CHANGES}"),
            Shut::Trial(trial) => self.on_trial(trial),
            Shut::Data(waits) => format!("{} {NO_APPS}", waits.text()),
        }
    }

    /// Whom to ask, for whoever opens a page or uses the API.
    pub fn notice(&self, shut: Shut) -> String {
        match shut {
            Shut::Trial(Trial::NoFolder) => format!("{ASK} {NO_CHANGES}"),
            Shut::Trial(trial) => self.on_trial(trial),
            Shut::Data(_) => format!("{ASK} {NO_APPS}"),
        }
    }

    fn on_trial(&self, trial: Trial) -> String {
        let since = self.since(trial).unwrap_or(self.0.started);
        let since = local_minute(since, &self.0.zone);
        format!(
            "An update is being tried since {since}. Nobody can change anything here until that is \
             over. This does not stop phones or calls."
        )
    }

    /// The engine has named a newer site than this data has ever given. After a new start, the
    /// data waits.
    pub fn older_copy_found(&self) {
        warn!(
            "the call engine knows a newer site than this database, so the data is an older copy, \
             and waits from now on. The server starts anew for that"
        );
        self.0.older_copy.notify_one();
    }

    /// Ends when the server has to start anew, because the data waits from now on, or because
    /// somebody has ended that.
    pub async fn until_changed(self) {
        loop {
            tokio::select! {
                () = self.0.older_copy.notified() => return,
                () = sleep(LOOK_EVERY) => {}
            }
            let gate = self.clone();
            let changed = spawn_blocking(move || gate.0.is_changed());
            if changed.await.unwrap_or_default() {
                info!("the file {MACHINE} is another one now, so the server starts anew");
                return;
            }
        }
    }
}

impl Inner {
    fn is_changed(&self) -> bool {
        // It is missing while `restored` is at work, which a new start would stop.
        let written = self.marks.written();
        let is_new = written.is_some() && written != self.written;
        match self.waits {
            Some(Waits::NoMachine) => self.marks.waits() != self.waits,
            Some(Waits::OtherMachine) => self.marks.waits().is_none(),
            // The file was right already, so only another one says that something has happened.
            Some(Waits::OlderCopy) | None => is_new && self.marks.waits().is_none(),
        }
    }
}

impl Shut {
    pub fn of(trial: Trial) -> Option<Self> {
        (trial != Trial::Off).then_some(Self::Trial(trial))
    }
}

impl Waits {
    /// What is wrong, and what somebody on the machine has to do.
    pub fn text(self) -> &'static str {
        match self {
            Self::NoMachine => {
                "The ID of this machine could not be read. Repair the unit. Do not run \
                 \"restored\" for this."
            }
            Self::OtherMachine => {
                "This data was last used on another machine, or this machine has a new ID. Run \
                 \"restored\"."
            }
            Self::OlderCopy => {
                "The call engine knows newer changes than there are in this data, so it is an \
                 older copy. Run \"restored\"."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
    use tempfile::TempDir;
    use tokio::time::timeout;

    use super::*;
    use crate::test_log::capture;

    const MINUTE: Duration = Duration::from_secs(60);

    /// A machine with the ID `one` and an empty `/data`.
    fn machine() -> (TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["data", "trial", "machine"] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        let config = Config {
            data_dir: dir.path().join("data"),
            trial_dir: dir.path().join("trial"),
            machine_dir: dir.path().join("machine"),
            ..Config::default()
        };
        fs::write(config.machine_dir.join(MACHINE), "one\n").unwrap();
        (dir, config)
    }

    fn in_development(config: &Config) -> Config {
        Config {
            listen: "127.0.0.1:0".parse().ok(),
            ..config.clone()
        }
    }

    fn is_empty(folder: &Path) -> bool {
        fs::read_dir(folder).unwrap().next().is_none()
    }

    #[test]
    fn whatever_is_there_is_a_trial() {
        let (_dir, config) = machine();
        let trial = config.trial_dir.join(TRIAL);
        let look = || Marks::of(&config).trial();
        assert_eq!(look(), Trial::Off);
        fs::write(&trial, "").unwrap();
        assert!(matches!(look(), Trial::On(_)));
        fs::remove_file(&trial).unwrap();
        std::os::unix::fs::symlink("nowhere", &trial).unwrap();
        assert!(matches!(look(), Trial::On(_)));
        fs::remove_file(&trial).unwrap();
        fs::create_dir(&trial).unwrap();
        assert!(matches!(look(), Trial::On(_)));
        let development = Marks::of(&in_development(&config));
        assert!(matches!(development.trial(), Trial::On(_)));
        fs::remove_dir(&trial).unwrap();
        fs::remove_dir(&config.trial_dir).unwrap();
        assert_eq!(look(), Trial::NoFolder);
        assert_eq!(development.trial(), Trial::Off);
        // Nor is a file a folder.
        fs::write(&config.trial_dir, "").unwrap();
        assert_eq!(look(), Trial::NoFolder);
    }

    #[test]
    fn what_is_an_id() {
        let (_dir, config) = machine();
        let id = config.machine_dir.join(MACHINE);
        let marks = Marks::of(&config);
        for (text, wanted) in [
            ("one\n", Some("one")),
            ("none", Some("none")),
            (
                "4f1d7c0a-92be-4e35-a8d6-b3097c21e5f8\n",
                Some("4f1d7c0a-92be-4e35-a8d6-b3097c21e5f8"),
            ),
            ("", None),
            ("\n", None),
            ("one two", None),
            ("one\ntwo\n", None),
            ("é", None),
            (&"1".repeat(129), None),
            (&"1".repeat(5000), None),
        ] {
            fs::write(&id, text).unwrap();
            assert_eq!(marks.this_machine().as_deref(), wanted, "{text:?}");
        }
        fs::remove_file(&id).unwrap();
        assert_eq!(marks.this_machine(), None);
        // There is no unit then that writes it.
        let development = Marks::of(&in_development(&config));
        assert_eq!(development.this_machine().as_deref(), Some(NO_ID));
        fs::write(&id, "").unwrap();
        assert_eq!(development.this_machine(), None, "one that is there counts");
    }

    #[tokio::test]
    async fn a_new_database_is_right_for_the_machine_it_is_made_on() {
        let (_dir, config) = machine();
        let (gate, db) = Gate::open(&config).await.unwrap();
        assert_eq!(gate.shut().await, None);
        assert_eq!(gate.health().await, "ok");
        db.close().await;
        let written = config.data_dir.join(MACHINE);
        assert_eq!(fs::read_to_string(&written).unwrap(), "one\n");
        // The same one, as after an ordinary restart.
        let (gate, db) = Gate::open(&config).await.unwrap();
        assert_eq!(gate.waits(), None);
        db.close().await;

        let this = config.machine_dir.join(MACHINE);
        for (id, waits) in [("two", Waits::OtherMachine), ("", Waits::NoMachine)] {
            fs::write(&this, id).unwrap();
            let (gate, db) = Gate::open(&config).await.unwrap();
            assert_eq!(gate.shut().await, Some(Shut::Data(waits)));
            assert_eq!(gate.health().await, "waits");
            db.close().await;
            // Only `restored` may say that it is right.
            assert_eq!(fs::read_to_string(&written).unwrap(), "one\n");
        }
        // As whoever puts the data back by hand does.
        fs::write(&this, "one").unwrap();
        fs::remove_file(&written).unwrap();
        let (gate, _db) = Gate::open(&config).await.unwrap();
        assert_eq!(gate.waits(), Some(Waits::OtherMachine));
        assert!(!written.exists());
    }

    async fn has_an_older_copy(config: &Config) {
        let database = SqliteConnectOptions::new().filename(config.data_dir.join(db::FILE));
        let mut database = database.connect().await.unwrap();
        let older = sqlx::query("UPDATE site SET older_since = 1000");
        older.execute(&mut database).await.unwrap();
    }

    #[tokio::test]
    async fn the_engine_can_say_that_it_is_an_older_copy() {
        let (_dir, config) = machine();
        let (_, db) = Gate::open(&config).await.unwrap();
        db.close().await;
        has_an_older_copy(&config).await;
        let (gate, db) = Gate::open(&config).await.unwrap();
        assert_eq!(gate.waits(), Some(Waits::OlderCopy));
        db.close().await;
        let (gate, _db) = Gate::open(&in_development(&config)).await.unwrap();
        assert_eq!(gate.waits(), Some(Waits::OlderCopy));
    }

    /// The old database could be on its way back, or the volume with it is missing.
    #[tokio::test]
    async fn no_new_database_is_made_when_that_may_be_wrong() {
        let (_dir, config) = machine();
        let trial = config.trial_dir.join(TRIAL);
        let refused = async |config: &Config| {
            let refused = Gate::open(config).await.err().unwrap();
            assert!(is_empty(&config.data_dir));
            refused.to_string()
        };
        fs::write(&trial, "").unwrap();
        for config in [&config, &in_development(&config)] {
            let text = refused(config).await;
            assert!(
                text.ends_with("none is made while an update is being tried"),
                "{text}"
            );
        }
        fs::remove_file(&trial).unwrap();
        fs::remove_dir(&config.trial_dir).unwrap();
        let text = refused(&config).await;
        assert!(
            text.ends_with("needs the compose.yaml that belongs to it"),
            "{text}"
        );
        fs::create_dir(&config.trial_dir).unwrap();
        fs::remove_file(config.machine_dir.join(MACHINE)).unwrap();
        let text = refused(&config).await;
        assert!(text.ends_with("Repair the unit that writes it"), "{text}");
    }

    /// There is neither a unit nor a script.
    #[tokio::test]
    async fn development_needs_nothing_and_the_log_says_so() {
        let (logged, _guard) = capture(tracing::Level::WARN);
        let (_dir, config) = machine();
        let config = Config {
            trial_dir: "/does/not/exist".into(),
            machine_dir: "/does/not/exist".into(),
            ..in_development(&config)
        };
        for start in 1..=2 {
            let (gate, db) = Gate::open(&config).await.unwrap();
            assert_eq!(gate.shut().await, None);
            db.close().await;
            let says = "No trial of an update and no older copy of the data is noticed";
            assert_eq!(logged.text().matches(says).count(), start);
        }
    }

    #[tokio::test]
    async fn the_log_says_why_the_pages_are_shut() {
        let (logged, _guard) = capture(tracing::Level::WARN);
        let (_dir, config) = machine();
        fs::write(config.machine_dir.join(MACHINE), "none").unwrap();
        let (_, db) = Gate::open(&config).await.unwrap();
        db.close().await;
        assert!(logged.text().contains("this machine has no ID"));
        assert!(!logged.text().contains("the API are shut"));
        fs::write(config.machine_dir.join(MACHINE), "two").unwrap();
        fs::write(config.trial_dir.join(TRIAL), "").unwrap();
        let (_, db) = Gate::open(&config).await.unwrap();
        db.close().await;
        fs::remove_dir_all(&config.trial_dir).unwrap();
        fs::write(config.machine_dir.join(MACHINE), "").unwrap();
        let (_, db) = Gate::open(&config).await.unwrap();
        db.close().await;
        fs::write(config.machine_dir.join(MACHINE), "none").unwrap();
        has_an_older_copy(&config).await;
        Gate::open(&config).await.unwrap();
        for says in [
            "An update is being tried since",
            "last used on another machine",
            "no folder /trial",
            "The ID of this machine could not be read",
            "so it is an older copy",
        ] {
            assert!(logged.text().contains(says), "{says}");
        }
    }

    /// Whoever has forgotten to end a trial hears about it, also if a clock was wrong.
    #[tokio::test]
    async fn a_trial_takes_long_after_a_quarter_of_an_hour() {
        let (_dir, config) = machine();
        let file = File::create(config.trial_dir.join(TRIAL)).unwrap();
        let now = SystemTime::now();
        // How long ago the file was made and the server started, and whether that is long. A
        // clock that is ahead gives a time in the future.
        for (made, started, is_long) in [
            (now - 14 * MINUTE, now, false),
            (now - 16 * MINUTE, now, true),
            // The one from before the update, which is about to be replaced.
            (now, now - 1000 * MINUTE, false),
            (now + 1000 * MINUTE, now - 14 * MINUTE, false),
            (now + 1000 * MINUTE, now - 16 * MINUTE, true),
            (now + 1000 * MINUTE, now + 10 * MINUTE, false),
        ] {
            file.set_modified(made).unwrap();
            let gate = started_at(&config, started);
            let trial = gate.trial().await;
            assert_eq!(gate.takes_long(trial), is_long, "{made:?} {started:?}");
            assert_eq!(gate.health().await, if is_long { "trial" } else { "ok" });
            assert!(gate.shut().await.is_some());
        }
        fs::remove_dir_all(&config.trial_dir).unwrap();
        let gate = started_at(&config, now - 16 * MINUTE);
        assert_eq!(gate.health().await, "trial");
        let gate = started_at(&config, now);
        assert_eq!(gate.health().await, "ok");
        assert!(gate.shut().await.is_some());
    }

    fn started_at(config: &Config, started: SystemTime) -> Gate {
        let mut gate = Gate::new(Marks::of(config), None, config);
        Arc::get_mut(&mut gate.0).unwrap().started = started;
        gate
    }

    #[test]
    fn what_ends_the_waiting() {
        let (_dir, config) = machine();
        let this = config.machine_dir.join(MACHINE);
        let marks = Marks::of(&config);
        let waits = |waits| {
            let gate = Gate::new(marks.clone(), waits, &config);
            move || gate.0.is_changed()
        };
        // The unit runs after the server, or was repaired.
        marks.write("one").unwrap();
        fs::remove_file(&this).unwrap();
        let is_changed = waits(marks.waits());
        assert_eq!(marks.waits(), Some(Waits::NoMachine));
        assert!(!is_changed());
        fs::write(&this, "two").unwrap();
        assert!(is_changed(), "it waits for another reason now");

        // On another machine, somebody runs `restored`.
        let is_changed = waits(marks.waits());
        assert!(!is_changed());
        marks.remove().unwrap();
        assert!(!is_changed(), "the command is still at work");
        marks.write("two").unwrap();
        assert!(is_changed());

        // Then the ID was right all the time.
        for because in [Some(Waits::OlderCopy), None] {
            let is_changed = waits(because);
            assert!(!is_changed());
            marks.remove().unwrap();
            assert!(!is_changed());
            marks.write("two").unwrap();
            assert!(is_changed(), "{because:?}");
        }

        // A machine for development needs no file, and the command is at work there as well.
        fs::remove_file(&this).unwrap();
        let marks = Marks::of(&in_development(&config));
        let gate = Gate::new(marks.clone(), marks.waits(), &config);
        marks.remove().unwrap();
        assert!(!gate.0.is_changed());
        marks.write(NO_ID).unwrap();
        assert!(gate.0.is_changed());
    }

    #[tokio::test]
    async fn an_older_copy_that_is_found_ends_the_server() {
        let (_dir, config) = machine();
        let gate = Gate::new(Marks::of(&config), None, &config);
        let quiet = timeout(LOOK_EVERY * 2, gate.clone().until_changed()).await;
        assert!(quiet.is_err());
        gate.older_copy_found();
        let ends = timeout(20 * LOOK_EVERY, gate.until_changed()).await;
        assert_eq!(ends, Ok(()));
    }
}
