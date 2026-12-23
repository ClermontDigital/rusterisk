use std::{
    env,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream},
    process::ExitCode,
    time::Duration,
};

use rusterisk_server::{config::Config, server::Server, signin::reset};
use tokio::signal::unix::{SignalKind, signal};
use tracing::{error, info, warn};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

fn main() -> ExitCode {
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        [] => serve(config),
        ["healthcheck"] => finish(healthcheck(config.listen)),
        ["reset-account", name] => finish(reset_account(&config, name)),
        _ => {
            eprintln!("usage: rusterisk-server [healthcheck | reset-account <name>]");
            ExitCode::FAILURE
        }
    }
}

fn finish<E: std::fmt::Display>(result: Result<(), E>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn reset_account(config: &Config, name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Runtime::new()?;
    let reset = reset::reset_account(config, name, ask);
    println!("{}", runtime.block_on(reset)?);
    Ok(())
}

/// Not on the standard output, which has only the result.
fn ask(question: &str) -> bool {
    eprint!("{question}");
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).is_ok() && answer.trim() == "yes"
}

fn serve(config: Config) -> ExitCode {
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_ansi(false))
        .with(config.log.clone())
        .init();

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            error!(%error, "cannot start");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(run(config));
    // A disk that hangs can keep a thread for ever.
    runtime.shutdown_timeout(Duration::from_secs(1));
    match result {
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
    for problem in &config.ignored {
        error!(
            "{problem}. This setting counts as not set until it is corrected and the server \
             started again. Phones and calls carry on"
        );
    }
    if config.ws_url.is_none() {
        warn!("there is no valid RUSTERISK_WS_URL, so no mobile phone can be paired");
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
