//! Brings Asterisk in line with the database.
//!
//! The database is always changed first. This loop then writes the files and has Asterisk read
//! them, and does not give up until that has worked. Every round starts from the whole database,
//! so nothing has to be remembered about what changed.
//!
//! Every round has two parts, the phones and then voicemail. The second waits for the first and
//! never holds it up: a removed phone must stop ringing, whatever is wrong with a mailbox.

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
    generated::{FileSet, GeneratedFiles, WriteError, Written, WrittenForVoicemail},
    push::Reach,
    voicemail::Facts,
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
    /// Only voicemail waits like this.
    #[error("the phones come first")]
    PhonesFirst,
    #[error("there is a newer change")]
    Overtaken,
}

impl ApplyError {
    /// For the admin. The log has the details.
    fn reason(&self) -> &'static str {
        match self {
            Self::Db(_) => "The database could not be read.",
            Self::Write(_) => "The files for Asterisk could not be written.",
            Self::Control(ControlError::Unreachable) => "Asterisk is unreachable.",
            Self::Control(ControlError::SignIn) => {
                "Asterisk refuses this server. It has to be restarted once."
            }
            Self::Control(ControlError::Refused(_)) => "Asterisk refused to reload.",
            Self::Stopped => "Something went wrong. The server's log has the details.",
            Self::PhonesFirst | Self::Overtaken => "The phones come first.",
        }
    }
}

/// Changes are counted, and both parts count the same ones. A change is in effect for a part once
/// the count that was applied reaches it.
#[derive(Debug)]
struct Progress {
    wanted: u64,
    /// The last one that Asterisk has to be told about for the phones.
    reload: u64,
    phones: Stage,
    voicemail: Stage,
    reach: Reach,
    facts: Arc<Facts>,
}

#[derive(Debug)]
struct Stage {
    tried: u64,
    applied: u64,
    /// When the oldest change that is still waiting was made.
    since: SystemTime,
    reason: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Phones,
    Voicemail,
}

impl Progress {
    fn want(&mut self) -> u64 {
        for stage in [&mut self.phones, &mut self.voicemail] {
            if stage.applied == self.wanted {
                stage.since = SystemTime::now();
            }
        }
        self.wanted += 1;
        self.wanted
    }

    fn want_reload(&mut self) -> u64 {
        self.reload = self.want();
        self.reload
    }

    fn stage(&self, part: Part) -> &Stage {
        match part {
            Part::Phones => &self.phones,
            Part::Voicemail => &self.voicemail,
        }
    }

    fn stage_mut(&mut self, part: Part) -> &mut Stage {
        match part {
            Part::Phones => &mut self.phones,
            Part::Voicemail => &mut self.voicemail,
        }
    }

    fn is_applied(&self, part: Part) -> bool {
        self.stage(part).applied == self.wanted
    }
}

impl Stage {
    fn new() -> Self {
        Self {
            tried: 0,
            applied: 0,
            since: SystemTime::now(),
            reason: None,
        }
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
        reach: Reach,
        control: Arc<dyn Control>,
        timing: ApplyTiming,
    ) -> Result<(Self, JoinHandle<()>), ApplyError> {
        let facts = Arc::<Facts>::default();
        let progress = Arc::new(watch::Sender::new(Progress {
            wanted: 1,
            reload: 1,
            phones: Stage::new(),
            voicemail: Stage::new(),
            reach,
            facts: facts.clone(),
        }));
        let applier = Self {
            progress: progress.clone(),
            wait: timing.wait,
        };
        let set = file_set(&db, &ami_secret, reach, &facts).await?;
        let mut worker = Worker {
            db,
            files,
            ami_secret,
            control,
            progress,
            set,
            described: 1,
            phones_written: false,
            reload_due: true,
            mailboxes_due: true,
            rights_due: false,
        };
        match worker.write_for_phones().await {
            Err(error @ ApplyError::Write(WriteError::Io { missing: true, .. })) => {
                return Err(error);
            }
            Err(error) => error!(%error, "Asterisk carries on with older files"),
            Ok(_) => {
                if let Err(error) = worker.write_for_voicemail().await {
                    error!(%error, "voicemail carries on with older files");
                }
            }
        }
        Ok((applier, tokio::spawn(worker.run(timing))))
    }

    /// Call this after every change to the database, unless `update_directory` is enough. Says
    /// whether Asterisk has been told of the change, as far as phones are concerned. When it has
    /// not, the loop keeps trying.
    pub async fn apply(&self) -> bool {
        self.apply_for(&[Part::Phones]).await
    }

    /// The same for a change to a mailbox: it says whether Asterisk knows that as well.
    pub async fn apply_with_voicemail(&self) -> bool {
        self.apply_for(&[Part::Phones, Part::Voicemail]).await
    }

    async fn apply_for(&self, parts: &[Part]) -> bool {
        let mut mine = 0;
        self.progress
            .send_modify(|progress| mine = progress.want_reload());
        let mut progress = self.progress.subscribe();
        let all = |progress: &Progress, count: fn(&Stage) -> u64| {
            parts
                .iter()
                .all(|part| count(progress.stage(*part)) >= mine)
        };
        let tried = timeout(self.wait, progress.wait_for(|p| all(p, |s| s.tried))).await;
        matches!(tried, Ok(Ok(progress)) if all(&progress, |s| s.applied))
    }

    /// Call this when a phone can be woken from now on, or no longer. Only the directory says so,
    /// and Asterisk reads that on every call without being told. Nobody has to wait: if it cannot
    /// be written, the loop keeps trying. If it is right already, nothing is written.
    pub fn update_directory(&self) {
        self.progress.send_modify(|progress| {
            progress.want();
        });
    }

    /// Call this when it is known whose phones a push can reach. It works like `update_directory`.
    pub fn set_reach(&self, reach: Reach) {
        self.progress.send_if_modified(|progress| {
            let is_new = progress.reach != reach;
            if is_new {
                progress.reach = reach;
                progress.want();
            }
            is_new
        });
    }

    /// Call this when the greetings or the callers who have to wait are different ones. It works
    /// like `update_directory`.
    pub fn set_facts(&self, facts: Facts) {
        self.progress.send_if_modified(|progress| {
            let is_new = *progress.facts != facts;
            if is_new {
                progress.facts = Arc::new(facts);
                progress.want();
            }
            is_new
        });
    }

    /// What is still waiting, and of both parts the phones, because that is worse.
    pub fn pending(&self) -> Option<Pending> {
        let progress = self.progress.borrow();
        let part = [Part::Phones, Part::Voicemail]
            .into_iter()
            .find(|part| !progress.is_applied(*part))?;
        let stage = progress.stage(part);
        Some(Pending {
            since: stage.since,
            reason: stage.reason.unwrap_or("Asterisk is being told now."),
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
    /// The phones' files are what they should be. Until then, those for voicemail stay as they are.
    phones_written: bool,
    /// Asterisk may not know what is in the files for the phones.
    reload_due: bool,
    /// The same for the list of mailboxes.
    mailboxes_due: bool,
    /// The same for what this service may do at Asterisk.
    rights_due: bool,
}

impl Worker {
    /// Runs until it is stopped from outside.
    async fn run(mut self, timing: ApplyTiming) {
        let mut changes = self.progress.subscribe();
        let mut status = self.control.status();
        let mut phones = Tries::new(Part::Phones, &timing);
        let mut voicemail = Tries::new(Part::Voicemail, &timing);
        loop {
            let (target, phones_due, voicemail_due) = {
                let progress = changes.borrow_and_update();
                self.reload_due |= progress.reload > progress.phones.applied;
                (
                    progress.wanted,
                    !progress.is_applied(Part::Phones),
                    !progress.is_applied(Part::Voicemail),
                )
            };
            if phones_due || voicemail_due {
                // From here on, a new connection cuts the wait below short.
                status.mark_unchanged();
            }
            let mut wait = None;
            if phones_due {
                let result = self.apply_phones(target).await;
                wait = phones.finish(&self.progress, target, result);
            }
            let phones_failed = wait.is_some();
            if voicemail_due {
                let result = self.apply_voicemail(target, &mut changes).await;
                if matches!(result, Err(ApplyError::Overtaken)) {
                    continue;
                }
                let longer = voicemail.finish(&self.progress, target, result);
                wait = wait.or(longer);
            }
            if wait.is_none() && (phones_due || voicemail_due) {
                continue;
            }
            let retry = async {
                match wait {
                    Some(wait) => sleep(wait).await,
                    None => std::future::pending().await,
                }
            };
            let has_new_status = tokio::select! {
                // Cannot fail: this task holds a sender too.
                _ = changes.wait_for(|progress| progress.wanted > target) => false,
                _ = next(&mut status) => true,
                () = retry => false,
            };
            // When the phones have to be tried again anyway, that includes their files.
            if has_new_status && !phones_failed {
                self.check_files().await;
            }
        }
    }

    async fn apply_phones(&mut self, target: u64) -> Result<(), ApplyError> {
        if self.described < target {
            let (reach, facts) = {
                let progress = self.progress.borrow();
                (progress.reach, progress.facts.clone())
            };
            self.set = file_set(&self.db, &self.ami_secret, reach, &facts).await?;
            self.described = target;
        }
        let written = self.write_for_phones().await;
        // Even if nobody asked for one: the files may have been lost, or changed by someone else.
        self.reload_due |= !matches!(written, Ok(Written { others: false, .. }));
        written?;
        if self.reload_due {
            self.control.reload(Module::Pjsip).await?;
            self.reload_due = false;
        }
        Ok(())
    }

    async fn apply_voicemail(
        &mut self,
        target: u64,
        changes: &mut watch::Receiver<Progress>,
    ) -> Result<(), ApplyError> {
        // A mailbox may be erased only when the directory no longer names it.
        if self.described < target || !self.phones_written {
            return Err(ApplyError::PhonesFirst);
        }
        // Whatever Asterisk says about the phones: it may start from the files at any moment.
        self.write_for_voicemail().await?;
        if !self.mailboxes_due && !self.rights_due {
            return Ok(());
        }
        if self.reload_due {
            return Err(ApplyError::PhonesFirst);
        }
        tokio::select! {
            told = self.tell_about_voicemail() => told,
            // It can take Asterisk a while to answer, and this may be a phone to remove.
            _ = changes.wait_for(|progress| progress.wanted > target) => {
                Err(ApplyError::Overtaken)
            }
        }
    }

    async fn tell_about_voicemail(&mut self) -> Result<(), ApplyError> {
        if self.mailboxes_due {
            self.control.reload(Module::Voicemail).await?;
            self.mailboxes_due = false;
        }
        if self.rights_due {
            self.control.renew_rights().await?;
            self.rights_due = false;
        }
        Ok(())
    }

    /// The connection came or went, so Asterisk may be starting, and then it needs the files.
    async fn check_files(&mut self) {
        let phones = self.write_for_phones().await;
        let voicemail = match phones {
            Ok(_) => self.write_for_voicemail().await,
            Err(_) => Ok(WrittenForVoicemail::default()),
        };
        let phones_changed = !matches!(phones, Ok(written) if !written.anything());
        let voicemail_changed = !matches!(voicemail, Ok(written) if !written.anything());
        if !phones_changed && !voicemail_changed {
            return;
        }
        match phones.err().or(voicemail.err()) {
            None => warn!("the files for Asterisk were missing or changed, and are restored"),
            Some(error) => error!(%error, "the files for Asterisk are missing or changed"),
        }
        // It may have read the wrong ones.
        self.progress.send_modify(|progress| {
            if phones_changed {
                progress.want_reload();
            } else {
                progress.want();
            }
        });
    }

    async fn write_for_phones(&mut self) -> Result<Written, ApplyError> {
        let (files, set) = (self.files.clone(), self.set.clone());
        let written = spawn_blocking(move || files.restore(&set)).await;
        self.phones_written = matches!(written, Ok(Ok(_)));
        let written = written.map_err(|_| ApplyError::Stopped)??;
        self.rights_due |= written.rights;
        Ok(written)
    }

    async fn write_for_voicemail(&mut self) -> Result<WrittenForVoicemail, ApplyError> {
        let (files, set) = (self.files.clone(), self.set.clone());
        let written = spawn_blocking(move || files.restore_voicemail(&set)).await;
        // After a failure nobody knows what is in the files.
        self.mailboxes_due |= !matches!(written, Ok(Ok(written)) if !written.mailboxes);
        Ok(written.map_err(|_| ApplyError::Stopped)??)
    }
}

/// Remembers how one part has been doing, for the waits and for the log.
struct Tries {
    part: Part,
    backoff: Backoff,
    remind_every: Duration,
    last_warning: Option<Instant>,
}

impl Tries {
    fn new(part: Part, timing: &ApplyTiming) -> Self {
        Self {
            part,
            backoff: Backoff::new(timing.retry_first, timing.retry_longest),
            remind_every: timing.remind_every,
            last_warning: None,
        }
    }

    /// Writes down how it went. If it has to be tried again, says after how long.
    fn finish(
        &mut self,
        progress: &watch::Sender<Progress>,
        target: u64,
        result: Result<(), ApplyError>,
    ) -> Option<Duration> {
        let part = self.part;
        let Err(error) = result else {
            progress.send_modify(|progress| {
                let stage = progress.stage_mut(part);
                stage.tried = target;
                stage.applied = target;
                stage.reason = None;
                // Anything still waiting came in during this round.
                stage.since = SystemTime::now();
            });
            self.backoff.reset();
            if self.last_warning.take().is_some() {
                match part {
                    Part::Phones => info!("Asterisk has been told of all changes again"),
                    Part::Voicemail => info!("Asterisk knows all changes to voicemail again"),
                }
            }
            return None;
        };
        progress.send_modify(|progress| {
            let stage = progress.stage_mut(part);
            stage.tried = target;
            stage.reason = Some(error.reason());
        });
        let is_due = |last: Instant| last.elapsed() >= self.remind_every;
        if matches!(error, ApplyError::PhonesFirst) || !self.last_warning.is_none_or(is_due) {
            debug!(?part, %error, "changes are still waiting");
        } else {
            match part {
                Part::Phones => warn!(
                    %error,
                    "changes are saved but not applied yet: a removed phone may still ring"
                ),
                Part::Voicemail => warn!(
                    %error,
                    "changes to voicemail are saved but not applied yet: a new mailbox may take \
                     no messages"
                ),
            }
            self.last_warning = Some(Instant::now());
        }
        Some(self.backoff.next_wait())
    }
}

async fn file_set(
    db: &Db,
    ami_secret: &str,
    reach: Reach,
    facts: &Facts,
) -> Result<FileSet, ApplyError> {
    let stored = db.extensions().await?;
    for problem in &stored.problems {
        error!(problem, "the database holds something invalid");
    }
    Ok(FileSet::new(ami_secret, &stored, reach, facts)?)
}

async fn next(status: &mut watch::Receiver<Status>) -> Status {
    if status.changed().await.is_err() {
        // The sender is gone, so there will never be another.
        std::future::pending::<()>().await;
    }
    *status.borrow_and_update()
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::unix::fs::MetadataExt,
        path::PathBuf,
        sync::{
            Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };

    use tempfile::TempDir;

    use super::*;
    use crate::{
        ami::{BoxFuture, Changed, MessageChange},
        db::{Caller, NewDevice, NewMobile},
        types::{
            DeviceName, DeviceUsername, DisplayName, ExtensionNumber, Platform, PushTarget,
            SecretHash, SipDigest, SipPassword,
        },
        voicemail::CallerKey,
    };

    struct FakeControl {
        status: watch::Sender<Status>,
        /// Answers with silence instead of refusing.
        silent: AtomicBool,
        directory: PathBuf,
        /// What was in the directory file at each reload for the phones.
        reloads: Mutex<Vec<String>>,
        /// The same as `silent`, but only for voicemail.
        voicemail_silent: AtomicBool,
        voicemail_reloads: AtomicUsize,
        renewals: AtomicUsize,
    }

    impl Control for FakeControl {
        fn reload(&self, module: Module) -> BoxFuture<'_, Result<(), ControlError>> {
            Box::pin(async move {
                let is_silent = self.silent.load(Ordering::Relaxed)
                    || module == Module::Voicemail && self.voicemail_silent.load(Ordering::Relaxed);
                if is_silent {
                    std::future::pending::<()>().await;
                }
                if *self.status.borrow() == Status::Unreachable {
                    return Err(ControlError::Unreachable);
                }
                if module == Module::Voicemail {
                    self.voicemail_reloads.fetch_add(1, Ordering::Relaxed);
                    return Ok(());
                }
                assert_eq!(module, Module::Pjsip);
                let text = fs::read_to_string(&self.directory).unwrap();
                self.reloads.lock().unwrap().push(text);
                Ok(())
            })
        }

        fn change_message(&self, _: MessageChange) -> BoxFuture<'_, Result<Changed, ControlError>> {
            unreachable!("nothing here changes a message")
        }

        fn renew_rights(&self) -> BoxFuture<'_, Result<(), ControlError>> {
            self.renewals.fetch_add(1, Ordering::Relaxed);
            Box::pin(async { Ok(()) })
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
                voicemail_silent: AtomicBool::new(false),
                voicemail_reloads: AtomicUsize::new(0),
                renewals: AtomicUsize::new(0),
            });
            let (applier, _) = Applier::start(
                db.clone(),
                GeneratedFiles::new(dir.path().join("generated")).unwrap(),
                "abab".into(),
                Reach {
                    apns: true,
                    fcm: false,
                },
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
            self.create(number).await;
            self.applier.apply().await
        }

        /// Without telling the applier.
        async fn create(&self, number: &str) {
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
        }

        /// Pairs a phone that can be woken, without telling the applier.
        async fn add_phone(&self, number: &str) -> DeviceUsername {
            let (by, code) = (Caller::admin(), SecretHash::of(number));
            let number = ExtensionNumber::parse(number).unwrap();
            let later = SystemTime::now() + Duration::from_secs(60);
            let offered = self.db.create_pairing_code(&by, &number, &code, later);
            offered.await.unwrap();
            let username = DeviceUsername::generate();
            let mobile = NewMobile {
                device: NewDevice {
                    username: &username,
                    digest: &SipDigest::new(&username, &SipPassword::generate()),
                },
                name: &DeviceName::parse("Phone").unwrap(),
                platform: Platform::Ios,
                token_hash: &SecretHash::of(username.as_str()),
            };
            self.db.pair(&by, &code, mobile).await.unwrap();
            username
        }

        async fn send_token(&self, device: &DeviceUsername, provider: &str, digit: &str) {
            let target = PushTarget::parse(provider, &digit.repeat(64), "production").unwrap();
            self.db.set_push_target(device, &target).await.unwrap();
            self.applier.update_directory();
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
            self.file("directory.conf")
        }

        fn file(&self, name: &str) -> String {
            fs::read_to_string(self.dir.path().join("generated").join(name)).unwrap()
        }

        fn voicemail_reloads(&self) -> usize {
            self.control.voicemail_reloads.load(Ordering::Relaxed)
        }
    }

    #[tokio::test]
    async fn applied_means_asterisk_has_read_the_change() {
        let setup = Setup::new(Status::Connected).await;
        assert!(setup.add("101").await);
        let last = setup.control.reloads.lock().unwrap().last().cloned();
        assert!(last.unwrap().contains("[101]"));
        // Voicemail comes after the phones, and nobody waits for it here.
        setup.until_applied().await;
        assert!(setup.applier.apply_with_voicemail().await);
        assert_eq!(setup.applier.pending(), None);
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

    /// Phones send their token whenever the app starts.
    #[tokio::test]
    async fn a_push_token_changes_the_directory_and_nothing_else() {
        let setup = Setup::new(Status::Connected).await;
        setup.add("101").await;
        let phone = setup.add_phone("101").await;
        assert!(setup.applier.apply().await);
        let reloads = || setup.control.reloads.lock().unwrap().len();
        let (before, path) = (reloads(), &setup.control.directory);
        let waited_for = || setup.directory().matches("wake=yes").count();
        assert_eq!(waited_for(), 0);

        setup.send_token(&phone, "apns", "a").await;
        setup.until_applied().await;
        assert_eq!(waited_for(), 1);
        // A file that is written is another one each time.
        let written = fs::metadata(path).unwrap().ino();
        for digit in ["a", "b"] {
            setup.send_token(&phone, "apns", digit).await;
            setup.until_applied().await;
            assert_eq!(fs::metadata(path).unwrap().ino(), written);
        }
        // Nobody can wake it any more, because the server has no key for these.
        setup.send_token(&phone, "fcm", "a").await;
        setup.until_applied().await;
        assert_eq!(waited_for(), 0);
        assert_eq!(reloads(), before);

        // It works without Asterisk as well, which reads the file when it needs it.
        setup.control.status.send_replace(Status::Unreachable);
        setup.send_token(&phone, "apns", "a").await;
        setup.until_applied().await;
        assert_eq!(waited_for(), 1);
        // A change that Asterisk has to be told about still waits for it, whatever comes after.
        assert!(!setup.add("102").await);
        setup.send_token(&phone, "fcm", "a").await;
        let written = async {
            while waited_for() == 1 {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(20), written).await.unwrap();
        assert!(setup.applier.pending().is_some());
        assert_eq!(reloads(), before);
        setup.control.status.send_replace(Status::Connected);
        setup.until_applied().await;
        assert_eq!(reloads(), before + 1);
    }

    #[tokio::test]
    async fn the_directory_is_written_later_if_that_fails_at_first() {
        let retry = Duration::from_millis(20);
        let setup = Setup::with(Status::Connected, Duration::from_secs(20), retry).await;
        setup.add("101").await;
        let phone = setup.add_phone("101").await;
        assert!(setup.applier.apply().await);
        let dir = setup.dir.path().join("generated");
        let away = setup.dir.path().join("away");
        fs::rename(&dir, &away).unwrap();
        // Returns although nothing can be written now.
        setup.send_token(&phone, "apns", "a").await;
        timeout(Duration::from_secs(20), async {
            let reason = "The files for Asterisk could not be written.";
            while setup.applier.pending().is_none_or(|p| p.reason != reason) {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        fs::rename(&away, &dir).unwrap();
        setup.until_applied().await;
        assert!(setup.directory().contains("wake=yes"));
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
        setup.until_applied().await;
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
    async fn asterisk_learns_of_a_new_mailbox() {
        let setup = Setup::new(Status::Connected).await;
        setup.until_applied().await;
        // Once at the start, because Asterisk does not wait for the files for voicemail.
        assert_eq!(setup.voicemail_reloads(), 1);
        setup.create("101").await;
        assert!(setup.applier.apply_with_voicemail().await);
        assert_eq!(setup.voicemail_reloads(), 2);
        assert_eq!(setup.file("voicemail_boxes.conf").matches("=-").count(), 1);
        // Nothing about mailboxes is different now.
        assert!(setup.applier.apply_with_voicemail().await);
        assert_eq!(setup.voicemail_reloads(), 2);
    }

    /// Voicemail can fail in ways that have nothing to do with a phone. A phone that is removed
    /// has to stop ringing all the same.
    #[tokio::test]
    async fn trouble_with_voicemail_does_not_hold_up_the_phones() {
        let setup = Setup::waiting(Status::Connected, Duration::from_secs(2)).await;
        setup.until_applied().await;
        // Asterisk never answers.
        setup
            .control
            .voicemail_silent
            .store(true, Ordering::Relaxed);
        setup.create("101").await;
        assert!(!setup.applier.apply_with_voicemail().await);
        assert!(setup.add("102").await);
        assert!(setup.applier.pending().is_some());
        let reloads = setup.control.reloads.lock().unwrap().last().cloned();
        assert!(reloads.unwrap().contains("[102]"));
        // Whoever changes something in this state is told about the phones as always.
        assert!(setup.add("103").await);

        setup
            .control
            .voicemail_silent
            .store(false, Ordering::Relaxed);
        assert!(setup.applier.apply_with_voicemail().await);
        assert_eq!(setup.applier.pending(), None);
    }

    #[tokio::test]
    async fn a_file_for_voicemail_that_cannot_be_written_does_not_hold_up_the_phones() {
        let retry = Duration::from_millis(20);
        let setup = Setup::with(Status::Connected, Duration::from_secs(20), retry).await;
        setup.until_applied().await;
        let boxes = setup.dir.path().join("generated/voicemail_boxes.conf");
        fs::remove_file(&boxes).unwrap();
        // Something is in its place.
        fs::create_dir_all(boxes.join("x")).unwrap();
        assert!(setup.add("101").await);
        assert!(setup.directory().contains("[101]"));
        assert!(!setup.applier.apply_with_voicemail().await);
        let pending = setup.applier.pending().unwrap();
        assert_eq!(
            pending.reason,
            "The files for Asterisk could not be written."
        );
        fs::remove_dir_all(&boxes).unwrap();
        setup.until_applied().await;
        assert!(setup.file("voicemail_boxes.conf").contains("=-"));
    }

    #[tokio::test]
    async fn new_facts_are_written_and_asterisk_is_not_told() {
        let setup = Setup::new(Status::Connected).await;
        setup.create("101").await;
        assert!(setup.applier.apply_with_voicemail().await);
        let counts = || {
            let reloads = setup.control.reloads.lock().unwrap().len();
            (reloads, setup.voicemail_reloads())
        };
        let before = counts();
        let mut facts = Facts::default();
        let until = 1_798_000_000;
        facts.refused_callers.insert(CallerKey::of(None), until);
        for _ in 0..2 {
            setup.applier.set_facts(facts.clone());
            setup.until_applied().await;
            let callers = setup.file("voicemail_callers.conf");
            assert!(callers.contains("[c0]\nuntil=1798000000\n"));
        }
        assert_eq!(counts(), before);
    }

    #[tokio::test]
    async fn asterisk_is_told_when_this_service_may_do_more() {
        let setup = Setup::new(Status::Connected).await;
        setup.until_applied().await;
        let renewals = || setup.control.renewals.load(Ordering::Relaxed);
        assert_eq!(renewals(), 0);
        // As an older version has written it.
        let path = setup.dir.path().join("generated/manager_users.conf");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace(",reporting,user", "")).unwrap();
        assert!(setup.applier.apply_with_voicemail().await);
        assert_eq!(renewals(), 1);
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert!(setup.applier.apply_with_voicemail().await);
        assert_eq!(renewals(), 1);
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
