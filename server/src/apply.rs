//! Brings Asterisk in line with the database.
//!
//! The database is always changed first. This loop then writes the files and has Asterisk read
//! them, and does not give up until that has worked. Every round starts from the whole database,
//! so nothing has to be remembered about what changed.

use std::{sync::Arc, time::Duration};

use thiserror::Error;
use tokio::{
    sync::watch,
    task::{JoinHandle, spawn_blocking},
    time::{sleep, timeout},
};
use tracing::{debug, error, info, warn};

use crate::{
    ami::{Control, ControlError, Module, Status},
    backoff::Backoff,
    db::{Db, DbError},
    generated::{GeneratedFiles, WriteError},
};

#[derive(Debug, Clone)]
pub struct ApplyTiming {
    /// How long a request waits for its change before it is told `applied: false`.
    pub wait: Duration,
    pub retry_first: Duration,
    pub retry_longest: Duration,
}

impl Default for ApplyTiming {
    fn default() -> Self {
        Self {
            wait: Duration::from_secs(3),
            retry_first: Duration::from_millis(500),
            retry_longest: Duration::from_secs(30),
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

/// Changes are counted. A change is in effect once the count that was applied reaches it.
#[derive(Debug, Clone, Copy, Default)]
struct Progress {
    tried: u64,
    applied: u64,
}

/// Asks for changes to be applied. All copies talk to the same loop, which ends with the last one.
#[derive(Clone)]
pub struct Applier {
    wanted: Arc<watch::Sender<u64>>,
    progress: watch::Receiver<Progress>,
    wait: Duration,
}

impl Applier {
    /// Writes the files once before returning, because Asterisk may be waiting for them. The
    /// first reload happens as soon as Asterisk is there.
    pub async fn start(
        db: Db,
        files: GeneratedFiles,
        control: Arc<dyn Control>,
        timing: ApplyTiming,
    ) -> Result<(Self, JoinHandle<()>), ApplyError> {
        const FIRST: u64 = 1;
        let (wanted, wanted_seen) = watch::channel(FIRST);
        let (report, progress) = watch::channel(Progress::default());
        let mut worker = Worker {
            db,
            files,
            control,
            wanted: wanted_seen,
            report,
            written: 0,
        };
        worker.write(FIRST).await?;
        let applier = Self {
            wanted: Arc::new(wanted),
            progress,
            wait: timing.wait,
        };
        Ok((applier, tokio::spawn(worker.run(timing))))
    }

    /// Call this after every change to the database. Says whether Asterisk has taken the change.
    /// When it has not, the loop keeps trying.
    pub async fn apply(&self) -> bool {
        let mut mine = 0;
        self.wanted.send_modify(|count| {
            *count += 1;
            mine = *count;
        });
        let mut progress = self.progress.clone();
        let tried = timeout(self.wait, progress.wait_for(|p| p.tried >= mine)).await;
        matches!(tried, Ok(Ok(progress)) if progress.applied >= mine)
    }

    pub fn pending(&self) -> bool {
        self.progress.borrow().applied < *self.wanted.borrow()
    }
}

struct Worker {
    db: Db,
    files: GeneratedFiles,
    control: Arc<dyn Control>,
    wanted: watch::Receiver<u64>,
    report: watch::Sender<Progress>,
    /// The last change that is in the files.
    written: u64,
}

impl Worker {
    async fn run(mut self, timing: ApplyTiming) {
        let mut status = self.control.status();
        let mut backoff = Backoff::new(timing.retry_first, timing.retry_longest);
        let mut failing = false;
        loop {
            let target = *self.wanted.borrow_and_update();
            if self.report.borrow().applied == target {
                if self.wanted.changed().await.is_err() {
                    return;
                }
                continue;
            }
            // From here on, a new connection cuts the wait below short.
            status.mark_unchanged();
            match self.attempt(target).await {
                Ok(()) => {
                    self.report.send_replace(Progress {
                        tried: target,
                        applied: target,
                    });
                    backoff.reset();
                    if failing {
                        info!("Asterisk has all changes again");
                    }
                    failing = false;
                }
                Err(error) => {
                    self.report.send_modify(|progress| progress.tried = target);
                    if failing {
                        debug!(%error, "changes are still waiting");
                    } else {
                        warn!(%error, "changes are saved but not applied yet, trying again");
                    }
                    failing = true;
                    tokio::select! {
                        changed = self.wanted.changed() => if changed.is_err() {
                            return;
                        },
                        () = connected(&mut status) => {}
                        () = sleep(backoff.next_wait()) => {}
                    }
                }
            }
        }
    }

    async fn attempt(&mut self, target: u64) -> Result<(), ApplyError> {
        if self.written < target {
            self.write(target).await?;
        }
        // Asterisk looks at directory.conf on every call, so only the devices need a reload.
        self.control.reload(Module::Pjsip).await?;
        Ok(())
    }

    async fn write(&mut self, target: u64) -> Result<(), ApplyError> {
        let stored = self.db.extensions().await?;
        for problem in &stored.problems {
            error!(problem, "the database holds something invalid");
        }
        let files = self.files.clone();
        spawn_blocking(move || files.write_extensions(&stored.extensions))
            .await
            .map_err(|_| ApplyError::Stopped)??;
        self.written = target;
        Ok(())
    }
}

async fn connected(status: &mut watch::Receiver<Status>) {
    while status.changed().await.is_ok() {
        if *status.borrow_and_update() == Status::Connected {
            return;
        }
    }
    // The sender is gone, so this will never happen.
    std::future::pending().await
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
        db::NewDevice,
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
        task: JoinHandle<()>,
    }

    impl Setup {
        async fn new(status: Status) -> Self {
            Self::waiting(status, Duration::from_secs(20)).await
        }

        async fn waiting(status: Status, wait: Duration) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Db::open(&dir.path().join("test.db")).await.unwrap();
            let control = Arc::new(FakeControl {
                status: watch::channel(status).0,
                silent: AtomicBool::new(false),
                directory: dir.path().join("generated/directory.conf"),
                reloads: Mutex::default(),
            });
            let (applier, task) = Applier::start(
                db.clone(),
                GeneratedFiles::new(dir.path().join("generated")).unwrap(),
                control.clone(),
                ApplyTiming {
                    wait,
                    // Long enough that only a new connection can explain an earlier try.
                    retry_first: Duration::from_secs(60),
                    retry_longest: Duration::from_secs(60),
                },
            )
            .await
            .unwrap();
            Self {
                dir,
                db,
                control,
                applier,
                task,
            }
        }

        async fn add(&self, number: &str) -> bool {
            let username = DeviceUsername::generate();
            let digest = SipDigest::new(&username, &SipPassword::generate());
            self.db
                .create_extension(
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
                while self.applier.pending() {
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
        assert!(!setup.applier.pending());
        let reloads = setup.control.reloads.lock().unwrap();
        assert!(reloads.last().unwrap().contains("[101]"));
    }

    #[tokio::test]
    async fn an_unreachable_asterisk_gets_the_change_when_it_is_back() {
        let setup = Setup::new(Status::Unreachable).await;
        assert!(!setup.add("101").await);
        assert!(!setup.add("102").await);
        assert!(setup.applier.pending());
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
        assert!(setup.applier.pending());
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
        let setup = Setup::new(Status::Connected).await;
        setup.until_applied().await;
        let dir = setup.dir.path().join("generated");
        fs::rename(&dir, setup.dir.path().join("away")).unwrap();
        assert!(!setup.add("101").await);
        fs::rename(setup.dir.path().join("away"), &dir).unwrap();
        assert!(setup.add("102").await);
        assert!(setup.directory().contains("[101]"));
    }

    #[tokio::test]
    async fn the_loop_ends_with_the_last_applier() {
        let setup = Setup::new(Status::Unreachable).await;
        drop(setup.applier);
        timeout(Duration::from_secs(5), setup.task)
            .await
            .unwrap()
            .unwrap();
    }
}
