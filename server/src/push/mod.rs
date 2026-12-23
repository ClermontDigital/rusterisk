//! Sends the pushes that wake mobile phones.
//!
//! Nothing here may stop the service or a call. If a key is missing or wrong, the log and the
//! status say so, and desk phones ring as before. Keys, tokens and call IDs are never logged.

mod apple;
mod connection;
#[cfg(test)]
pub(crate) mod fake;
mod google;
#[cfg(test)]
mod tests;

use std::{
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use http_body_util::Full;
use hyper::{body::Bytes, header::HeaderValue};
use rustls::pki_types::{PrivatePkcs8KeyDer, pem::PemObject};
use serde_json::Value;
use tokio::time::{Instant, sleep};
use tracing::{info, warn};

pub use self::connection::Network;
use self::{
    apple::{Apple, AppleSettings},
    google::Google,
};
use crate::{
    api::limit::Budget,
    complaints::Complaints,
    files,
    types::{CallId, DeviceUsername, PushTarget},
};

type RequestBody = Full<Bytes>;

/// Repeated calls must not flood a phone.
const PUSHES_PER_MINUTE: usize = 10;

/// The settings as they are given. What is wrong with them is found out later, because it must not
/// keep the service from starting.
#[derive(Debug, Clone, Default)]
pub struct PushSettings {
    pub apns_key_file: Option<String>,
    pub apns_key_id: Option<String>,
    pub apns_team_id: Option<String>,
    pub apns_app_id: Option<String>,
    pub fcm_key_file: Option<String>,
}

impl PushSettings {
    /// Whose phones a push can reach if the settings turn out to be right.
    pub fn reach(&self) -> Reach {
        Reach {
            apns: matches!(apple_settings(self), Ok(Some(_))),
            fcm: self.fcm_key_file.is_some(),
        }
    }
}

pub const APNS_KEY_FILE: &str = "RUSTERISK_APNS_KEY_FILE";
pub const APNS_KEY_ID: &str = "RUSTERISK_APNS_KEY_ID";
pub const APNS_TEAM_ID: &str = "RUSTERISK_APNS_TEAM_ID";
pub const APNS_APP_ID: &str = "RUSTERISK_APNS_APP_ID";
pub const FCM_KEY_FILE: &str = "RUSTERISK_FCM_KEY_FILE";

#[derive(Debug, Clone)]
pub struct PushTiming {
    /// From the start of a call: two thirds of `RING_SECONDS` in the dialplan. A phone that wakes
    /// later than that does not ring any more.
    pub useful: Duration,
    /// For one attempt.
    pub apple_answer: Duration,
    pub google_answer: Duration,
    /// Before the second attempt when the first did not arrive.
    pub reconnect: Duration,
    /// From the start of the first attempt to the second, when the first did arrive or may have.
    pub google_again: Duration,
    /// How often to find out if Google accepts the key, while it does not.
    pub check_again: Duration,
}

impl Default for PushTiming {
    fn default() -> Self {
        Self {
            useful: Duration::from_secs(20),
            apple_answer: Duration::from_secs(5),
            google_answer: Duration::from_secs(10),
            reconnect: Duration::from_secs(1),
            google_again: Duration::from_secs(10),
            check_again: Duration::from_secs(5 * 60),
        }
    }
}

/// One setting that has a value.
pub(crate) struct Setting<'a> {
    pub name: &'static str,
    pub value: &'a str,
}

impl Setting<'_> {
    /// Says what is wrong without repeating the value: it could be a key, pasted by mistake.
    pub fn problem(&self, what: &str) -> String {
        format!("{} {what}", self.name)
    }
}

/// What became of one attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Delivered,
    /// The token no longer works, since then if that is known.
    Dead(Option<SystemTime>),
    /// Worth another attempt after this time.
    Again {
        after: Duration,
        problem: &'static str,
    },
    /// Something is wrong with this phone or its token, and nothing is known to be wrong with ours.
    OnlyThisPhone(&'static str),
    Failed(&'static str),
}

/// The token of a phone does not work any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dead {
    pub since: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushState {
    Ready,
    NotConfigured,
    Failing,
}

impl PushState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::NotConfigured => "not_configured",
            Self::Failing => "failing",
        }
    }
}

/// Apple or Google, as far as the settings allow.
enum Provider<T> {
    NotConfigured,
    /// The settings are wrong, which only a new start changes.
    Unusable,
    Configured {
        sender: T,
        /// Whether the last attempt failed for a reason that is not the phone's.
        failing: AtomicBool,
    },
}

impl<T> Provider<T> {
    fn new(name: &'static str, sender: Result<Option<T>, String>) -> Self {
        match sender {
            Ok(None) => Self::NotConfigured,
            Ok(Some(sender)) => Self::Configured {
                sender,
                failing: AtomicBool::new(false),
            },
            Err(problem) => {
                warn!(provider = name, "no pushes will be sent: {problem}");
                Self::Unusable
            }
        }
    }

    fn state(&self) -> PushState {
        match self {
            Self::NotConfigured => PushState::NotConfigured,
            Self::Unusable => PushState::Failing,
            Self::Configured { failing, .. } if failing.load(Ordering::Relaxed) => {
                PushState::Failing
            }
            Self::Configured { .. } => PushState::Ready,
        }
    }

    fn set_failing(&self, is_failing: bool) {
        if let Self::Configured { failing, .. } = self {
            failing.store(is_failing, Ordering::Relaxed);
        }
    }
}

/// Whose phones a push can reach, as far as the settings go. It stays the same until the next start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reach {
    pub apns: bool,
    pub fcm: bool,
}

impl Reach {
    pub fn covers(self, provider: &str) -> bool {
        match provider {
            "apns" => self.apns,
            _ => self.fcm,
        }
    }
}

pub struct Pusher {
    apple: Provider<Apple>,
    google: Provider<Google>,
    budget: Budget<DeviceUsername>,
    complaints: Mutex<Complaints>,
    timing: PushTiming,
}

impl Pusher {
    /// Reads the keys. They are not read again later.
    pub fn new(settings: &PushSettings, timing: PushTiming, network: Network) -> Self {
        let network = Arc::new(network);
        let apple = apple_settings(settings).and_then(|settings| {
            settings
                .map(|settings| Apple::new(&settings, &network, timing.clone()))
                .transpose()
        });
        let google = settings.fcm_key_file.as_deref().map(|value| {
            let name = FCM_KEY_FILE;
            Google::new(&Setting { name, value }, &network, timing.clone())
        });
        Self {
            apple: Provider::new("apns", apple),
            google: Provider::new("fcm", google.transpose()),
            budget: Budget::new(PUSHES_PER_MINUTE),
            complaints: Mutex::default(),
            timing,
        }
    }

    /// Trouble that may pass does not count.
    pub fn reach(&self) -> Reach {
        Reach {
            apns: matches!(self.apple, Provider::Configured { .. }),
            fcm: matches!(self.google, Provider::Configured { .. }),
        }
    }

    pub fn apple(&self) -> PushState {
        self.apple.state()
    }

    pub fn google(&self) -> PushState {
        self.google.state()
    }

    /// How long after the start of a call a push is any use.
    pub fn useful(&self) -> Duration {
        self.timing.useful
    }

    /// Ends when Google has accepted the key, so that a wrong one is found before the first call.
    /// Apple has no way to ask.
    pub async fn check(&self) {
        let Provider::Configured { sender, .. } = &self.google else {
            return;
        };
        loop {
            let problem = match sender.check().await {
                Outcome::Again { problem, .. } | Outcome::Failed(problem) => problem,
                Outcome::Delivered | Outcome::Dead(_) | Outcome::OnlyThisPhone(_) => {
                    self.google.set_failing(false);
                    return;
                }
            };
            if self.google() == PushState::Ready {
                warn!(provider = "fcm", problem, "phones cannot be woken");
            }
            self.google.set_failing(true);
            sleep(self.timing.check_again).await;
        }
    }

    /// Wakes one phone, with at most two attempts and none after `until`. Says if its token turns
    /// out to be dead.
    pub async fn wake(
        &self,
        device: &DeviceUsername,
        target: &PushTarget,
        call: &CallId,
        until: Instant,
        still_rings: impl Fn() -> bool,
    ) -> Option<Dead> {
        let provider = target.provider();
        let mut attempts_left = 2;
        loop {
            let now = Instant::now();
            let left = until.saturating_duration_since(now);
            if left.is_zero() || !still_rings() {
                return None;
            }
            // Before the budget, which is for what is really sent.
            let state = match provider {
                "apns" => self.apple(),
                _ => self.google(),
            };
            if state == PushState::NotConfigured {
                return None;
            }
            if self.budget.take(device, now.into_std()).is_err() {
                // Someone who calls all the time must not fill the log.
                let mut complaints = self
                    .complaints
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                complaints.add(&format!(
                    "{device} was not woken again: too many calls in a minute"
                ));
                return None;
            }
            attempts_left -= 1;
            let outcome = match (provider, &self.apple, &self.google) {
                ("apns", Provider::Configured { sender, .. }, _) => {
                    sender.push(target, call, left).await
                }
                ("fcm", _, Provider::Configured { sender, .. }) => {
                    sender.push(target, call, left).await
                }
                // The log has said why at the start.
                _ => return None,
            };
            let problem = match outcome {
                Outcome::Delivered => {
                    self.set_failing(provider, false);
                    return None;
                }
                Outcome::Dead(since) => {
                    info!(provider, %device, "the push token of this phone no longer works");
                    return Some(Dead { since });
                }
                Outcome::Again { after, .. }
                    // The other side can ask for any time, so never add it to a clock.
                    if attempts_left > 0
                        && after < until.saturating_duration_since(Instant::now()) =>
                {
                    sleep(after).await;
                    continue;
                }
                Outcome::OnlyThisPhone(problem) => {
                    warn!(provider, %device, problem, "a phone was not woken");
                    return None;
                }
                Outcome::Again { problem, .. } | Outcome::Failed(problem) => problem,
            };
            self.set_failing(provider, true);
            warn!(provider, %device, problem, "a phone was not woken");
            return None;
        }
    }

    fn set_failing(&self, provider: &str, failing: bool) {
        match provider {
            "apns" => self.apple.set_failing(failing),
            _ => self.google.set_failing(failing),
        }
    }
}

/// All four settings or none.
fn apple_settings(settings: &PushSettings) -> Result<Option<AppleSettings<'_>>, String> {
    let all = [
        (APNS_KEY_FILE, &settings.apns_key_file),
        (APNS_KEY_ID, &settings.apns_key_id),
        (APNS_TEAM_ID, &settings.apns_team_id),
        (APNS_APP_ID, &settings.apns_app_id),
    ];
    if all.iter().all(|(_, value)| value.is_none()) {
        return Ok(None);
    }
    if let Some((name, _)) = all.iter().find(|(_, value)| value.is_none()) {
        return Err(format!("{name} is not set"));
    }
    let [key_file, key_id, team_id, app_id] = all.map(|(name, value)| Setting {
        name,
        value: value.as_deref().unwrap_or_default(),
    });
    Ok(Some(AppleSettings {
        key_file,
        key_id,
        team_id,
        app_id,
    }))
}

/// Far more than a key takes.
const MAX_KEY_FILE: u64 = 64 * 1024;

/// For reading one of them.
const KEY_FILE_LIMIT: Duration = Duration::from_secs(5);

/// In a thread that can be left behind: a network drive that does not answer holds its readers for
/// ever, and the service has to start all the same.
pub(crate) fn read_file(setting: &Setting<'_>) -> Result<Vec<u8>, String> {
    let path = PathBuf::from(setting.value);
    let (done, contents) = mpsc::channel();
    thread::spawn(move || done.send(files::read_regular(&path, MAX_KEY_FILE)));
    let contents = contents
        .recv_timeout(KEY_FILE_LIMIT)
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
    contents.map_err(|error| match error.kind() {
        io::ErrorKind::InvalidInput => setting.problem("is not a regular file"),
        kind => setting.problem(&format!("cannot be read: {kind}")),
    })
}

fn read_pem(setting: &Setting<'_>) -> Result<Vec<u8>, String> {
    key_in_pem(&read_file(setting)?).ok_or_else(|| setting.problem("does not hold a private key"))
}

fn key_in_pem(pem: &[u8]) -> Option<Vec<u8>> {
    let key = PrivatePkcs8KeyDer::from_pem_slice(pem).ok()?;
    Some(key.secret_pkcs8_der().to_vec())
}

/// A signed JSON web token.
fn sign(
    header: &Value,
    claims: &Value,
    signature: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Option<String> {
    let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let text = format!("{}.{}", part(header), part(claims));
    let signature = signature(text.as_bytes())?;
    Some(format!("{text}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

/// Marked as secret, so that it is neither printed nor kept by the compression of headers.
fn secret_header(value: String) -> Option<HeaderValue> {
    let mut header = HeaderValue::try_from(value).ok()?;
    header.set_sensitive(true);
    Some(header)
}
