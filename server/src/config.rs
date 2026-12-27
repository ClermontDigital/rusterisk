//! Settings, read once from the environment at start.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    ops::RangeInclusive,
    path::PathBuf,
    str::FromStr,
    time::Duration,
};

use axum::http::Uri;
use jiff::tz::TimeZone;
use thiserror::Error;
use tracing_subscriber::filter::{LevelFilter, Targets};

use crate::{
    api::door::SiteName,
    db::DbTiming,
    engine::EngineTiming,
    http::{HttpLimits, listener::WebUsers},
    mail::{self, MailSettings, MailTiming},
    push::{self, PushSettings, PushTiming},
    signin::site::SiteUrl,
    types::MailAddress,
    voicemail::{DAY, MEGABYTE, VoicemailRules, VoicemailTiming},
    warnings::WarningRules,
};

/// The most minutes of calls to the outside in 24 hours that anybody can set on a page.
pub const MOST_MINUTES: &str = "RUSTERISK_MOST_MINUTES_A_DAY";
/// Where the internet reaches the call engine. The pages show it, for the provider.
pub const EXTERNAL_ADDRESS: &str = "RUSTERISK_EXTERNAL_ADDRESS";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{name}: {reason}")]
pub struct ConfigError {
    pub name: &'static str,
    reason: String,
}

/// Everything the service can be told from outside, plus the timings that tests shorten.
#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    /// Has the file `trial` while an update is being tried, see `shut.rs`. Neither this nor the
    /// next one is a setting: whoever mounts nothing there has to notice.
    pub trial_dir: PathBuf,
    /// Has the ID of this machine in the file `machine`.
    pub machine_dir: PathBuf,
    /// Has a folder for each front, with what it says about its certificate. No setting either.
    pub problem_dir: PathBuf,
    /// Where the call engine listens.
    pub engine_socket: PathBuf,
    /// The built web GUI.
    pub web_dir: PathBuf,
    /// Where the front connects, and the health check.
    pub web_socket: PathBuf,
    pub web_users: WebUsers,
    /// TCP in the place of that socket, for development on this machine.
    pub listen: Option<SocketAddr>,
    /// The name that requests have to ask for. Without it, none is answered.
    pub name: Option<SiteName>,
    /// Where people open the web GUI. Without it nobody can sign in.
    pub url: Option<SiteUrl>,
    /// Where mobile apps connect. Without it no phone can be paired.
    pub ws_url: Option<String>,
    /// The most minutes of a day that anybody can set. Without it, no line can be added.
    pub most_minutes_a_day: Option<u32>,
    pub external_address: Option<Ipv4Addr>,
    /// Allows a new database to take the place of the one whose phones the engine has.
    pub start_empty: bool,
    /// What goes into the log.
    pub log: Targets,
    /// What is wrong with settings that count as not set because of it.
    pub ignored: Vec<ConfigError>,
    pub limits: HttpLimits,
    pub push: PushSettings,
    pub voicemail: VoicemailRules,
    pub mail: MailSettings,
    pub warnings: WarningRules,
    pub timing: Timing,
    /// Failed pairing attempts allowed from one address in a minute.
    pub pair_attempts_per_minute: u32,
}

#[derive(Debug, Clone)]
pub struct Timing {
    pub database: DbTiming,
    pub engine: EngineTiming,
    pub push: PushTiming,
    pub voicemail: VoicemailTiming,
    pub mail: MailTiming,
    pub pairing_code_life: Duration,
    /// So long an update can be on trial before somebody hears about it.
    pub trial_after: Duration,
    /// Longest any request may take. Must be longer than `engine.wait` and `mail.send_now`.
    pub request: Duration,
    pub shutdown: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            database: DbTiming::default(),
            engine: EngineTiming::default(),
            push: PushTiming::default(),
            voicemail: VoicemailTiming::default(),
            mail: MailTiming::default(),
            pairing_code_life: Duration::from_secs(600),
            trial_after: Duration::from_secs(15 * 60),
            request: Duration::from_secs(30),
            shutdown: Duration::from_secs(5),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            data_dir: "/data".into(),
            trial_dir: "/trial".into(),
            machine_dir: "/run/rusterisk".into(),
            problem_dir: "/problem".into(),
            engine_socket: "/run/engine/engine.sock".into(),
            web_dir: "/usr/share/rusterisk/web".into(),
            web_socket: "/run/web/web.sock".into(),
            web_users: WebUsers::default(),
            listen: None,
            name: None,
            url: None,
            ws_url: None,
            most_minutes_a_day: None,
            external_address: None,
            start_empty: false,
            log: Targets::new().with_default(LevelFilter::INFO),
            ignored: Vec::new(),
            limits: HttpLimits::default(),
            push: PushSettings::default(),
            voicemail: VoicemailRules::default(),
            mail: MailSettings::default(),
            warnings: WarningRules::default(),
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
        if let Some(value) = get("RUSTERISK_ENGINE_SOCKET") {
            config.engine_socket = value.into();
        }
        if let Some(value) = get("RUSTERISK_WEB_DIR") {
            config.web_dir = value.into();
        }
        if let Some(value) = get("RUSTERISK_WEB_SOCKET") {
            config.web_socket = value.into();
        }
        if let Some(value) = get("RUSTERISK_DEV_LISTEN") {
            config.listen = Some(this_machine("RUSTERISK_DEV_LISTEN", &value)?);
        }
        if let Some(value) = get("RUSTERISK_NAME") {
            config.name = config.or_ignore(parse("RUSTERISK_NAME", &value));
        }
        if let Some(value) = get("RUSTERISK_URL") {
            config.url = config.or_ignore(parse("RUSTERISK_URL", &value));
        }
        if let Some(value) = get("RUSTERISK_WS_URL") {
            config.ws_url = config.or_ignore(app_address("RUSTERISK_WS_URL", value));
        }
        if let Some(value) = get(MOST_MINUTES) {
            let minutes = number(MOST_MINUTES, &value, 1..=u32::MAX);
            config.most_minutes_a_day = config.or_ignore(minutes);
        }
        if let Some(value) = get(EXTERNAL_ADDRESS) {
            config.external_address = config.or_ignore(outside_address(&value));
        }
        if let Some(value) = get("RUSTERISK_START_EMPTY") {
            config.start_empty = yes_or_no("RUSTERISK_START_EMPTY", &value)?;
        }
        if let Some(value) = get("RUSTERISK_APPLY_WAIT_MS") {
            let limit = config.timing.request;
            let wait = milliseconds("RUSTERISK_APPLY_WAIT_MS", &value, limit);
            if let Some(wait) = config.or_ignore(wait) {
                config.timing.engine.wait = wait;
            }
        }
        if let Some(value) = get("RUSTERISK_LOG")
            && let Some(log) = config.or_ignore(log_filter("RUSTERISK_LOG", &value))
        {
            config.log = log;
        }
        config.push = PushSettings {
            apns_key_file: get(push::APNS_KEY_FILE),
            apns_key_id: get(push::APNS_KEY_ID),
            apns_team_id: get(push::APNS_TEAM_ID),
            apns_app_id: get(push::APNS_APP_ID),
            fcm_key_file: get(push::FCM_KEY_FILE),
        };
        config.read_voicemail(get);
        config.read_mail(get);
        Ok(config)
    }

    /// Why a browser that opens the address of the pages gets no answer, although this address and
    /// the name of the site are both valid.
    pub fn shuts_browsers_out(&self) -> Option<&'static str> {
        let (url, name) = (self.url.as_ref()?, self.name.as_ref()?);
        if url.host() != name.to_string() {
            Some("its name is not the one in RUSTERISK_NAME")
        } else if url.has_port() && self.listen.is_none() {
            Some("it has a port")
        } else {
            None
        }
    }

    fn read_voicemail(&mut self, get: impl Fn(&'static str) -> Option<String>) {
        if let Some(value) = get("RUSTERISK_ADMINS_PLAY_VOICEMAIL") {
            let allowed = yes_or_no("RUSTERISK_ADMINS_PLAY_VOICEMAIL", &value);
            self.voicemail.admins_play = self.or_ignore(allowed).unwrap_or(false);
        }
        if let Some(value) = get("RUSTERISK_VOICEMAIL_DAYS") {
            let days = number("RUSTERISK_VOICEMAIL_DAYS", &value, 1..=3650);
            if let Some(days) = self.or_ignore(days) {
                self.voicemail.keep_for = DAY * days;
            }
        }
        if let Some(value) = get("RUSTERISK_VOICEMAIL_MB") {
            let allowed = ::types::limits::VOICEMAIL_UNITS;
            let megabytes = number("RUSTERISK_VOICEMAIL_MB", &value, allowed);
            if let Some(megabytes) = self.or_ignore(megabytes) {
                self.voicemail.space = u64::from(megabytes) * MEGABYTE;
            }
        }
        if let Some(value) = get("RUSTERISK_TIMEZONE") {
            // The names come with the program, because the image has no list of its own.
            let zone = TimeZone::get(&value).map_err(|_| ConfigError {
                name: "RUSTERISK_TIMEZONE",
                reason: "must be the name of a time zone, such as Australia/Melbourne".into(),
            });
            self.voicemail.zone = self.or_ignore(zone).unwrap_or(TimeZone::UTC);
        }
    }

    fn read_mail(&mut self, get: impl Fn(&'static str) -> Option<String>) {
        if let Some(value) = get(mail::SMTP_SERVER) {
            self.mail.is_wanted = true;
            self.mail.server = self.or_ignore(parse(mail::SMTP_SERVER, &value));
        }
        if let Some(value) = get(mail::SMTP_TLS) {
            let encryption = self.or_ignore(parse(mail::SMTP_TLS, &value));
            self.mail.encryption = encryption.unwrap_or_default();
        }
        if let Some(value) = get(mail::MAIL_FROM) {
            self.mail.from = self.or_ignore(mail_address(mail::MAIL_FROM, &value));
        }
        if let Some(value) = get(mail::WARNING_MAIL) {
            self.mail.warnings = self.or_ignore(mail_address(mail::WARNING_MAIL, &value));
        }
        self.mail.user = get(mail::SMTP_USER);
        self.mail.password_file = get(mail::SMTP_PASSWORD_FILE);
        self.mail.ca_file = get(mail::SMTP_CA_FILE);
    }

    /// For settings that calls do not depend on. A bad one is no reason to stop, because nobody
    /// could remove a lost phone then.
    fn or_ignore<T>(&mut self, value: Result<T, ConfigError>) -> Option<T> {
        value.map_err(|error| self.ignored.push(error)).ok()
    }
}

fn mail_address(name: &'static str, value: &str) -> Result<MailAddress, ConfigError> {
    MailAddress::parse(value).map_err(|_| ConfigError {
        name,
        reason: "must be one address, such as voicemail@office.example".into(),
    })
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

/// Nobody else can reach the server there, and what goes over it is not encrypted.
fn this_machine(name: &'static str, value: &str) -> Result<SocketAddr, ConfigError> {
    let address = value.parse().ok();
    let address = address.filter(|address: &SocketAddr| address.ip().is_loopback());
    address.ok_or_else(|| ConfigError {
        name,
        reason: "must be an address of this machine, such as 127.0.0.1:8080".into(),
    })
}

fn outside_address(value: &str) -> Result<Ipv4Addr, ConfigError> {
    value.parse().map_err(|_| ConfigError {
        name: EXTERNAL_ADDRESS,
        reason: "must be an IPv4 address, such as 203.0.113.7".into(),
    })
}

fn milliseconds(name: &'static str, value: &str, limit: Duration) -> Result<Duration, ConfigError> {
    let time = value.parse().ok().map(Duration::from_millis);
    time.filter(|time| *time < limit)
        .ok_or_else(|| ConfigError {
            name,
            reason: format!("must be a number below {}", limit.as_millis()),
        })
}

fn number(
    name: &'static str,
    value: &str,
    allowed: RangeInclusive<u32>,
) -> Result<u32, ConfigError> {
    let number = value.parse().ok();
    number
        .filter(|number| allowed.contains(number))
        .ok_or_else(|| ConfigError {
            name,
            reason: format!(
                "must be a number from {} to {}",
                allowed.start(),
                allowed.end()
            ),
        })
}

fn log_filter(name: &'static str, value: &str) -> Result<Targets, ConfigError> {
    // Alone, a word that is no level names a part of the program, and silences all others.
    let is_clear = |part: &str| part.contains('=') || part.parse::<LevelFilter>().is_ok();
    let filter = value.split(',').all(is_clear).then(|| value.parse().ok());
    filter.flatten().ok_or_else(|| ConfigError {
        name,
        reason: "must be a level such as info, or a list such as info,rusterisk_server=debug"
            .into(),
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
        assert_eq!(config.trial_dir, PathBuf::from("/trial"));
        assert_eq!(config.machine_dir, PathBuf::from("/run/rusterisk"));
        assert_eq!(config.problem_dir, PathBuf::from("/problem"));
        assert_eq!(config.timing.trial_after, Duration::from_secs(900));
        let socket = PathBuf::from("/run/engine/engine.sock");
        assert_eq!(config.engine_socket, socket);
        assert_eq!(config.web_socket, PathBuf::from("/run/web/web.sock"));
        let WebUsers { front, own } = config.web_users;
        assert_eq!((front, own), (10003, 10001));
        assert_eq!(config.listen, None);
        assert_eq!(config.name, None);
        assert_eq!(config.timing.pairing_code_life, Duration::from_secs(600));
        assert_eq!(config.url, None);
        assert_eq!(config.ws_url, None);
        assert!(!config.start_empty);
    }

    #[test]
    fn a_bad_setting_that_calls_do_not_need_counts_as_not_set() {
        for (name, value) in [
            ("RUSTERISK_URL", "pbx.example"),
            ("RUSTERISK_URL", "http://pbx.example"),
            ("RUSTERISK_URL", "https://pbx.example/phones"),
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
            ("RUSTERISK_NAME", "https://pbx.example"),
            ("RUSTERISK_NAME", "pbx.example:443"),
            ("RUSTERISK_NAME", "192.0.2.1"),
            ("RUSTERISK_APPLY_WAIT_MS", "soon"),
            ("RUSTERISK_APPLY_WAIT_MS", "-1"),
            ("RUSTERISK_APPLY_WAIT_MS", "30000"),
            ("RUSTERISK_LOG", "verbose"),
            ("RUSTERISK_LOG", "loud=very"),
            ("RUSTERISK_LOG", "info,rusterisk_server=loud"),
            ("RUSTERISK_ADMINS_PLAY_VOICEMAIL", "true"),
            ("RUSTERISK_VOICEMAIL_DAYS", "0"),
            ("RUSTERISK_VOICEMAIL_DAYS", "3651"),
            ("RUSTERISK_VOICEMAIL_DAYS", "for ever"),
            ("RUSTERISK_VOICEMAIL_MB", "9"),
            ("RUSTERISK_VOICEMAIL_MB", "2 GB"),
            ("RUSTERISK_TIMEZONE", "Melbourne"),
            ("RUSTERISK_TIMEZONE", "../../etc/passwd"),
            ("RUSTERISK_SMTP_SERVER", "mail.example"),
            ("RUSTERISK_SMTP_TLS", "no"),
            (
                "RUSTERISK_MAIL_FROM",
                "Rusterisk <voicemail@office.example>",
            ),
            ("RUSTERISK_WARNING_MAIL", "sam"),
            // Nobody may take one of these for "as many as you like".
            (MOST_MINUTES, "0"),
            (MOST_MINUTES, "-1"),
            (MOST_MINUTES, "3000 minutes"),
            (MOST_MINUTES, "unlimited"),
            (EXTERNAL_ADDRESS, "pbx.example"),
            (EXTERNAL_ADDRESS, "2001:db8::7"),
        ] {
            let config = with(name, value).unwrap();
            let default = Config::default();
            assert_eq!(config.timing.engine.wait, default.timing.engine.wait);
            assert_eq!(config.log, default.log);
            assert_eq!(config.url, None);
            assert_eq!(config.ws_url, None);
            assert_eq!(config.name, None);
            assert!(!config.voicemail.admins_play);
            assert_eq!(config.voicemail.keep_for, default.voicemail.keep_for);
            assert_eq!(config.voicemail.space, default.voicemail.space);
            assert_eq!(config.voicemail.zone, TimeZone::UTC);
            assert_eq!(config.most_minutes_a_day, None);
            assert_eq!(config.external_address, None);
            assert_eq!(config.mail.server, None);
            assert_eq!(config.mail.encryption, mail::Encryption::StartTls);
            assert!(config.mail.from.is_none() && config.mail.warnings.is_none());
            let [problem] = &config.ignored[..] else {
                panic!("{name}={value}: {:?}", config.ignored);
            };
            assert_eq!(problem.name, name);
            assert!(problem.to_string().starts_with(&format!("{name}: must")));
        }
        for (name, value) in [
            ("RUSTERISK_URL", "https://pbx.example"),
            ("RUSTERISK_WS_URL", "wss://pbx.example/ws"),
            ("RUSTERISK_NAME", "pbx.example"),
            ("RUSTERISK_NAME", ""),
            ("RUSTERISK_APPLY_WAIT_MS", "29999"),
            ("RUSTERISK_LOG", "warn,rusterisk_server=debug"),
        ] {
            assert_eq!(with(name, value).unwrap().ignored, []);
        }
        let config = with("RUSTERISK_URL", "https://pbx.example").unwrap();
        assert_eq!(config.url.unwrap().to_string(), "https://pbx.example");
        let config = with("RUSTERISK_NAME", "PBX.example").unwrap();
        assert_eq!(config.name.unwrap().to_string(), "pbx.example");
        let config = with("RUSTERISK_APPLY_WAIT_MS", "5").unwrap();
        assert_eq!(config.timing.engine.wait, Duration::from_millis(5));
        let config = with(MOST_MINUTES, "3000").unwrap();
        assert_eq!(config.most_minutes_a_day, Some(3_000));
        let config = with(EXTERNAL_ADDRESS, "203.0.113.7").unwrap();
        let address = Ipv4Addr::new(203, 0, 113, 7);
        assert_eq!(config.external_address, Some(address));
        let config = with("RUSTERISK_LOG", "debug").unwrap();
        assert_eq!(config.log, Targets::new().with_default(LevelFilter::DEBUG));
    }

    #[test]
    fn empty_variables_count_as_unset() {
        assert_eq!(with("RUSTERISK_DEV_LISTEN", "").unwrap().listen, None);
    }

    /// Both programs may get their settings from the same file.
    #[test]
    fn the_address_of_the_engine_is_not_ours() {
        let config = with("RUSTERISK_LISTEN", "0.0.0.0").unwrap();
        assert_eq!(config.listen, None);
        assert_eq!(config.ignored, []);
    }

    #[test]
    fn the_address_of_the_pages_has_to_fit_the_name() {
        let is_open = |url: &str, name: &str, listen: &str| {
            let config = Config::from_lookup(|asked| match asked {
                "RUSTERISK_URL" => Some(url.to_owned()),
                "RUSTERISK_NAME" => Some(name.to_owned()),
                "RUSTERISK_DEV_LISTEN" => Some(listen.to_owned()),
                _ => None,
            });
            config.unwrap().shuts_browsers_out().is_none()
        };
        let here = "127.0.0.1:8080";
        for (url, name, listen) in [
            ("https://pbx.example", "pbx.example", ""),
            ("https://PBX.example:443", "Pbx.example", ""),
            ("http://localhost:5173", "localhost", here),
            // Whoever has not set one of them hears that in other words.
            ("", "pbx.example", ""),
            ("https://pbx.example", "", ""),
        ] {
            assert!(is_open(url, name, listen), "{url} {name}");
        }
        for (url, name, listen) in [
            ("https://pbx.example", "localhost", ""),
            ("https://www.pbx.example", "pbx.example", ""),
            ("https://192.0.2.1", "pbx.example", ""),
            ("https://pbx.example:8443", "pbx.example", ""),
            ("http://127.0.0.1:8080", "localhost", here),
        ] {
            assert!(!is_open(url, name, listen), "{url} {name}");
        }
    }

    #[test]
    fn tcp_is_only_for_this_machine() {
        for address in ["127.0.0.1:8080", "[::1]:8080"] {
            let config = with("RUSTERISK_DEV_LISTEN", address).unwrap();
            assert_eq!(config.listen.unwrap().to_string(), address);
        }
        for address in [
            "0.0.0.0:8080",
            "[::]:8080",
            "192.0.2.1:8080",
            "10.0.0.1:8080",
            "localhost:8080",
            "127.0.0.1",
        ] {
            let error = with("RUSTERISK_DEV_LISTEN", address)
                .unwrap_err()
                .to_string();
            assert!(error.starts_with("RUSTERISK_DEV_LISTEN: must"), "{error}");
        }
    }

    /// They are checked later, because a phone that cannot be woken is no reason to stop.
    #[test]
    fn push_settings_are_taken_as_they_are() {
        let config = Config::from_lookup(|name| {
            Some(name.to_owned()).filter(|n| n.contains("_KEY_") || n.ends_with("_ID"))
        })
        .unwrap();
        let push = config.push;
        for (value, name) in [
            (push.apns_key_file, "RUSTERISK_APNS_KEY_FILE"),
            (push.apns_key_id, "RUSTERISK_APNS_KEY_ID"),
            (push.apns_team_id, "RUSTERISK_APNS_TEAM_ID"),
            (push.apns_app_id, "RUSTERISK_APNS_APP_ID"),
            (push.fcm_key_file, "RUSTERISK_FCM_KEY_FILE"),
        ] {
            assert_eq!(value.as_deref(), Some(name));
        }
        let config = with("RUSTERISK_FCM_KEY_FILE", "").unwrap();
        assert_eq!(config.push.fcm_key_file, None);
    }

    #[test]
    fn voicemail_settings() {
        let voicemail = |name, value| with(name, value).unwrap().voicemail;
        let default = Config::default().voicemail;
        assert_eq!(default.dir, PathBuf::from("/voicemail"));
        assert_eq!(default.keep_for.as_secs(), 90 * 86_400);
        assert_eq!(default.space, 2_000_000_000);
        // The call engine reads the same setting, and has to make the same of it.
        assert_eq!(default.space, ::types::limits::VOICEMAIL_BYTES);
        for wrong in ["9", "0", "1000000001"] {
            let config = with("RUSTERISK_VOICEMAIL_MB", wrong).unwrap();
            assert_eq!(config.voicemail.space, default.space, "{wrong}");
        }
        assert!(voicemail("RUSTERISK_ADMINS_PLAY_VOICEMAIL", "yes").admins_play);
        let days = voicemail("RUSTERISK_VOICEMAIL_DAYS", "3650").keep_for;
        assert_eq!(days.as_secs(), 3650 * 86_400);
        assert_eq!(voicemail("RUSTERISK_VOICEMAIL_MB", "10").space, 10_000_000);
        let zone = voicemail("RUSTERISK_TIMEZONE", "Australia/Melbourne").zone;
        assert_eq!(zone.iana_name(), Some("Australia/Melbourne"));
    }

    #[test]
    fn mail_settings() {
        let config = Config::from_lookup(|name| {
            let value = match name {
                "RUSTERISK_SMTP_SERVER" => "mail.example:465",
                "RUSTERISK_SMTP_TLS" => "tls",
                "RUSTERISK_SMTP_USER" => "voicemail",
                "RUSTERISK_SMTP_PASSWORD_FILE" => "/run/secrets/smtp",
                "RUSTERISK_SMTP_CA_FILE" => "/run/secrets/ca.pem",
                "RUSTERISK_MAIL_FROM" => "voicemail@office.example",
                "RUSTERISK_WARNING_MAIL" => "sam@office.example",
                _ => return None,
            };
            Some(value.to_owned())
        })
        .unwrap();
        assert_eq!(config.ignored, []);
        let mail = config.mail;
        let server = mail.server.unwrap();
        assert_eq!((server.host.as_str(), server.port), ("mail.example", 465));
        assert_eq!(mail.encryption, mail::Encryption::Tls);
        assert_eq!(mail.user.as_deref(), Some("voicemail"));
        assert_eq!(mail.password_file.as_deref(), Some("/run/secrets/smtp"));
        assert_eq!(mail.ca_file.as_deref(), Some("/run/secrets/ca.pem"));
        assert_eq!(mail.from.unwrap().expose(), "voicemail@office.example");
        assert_eq!(mail.warnings.unwrap().expose(), "sam@office.example");
        assert!(!Config::default().mail.is_wanted);
        // A mistake there does not look as if nobody wanted mail.
        let wrong = with("RUSTERISK_SMTP_SERVER", "mail.example").unwrap();
        assert!(wrong.mail.is_wanted);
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
            ("RUSTERISK_DEV_LISTEN", "8080"),
            ("RUSTERISK_START_EMPTY", "true"),
        ] {
            let error = with(name, value).unwrap_err().to_string();
            assert!(error.starts_with(name), "{name}={value}: {error}");
        }
    }
}
