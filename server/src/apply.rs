//! Brings Asterisk in line with the database.
//!
//! The database is always changed first. This loop then writes the files and has Asterisk read
//! them, and does not give up until that has worked. Every round starts from the whole database,
//! so nothing has to be remembered about what changed.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use thiserror::Error;
use tokio::{
    sync::watch,
    task::{JoinHandle, spawn_blocking},
    time::{Instant, sleep, timeout},
};
use tracing::{debug, error, info, warn};

use crate::{
    ami::{Control, ControlError, Module, Status},
    backoff::Backoff,
    db::{Db, DbError},
    generated::{FileSet, GeneratedFiles, WriteError},
};

#[derive(Debug, Clone)]
pub struct ApplyTiming {
    /// How long a request waits for its change before it is told `applied: false`.
    pub wait: Duration,
    pub retry_first: Duration,
    pub retry_longest: Duration,
    /// How often the log says that a change is still waiting.
    pub remind_every: Duration,
}

impl Default for ApplyTiming {
    fn default() -> Self {
        Self {
            wait: Duration::from_secs(3),
            retry_first: Duration::from_millis(500),
            retry_longest: Duration::from_secs(30),
            remind_every: Duration::from_secs(60),
        }
    }
}

#[derive(Debug, Error)]
pub enum ApplyError {
    #[error("{0}")]
    Db(#[from] DbError),
    #[error("{0}")]
    Write(#[from] WriteError),
    #[error("{0}")]
    Control(#[from] ControlError),
    #[error("writing the files stopped unexpectedly")]
    Stopped,
}

impl ApplyError {
    /// For the admin. The log has the details.
    fn reason(&self) -> &'static str {
        match self {
            Self::Db(_) => "The database could not be read.",
            Self::Write(_) => "The files for Asterisk could not be written.",
            Self::Control(ControlError::Unreachable) => "Asterisk is unreachable.",
            Self::Control(ControlError::Refused(_)) => "Asterisk refused to reload.",
            Self::Stopped => "Something went wrong. The server's log has the details.",
        }
    }
}

/// Changes are counted. A change is in effect once the count that was applied reaches it.
#[derive(Debug)]
struct Progress {
    wanted: u64,
    tried: u64,
    applied: u64,
    /// When the oldest change that is still waiting was made.
    since: SystemTime,
    reason: Option<&'static str>,
}

impl Progress {
    fn want(&mut self) -> u64 {
        if self.applied == self.wanted {
            self.since = SystemTime::now();
        }
        self.wanted += 1;
        self.wanted
    }
}

/// A change that Asterisk does not have yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub since: SystemTime,
    pub reason: &'static str,
}

/// Asks for changes to be applied. All copies talk to the same loop.
#[derive(Clone)]
pub struct Applier {
    progress: Arc<watch::Sender<Progress>>,
    wait: Duration,
}

impl Applier {
    /// Writes the files once before returning, because Asterisk may be waiting for them. It fails
    /// only if a file is missing and stays so: with an older one, Asterisk can carry on. The first
    /// reload happens as soon as Asterisk is there.
    pub async fn start(
        db: Db,
        files: GeneratedFiles,
        ami_secret: String,
        control: Arc<dyn Control>,
        timing: ApplyTiming,
    ) -> Result<(Self, JoinHandle<()>), ApplyError> {
        let progress = Arc::new(watch::Sender::new(Progress {
            wanted: 1,
            tried: 0,
            applied: 0,
            since: SystemTime::now(),
            reason: None,
        }));
        let applier = Self {
            progress: progress.clone(),
            wait: timing.wait,
        };
        let set = file_set(&db, &ami_secret).await?;
        let worker = Worker {
            db,
            files,
            ami_secret,
            control,
            progress,
            set,
            described: 1,
        };
        match worker.restore_files().await {
            Err(error @ ApplyError::Write(WriteError::Io { missing: true, .. })) => {
                return Err(error);
            }
            Err(error) => error!(%error, "Asterisk carries on with older files"),
            Ok(_) => {}
        }
        Ok((applier, tokio::spawn(worker.run(timing))))
    }

    /// Call this after every change to the database. Says whether Asterisk has been told of the
    /// change. When it has not, the loop keeps trying.
    pub async fn apply(&self) -> bool {
        let mut mine = 0;
        self.progress
            .send_modify(|progress| mine = progress.want());
        let mut progress = self.progress.subscribe();
        let tried = timeout(self.wait, progress.wait_for(|p| p.tried >= mine)).await;
        matches!(tried, Ok(Ok(progress)) if progress.applied >= mine)
    }

    pub fn pending(&self) -> Option<Pending> {
        let progress = self.progress.borrow();
        (progress.applied < progress.wanted).then(|| Pending {
            since: progress.since,
            reason: progress.reason.unwrap_or("Asterisk is being told now."),
        })
    }
}

struct Worker {
    db: Db,
    files: GeneratedFiles,
    ami_secret: String,
    control: Arc<dyn Control>,
    progress: Arc<watch::Sender<Progress>>,
    /// What the files should contain, as of the last change in `described`.
    set: FileSet,
    described: u64,
}

impl Worker {
    /// Runs until it is stopped from outside.
    async fn run(mut self, timing: ApplyTiming) {
        let mut progress = self.progress.subscribe();
        let mut status = self.control.status();
        let mut backoff = Backoff::new(timing.retry_first, timing.retry_longest);
        let mut last_warning: Option<Instant> = None;
        loop {
            let (target, applied) = {
                let progress = progress.borrow_and_update();
                (progress.wanted, progress.applied)
            };
            if applied == target {
                tokio::select! {
                    // Cannot fail: this task holds a sender too.
                    _ = progress.changed() => {}
                    _ = next(&mut status) => self.check_files().await,
                }
                continue;
            }
            // From here on, a new connection cuts the wait below short.
            status.mark_unchanged();
            let Err(error) = self.attempt(target).await else {
                self.progress.send_modify(|progress| {
                    progress.tried = target;
                    progress.applied = target;
                    progress.reason = None;
                    // Anything still waiting came in during this round.
                    progress.since = SystemTime::now();
                });
                backoff.reset();
                if last_warning.take().is_some() {
                    info!("Asterisk has been told of all changes again");
                }
                continue;
            };
            self.progress.send_modify(|progress| {
                progress.tried = target;
                progress.reason = Some(error.reason());
            });
            if last_warning.is_none_or(|last| last.elapsed() >= timing.remind_every) {
                warn!(%error, "changes are saved but not applied yet: a removed phone may still ring");
                last_warning = Some(Instant::now());
            } else {
                debug!(%error, "changes are still waiting");
            }
            tokio::select! {
                _ = progress.wait_for(|progress| progress.wanted > target) => {}
                () = connected(&mut status) => {}
                () = sleep(backoff.next_wait()) => {}
            }
        }
    }

    async fn attempt(&mut self, target: u64) -> Result<(), ApplyError> {
        if self.described < target {
            self.set = file_set(&self.db, &self.ami_secret).await?;
            self.described = target;
        }
        self.restore_files().await?;
        self.control.reload(Module::Pjsip).await?;
        Ok(())
    }

    /// The connection came or went, so Asterisk may be starting, and then it needs the files.
    async fn check_files(&self) {
        match self.restore_files().await {
            Ok(false) => return,
            Ok(true) => warn!("the files for Asterisk were missing or changed, and are restored"),
            Err(error) => error!(%error, "the files for Asterisk are missing or changed"),
        }
        // It may have read the wrong ones.
        self.progress.send_modify(|progress| {
            progress.want();
        });
    }

    async fn restore_files(&self) -> Result<bool, ApplyError> {
        let (files, set) = (self.files.clone(), self.set.clone());
        let changed = spawn_blocking(move || files.restore(&set)).await;
        Ok(changed.map_err(|_| ApplyError::Stopped)??)
    }
}

async fn file_set(db: &Db, ami_secret: &str) -> Result<FileSet, ApplyError> {
    let stored = db.extensions().await?;
    for problem in &stored.problems {
        error!(problem, "the database holds something invalid");
    }
    Ok(FileSet::new(ami_secret, &stored.extensions)?)
}

async fn next(status: &mut watch::Receiver<Status>) -> Status {
    if status.changed().await.is_err() {
        // The sender is gone, so there will never be another.
        std::future::pending::<()>().await;
    }
    *status.borrow_and_update()
}

async fn connected(status: &mut watch::Receiver<Status>) {
    while next(status).await != Status::Connected {}
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };

    use tempfile::TempDir;

    use super::*;
    use crate::{
        ami::BoxFuture,
        db::{Caller, NewDevice},
        types::{DeviceUsername, DisplayName, ExtensionNumber, SipDigest, SipPassword},
    };

    struct FakeControl {
        status: watch::Sender<Status>,
        /// Answers with silence instead of refusing.
        silent: AtomicBool,
        directory: PathBuf,
        /// What was in the directory file at each reload.
        reloads: Mutex<Vec<String>>,
    }

    impl Control for FakeControl {
        fn reload(&self, module: Module) -> BoxFuture<'_, Result<(), ControlError>> {
            assert_eq!(module, Module::Pjsip);
            Box::pin(async move {
                if self.silent.load(Ordering::Relaxed) {
                    std::future::pending::<()>().await;
                }
                if *self.status.borrow() == Status::Unreachable {
                    return Err(ControlError::Unreachable);
                }
                let text = fs::read_to_string(&self.directory).unwrap();
                self.reloads.lock().unwrap().push(text);
                Ok(())
            })
        }

        fn status(&self) -> watch::Receiver<Status> {
            self.status.subscribe()
        }
    }

    struct Setup {
        dir: TempDir,
        db: Db,
        control: Arc<FakeControl>,
        applier: Applier,
    }

    impl Setup {
        async fn new(status: Status) -> Self {
            Self::waiting(status, Duration::from_secs(20)).await
        }

        async fn waiting(status: Status, wait: Duration) -> Self {
            // Long enough that only a new connection can explain an earlier try.
            Self::with(status, wait, Duration::from_secs(60)).await
        }

        async fn with(status: Status, wait: Duration, retry: Duration) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Db::open(&dir.path().join("test.db")).await.unwrap();
            let control = Arc::new(FakeControl {
                status: watch::channel(status).0,
                silent: AtomicBool::new(false),
                directory: dir.path().join("generated/directory.conf"),
                reloads: Mutex::default(),
            });
            let (applier, _) = Applier::start(
                db.clone(),
                GeneratedFiles::new(dir.path().join("generated")).unwrap(),
                "abab".into(),
                control.clone(),
                ApplyTiming {
                    wait,
                    retry_first: retry,
                    retry_longest: retry,
                    remind_every: Duration::from_secs(60),
                },
            )
            .await
            .unwrap();
            Self {
                dir,
                db,
                control,
                applier,
            }
        }

        async fn add(&self, number: &str) -> bool {
            let username = DeviceUsername::generate();
            let digest = SipDigest::new(&username, &SipPassword::generate());
            self.db
                .create_extension(
                    &Caller::admin(),
                    &ExtensionNumber::parse(number).unwrap(),
                    &DisplayName::parse("Reception").unwrap(),
                    NewDevice {
                        username: &username,
                        digest: &digest,
                    },
                )
                .await
                .unwrap();
            self.applier.apply().await
        }

        async fn until_applied(&self) {
            timeout(Duration::from_secs(20), async {
                while self.applier.pending().is_some() {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("changes are applied");
        }

        fn directory(&self) -> String {
            fs::read_to_string(self.dir.path().join("generated/directory.conf")).unwrap()
        }
    }

    #[tokio::test]
    async fn applied_means_asterisk_has_read_the_change() {
        let setup = Setup::new(Status::Connected).await;
        assert!(setup.add("101").await);
        assert_eq!(setup.applier.pending(), None);
        let reloads = setup.control.reloads.lock().unwrap();
        assert!(reloads.last().unwrap().contains("[101]"));
    }

    #[tokio::test]
    async fn an_unreachable_asterisk_gets_the_change_when_it_is_back() {
        let setup = Setup::new(Status::Unreachable).await;
        assert!(!setup.add("101").await);
        assert!(!setup.add("102").await);
        let pending = setup.applier.pending().unwrap();
        assert_eq!(pending.reason, "Asterisk is unreachable.");
        // It can start from the files without this service, so they must be up to date.
        assert!(setup.directory().contains("[102]"));
        setup.control.status.send_replace(Status::Connected);
        setup.until_applied().await;
        let reloads = setup.control.reloads.lock().unwrap();
        assert_eq!(reloads.len(), 1);
        assert!(reloads[0].contains("[101]") && reloads[0].contains("[102]"));
    }

    #[tokio::test]
    async fn a_slow_asterisk_does_not_hold_up_the_answer_for_long() {
        let setup = Setup::waiting(Status::Connected, Duration::from_millis(100)).await;
        setup.until_applied().await;
        setup.control.silent.store(true, Ordering::Relaxed);
        assert!(!setup.add("101").await);
        assert!(setup.applier.pending().is_some());
    }

    #[tokio::test]
    async fn changes_made_together_are_all_applied() {
        let setup = Arc::new(Setup::new(Status::Connected).await);
        let mut tasks = tokio::task::JoinSet::new();
        for number in 200..230 {
            let setup = setup.clone();
            tasks.spawn(async move { setup.add(&number.to_string()).await });
        }
        assert!(tasks.join_all().await.into_iter().all(|applied| applied));
        let directory = setup.directory();
        assert_eq!(directory.matches("name=Reception").count(), 30);
    }

    #[tokio::test]
    async fn a_failed_write_is_tried_again() {
        let retry = Duration::from_millis(20);
        let setup = Setup::with(Status::Connected, Duration::from_secs(20), retry).await;
        setup.until_applied().await;
        let dir = setup.dir.path().join("generated");
        let away = setup.dir.path().join("away");
        fs::rename(&dir, &away).unwrap();
        assert!(!setup.add("101").await);
        let pending = setup.applier.pending().unwrap();
        assert_eq!(
            pending.reason,
            "The files for Asterisk could not be written."
        );
        fs::rename(&away, &dir).unwrap();
        // Nothing else happens: no other change, and no new connection.
        setup.until_applied().await;
        assert!(setup.directory().contains("[101]"));
        let reloads = setup.control.reloads.lock().unwrap();
        assert!(reloads.last().unwrap().contains("[101]"));
    }

    #[tokio::test]
    async fn the_start_of_the_wait_is_when_the_oldest_change_was_made() {
        let setup = Setup::new(Status::Connected).await;
        setup.until_applied().await;
        setup.control.status.send_replace(Status::Unreachable);
        let before = SystemTime::now();
        setup.add("101").await;
        let since = setup.applier.pending().unwrap().since;
        assert!(since >= before && since <= SystemTime::now());
        setup.add("102").await;
        assert_eq!(setup.applier.pending().unwrap().since, since);
    }

    /// Asterisk reads the files when it starts, and that is when a connection comes or goes.
    #[tokio::test]
    async fn lost_files_are_back_before_asterisk_is() {
        let setup = Setup::new(Status::Connected).await;
        assert!(setup.add("101").await);
        let generated = setup.dir.path().join("generated");
        let good = setup.directory();
        fs::remove_file(generated.join("manager_users.conf")).unwrap();
        fs::write(generated.join("directory.conf"), "").unwrap();
        setup.control.status.send_replace(Status::Unreachable);
        timeout(Duration::from_secs(20), async {
            while setup.applier.pending().is_none() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the files are noticed");
        assert_eq!(setup.directory(), good);
        assert!(generated.join("manager_users.conf").exists());
        // It may have read the wrong files in the meantime, so it has to read them again.
        let reloads = setup.control.reloads.lock().unwrap().len();
        setup.control.status.send_replace(Status::Connected);
        setup.until_applied().await;
        assert_eq!(setup.control.reloads.lock().unwrap().len(), reloads + 1);
    }

    #[tokio::test]
    async fn a_connection_that_comes_and_goes_changes_nothing_by_itself() {
        let setup = Setup::new(Status::Connected).await;
        setup.until_applied().await;
        for status in [Status::Unreachable, Status::Connected] {
            setup.control.status.send_replace(status);
            sleep(Duration::from_millis(50)).await;
            assert_eq!(setup.applier.pending(), None);
        }
        assert_eq!(setup.control.reloads.lock().unwrap().len(), 1);
    }
}
