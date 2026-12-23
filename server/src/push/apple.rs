//! Apple's push service, for calls (VoIP pushes).
//!
//! <https://developer.apple.com/documentation/usernotifications/sending-notification-requests-to-apns>
//! <https://developer.apple.com/documentation/pushkit/responding-to-voip-notifications-from-pushkit>

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use aws_lc_rs::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use hyper::{
    Request, StatusCode,
    header::{AUTHORIZATION, HeaderValue},
};
use serde::Deserialize;
use serde_json::json;

use super::{
    Outcome, PushTiming, Setting,
    connection::{Answer, Connection, Lost, Network},
    read_pem, secret_header, sign,
};
use crate::types::{CallId, PushTarget};

pub const PRODUCTION: &str = "api.push.apple.com";
pub const SANDBOX: &str = "api.sandbox.push.apple.com";

/// Apple refuses a token that is older than an hour, and one that is renewed more often than every
/// 20 minutes.
const RENEW_AFTER: Duration = Duration::from_secs(45 * 60);
const RENEW_NOT_BEFORE: Duration = Duration::from_secs(20 * 60);

pub struct Apple {
    key: EcdsaKeyPair,
    key_id: String,
    team_id: String,
    topic: HeaderValue,
    token: Mutex<Option<Token>>,
    production: Connection,
    sandbox: Connection,
    timing: PushTiming,
}

struct Token {
    header: HeaderValue,
    issued: SystemTime,
}

impl Token {
    /// Not if it is from the future, because then the clock was wrong when it was made.
    fn is_younger_than(&self, age: Duration, now: SystemTime) -> bool {
        now.duration_since(self.issued)
            .is_ok_and(|since| since < age)
    }
}

/// The settings, once each is known to be there.
pub struct AppleSettings<'a> {
    pub key_file: Setting<'a>,
    pub key_id: Setting<'a>,
    pub team_id: Setting<'a>,
    pub app_id: Setting<'a>,
}

impl Apple {
    pub fn new(
        settings: &AppleSettings<'_>,
        network: &Arc<Network>,
        timing: PushTiming,
    ) -> Result<Self, String> {
        let AppleSettings {
            key_file,
            key_id,
            team_id,
            app_id,
        } = settings;
        for id in [key_id, team_id] {
            let is_valid = id.value.len() == 10
                && id
                    .value
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
            if !is_valid {
                return Err(id.problem("must be 10 capital letters and digits"));
            }
        }
        let is_app_id = (1..=155).contains(&app_id.value.len())
            && app_id
                .value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
        if !is_app_id {
            return Err(app_id.problem("must be the identifier of an app"));
        }
        if app_id.value.ends_with(".voip") {
            return Err(app_id.problem("must be the identifier of the app, without .voip"));
        }
        let key = read_pem(key_file)?;
        let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
        let key = EcdsaKeyPair::from_pkcs8(algorithm, &key)
            .map_err(|_| key_file.problem("is not a key from Apple"))?;
        Ok(Self {
            key,
            key_id: key_id.value.to_owned(),
            team_id: team_id.value.to_owned(),
            topic: HeaderValue::try_from(format!("{}.voip", app_id.value))
                .map_err(|_| app_id.problem("must be the identifier of an app"))?,
            token: Mutex::default(),
            production: Connection::new(PRODUCTION, network.clone()),
            sandbox: Connection::new(SANDBOX, network.clone()),
            timing,
        })
    }

    /// `left` is for how long the push is any use.
    pub(super) async fn push(&self, target: &PushTarget, call: &CallId, left: Duration) -> Outcome {
        let connection = match target.environment() {
            "sandbox" => &self.sandbox,
            _ => &self.production,
        };
        let now = SystemTime::now();
        let expires = (now + left).duration_since(UNIX_EPOCH).unwrap_or_default();
        let request = self.bearer(now).and_then(|bearer| {
            Request::post(format!(
                "https://{}/3/device/{}",
                connection.host(),
                target.token()
            ))
            .header(AUTHORIZATION, bearer)
            .header("apns-topic", self.topic.clone())
            .header("apns-push-type", "voip")
            .header("apns-priority", "10")
            .header("apns-expiration", expires.as_secs())
            .body(json!({"call_id": call.as_str()}).to_string().into())
            .ok()
        });
        let Some(request) = request else {
            return Outcome::Failed("cannot sign the request");
        };
        match connection
            .send(request, self.timing.apple_answer.min(left))
            .await
        {
            Ok(answer) => {
                let verdict = verdict(&answer);
                if verdict == Verdict::GoingAway {
                    connection.give_up(answer.connection).await;
                }
                self.act_on(verdict, now)
            }
            Err(lost) => Outcome::Again {
                after: self.timing.reconnect,
                problem: match lost {
                    Lost::NotSent => "cannot be reached",
                    Lost::NoAnswer => "did not answer",
                },
            },
        }
    }

    fn act_on(&self, verdict: Verdict, now: SystemTime) -> Outcome {
        match verdict {
            Verdict::Accepted => Outcome::Delivered,
            Verdict::Dead(since) => Outcome::Dead(since),
            Verdict::GoingAway => Outcome::Again {
                after: Duration::ZERO,
                problem: "Shutdown",
            },
            Verdict::OldToken if self.drop_old_token(now) => Outcome::Again {
                after: Duration::ZERO,
                problem: "ExpiredProviderToken",
            },
            Verdict::OldToken => {
                Outcome::Failed("ExpiredProviderToken: is the clock of this machine right?")
            }
            Verdict::OnlyThisPhone(reason) => Outcome::OnlyThisPhone(reason),
            Verdict::Refused(reason) => Outcome::Failed(reason),
        }
    }

    /// Whether the next request will have a new token.
    fn drop_old_token(&self, now: SystemTime) -> bool {
        let mut token = self.token.lock().unwrap_or_else(PoisonError::into_inner);
        if token
            .as_ref()
            .is_some_and(|token| token.is_younger_than(RENEW_NOT_BEFORE, now))
        {
            return false;
        }
        *token = None;
        true
    }

    fn bearer(&self, now: SystemTime) -> Option<HeaderValue> {
        let mut token = self.token.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(token) = &*token
            && token.is_younger_than(RENEW_AFTER, now)
        {
            return Some(token.header.clone());
        }
        let issued = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
        let header = json!({"alg": "ES256", "kid": self.key_id});
        let claims = json!({"iss": self.team_id, "iat": issued});
        let token_text = sign(&header, &claims, |text| {
            let signature = self.key.sign(&SystemRandom::new(), text).ok()?;
            Some(signature.as_ref().to_vec())
        })?;
        let header = secret_header(format!("bearer {token_text}"))?;
        *token = Some(Token {
            header: header.clone(),
            issued: now,
        });
        Some(header)
    }
}

/// What an answer means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Accepted,
    /// The phone no longer has this token, since then if Apple says when.
    Dead(Option<SystemTime>),
    /// This server stops. Another one answers.
    GoingAway,
    /// Ours, not the phone's.
    OldToken,
    /// It says nothing about other phones.
    OnlyThisPhone(&'static str),
    Refused(&'static str),
}

/// Apple's reasons for which nothing can be done here and now. Only these are ever logged.
const REASONS: [&str; 20] = [
    "BadCertificateEnvironment",
    "BadExpirationDate",
    "BadPath",
    "BadPriority",
    "BadTopic",
    "DuplicateHeaders",
    "Forbidden",
    "IdleTimeout",
    "InternalServerError",
    "InvalidProviderToken",
    "InvalidPushType",
    "MethodNotAllowed",
    "MissingDeviceToken",
    "MissingProviderToken",
    "MissingTopic",
    "PayloadEmpty",
    "PayloadTooLarge",
    "ServiceUnavailable",
    "TooManyProviderTokenUpdates",
    "TopicDisallowed",
];

#[derive(Default, Deserialize)]
struct Refusal {
    #[serde(default)]
    reason: String,
    /// In milliseconds.
    timestamp: Option<u64>,
}

fn verdict(answer: &Answer) -> Verdict {
    if answer.status == StatusCode::OK {
        return Verdict::Accepted;
    }
    let refusal: Refusal = serde_json::from_slice(&answer.body).unwrap_or_default();
    match (answer.status.as_u16(), refusal.reason.as_str()) {
        (410, "Unregistered" | "ExpiredToken") => {
            let since = refusal.timestamp.map(Duration::from_millis);
            Verdict::Dead(since.and_then(|since| UNIX_EPOCH.checked_add(since)))
        }
        (400, "BadDeviceToken") => Verdict::Dead(None),
        (403, "ExpiredProviderToken") => Verdict::OldToken,
        (503, "Shutdown") => Verdict::GoingAway,
        // Not dead: with a wrong setting, every phone would lose its token.
        (400, "DeviceTokenNotForTopic") => Verdict::OnlyThisPhone(
            "DeviceTokenNotForTopic: it has another app, or RUSTERISK_APNS_APP_ID is wrong",
        ),
        // Apple counts these for each phone.
        (429, "TooManyRequests") => Verdict::OnlyThisPhone("TooManyRequests"),
        (_, reason) => Verdict::Refused(
            REASONS
                .into_iter()
                .find(|known| *known == reason)
                .unwrap_or("refused for an unknown reason"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use hyper::body::Bytes;

    use super::{
        super::{
            apple_settings,
            fake::{Fakes, apple_says},
        },
        *,
    };

    fn answer(status: u16, body: &str) -> Verdict {
        verdict(&Answer {
            connection: 1,
            status: StatusCode::from_u16(status).unwrap(),
            retry_after: None,
            body: Bytes::from(body.to_owned()),
        })
    }

    #[tokio::test]
    async fn our_token_is_renewed_in_time_and_not_too_often() {
        const MINUTE: Duration = Duration::from_secs(60);
        let fakes = Fakes::start().await;
        let settings = apple_settings(&fakes.settings).unwrap().unwrap();
        let timing = PushTiming::default();
        let apple = Apple::new(&settings, &Arc::new(fakes.network()), timing).unwrap();
        let now = SystemTime::now();
        // Each signature is another one, so a new token never looks like the last.
        let first = apple.bearer(now).unwrap();
        assert!(first.is_sensitive());
        assert_eq!(apple.bearer(now + 44 * MINUTE).unwrap(), first);
        let second = apple.bearer(now + 46 * MINUTE).unwrap();
        assert_ne!(second, first);
        // The clock was wrong, and is right now.
        let third = apple.bearer(now).unwrap();
        assert_ne!(third, second);
        assert!(!apple.drop_old_token(now + 19 * MINUTE));
        assert_eq!(apple.bearer(now).unwrap(), third);

        // Apple's clock and ours do not agree, and this token is old enough to try another.
        apple.token.lock().unwrap().as_mut().unwrap().issued = now - 21 * MINUTE;
        let host = fakes.host(PRODUCTION);
        host.next([apple_says(403, "ExpiredProviderToken")]);
        let target = PushTarget::parse("apns", &"a".repeat(64), "production").unwrap();
        let call = CallId::parse("5f0c1d1e-8a39-4b56-9d1c-0123456789ab").unwrap();
        let refused = apple.push(&target, &call, MINUTE).await;
        assert!(matches!(
            refused,
            Outcome::Again {
                after: Duration::ZERO,
                ..
            }
        ));
        assert_eq!(apple.push(&target, &call, MINUTE).await, Outcome::Delivered);
        let received = host.all();
        assert_ne!(
            received[0].header("authorization"),
            received[1].header("authorization")
        );
    }

    #[test]
    fn answers_are_understood() {
        let since = UNIX_EPOCH + Duration::from_millis(1_800_000_000_123);
        let dead = r#"{"reason":"Unregistered","timestamp":1800000000123}"#;
        for (status, body, expected) in [
            (200, "", Verdict::Accepted),
            (410, dead, Verdict::Dead(Some(since))),
            (410, r#"{"reason":"ExpiredToken"}"#, Verdict::Dead(None)),
            (400, r#"{"reason":"BadDeviceToken"}"#, Verdict::Dead(None)),
            (503, r#"{"reason":"Shutdown"}"#, Verdict::GoingAway),
            (
                403,
                r#"{"reason":"ExpiredProviderToken"}"#,
                Verdict::OldToken,
            ),
        ] {
            assert_eq!(answer(status, body), expected, "{status} {body}");
        }
        // Faults in the settings must not cost every phone its token.
        for (status, reason) in [
            (400, "BadTopic"),
            (400, "TopicDisallowed"),
            (403, "InvalidProviderToken"),
            (403, "BadCertificateEnvironment"),
            (500, "InternalServerError"),
            (503, "ServiceUnavailable"),
        ] {
            let body = json!({"reason": reason}).to_string();
            assert_eq!(answer(status, &body), Verdict::Refused(reason));
        }
        for (status, reason) in [(400, "DeviceTokenNotForTopic"), (429, "TooManyRequests")] {
            let body = json!({"reason": reason}).to_string();
            let verdict = answer(status, &body);
            assert!(matches!(verdict, Verdict::OnlyThisPhone(_)), "{verdict:?}");
        }
        // Nor may something between us and Apple.
        for (status, body) in [
            (410, ""),
            (410, "<html>gone</html>"),
            (410, r#"{"reason":7}"#),
            (400, r#"{"reason":"Unregistered"}"#),
            (307, ""),
            (204, ""),
            (400, r#"{"reason":"a secret\nforged line"}"#),
        ] {
            let unknown = Verdict::Refused("refused for an unknown reason");
            assert_eq!(answer(status, body), unknown, "{status} {body}");
        }
    }
}
