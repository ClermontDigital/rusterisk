use std::{
    env,
    error::Error,
    io,
    process::ExitCode,
    time::{Duration, SystemTime},
};

use rusterisk_server::{
    calls, check::check_database, config::Config, own, server::Server, signin::reset,
};
use tokio::{
    runtime::{Builder, Runtime},
    signal::unix::{SignalKind, signal},
};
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
        ["healthcheck"] => finish(healthcheck(&config)),
        ["calls"] => say_calls(&config).unwrap_or_else(|error| {
            eprintln!("Nobody knows whether calls are up: {error}");
            ExitCode::FAILURE
        }),
        ["check-database", copy] => finish(check(&config, copy)),
        ["reset-account", name] => finish(reset_account(&config, name)),
        _ => {
            eprintln!(
                "usage: rusterisk-server [healthcheck | calls | check-database <copy> | \
                 reset-account <name>]"
            );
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

fn check(config: &Config, copy: &str) -> Result<(), Box<dyn Error>> {
    let runtime = Runtime::new()?;
    println!("{}", runtime.block_on(check_database(config, copy))?);
    Ok(())
}

fn reset_account(config: &Config, name: &str) -> Result<(), Box<dyn Error>> {
    let runtime = Runtime::new()?;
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

    let runtime = match Runtime::new() {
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

async fn run(config: Config) -> Result<(), Box<dyn Error>> {
    // Listen for signals first, so that one sent during start is not lost.
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    for problem in &config.ignored {
        error!(
            "{problem}. This setting counts as not set until it is corrected and the server \
             started again. Phones and calls carry on"
        );
    }
    if config.name.is_none() {
        error!(
            "there is no valid RUSTERISK_NAME, so nobody gets to the web pages and no app to this \
             server. Phones and calls carry on"
        );
    }
    if let Some(reason) = config.shuts_browsers_out() {
        error!(
            "nobody gets to the web pages at the address in RUSTERISK_URL, because {reason}. \
             Phones and calls carry on"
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
fn healthcheck(config: &Config) -> Result<(), Box<dyn Error>> {
    if config.name.is_none() {
        return Err("there is no valid RUSTERISK_NAME, so nobody gets to the web pages".into());
    }
    let runtime = Builder::new_current_thread().enable_all().build()?;
    match runtime.block_on(own::get(config, "/healthz"))? {
        (200, _) => Ok(()),
        _ => Err("the server did not answer 200".into()),
    }
}

/// Ends with 0, 9, 10 or 1. See `calls::Answer::code`.
fn say_calls(config: &Config) -> Result<ExitCode, Box<dyn Error>> {
    let runtime = Builder::new_current_thread().enable_all().build()?;
    let ask = async || match own::get(config, "/calls").await? {
        (200, answer) => serde_json::from_str(&answer).map_err(io::Error::from),
        (status, _) => Err(io::Error::other(format!("the server answered {status}"))),
    };
    let answer = runtime.block_on(calls::wait(ask))?;
    println!("{}", answer.say(SystemTime::now(), &config.voicemail.zone));
    Ok(answer.code().into())
}
