//! Puts the parts together, and takes them down again in order.

use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use thiserror::Error;
use tokio::{
    net::TcpListener,
    sync::{Semaphore, watch},
    task::JoinHandle,
    time::timeout,
};
use tracing::{error, info, warn};

use crate::{
    ami::{AmiClient, Control, UnsafeHeader},
    api::{
        self, Service,
        limit::{RateLimit, RefusalLimit},
    },
    apply::{Applier, ApplyError},
    config::Config,
    db::{Db, DbError},
    files,
    generated::{AMI_USER, GeneratedFiles},
    http,
    types::SecretHash,
};

/// Each is a write to the disk.
const REFUSALS_RECORDED_PER_MINUTE: u32 = 60;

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
    db: Db,
    config: Config,
}

impl Server {
    pub async fn start(config: Config) -> Result<Self, StartError> {
        let at = |path: PathBuf| move |source| StartError::File { path, source };

        let database = config.data_dir.join("rusterisk.db");
        // Before anything is created, so that the next start finds the same and refuses as well.
        refuse_lost_data(&config, &database).await?;

        files::ensure_dir(&config.data_dir, 0o700).map_err(at(config.data_dir.clone()))?;
        let secret = |name| {
            let path = config.data_dir.join(name);
            files::load_or_create_secret(&path).map_err(at(path))
        };
        let admin_token = secret("admin-token")?;
        let ami_secret = secret("ami-secret")?;
        let db = Db::open(&database).await?;

        let generated = GeneratedFiles::new(config.generated_dir.clone())
            .map_err(at(config.generated_dir.clone()))?;
        let (ami, ami_task) = AmiClient::start(
            config.ami_addr.clone(),
            AMI_USER,
            &ami_secret,
            config.timing.ami.clone(),
        )?;
        let asterisk = ami.status();
        let timing = config.timing.apply.clone();
        let (applier, apply_task) =
            Applier::start(db.clone(), generated, ami_secret, ami, timing).await?;

        let service = Service {
            db: db.clone(),
            applier,
            asterisk,
            admin_token: SecretHash::of(&admin_token),
            ws_url: config.ws_url.clone(),
            pairing_code_life: config.timing.pairing_code_life,
            pair_limit: RateLimit::new(config.pair_attempts_per_minute),
            refusal_limit: RefusalLimit::new(REFUSALS_RECORDED_PER_MINUTE),
            trusted_proxies: config.trusted_proxies.clone(),
            requests: Semaphore::new(config.limits.requests),
            pairings: Semaphore::new(config.limits.pairings),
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
        let http = tokio::spawn(http::serve(listener, app, limits, wait_for_stop(stopped)));
        Ok(Self {
            addr,
            stop,
            http,
            apply: apply_task,
            ami: ami_task,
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
            // In this order, because the last ends by itself when the one before it is gone.
            biased;
            ended = &mut self.http => ("http", ended),
            ended = &mut self.apply => ("apply", ended),
            ended = &mut self.ami => ("ami", ended),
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
        self.apply.abort();
        self.ami.abort();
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

    #[tokio::test]
    async fn the_end_of_any_part_is_noticed() {
        for part in ["http", "apply", "ami"] {
            let dir = tempfile::tempdir().unwrap();
            let config = Config {
                data_dir: dir.path().join("data"),
                generated_dir: dir.path().join("generated"),
                ami_addr: "127.0.0.1:1".into(),
                listen: SocketAddr::from(([127, 0, 0, 1], 0)),
                ..Config::default()
            };
            let mut server = Server::start(config).await.unwrap();
            let quiet = timeout(Duration::from_millis(50), server.failed()).await;
            assert!(quiet.is_err(), "nothing has ended yet");
            match part {
                "http" => server.http.abort(),
                "apply" => server.apply.abort(),
                _ => server.ami.abort(),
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
