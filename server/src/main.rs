use std::{
    env,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream},
    process::ExitCode,
    time::Duration,
};

use rusterisk_server::{config::Config, server::Server};
use tokio::signal::unix::{SignalKind, signal};
use tracing::{error, info, warn};
use tracing_subscriber::{filter::Targets, layer::SubscriberExt, util::SubscriberInitExt};

fn main() -> ExitCode {
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    match env::args().nth(1).as_deref() {
        None => serve(config),
        Some("healthcheck") => match healthcheck(config.listen) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        },
        Some(_) => {
            eprintln!("usage: rusterisk-server [healthcheck]");
            ExitCode::FAILURE
        }
    }
}

fn serve(config: Config) -> ExitCode {
    let filter = match env::var("RUSTERISK_LOG") {
        Ok(value) if !value.is_empty() => value.parse::<Targets>(),
        _ => "info".parse(),
    };
    let filter = match filter {
        Ok(filter) => filter,
        Err(error) => {
            eprintln!("RUSTERISK_LOG: {error}");
            return ExitCode::FAILURE;
        }
    };
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_ansi(false))
        .with(filter)
        .init();

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            error!(%error, "cannot start");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(config)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            error!(%error, "stopped with an error");
            ExitCode::FAILURE
        }
    }
}

async fn run(config: Config) -> Result<(), Box<dyn std::error::Error>> {
    // Listen for signals first, so that one sent during start is not lost.
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    if config.ws_url.is_none() {
        warn!("RUSTERISK_WS_URL is not set, so no mobile phone can be paired");
    }
    let mut server = Server::start(config).await?;
    let failed = tokio::select! {
        _ = terminate.recv() => None,
        _ = interrupt.recv() => None,
        part = server.failed() => Some(part),
    };
    info!("stopping");
    server.shutdown().await;
    match failed {
        None => Ok(()),
        // Whatever runs this service starts it again.
        Some(part) => Err(format!("{part} ended unexpectedly").into()),
    }
}

/// Lets the container check itself without a shell or an HTTP client in the image.
fn healthcheck(listen: SocketAddr) -> io::Result<()> {
    let limit = Duration::from_secs(3);
    let ip = match listen.ip() {
        ip if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        ip => ip,
    };
    let mut stream = TcpStream::connect_timeout(&SocketAddr::new(ip, listen.port()), limit)?;
    stream.set_read_timeout(Some(limit))?;
    stream.set_write_timeout(Some(limit))?;
    stream.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut status = [0; 12];
    stream.read_exact(&mut status)?;
    if &status == b"HTTP/1.1 200" {
        Ok(())
    } else {
        Err(io::Error::other("the service did not answer 200"))
    }
}
