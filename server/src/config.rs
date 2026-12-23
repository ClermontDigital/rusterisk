//! Settings, read once from the environment at start.

use std::{net::SocketAddr, path::PathBuf, str::FromStr, time::Duration};

use thiserror::Error;

use crate::types::Realm;

const DEFAULT_WS_URL: &str = "ws://localhost:8088/ws";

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
    pub realm: Realm,
    pub ws_url: String,
    pub timing: Timing,
    /// Pairing attempts allowed from one address in a minute.
    pub pair_attempts_per_minute: u32,
}

#[derive(Debug, Clone)]
pub struct Timing {
    /// How long a request waits for Asterisk to take a change before answering `applied: false`.
    pub apply_wait: Duration,
    pub pairing_code_life: Duration,
    /// Longest any request may take. Must be longer than `apply_wait`.
    pub request: Duration,
    pub shutdown: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            apply_wait: Duration::from_secs(5),
            pairing_code_life: Duration::from_secs(600),
            request: Duration::from_secs(30),
            shutdown: Duration::from_secs(10),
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
            realm: Realm::default(),
            ws_url: DEFAULT_WS_URL.into(),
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
        if let Some(value) = get("RUSTERISK_REALM") {
            config.realm = Realm::parse(&value).map_err(|invalid| ConfigError {
                name: "RUSTERISK_REALM",
                reason: invalid.message.into(),
            })?;
        }
        if let Some(value) = get("RUSTERISK_WS_URL") {
            config.ws_url = web_socket_url("RUSTERISK_WS_URL", value)?;
        }
        if let Some(value) = get("RUSTERISK_APPLY_WAIT_MS") {
            let wait = Duration::from_millis(parse("RUSTERISK_APPLY_WAIT_MS", &value)?);
            if wait >= config.timing.request {
                return Err(ConfigError {
                    name: "RUSTERISK_APPLY_WAIT_MS",
                    reason: format!("must be less than {} ms", config.timing.request.as_millis()),
                });
            }
            config.timing.apply_wait = wait;
        }
        Ok(config)
    }

    pub fn ws_url_is_default(&self) -> bool {
        self.ws_url == DEFAULT_WS_URL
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

fn web_socket_url(name: &'static str, value: String) -> Result<String, ConfigError> {
    let rest = value
        .strip_prefix("wss://")
        .or_else(|| value.strip_prefix("ws://"));
    let valid = rest.is_some_and(|rest| {
        !rest.is_empty() && !rest.starts_with('/') && rest.chars().all(|c| c.is_ascii_graphic())
    });
    if valid {
        Ok(value)
    } else {
        Err(ConfigError {
            name,
            reason: "must be a ws:// or wss:// address".into(),
        })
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
        assert_eq!(config.realm.as_str(), "rusterisk");
        assert_eq!(config.timing.pairing_code_life, Duration::from_secs(600));
        assert!(config.ws_url_is_default());
    }

    #[test]
    fn empty_variables_count_as_unset() {
        assert_eq!(with("RUSTERISK_LISTEN", "").unwrap().listen.port(), 8080);
    }

    #[test]
    fn bad_values_name_the_variable() {
        for (name, value) in [
            ("RUSTERISK_LISTEN", "8080"),
            ("RUSTERISK_AMI_ADDR", "asterisk"),
            ("RUSTERISK_AMI_ADDR", ":5038"),
            ("RUSTERISK_REALM", "a\nb"),
            ("RUSTERISK_WS_URL", "http://pbx.example/ws"),
            ("RUSTERISK_WS_URL", "wss://"),
            ("RUSTERISK_WS_URL", "wss://pbx.example/a b"),
            ("RUSTERISK_APPLY_WAIT_MS", "soon"),
            ("RUSTERISK_APPLY_WAIT_MS", "30000"),
        ] {
            let error = with(name, value).unwrap_err().to_string();
            assert!(error.starts_with(name), "{name}={value}: {error}");
        }
    }
}
