//! Settings, read once from the environment at start.

use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    str::FromStr,
    time::Duration,
};

use axum::http::Uri;
use thiserror::Error;

use crate::{ami::AmiTiming, api::client::TrustedProxies, apply::ApplyTiming, http::HttpLimits};

#[derive(Debug, Error)]
#[error("{name}: {reason}")]
pub struct ConfigError {
    name: &'static str,
    reason: String,
}

/// Everything the service can be told from outside, plus the timings that tests shorten.
#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub generated_dir: PathBuf,
    pub ami_addr: String,
    pub listen: SocketAddr,
    /// Where mobile apps connect. Without it no phone can be paired.
    pub ws_url: Option<String>,
    /// Allows a new database to replace files that describe phones.
    pub start_empty: bool,
    /// Proxies that say where a request came from.
    pub trusted_proxies: TrustedProxies,
    pub limits: HttpLimits,
    pub timing: Timing,
    /// Failed pairing attempts allowed from one address in a minute.
    pub pair_attempts_per_minute: u32,
}

#[derive(Debug, Clone)]
pub struct Timing {
    pub ami: AmiTiming,
    pub apply: ApplyTiming,
    pub pairing_code_life: Duration,
    /// Longest any request may take. Must be longer than `apply.wait`.
    pub request: Duration,
    pub shutdown: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            ami: AmiTiming::default(),
            apply: ApplyTiming::default(),
            pairing_code_life: Duration::from_secs(600),
            request: Duration::from_secs(30),
            shutdown: Duration::from_secs(5),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            data_dir: "/data".into(),
            generated_dir: "/generated".into(),
            ami_addr: "asterisk-control:5038".into(),
            listen: SocketAddr::from(([0, 0, 0, 0], 8080)),
            ws_url: None,
            start_empty: false,
            trusted_proxies: TrustedProxies::default(),
            limits: HttpLimits::default(),
            timing: Timing::default(),
            pair_attempts_per_minute: 10,
        }
    }
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// An empty variable counts as not set, which is how Compose passes an unset one.
    pub fn from_lookup(
        lookup: impl Fn(&'static str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let get = |name| lookup(name).filter(|value| !value.is_empty());
        let mut config = Self::default();
        if let Some(value) = get("RUSTERISK_DATA_DIR") {
            config.data_dir = value.into();
        }
        if let Some(value) = get("RUSTERISK_GENERATED_DIR") {
            config.generated_dir = value.into();
        }
        if let Some(value) = get("RUSTERISK_AMI_ADDR") {
            config.ami_addr = host_and_port("RUSTERISK_AMI_ADDR", value)?;
        }
        if let Some(value) = get("RUSTERISK_LISTEN") {
            config.listen = parse("RUSTERISK_LISTEN", &value)?;
        }
        if let Some(value) = get("RUSTERISK_WS_URL") {
            config.ws_url = Some(app_address("RUSTERISK_WS_URL", value)?);
        }
        if let Some(value) = get("RUSTERISK_START_EMPTY") {
            config.start_empty = yes_or_no("RUSTERISK_START_EMPTY", &value)?;
        }
        if let Some(value) = get("RUSTERISK_TRUSTED_PROXIES") {
            config.trusted_proxies = parse("RUSTERISK_TRUSTED_PROXIES", &value)?;
        }
        if let Some(value) = get("RUSTERISK_APPLY_WAIT_MS") {
            let wait = Duration::from_millis(parse("RUSTERISK_APPLY_WAIT_MS", &value)?);
            if wait >= config.timing.request {
                return Err(ConfigError {
                    name: "RUSTERISK_APPLY_WAIT_MS",
                    reason: format!("must be less than {} ms", config.timing.request.as_millis()),
                });
            }
            config.timing.apply.wait = wait;
        }
        Ok(config)
    }
}

fn parse<T: FromStr>(name: &'static str, value: &str) -> Result<T, ConfigError>
where
    T::Err: std::fmt::Display,
{
    value.parse().map_err(|error: T::Err| ConfigError {
        name,
        reason: error.to_string(),
    })
}

fn yes_or_no(name: &'static str, value: &str) -> Result<bool, ConfigError> {
    match value {
        "yes" => Ok(true),
        "no" => Ok(false),
        _ => Err(ConfigError {
            name,
            reason: "must be yes or no".into(),
        }),
    }
}

fn host_and_port(name: &'static str, value: String) -> Result<String, ConfigError> {
    let valid = value
        .rsplit_once(':')
        .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok());
    if valid {
        Ok(value)
    } else {
        Err(ConfigError {
            name,
            reason: "must be host:port".into(),
        })
    }
}

/// Passwords and calls go over this connection, so it is encrypted unless it stays on this machine.
fn app_address(name: &'static str, value: String) -> Result<String, ConfigError> {
    let error = |reason: &str| ConfigError {
        name,
        reason: reason.into(),
    };
    let not_an_address = "must be an address such as wss://pbx.example/ws";
    let uri: Uri = value.parse().map_err(|_| error(not_an_address))?;
    let (Some(scheme), Some(host)) = (uri.scheme_str(), uri.host()) else {
        return Err(error(not_an_address));
    };
    // The parser drops a fragment without a word, and a login has no place here.
    if host.is_empty() || value.contains(['#', '@']) {
        return Err(error(not_an_address));
    }
    let ip = host.trim_start_matches('[').trim_end_matches(']').parse();
    let this_machine = host == "localhost" || ip.is_ok_and(|ip: IpAddr| ip.is_loopback());
    match scheme {
        "wss" => Ok(value),
        "ws" if this_machine => Ok(value),
        "ws" => Err(error("must start with wss://, except on this machine")),
        _ => Err(error(not_an_address)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(name: &'static str, value: &'static str) -> Result<Config, ConfigError> {
        Config::from_lookup(|asked| (asked == name).then(|| value.to_string()))
    }

    #[test]
    fn defaults_match_the_contract() {
        let config = Config::from_lookup(|_| None).unwrap();
        assert_eq!(config.data_dir, PathBuf::from("/data"));
        assert_eq!(config.generated_dir, PathBuf::from("/generated"));
        assert_eq!(config.ami_addr, "asterisk-control:5038");
        assert_eq!(config.listen.to_string(), "0.0.0.0:8080");
        assert_eq!(config.timing.pairing_code_life, Duration::from_secs(600));
        assert_eq!(config.ws_url, None);
        assert!(!config.start_empty);
    }

    #[test]
    fn empty_variables_count_as_unset() {
        assert_eq!(with("RUSTERISK_LISTEN", "").unwrap().listen.port(), 8080);
    }

    #[test]
    fn starting_empty_has_to_be_asked_for() {
        assert!(with("RUSTERISK_START_EMPTY", "yes").unwrap().start_empty);
        assert!(!with("RUSTERISK_START_EMPTY", "no").unwrap().start_empty);
    }

    #[test]
    fn the_app_address_is_encrypted_or_on_this_machine() {
        for address in [
            "wss://pbx.example/ws",
            "wss://pbx.example:8443",
            "wss://203.0.113.7/ws",
            "ws://localhost:8088/ws",
            "ws://127.0.0.1:8088/ws",
            "ws://[::1]:8088/ws",
        ] {
            let config = with("RUSTERISK_WS_URL", address).unwrap();
            assert_eq!(config.ws_url.as_deref(), Some(address));
        }
    }

    #[test]
    fn bad_values_name_the_variable() {
        for (name, value) in [
            ("RUSTERISK_LISTEN", "8080"),
            ("RUSTERISK_AMI_ADDR", "asterisk"),
            ("RUSTERISK_AMI_ADDR", ":5038"),
            ("RUSTERISK_WS_URL", "http://pbx.example/ws"),
            ("RUSTERISK_WS_URL", "wss://"),
            ("RUSTERISK_WS_URL", "wss://pbx.example/a b"),
            ("RUSTERISK_WS_URL", "wss://pbx.example/ws#x"),
            ("RUSTERISK_WS_URL", "wss://user@pbx.example/ws"),
            ("RUSTERISK_WS_URL", "pbx.example"),
            ("RUSTERISK_WS_URL", "/ws"),
            ("RUSTERISK_WS_URL", "ws://pbx.example/ws"),
            ("RUSTERISK_WS_URL", "ws://192.168.1.5:8088/ws"),
            ("RUSTERISK_WS_URL", "ws://localhost.example/ws"),
            ("RUSTERISK_WS_URL", "ws://127.0.0.1.example/ws"),
            ("RUSTERISK_START_EMPTY", "true"),
            ("RUSTERISK_TRUSTED_PROXIES", "proxy"),
            ("RUSTERISK_TRUSTED_PROXIES", "0.0.0.0/0"),
            ("RUSTERISK_APPLY_WAIT_MS", "soon"),
            ("RUSTERISK_APPLY_WAIT_MS", "30000"),
        ] {
            let error = with(name, value).unwrap_err().to_string();
            assert!(error.starts_with(name), "{name}={value}: {error}");
        }
    }
}
