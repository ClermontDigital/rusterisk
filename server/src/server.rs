//! Puts the parts together, and takes them down again in order.

use std::{io, net::SocketAddr, path::PathBuf};

use thiserror::Error;
use tokio::{net::TcpListener, sync::watch, task::JoinHandle, time::timeout};
use tracing::{info, warn};

use crate::{
    ami::{AmiClient, Control, UnsafeHeader},
    api::{self, Service, limit::RateLimit},
    apply::{Applier, ApplyError},
    config::Config,
    db::{Db, DbError},
    files,
    generated::{AMI_USER, GeneratedFiles, WriteError},
    types::SecretHash,
};

#[derive(Debug, Error)]
pub enum StartError {
    #[error("{path}: {source}")]
    File { path: PathBuf, source: io::Error },
    #[error("{0}")]
    Db(#[from] DbError),
    #[error("{0}")]
    Write(#[from] WriteError),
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
    http: JoinHandle<io::Result<()>>,
    db: Db,
    background: Vec<JoinHandle<()>>,
    config: Config,
}

impl Server {
    pub async fn start(config: Config) -> Result<Self, StartError> {
        let at = |path: PathBuf| move |source| StartError::File { path, source };

        files::ensure_dir(&config.data_dir, 0o700).map_err(at(config.data_dir.clone()))?;
        let secret = |name| {
            let path = config.data_dir.join(name);
            files::load_or_create_secret(&path).map_err(at(path))
        };
        let admin_token = secret("admin-token")?;
        let ami_secret = secret("ami-secret")?;
        let db = Db::open(&config.data_dir.join("rusterisk.db")).await?;

        // Asterisk waits for all three files, so write them before anything can hold us up.
        let generated = GeneratedFiles::new(config.generated_dir.clone())
            .map_err(at(config.generated_dir.clone()))?;
        generated.write_manager_users(&ami_secret)?;
        let (ami, ami_task) = AmiClient::start(
            config.ami_addr.clone(),
            AMI_USER,
            &ami_secret,
            config.timing.ami.clone(),
        )?;
        let asterisk = ami.status();
        let (applier, apply_task) =
            Applier::start(db.clone(), generated, ami, config.timing.apply.clone()).await?;

        let service = Service {
            db: db.clone(),
            applier,
            asterisk,
            admin_token: SecretHash::of(&admin_token),
            realm: config.realm.clone(),
            ws_url: config.ws_url.clone(),
            pairing_code_life: config.timing.pairing_code_life,
            pair_limit: RateLimit::new(config.pair_attempts_per_minute),
        };
        let app = api::router(service, config.timing.request)
            .into_make_service_with_connect_info::<SocketAddr>();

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
        let http = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(wait_for_stop(stopped))
                .await
        });
        Ok(Self {
            addr,
            stop,
            http,
            db,
            background: vec![apply_task, ami_task],
            config,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Finishes the requests in progress, within a time limit, then stops. A change that Asterisk
    /// does not have yet is in the database, and is applied at the next start.
    pub async fn shutdown(mut self) {
        self.stop.send_replace(true);
        if timeout(self.config.timing.shutdown, &mut self.http)
            .await
            .is_err()
        {
            warn!("some requests did not finish in time");
            self.http.abort();
        }
        for task in &self.background {
            task.abort();
        }
        self.db.close().await;
        info!("stopped");
    }
}

async fn wait_for_stop(mut stopped: watch::Receiver<bool>) {
    // An error means the sender is gone, which is also a reason to stop.
    let _ = stopped.wait_for(|stop| *stop).await;
}
