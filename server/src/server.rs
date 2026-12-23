//! Puts the parts together, and takes them down again in order.

use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use thiserror::Error;
use tokio::{
    net::TcpListener,
    sync::{self, Notify, Semaphore, watch},
    task::JoinHandle,
    time::timeout,
};
use tracing::{error, info, warn};

use crate::{
    ami::{AmiClient, Control, UnsafeHeader},
    api::{
        self, ONE_PLAY, Service,
        limit::{AtOnce, Budget, RateLimit, Recent, RefusalLimit},
        web::WebFiles,
    },
    apply::{Applier, ApplyError},
    config::Config,
    db::{Db, DbError},
    files,
    generated::{self, AMI_USER, GeneratedFiles},
    http,
    mail::Mailer,
    push::{Network, Pusher},
    signin::SignIn,
    voicemail::{Keeper, Voicemail, keep_running},
    wake::{self, Calls},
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
    Db(#[from] DbError),
    #[error(
        "there is no data in {database}, but the files in {generated} describe phones. Nothing was \
         changed, and Asterisk carries on with those files. Check that the right volume is \
         mounted, or restore the database from a backup. To lose those phones and start afresh, \
         set RUSTERISK_START_EMPTY=yes for one start"
    )]
    DataLost {
        database: PathBuf,
        generated: PathBuf,
    },
    #[error("{0}")]
    Apply(#[from] ApplyError),
    #[error("{0}")]
    Secret(#[from] UnsafeHeader),
    #[error("cannot listen on {addr}: {source}")]
    Listen { addr: SocketAddr, source: io::Error },
}

/// A running service.
pub struct Server {
    addr: SocketAddr,
    stop: watch::Sender<bool>,
    http: JoinHandle<()>,
    apply: JoinHandle<()>,
    ami: JoinHandle<()>,
    calls: JoinHandle<()>,
    emergencies: JoinHandle<()>,
    /// Voicemail and mail. They start again by themselves, and never end the service.
    side_parts: [JoinHandle<()>; 2],
    db: Db,
    config: Config,
}

impl Server {
    pub async fn start(config: Config) -> Result<Self, StartError> {
        Self::start_on(config, Network::internet()).await
    }

    /// Tests put other servers in the place of Apple and Google.
    pub(crate) async fn start_on(config: Config, network: Network) -> Result<Self, StartError> {
        let at = |path: PathBuf| move |source| StartError::File { path, source };

        let database = config.data_dir.join("rusterisk.db");
        // Before anything is created, so that the next start finds the same and refuses as well.
        refuse_lost_data(&config, &database).await?;

        files::ensure_dir(&config.data_dir, 0o700).map_err(at(config.data_dir.clone()))?;
        // Before the database is opened, because that creates it.
        let has_run = Db::exists(&database).await?;
        let ami_secret = config.data_dir.join("ami-secret");
        let ami_secret = generated::ami_secret(&ami_secret, &config.generated_dir, has_run);
        let db = Db::open(&database).await?;

        let generated = GeneratedFiles::new(config.generated_dir.clone())
            .map_err(at(config.generated_dir.clone()))?;
        let (ami, events, ami_task) = AmiClient::start(
            config.ami_addr.clone(),
            AMI_USER,
            &ami_secret,
            config.timing.ami.clone(),
        )?;
        let asterisk = ami.status();
        // The files say which phones a push can wake. Until the keys have been read, that is what
        // the settings promise.
        let (applier, apply_task) = Applier::start(
            db.clone(),
            generated,
            ami_secret,
            config.push.reach(),
            ami.clone(),
            config.timing.apply.clone(),
        )
        .await?;

        // Only now, when the phones have their files, because none of this may keep them waiting.
        let timing = config.timing.push.clone();
        let pusher = Arc::new(Pusher::new(&config.push, timing, network));
        applier.set_reach(pusher.reach());
        let sign_in = SignIn::start(&config, &db).await;
        let web = WebFiles::load(&config.web_dir).unwrap_or_else(|error| {
            let dir = config.web_dir.display();
            error!(%error, %dir, "the web GUI is off, because its files cannot be read");
            WebFiles::default()
        });
        let calls = Arc::new(Calls::default());
        let calls_task = tokio::spawn(wake::follow_calls(
            events.wakes,
            calls.clone(),
            db.clone(),
            applier.clone(),
            pusher.clone(),
        ));
        let record = wake::record_emergencies(events.emergencies, db.clone());
        let emergencies_task = tokio::spawn(record);

        let voicemail = Arc::new(Voicemail::new(config.voicemail.clone()));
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
        let keep = {
            let (voicemail, db, applier) = (voicemail.clone(), db.clone(), applier.clone());
            let timing = config.timing.voicemail.clone();
            let hints = Arc::new(sync::Mutex::new(events.mailboxes));
            move || {
                let keeper = Keeper {
                    voicemail: voicemail.clone(),
                    db: db.clone(),
                    applier: applier.clone(),
                    control: ami.clone(),
                    mail: due.clone(),
                    timing: timing.clone(),
                };
                keeper.run(hints.clone())
            }
        };
        let send = {
            let mailer = mailer.clone();
            move || mailer.clone().run()
        };
        let side_parts = [
            tokio::spawn(keep_running("voicemail", START_AGAIN_AFTER, keep)),
            tokio::spawn(keep_running("mail", START_AGAIN_AFTER, send)),
        ];

        let service = Service {
            calls,
            pusher,
            voicemail,
            mailer,
            db: db.clone(),
            applier,
            asterisk,
            sign_in,
            web,
            ws_url: config.ws_url.clone(),
            ignored_settings: config.ignored.iter().map(|problem| problem.name).collect(),
            pairing_code_life: config.timing.pairing_code_life,
            pair_limit: RateLimit::new(config.pair_attempts_per_minute),
            link_limit: RateLimit::new(WRONG_LINKS_PER_MINUTE),
            refusal_limit: RefusalLimit::new(REFUSALS_RECORDED_PER_MINUTE),
            trusted_proxies: config.trusted_proxies.clone(),
            requests: Semaphore::new(config.limits.requests),
            phones: Semaphore::new(config.limits.phones),
            pairings: Semaphore::new(config.limits.pairings),
            links: Semaphore::new(LINKS_AT_ONCE),
            arriving: AtOnce::new(config.limits.arriving_per_address),
            push_changes: Budget::new(PUSH_CHANGES_PER_MINUTE),
            playing: Recent::new(ONE_PLAY),
        };
        let app = api::router(service, config.timing.request);

        let listen_error = |source| StartError::Listen {
            addr: config.listen,
            source,
        };
        let listener = TcpListener::bind(config.listen)
            .await
            .map_err(listen_error)?;
        let addr = listener.local_addr().map_err(listen_error)?;
        info!(%addr, "listening");

        let (stop, stopped) = watch::channel(false);
        let limits = config.limits.clone();
        let proxies = config.trusted_proxies.clone();
        let stopped = wait_for_stop(stopped);
        let http = tokio::spawn(http::serve(listener, app, limits, proxies, stopped));
        Ok(Self {
            addr,
            stop,
            http,
            apply: apply_task,
            ami: ami_task,
            calls: calls_task,
            emergencies: emergencies_task,
            side_parts,
            db,
            config,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Waits until a part ends that should run for as long as the service does, and names it. The
    /// service is then no use any more, even though it may still answer.
    pub async fn failed(&mut self) -> &'static str {
        let (part, ended) = tokio::select! {
            // In this order, because the later ones end by themselves when an earlier one is gone.
            biased;
            ended = &mut self.http => ("http", ended),
            ended = &mut self.apply => ("apply", ended),
            ended = &mut self.ami => ("ami", ended),
            ended = &mut self.calls => ("calls", ended),
            ended = &mut self.emergencies => ("emergencies", ended),
        };
        // A panic has already been printed, with its place in the code.
        let panicked = ended.is_err_and(|error| error.is_panic());
        error!(part, panicked, "a part of the service ended unexpectedly");
        part
    }

    /// Finishes the requests in progress, within a time limit, then stops. A change that Asterisk
    /// does not have yet is in the database, and is applied at the next start.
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
        self.apply.abort();
        self.ami.abort();
        self.calls.abort();
        // This one ends by itself after the connection, when it has written down what it knows.
        if !self.emergencies.is_finished() {
            let _ = timeout(self.config.timing.shutdown, &mut self.emergencies).await;
            self.emergencies.abort();
        }
        self.db.close().await;
        info!("stopped");
    }
}

/// Without this, an empty database would be written over the only description of the phones that is
/// left, and every phone would stop working.
async fn refuse_lost_data(config: &Config, database: &Path) -> Result<(), StartError> {
    if config.start_empty {
        warn!(
            "RUSTERISK_START_EMPTY is set, so lost data goes unnoticed. Remove it after this start"
        );
        return Ok(());
    }
    let generated = &config.generated_dir;
    let described =
        GeneratedFiles::describe_anything(generated).map_err(|source| StartError::File {
            path: generated.clone(),
            source,
        })?;
    if described && !Db::exists(database).await? {
        return Err(StartError::DataLost {
            database: database.to_owned(),
            generated: generated.clone(),
        });
    }
    Ok(())
}

async fn wait_for_stop(mut stopped: watch::Receiver<bool>) {
    // An error means the sender is gone, which is also a reason to stop.
    let _ = stopped.wait_for(|stop| *stop).await;
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    async fn start(dir: &Path) -> Server {
        let config = Config {
            data_dir: dir.join("data"),
            generated_dir: dir.join("generated"),
            ami_addr: "127.0.0.1:1".into(),
            listen: SocketAddr::from(([127, 0, 0, 1], 0)),
            ..Config::default()
        };
        Server::start(config).await.unwrap()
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
        assert!(server.side_parts.iter().all(JoinHandle::is_finished));
        tokio::net::TcpStream::connect(server.addr()).await.unwrap();
        timeout(Duration::from_secs(20), server.shutdown())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn the_end_of_any_part_is_noticed() {
        for part in ["http", "apply", "ami", "calls", "emergencies"] {
            let dir = tempfile::tempdir().unwrap();
            let mut server = start(dir.path()).await;
            let quiet = timeout(Duration::from_millis(50), server.failed()).await;
            assert!(quiet.is_err(), "nothing has ended yet");
            match part {
                "http" => server.http.abort(),
                "apply" => server.apply.abort(),
                "ami" => server.ami.abort(),
                "calls" => server.calls.abort(),
                _ => server.emergencies.abort(),
            }
            let failed = timeout(Duration::from_secs(20), server.failed()).await;
            assert_eq!(failed, Ok(part));
            // Stopping still works, whatever is left.
            timeout(Duration::from_secs(20), server.shutdown())
                .await
                .unwrap();
        }
    }
}
