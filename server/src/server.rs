//! Puts the parts together, and takes them down again in order.

use std::{
    fmt::Display, future::Future, io, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration,
};

use ::types::limits::SERVER_USER;
use axum::Router;
use thiserror::Error;
use tokio::{
    net::TcpListener,
    sync::{Notify, Semaphore, watch},
    task::JoinHandle,
    time::timeout,
};
use tracing::{error, info, warn};

use crate::{
    api::{
        self, A_WEEK, AT_ONCE_PER_CONNECTION, CONNECTION_USED, ELSEWHERE_SAID_EVERY,
        LINES_FOR_STRANGERS, MESSAGES_AT_ONCE_PER_CONNECTION, MESSAGES_PER_CONNECTION,
        MUCH_IN_A_WEEK_PER_CONNECTION, MUCH_PER_CONNECTION, MUCH_SAID_EVERY, MUCH_WITHIN,
        NEW_PERSONS_PER_CONNECTION, NEW_PERSONS_WITHIN, ONE_PLAY, OTHERS_AT_ONCE,
        RECORDINGS_PER_CONNECTION, REQUESTS_PER_CONNECTION, Service, TICKETS_PER_CONNECTION,
        door::OwnHost,
        limit::{AtOnce, Budget, LogLimit, RateLimit, Recent, RefusalLimit},
        web::WebFiles,
    },
    certificates::{self, Fronts},
    config::Config,
    db::{Db, LineRules},
    engine::{Engine, EngineSettings},
    files,
    http::{self, listener::Socket},
    mail::{Caretaker, MailState, Mailer, Receivers, SMTP_SERVER, WARNING_MAIL},
    push::{Network, PushSettings, Pusher},
    shut::{CannotOpen, Gate},
    signin::{self, SignIn},
    site::Facts,
    voicemail::{Keeper, Voicemail, keep_running},
    wake::{self, Calls},
    warnings::Warnings,
};

/// Each is a write to the disk.
const REFUSALS_RECORDED_PER_MINUTE: usize = 60;

/// For one phone. Each is a write to the disk too, and an app has a new token now and then.
const PUSH_CHANGES_PER_MINUTE: usize = 10;

/// Keys that are not known, from one address.
const WRONG_LINKS_PER_MINUTE: u32 = 10;
const LINKS_AT_ONCE: usize = 16;

/// Before a part that ended is started again, so that one that ends at once does no harm.
const START_AGAIN_AFTER: Duration = Duration::from_secs(10);

#[derive(Debug, Error)]
pub enum StartError {
    #[error("{path}: {source}")]
    File { path: PathBuf, source: io::Error },
    #[error("{0}")]
    Data(#[from] CannotOpen),
    #[error("cannot listen on {at}: {source}")]
    Listen { at: String, source: io::Error },
}

/// Why a service is no use any more. Whatever runs it starts it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Ended {
    #[error("{0} ended unexpectedly")]
    Part(&'static str),
    #[error("the data waits from now on, or does so no longer, and everything has to start anew")]
    Data,
}

/// A running service.
pub struct Server {
    /// Only in development.
    addr: Option<SocketAddr>,
    stop: watch::Sender<bool>,
    http: JoinHandle<()>,
    engine: JoinHandle<()>,
    calls: JoinHandle<()>,
    /// Ends when our connection to the database is stuck.
    database: JoinHandle<()>,
    /// Ends when the data has to wait, or does not wait any more.
    data: JoinHandle<()>,
    /// Voicemail and mail. They start again by themselves, and never end the service.
    side_parts: Vec<JoinHandle<()>>,
    db: Db,
    config: Config,
}

impl Server {
    pub async fn start(config: Config) -> Result<Self, StartError> {
        Self::start_on(config, Network::internet()).await
    }

    /// Tests put other servers in the place of Apple and Google.
    pub(crate) async fn start_on(config: Config, network: Network) -> Result<Self, StartError> {
        let data_dir = &config.data_dir;
        files::ensure_dir(data_dir, 0o700).map_err(|source| StartError::File {
            path: data_dir.clone(),
            source,
        })?;
        let (gate, db) = Gate::open(&config).await?;
        let trial = gate.trial().await;
        // The engine gets the passwords of lines with the first site, so their key comes first.
        let vault = signin::vault(&config, trial);
        let db = db.with_vault(vault.as_ref().ok().cloned());
        let waits = gate.waits().is_some();
        // Whoever would get them may have been removed since.
        let push = if waits {
            PushSettings::default()
        } else {
            config.push.clone()
        };
        if config.start_empty {
            warn!(
                "RUSTERISK_START_EMPTY is set, so lost data goes unnoticed. Remove it after this \
                 start"
            );
        }
        // The engine is told which phones a push can wake. Until the keys have been read, that is
        // what the settings promise.
        let zone = config.voicemail.zone.iana_name().unwrap_or("UTC");
        let caretaker = Caretaker::of(&config);
        let voicemail = Arc::new(Voicemail::new(config.voicemail.clone()));
        let settings = EngineSettings {
            socket: config.engine_socket.clone(),
            user: SERVER_USER,
            facts: Facts {
                zone: zone.into(),
                reach: push.reach(),
                uses_lines: false,
                most_minutes_a_day: config.most_minutes_a_day,
            },
            start_empty: config.start_empty,
            caretaker: caretaker.clone(),
            gate: gate.clone(),
            messages: voicemail.clone(),
        };
        let (engine, wakes, engine_task) =
            Engine::start(db.clone(), settings, config.timing.engine.clone());

        // Only now, because none of this may keep the phones waiting.
        let timing = config.timing.push.clone();
        let pusher = Arc::new(Pusher::new(&push, timing, network));
        engine.set_reach(pusher.reach());
        let sign_in = SignIn::start(&config, &db, vault, trial).await;
        let web = WebFiles::load(&config.web_dir).unwrap_or_else(|error| {
            let dir = config.web_dir.display();
            error!(%error, %dir, "the web GUI is off, because its files cannot be read");
            WebFiles::default()
        });
        let calls = Arc::new(Calls::default());
        let calls_task = tokio::spawn(wake::follow_calls(
            wakes,
            calls.clone(),
            db.clone(),
            engine.clone(),
            pusher.clone(),
        ));

        let due = Arc::new(Notify::new());
        let mailer = Arc::new(Mailer::new(
            &config.mail,
            config.url.as_ref(),
            config.voicemail.zone.clone(),
            db.clone(),
            voicemail.clone(),
            due.clone(),
            config.timing.mail.clone(),
        ));
        let receivers = if waits {
            Receivers::Caretaker(config.mail.warnings.clone())
        } else {
            Receivers::Everyone
        };
        let send = {
            let mailer = mailer.clone();
            move || mailer.clone().run(receivers.clone())
        };
        let mut side_parts = vec![tokio::spawn(keep_running("mail", START_AGAIN_AFTER, send))];
        certificates::say(&config);
        let nobody = "so nobody gets a mail when phones do not work";
        if caretaker.is_none() {
            warn!("RUSTERISK_WARNING_MAIL is missing or not valid, {nobody}");
        }
        if mailer.state() == MailState::NotConfigured {
            warn!("RUSTERISK_SMTP_SERVER is missing, {nobody}");
        }
        if let Some(caretaker) = caretaker.clone() {
            let (engine, mailer) = (engine.clone(), mailer.clone());
            let timing = config.timing.engine.clone();
            let warn = move || {
                let (mailer, caretaker) = (mailer.clone(), caretaker.clone());
                engine.clone().warn_of_journal(timing.clone(), move || {
                    let (mailer, caretaker) = (mailer.clone(), caretaker.clone());
                    async move {
                        let letter = caretaker.journal_fails();
                        let sent = mailer.send_letter(&caretaker.address, letter).await;
                        sent.is_ok()
                    }
                })
            };
            let warn = keep_running("warnings about the journal", START_AGAIN_AFTER, warn);
            side_parts.push(tokio::spawn(warn));
        }
        let warn = {
            let (engine, gate) = (engine.clone(), gate.clone());
            let (db, mailer) = (db.clone(), mailer.clone());
            let (caretaker, data_dir) = (caretaker.clone(), data_dir.clone());
            let (problem_dir, rules) = (config.problem_dir.clone(), config.warnings.clone());
            move || {
                let warnings = Warnings {
                    fronts: Fronts::new(problem_dir.clone()),
                    engine: engine.clone(),
                    gate: gate.clone(),
                    db: db.clone(),
                    mailer: mailer.clone(),
                    caretaker: caretaker.clone(),
                    data_dir: data_dir.clone(),
                    rules: rules.clone(),
                };
                warnings.run()
            }
        };
        let warn = keep_running("warnings", START_AGAIN_AFTER, warn);
        side_parts.push(tokio::spawn(warn));
        let keep = {
            let (voicemail, db, engine) = (voicemail.clone(), db.clone(), engine.clone());
            let timing = config.timing.voicemail.clone();
            move || {
                let keeper = Keeper {
                    voicemail: voicemail.clone(),
                    db: db.clone(),
                    engine: Arc::new(engine.clone()),
                    mail: due.clone(),
                    timing: timing.clone(),
                };
                keeper.run()
            }
        };
        let keep = keep_running("voicemail", START_AGAIN_AFTER, keep);
        side_parts.push(tokio::spawn(keep));

        let mut no_mail_without = Vec::new();
        if caretaker.is_none() {
            no_mail_without.push(WARNING_MAIL);
        }
        if !mailer.can_send() {
            no_mail_without.push(SMTP_SERVER);
        }
        let line_rules = LineRules {
            no_mail_without,
            most_minutes_a_day: config.most_minutes_a_day,
        };
        let engine_says = {
            let engine = engine.clone();
            move || engine.says()
        };
        let service = Service {
            gate: gate.clone(),
            data_dir: data_dir.clone(),
            calls,
            pusher,
            voicemail,
            mailer,
            caretaker,
            db: db
                .clone()
                .with_line_rules(line_rules)
                .with_engine(engine_says),
            engine,
            sign_in,
            web,
            ws_url: config.ws_url.clone(),
            external_address: config.external_address,
            host: OwnHost {
                name: config.name.clone(),
                any_port: config.listen.is_some(),
            },
            ignored_settings: config.ignored.iter().map(|problem| problem.name).collect(),
            pairing_code_life: config.timing.pairing_code_life,
            pair_limit: RateLimit::new(config.pair_attempts_per_minute),
            link_limit: RateLimit::new(WRONG_LINKS_PER_MINUTE),
            refusal_limit: RefusalLimit::new(REFUSALS_RECORDED_PER_MINUTE),
            strangers_logged: LogLimit::new(LINES_FOR_STRANGERS),
            requests: Semaphore::new(config.limits.requests),
            phones: Semaphore::new(config.limits.phones),
            pairings: Semaphore::new(config.limits.pairings),
            links: Semaphore::new(LINKS_AT_ONCE),
            at_once: AtOnce::new(config.limits.requests_per_address),
            arriving: AtOnce::new(config.limits.arriving_per_address),
            trials: AtOnce::new(1),
            push_changes: Budget::new(PUSH_CHANGES_PER_MINUTE),
            playing: Recent::new(ONE_PLAY),
            others: Semaphore::new(OTHERS_AT_ONCE),
            connections_at_once: AtOnce::new(AT_ONCE_PER_CONNECTION),
            connection_requests: Budget::new(REQUESTS_PER_CONNECTION),
            tickets: Budget::new(TICKETS_PER_CONNECTION),
            connections_used: Recent::new(CONNECTION_USED),
            messages_at_once: AtOnce::new(MESSAGES_AT_ONCE_PER_CONNECTION),
            message_requests: Budget::new(MESSAGES_PER_CONNECTION),
            recordings: AtOnce::new(RECORDINGS_PER_CONNECTION),
            new_persons: Budget::every(NEW_PERSONS_PER_CONNECTION, NEW_PERSONS_WITHIN),
            much: Budget::every(MUCH_PER_CONNECTION, MUCH_WITHIN),
            much_in_a_week: Budget::every(MUCH_IN_A_WEEK_PER_CONNECTION, A_WEEK),
            much_said: Recent::new(MUCH_SAID_EVERY),
            elsewhere_said: Recent::new(ELSEWHERE_SAID_EVERY),
        };
        let app = api::router(Arc::new(service), config.timing.request);

        let (stop, stopped) = watch::channel(false);
        let stopped = wait_for_stop(stopped);
        let (addr, http) = listen(&config, app, stopped).await?;
        let database = tokio::spawn(db.clone().until_stuck(config.timing.database.clone()));
        Ok(Self {
            addr,
            stop,
            http,
            engine: engine_task,
            calls: calls_task,
            database,
            data: tokio::spawn(gate.until_changed()),
            side_parts,
            db,
            config,
        })
    }

    /// In development, where it listens for TCP.
    pub fn addr(&self) -> Option<SocketAddr> {
        self.addr
    }

    /// Waits until a part ends that should run for as long as the service does. The service is then
    /// no use any more, even though it may still answer.
    pub async fn failed(&mut self) -> Ended {
        let (part, ended) = tokio::select! {
            // In this order, because the later ones end by themselves when an earlier one is gone.
            biased;
            ended = &mut self.http => ("http", ended),
            ended = &mut self.engine => ("engine", ended),
            ended = &mut self.calls => ("calls", ended),
            ended = &mut self.database => ("database", ended),
            ended = &mut self.data => {
                if ended.is_ok() {
                    return Ended::Data;
                }
                ("data", ended)
            }
        };
        // A panic has already been printed, with its place in the code.
        let panicked = ended.is_err_and(|error| error.is_panic());
        error!(part, panicked, "a part of the service ended unexpectedly");
        Ended::Part(part)
    }

    /// Finishes the requests in progress, within a time limit, then stops. A change that the
    /// engine does not have yet is in the database, and is applied at the next start.
    pub async fn shutdown(mut self) {
        self.stop.send_replace(true);
        // If it has ended already, there is nothing to wait for.
        if !self.http.is_finished()
            && timeout(self.config.timing.shutdown, &mut self.http)
                .await
                .is_err()
        {
            warn!("some requests did not finish in time");
            self.http.abort();
        }
        for part in &self.side_parts {
            part.abort();
        }
        self.engine.abort();
        self.calls.abort();
        self.database.abort();
        self.data.abort();
        // Something that holds the database does not keep the service from being started again.
        let closed = timeout(self.config.timing.shutdown, self.db.close());
        if closed.await.is_err() {
            warn!("the database could not be closed in time");
        }
        info!("stopped");
    }
}

/// Answers requests from the front, or in development from this machine.
async fn listen(
    config: &Config,
    app: Router,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(Option<SocketAddr>, JoinHandle<()>), StartError> {
    let limits = config.limits.clone();
    let failed = |at: &dyn Display| {
        let at = at.to_string();
        move |source| StartError::Listen { at, source }
    };
    if let Some(addr) = config.listen {
        let listener = TcpListener::bind(addr).await.map_err(failed(&addr))?;
        let addr = listener.local_addr().map_err(failed(&addr))?;
        info!(%addr, "listening");
        warn!("there is no encryption and no front with TCP, so this is only for development");
        let http = tokio::spawn(http::serve(listener, app, limits, stop));
        return Ok((Some(addr), http));
    }
    let path = config.web_socket.display();
    let socket = Socket::open(&config.web_socket, config.web_users).map_err(failed(&path))?;
    info!(%path, "listening");
    Ok((None, tokio::spawn(http::serve(socket, app, limits, stop))))
}

async fn wait_for_stop(mut stopped: watch::Receiver<bool>) {
    // An error means the sender is gone, which is also a reason to stop.
    let _ = stopped.wait_for(|stop| *stop).await;
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::Path,
        time::{Duration, SystemTime},
    };

    use link::{Entry, Store};
    use sqlx::{ConnectOptions, Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    use tokio::time::{Instant, sleep};

    use super::*;
    use crate::{
        config::Timing,
        db::DbTiming,
        engine::EngineTiming,
        fake_engine::FakeEngine,
        mail::{MailSettings, fake::FakeServer},
        test_log::capture,
        types::MailAddress,
        voicemail::{VoicemailRules, office::until},
        warnings::WarningRules,
    };

    fn config(dir: &Path) -> Config {
        for folder in ["trial", "machine"] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        fs::write(dir.join("machine/machine"), "one\n").unwrap();
        Config {
            data_dir: dir.join("data"),
            engine_socket: dir.join("engine.sock"),
            voicemail: VoicemailRules {
                dir: dir.join("voicemail"),
                ..VoicemailRules::default()
            },
            web_socket: dir.join("web.sock"),
            trial_dir: dir.join("trial"),
            machine_dir: dir.join("machine"),
            problem_dir: dir.join("problem"),
            ..Config::default()
        }
    }

    async fn start(dir: &Path) -> Server {
        Server::start(config(dir)).await.unwrap()
    }

    /// Mails go to this server, and the caretaker gets one soon.
    fn config_with_mail(dir: &Path, mails: &FakeServer, warn_every: Duration) -> Config {
        Config {
            url: Some("https://pbx.example".parse().unwrap()),
            mail: MailSettings {
                warnings: MailAddress::parse("sam@office.example").ok(),
                ..mails.settings()
            },
            timing: Timing {
                engine: EngineTiming {
                    retry_first: Duration::from_millis(10),
                    journal_again: Duration::from_millis(10),
                    warn_after: Duration::from_millis(100),
                    warn_every,
                    ..EngineTiming::default()
                },
                ..Timing::default()
            },
            ..config(dir)
        }
    }

    async fn other_program(dir: &Path) -> SqliteConnection {
        let options = SqliteConnectOptions::new().filename(dir.join("data/rusterisk.db"));
        options.connect().await.unwrap()
    }

    /// The disk with the database can be full, so nothing about this mail may need it.
    #[tokio::test]
    async fn a_mail_says_that_calls_are_not_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let sql = async |statement: &str| {
            let mut database = other_program(dir.path()).await;
            let done = sqlx::raw_sql(statement).execute(&mut database);
            done.await.unwrap();
        };
        let every = Duration::from_millis(500);
        let mails = FakeServer::start().await;
        let config = config_with_mail(dir.path(), &mails, every);
        let fake = FakeEngine::start(dir.path());
        let server = Server::start(config).await.unwrap();
        for table in ["journal", "mail_notices"] {
            sql(&format!(
                "CREATE TRIGGER no_room_in_{table} BEFORE INSERT ON {table} \
                 BEGIN SELECT RAISE(ABORT, 'no room'); END"
            ))
            .await;
        }
        fake.writes(Store::Calls, Entry::Started);
        let received = async |count| {
            until(|| async { (mails.received().len() >= count).then_some(()) }).await;
            mails.received()
        };
        let first = received(1).await.remove(0);
        assert_eq!(first.header("Subject"), "Calls are not being recorded");
        assert_eq!(first.to, ["sam@office.example"]);
        let since = Instant::now();
        received(2).await;
        // It was on its way for a moment before it was seen here.
        assert!(since.elapsed() >= every / 2);

        sql("DROP TRIGGER no_room_in_journal").await;
        until(|| async { (fake.unconfirmed() == 0).then_some(()) }).await;
        // One can be on its way still.
        sleep(every).await;
        let count = mails.received().len();
        sleep(every * 2).await;
        assert_eq!(mails.received().len(), count, "all is well again");
        server.shutdown().await;
    }

    /// The first time as after a power cut from which only the server has come back.
    #[tokio::test]
    async fn mails_say_that_the_engine_is_gone_and_that_it_is_back() {
        let dir = tempfile::tempdir().unwrap();
        let mails = FakeServer::start().await;
        let soon = Duration::from_millis(100);
        let config = Config {
            warnings: WarningRules {
                look_every: Duration::from_millis(10),
                least_free: 0,
                gone_after: soon,
                back_after: soon,
                ..WarningRules::default()
            },
            ..config_with_mail(dir.path(), &mails, Duration::from_secs(60))
        };
        let fake = FakeEngine::stopped(dir.path());
        let server = Server::start(config).await.unwrap();
        let mut expected = Vec::new();
        for _ in 0..2 {
            fake.stop();
            expected.push("Phones may not work, because the call engine is gone");
            until(|| async { (mails.subjects() == expected).then_some(()) }).await;
            fake.start_again();
            expected.push("The call engine is back");
            until(|| async { (mails.subjects() == expected).then_some(()) }).await;
        }
        assert_eq!(mails.received()[0].to, ["sam@office.example"]);
        server.shutdown().await;
    }

    /// The front runs in another container, and only its file says when a certificate ends.
    #[tokio::test]
    async fn a_mail_says_that_a_certificate_ends_soon() {
        let dir = tempfile::tempdir().unwrap();
        let mails = FakeServer::start().await;
        let config = Config {
            warnings: WarningRules {
                look_every: Duration::from_millis(10),
                least_free: 0,
                ..WarningRules::default()
            },
            ..config_with_mail(dir.path(), &mails, Duration::from_secs(60))
        };
        let _fake = FakeEngine::start(dir.path());
        let folder = dir.path().join("problem/web");
        fs::create_dir_all(&folder).unwrap();
        let ends = SystemTime::now() + Duration::from_secs(13 * 24 * 60 * 60);
        let ends = ends.duration_since(SystemTime::UNIX_EPOCH).unwrap();
        fs::write(
            folder.join("problem"),
            format!("ends 1 {}\n", ends.as_secs()),
        )
        .unwrap();
        let server = Server::start(config).await.unwrap();
        until(|| async { (!mails.received().is_empty()).then_some(()) }).await;
        assert_eq!(
            mails.subjects(),
            ["The certificate for the web pages ends soon"]
        );
        assert_eq!(mails.received()[0].to, ["sam@office.example"]);
        server.shutdown().await;
    }

    #[tokio::test]
    async fn the_log_says_when_nobody_gets_a_mail() {
        const FOLDER: &str = "there is no folder";
        const ADDRESS: &str = "RUSTERISK_WARNING_MAIL is missing or not valid";
        const SERVER: &str = "RUSTERISK_SMTP_SERVER is missing";
        let mails = FakeServer::start().await;
        for missing in [None, Some(FOLDER), Some(ADDRESS), Some(SERVER)] {
            let (logged, _guard) = capture(tracing::Level::WARN);
            let dir = tempfile::tempdir().unwrap();
            let mut config = config_with_mail(dir.path(), &mails, Duration::from_secs(60));
            let warnings = config.mail.warnings.clone();
            match missing {
                Some(ADDRESS) => config.mail.warnings = None,
                Some(SERVER) => {
                    config.mail = MailSettings {
                        warnings,
                        ..MailSettings::default()
                    }
                }
                _ => {}
            }
            if missing != Some(FOLDER) {
                fs::create_dir_all(dir.path().join("problem/web")).unwrap();
            }
            Server::start(config).await.unwrap().shutdown().await;
            for line in [FOLDER, ADDRESS, SERVER] {
                let is_there = logged.text().contains(line);
                assert_eq!(is_there, missing == Some(line), "{line}");
            }
        }
    }

    /// Whatever runs the service starts it again. Otherwise no stolen phone could be removed until
    /// somebody notices, and phones can call all the same.
    #[tokio::test]
    async fn a_change_that_never_ends_ends_the_service() {
        let stuck_for = Duration::from_secs(2);
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            timing: Timing {
                database: DbTiming {
                    look_every: Duration::from_millis(10),
                    stuck_for,
                },
                shutdown: Duration::from_millis(200),
                ..Timing::default()
            },
            ..config(dir.path())
        };
        let mut server = Server::start(config).await.unwrap();
        assert!(timeout(stuck_for * 2, server.failed()).await.is_err());
        let start = Instant::now();
        server.db.forget_a_change().await;
        let failed = timeout(stuck_for * 10, server.failed()).await;
        assert_eq!(failed, Ok(Ended::Part("database")));
        assert!(start.elapsed() > stuck_for / 2);
        timeout(stuck_for * 10, server.shutdown()).await.unwrap();
    }

    /// A new start would not help, and would take the pages and the mail away as well.
    #[tokio::test]
    async fn another_program_that_holds_the_database_ends_nothing() {
        // Longer than SQLite waits for the other program.
        let stuck_for = Duration::from_secs(8);
        let dir = tempfile::tempdir().unwrap();
        let mails = FakeServer::start().await;
        let mut config = config_with_mail(dir.path(), &mails, Duration::from_secs(60));
        config.timing.database = DbTiming {
            look_every: Duration::from_millis(10),
            stuck_for,
        };
        let fake = FakeEngine::start(dir.path());
        let mut server = Server::start(config).await.unwrap();
        let mut other = other_program(dir.path()).await;
        let mut sql = async |statement| {
            let done = sqlx::raw_sql(statement).execute(&mut other);
            done.await.unwrap();
        };
        sql("BEGIN IMMEDIATE").await;
        fake.writes(Store::Calls, Entry::Started);
        let failed = timeout(stuck_for * 3 / 2, server.failed()).await;
        assert!(failed.is_err(), "{failed:?}");
        let mail = until(|| async { mails.received().into_iter().next() }).await;
        assert_eq!(mail.header("Subject"), "Calls are not being recorded");
        let text = mail.text.replace("=\r\n", "");
        assert!(text.contains("another program"), "{text}");
        server.db.stored().await.unwrap();

        sql("ROLLBACK").await;
        until(|| async { (fake.unconfirmed() == 0).then_some(()) }).await;
        server.shutdown().await;
    }

    /// The data comes from another machine, and somebody has run the command for that.
    #[tokio::test]
    async fn it_starts_anew_when_the_data_is_right_for_this_machine() {
        let dir = tempfile::tempdir().unwrap();
        start(dir.path()).await.shutdown().await;
        let config = config(dir.path());
        fs::write(dir.path().join("machine/machine"), "two\n").unwrap();
        let mut server = Server::start(config).await.unwrap();
        let quiet = timeout(Duration::from_millis(1500), server.failed()).await;
        assert!(quiet.is_err(), "{quiet:?}");
        fs::write(dir.path().join("data/machine"), "two\n").unwrap();
        let ended = timeout(Duration::from_secs(20), server.failed()).await;
        assert_eq!(ended, Ok(Ended::Data));
        server.shutdown().await;
    }

    /// Whoever would get them may have been removed since it was saved.
    #[tokio::test]
    async fn while_the_data_waits_nobody_from_it_gets_mail_or_a_push() {
        let (logged, _guard) = capture(tracing::Level::WARN);
        let dir = tempfile::tempdir().unwrap();
        start(dir.path()).await.shutdown().await;
        let notices = "INSERT INTO mail_notices (address, subject, text, created_at) VALUES \
             ('alex@office.example', 'For Alex', 'Text', unixepoch()), \
             ('sam@office.example', 'For Sam', 'Text', unixepoch())";
        let mut database = other_program(dir.path()).await;
        let written = sqlx::raw_sql(notices).execute(&mut database);
        written.await.unwrap();
        database.close().await.unwrap();

        let mails = FakeServer::start().await;
        let day = Duration::from_secs(24 * 60 * 60);
        let mut config = config_with_mail(dir.path(), &mails, day);
        config.push.fcm_key_file = Some("/does/not/exist".into());
        let received = async |count| {
            until(|| async { (mails.received().len() >= count).then_some(()) }).await;
        };
        // Each start looks for the keys, unless there is nobody to wake.
        let looks_for_keys = || logged.text().contains("no pushes will be sent");
        fs::write(dir.path().join("machine/machine"), "two\n").unwrap();
        let server = Server::start(config.clone()).await.unwrap();
        received(1).await;
        sleep(Duration::from_millis(300)).await;
        server.shutdown().await;
        assert_eq!(mails.subjects(), ["For Sam"], "he looks after the site");
        assert!(!looks_for_keys());

        fs::write(dir.path().join("data/machine"), "two\n").unwrap();
        let server = Server::start(config).await.unwrap();
        received(2).await;
        server.shutdown().await;
        assert_eq!(mails.subjects(), ["For Sam", "For Alex"]);
        assert!(looks_for_keys());
    }

    /// Calls need neither of them, so the service carries on.
    #[tokio::test]
    async fn the_end_of_voicemail_and_mail_ends_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = start(dir.path()).await;
        for part in &server.side_parts {
            part.abort();
        }
        let quiet = timeout(Duration::from_millis(200), server.failed()).await;
        assert!(quiet.is_err(), "{quiet:?}");
        assert_eq!(server.side_parts.len(), 3);
        assert!(server.side_parts.iter().all(JoinHandle::is_finished));
        let socket = dir.path().join("web.sock");
        tokio::net::UnixStream::connect(socket).await.unwrap();
        timeout(Duration::from_secs(20), server.shutdown())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn the_end_of_any_part_is_noticed() {
        for part in ["http", "engine", "calls"] {
            let dir = tempfile::tempdir().unwrap();
            let mut server = start(dir.path()).await;
            let quiet = timeout(Duration::from_millis(50), server.failed()).await;
            assert!(quiet.is_err(), "nothing has ended yet");
            match part {
                "http" => server.http.abort(),
                "engine" => server.engine.abort(),
                _ => server.calls.abort(),
            }
            let failed = timeout(Duration::from_secs(20), server.failed()).await;
            assert_eq!(failed, Ok(Ended::Part(part)));
            // Stopping still works, whatever is left.
            timeout(Duration::from_secs(20), server.shutdown())
                .await
                .unwrap();
        }
    }
}
