//! Puts the parts together, and takes them down again in order.

use std::{io, net::SocketAddr};

use axum::http::StatusCode;
use thiserror::Error;
use tokio::{net::TcpListener, sync::watch, task::JoinHandle, time::timeout};
use tower_http::{limit::RequestBodyLimitLayer, timeout::TimeoutLayer};
use tracing::{info, warn};

use crate::{api, config::Config};

/// Every request body this service accepts is a small JSON object.
const MAX_BODY_BYTES: usize = 16 * 1024;

#[derive(Debug, Error)]
pub enum StartError {
    #[error("cannot listen on {addr}: {source}")]
    Listen { addr: SocketAddr, source: io::Error },
}

/// A running service.
pub struct Server {
    addr: SocketAddr,
    stop: watch::Sender<bool>,
    http: JoinHandle<io::Result<()>>,
    config: Config,
}

impl Server {
    pub async fn start(config: Config) -> Result<Self, StartError> {
        let (stop, stopped) = watch::channel(false);
        let app = api::router()
            .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
            .layer(TimeoutLayer::with_status_code(
                StatusCode::SERVICE_UNAVAILABLE,
                config.timing.request,
            ))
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

        let http = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(wait_for_stop(stopped))
                .await
        });
        Ok(Self {
            addr,
            stop,
            http,
            config,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Finishes the requests in progress, within a time limit, then stops.
    pub async fn shutdown(mut self) {
        self.stop.send_replace(true);
        if timeout(self.config.timing.shutdown, &mut self.http)
            .await
            .is_err()
        {
            warn!("some requests did not finish in time");
            self.http.abort();
        }
        info!("stopped");
    }
}

async fn wait_for_stop(mut stopped: watch::Receiver<bool>) {
    // An error means the sender is gone, which is also a reason to stop.
    let _ = stopped.wait_for(|stop| *stop).await;
}
