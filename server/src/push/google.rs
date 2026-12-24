//! Google's push service, Firebase Cloud Messaging, through its HTTP v1 interface.
//!
//! <https://firebase.google.com/docs/reference/fcm/rest/v1/projects.messages>
//! <https://developers.google.com/identity/protocols/oauth2/service-account#httprest>

use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use aws_lc_rs::{
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use hyper::{
    Request, StatusCode,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue},
};
use serde::Deserialize;
use serde_json::json;
use tokio::{
    sync::Mutex,
    time::{Instant, timeout},
};

use super::{
    Outcome, PushTiming, RequestBody, Setting,
    connection::{Answer, Connection, Lost, Network},
    key_in_pem, read_file, secret_header, sign,
};
use crate::types::{CallId, PushTarget};

pub const TOKENS: &str = "oauth2.googleapis.com";
pub const MESSAGES: &str = "fcm.googleapis.com";

const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";

/// So that it does not run out on the way.
const RENEW_BEFORE_END: Duration = Duration::from_secs(5 * 60);

pub struct Google {
    key: RsaKeyPair,
    key_id: String,
    email: String,
    address: String,
    access: Mutex<Option<Access>>,
    tokens: Connection,
    messages: Connection,
    timing: PushTiming,
}

/// A short-lived token, which is what the key is exchanged for.
#[derive(Clone)]
struct Access {
    header: HeaderValue,
    fetched: Instant,
    good_until: Instant,
}

/// The parts of the file that are used. The addresses in it are not.
#[derive(Deserialize)]
struct ServiceAccount {
    r#type: String,
    project_id: String,
    private_key_id: String,
    private_key: String,
    client_email: String,
}

impl Google {
    pub fn new(
        file: &Setting<'_>,
        network: &Arc<Network>,
        timing: PushTiming,
    ) -> Result<Self, String> {
        let problem = |what| file.problem(what);
        // The parser's own message could repeat what is in the file.
        let account: ServiceAccount = serde_json::from_slice(&read_file(file)?)
            .map_err(|_| problem("is not a service account file from Google"))?;
        let is = |text: &str, longest, others: &[u8]| {
            (1..=longest).contains(&text.len())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || others.contains(&b))
        };
        if account.r#type != "service_account" {
            return Err(problem("is not a service account file from Google"));
        }
        // It becomes part of an address.
        if !is(&account.project_id, 100, b"-.:") || account.project_id.contains("..") {
            return Err(problem("has an invalid project_id"));
        }
        if !is(&account.private_key_id, 128, b"-_") {
            return Err(problem("has an invalid private_key_id"));
        }
        if !is(&account.client_email, 254, b"-_.@") {
            return Err(problem("has an invalid client_email"));
        }
        let key = key_in_pem(account.private_key.as_bytes())
            .and_then(|key| RsaKeyPair::from_pkcs8(&key).ok())
            .ok_or_else(|| problem("has an invalid private_key"))?;
        Ok(Self {
            key,
            key_id: account.private_key_id,
            email: account.client_email,
            address: format!(
                "https://{MESSAGES}/v1/projects/{}/messages:send",
                account.project_id
            ),
            access: Mutex::default(),
            tokens: Connection::new(TOKENS, network.clone()),
            messages: Connection::new(MESSAGES, network.clone()),
            timing,
        })
    }

    /// Finds out if Google accepts the key, before the first call depends on it.
    pub(super) async fn check(&self) -> Outcome {
        match self.access(self.timing.google_answer).await {
            Ok(_) => Outcome::Delivered,
            Err(outcome) => outcome,
        }
    }

    /// `left` is for how long the push is any use.
    pub(super) async fn push(&self, target: &PushTarget, call: &CallId, left: Duration) -> Outcome {
        let end = Instant::now() + left;
        let access = match self.access(self.timing.google_answer.min(left)).await {
            Ok(access) => access,
            Err(outcome) => return outcome,
        };
        let left = end.saturating_duration_since(Instant::now());
        let message = json!({"message": {
            "token": target.token(),
            "data": {"call_id": call.expose()},
            "android": {"priority": "HIGH", "ttl": format!("{}s", left.as_secs())},
        }});
        let request = Request::post(&self.address)
            .header(AUTHORIZATION, access.header.clone())
            .header(CONTENT_TYPE, "application/json")
            .body(message.to_string().into());
        let Ok(request) = request else {
            return Outcome::Failed("cannot make the request");
        };
        let started = Instant::now();
        let sent = self
            .messages
            .send(request, self.timing.google_answer.min(left));
        match sent.await {
            Ok(answer) => match verdict(&answer) {
                Verdict::Accepted => Outcome::Delivered,
                Verdict::Dead => Outcome::Dead(None),
                Verdict::Busy(wait) => Outcome::Again {
                    after: wait.max(self.pause_since(started)),
                    problem: "UNAVAILABLE",
                },
                Verdict::Unauthorized => self.renew_access(&access).await,
                Verdict::OnlyThisPhone(reason) => Outcome::OnlyThisPhone(reason),
                Verdict::Refused(reason) => Outcome::Failed(reason),
            },
            Err(Lost::NotSent) => self.unreachable(),
            Err(Lost::NoAnswer) => Outcome::Again {
                after: self.pause_since(started),
                problem: "did not answer",
            },
        }
    }

    /// What is left of the time that Google wants between two attempts. The wait for an answer is
    /// part of it: with both in full, a silent Google would be asked once and never again.
    fn pause_since(&self, started: Instant) -> Duration {
        self.timing.google_again.saturating_sub(started.elapsed())
    }

    fn unreachable(&self) -> Outcome {
        Outcome::Again {
            after: self.timing.reconnect,
            problem: "cannot be reached",
        }
    }

    #[cfg(test)]
    pub(super) async fn forget_access(&self) {
        *self.access.lock().await = None;
    }

    /// One that was good a while ago can be replaced. A new one that is refused cannot.
    async fn renew_access(&self, refused: &Access) -> Outcome {
        let mut access = self.access.lock().await;
        if access
            .as_ref()
            .is_some_and(|access| access.fetched == refused.fetched)
        {
            *access = None;
        }
        if refused.fetched.elapsed() < self.timing.google_again {
            return Outcome::Failed("UNAUTHENTICATED");
        }
        Outcome::Again {
            after: Duration::ZERO,
            problem: "UNAUTHENTICATED",
        }
    }

    /// The limit is also for the wait behind others who are asking.
    async fn access(&self, limit: Duration) -> Result<Access, Outcome> {
        let started = Instant::now();
        // Held while asking, so that a call to ten phones asks once.
        let mut access = timeout(limit, self.access.lock())
            .await
            .map_err(|_| self.unreachable())?;
        if let Some(access) = &*access
            && Instant::now() < access.good_until
        {
            return Ok(access.clone());
        }
        // Not cut short from here: then a connection that is dead would be used again.
        let left = limit.saturating_sub(started.elapsed());
        let new = self.fetch_access(left).await?;
        *access = Some(new.clone());
        Ok(new)
    }

    async fn fetch_access(&self, limit: Duration) -> Result<Access, Outcome> {
        let failed = Outcome::Failed("cannot sign the request");
        let request = self.token_request(SystemTime::now()).ok_or(failed)?;
        let started = Instant::now();
        let answer = match self.tokens.send(request, limit).await {
            Ok(answer) => answer,
            // No push has been sent yet, so there is no reason to wait long.
            Err(_) => return Err(self.unreachable()),
        };
        if answer.status.is_server_error() {
            return Err(Outcome::Again {
                after: self.pause_since(started),
                problem: "gives no access token now",
            });
        }
        if answer.status != StatusCode::OK {
            return Err(Outcome::Failed(
                "does not accept the service account, or the clock of this machine is wrong",
            ));
        }
        let unusable = Outcome::Failed("sent an access token that cannot be used");
        let granted: Granted = serde_json::from_slice(&answer.body).map_err(|_| unusable)?;
        let header = secret_header(format!("Bearer {}", granted.access_token));
        let life = Duration::from_secs(granted.expires_in.min(3600));
        let now = Instant::now();
        Ok(Access {
            header: header.ok_or(unusable)?,
            fetched: now,
            good_until: now + life.saturating_sub(RENEW_BEFORE_END),
        })
    }

    fn token_request(&self, now: SystemTime) -> Option<Request<RequestBody>> {
        let issued = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
        let header = json!({"alg": "RS256", "typ": "JWT", "kid": self.key_id});
        let claims = json!({
            "iss": self.email,
            "scope": SCOPE,
            "aud": format!("https://{TOKENS}/token"),
            "iat": issued,
            "exp": issued + 3600,
        });
        let assertion = sign(&header, &claims, |text| {
            let mut signature = vec![0; self.key.public_modulus_len()];
            let random = SystemRandom::new();
            self.key
                .sign(&RSA_PKCS1_SHA256, &random, text, &mut signature)
                .ok()?;
            Some(signature)
        })?;
        let grant = "urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer";
        Request::post(format!("https://{TOKENS}/token"))
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(format!("grant_type={grant}&assertion={assertion}").into())
            .ok()
    }
}

#[derive(Deserialize)]
struct Granted {
    access_token: String,
    expires_in: u64,
}

/// What an answer means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Accepted,
    Dead,
    /// Worth trying again, but not sooner than this.
    Busy(Duration),
    Unauthorized,
    /// It says nothing about other phones.
    OnlyThisPhone(&'static str),
    Refused(&'static str),
}

#[derive(Default, Deserialize)]
struct Refusal {
    #[serde(default)]
    error: RefusalDetails,
}

#[derive(Default, Deserialize)]
struct RefusalDetails {
    #[serde(default)]
    details: Vec<Detail>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Detail {
    #[serde(rename = "@type")]
    kind: String,
    error_code: String,
    field_violations: Vec<Violation>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Violation {
    field: String,
}

fn verdict(answer: &Answer) -> Verdict {
    let status = answer.status.as_u16();
    if status == 200 {
        return Verdict::Accepted;
    }
    let refusal: Refusal = serde_json::from_slice(&answer.body).unwrap_or_default();
    let details = &refusal.error.details;
    let code = details
        .iter()
        .find(|detail| detail.kind == "type.googleapis.com/google.firebase.fcm.v1.FcmError")
        .map_or("", |detail| detail.error_code.as_str());
    // The same code stands for a message that is wrong in itself, which is not the phone's fault.
    let only_the_token = details
        .iter()
        .flat_map(|detail| &detail.field_violations)
        .all(|violation| violation.field == "message.token");
    match (status, code) {
        (404, "UNREGISTERED") => Verdict::Dead,
        (400, "INVALID_ARGUMENT") if only_the_token => Verdict::Dead,
        (400, "INVALID_ARGUMENT") => Verdict::Refused("INVALID_ARGUMENT"),
        // Only for tokens from iPhones and browsers, which the app never sends here.
        (401, "THIRD_PARTY_AUTH_ERROR") => Verdict::OnlyThisPhone("THIRD_PARTY_AUTH_ERROR"),
        (403, "THIRD_PARTY_PERMISSION_DENIED") => {
            Verdict::OnlyThisPhone("THIRD_PARTY_PERMISSION_DENIED")
        }
        (401, _) => Verdict::Unauthorized,
        // Not dead: with a key for another project, every phone would lose its token.
        (403, "SENDER_ID_MISMATCH") => Verdict::OnlyThisPhone(
            "SENDER_ID_MISMATCH: its app belongs to another project than RUSTERISK_FCM_KEY_FILE",
        ),
        (403, _) => Verdict::Refused("the service account may not send messages"),
        // To be left alone for a minute at least, which is too long for a call.
        (429, _) => Verdict::Refused("QUOTA_EXCEEDED"),
        (500 | 503, _) => match answer.retry_after.as_deref().map(str::parse) {
            None => Verdict::Busy(Duration::ZERO),
            Some(Ok(seconds)) => Verdict::Busy(Duration::from_secs(seconds)),
            // A date, and Google does not send those for less than a call takes.
            Some(Err(_)) => Verdict::Refused("UNAVAILABLE"),
        },
        _ => Verdict::Refused("refused for an unknown reason"),
    }
}

#[cfg(test)]
mod tests {
    use hyper::body::Bytes;

    use super::*;

    fn answer(status: u16, retry_after: Option<&str>, body: &str) -> Verdict {
        verdict(&Answer {
            connection: 1,
            status: StatusCode::from_u16(status).unwrap(),
            retry_after: retry_after.map(str::to_owned),
            body: Bytes::from(body.to_owned()),
        })
    }

    fn fcm(code: &str, field: Option<&str>) -> String {
        let mut details = vec![json!({
            "@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError",
            "errorCode": code,
        })];
        if let Some(field) = field {
            details.push(json!({
                "@type": "type.googleapis.com/google.rpc.BadRequest",
                "fieldViolations": [{"field": field, "description": "Invalid value"}],
            }));
        }
        json!({"error": {"code": 400, "message": "m", "status": "S", "details": details}})
            .to_string()
    }

    #[test]
    fn answers_are_understood() {
        let busy = |seconds| Verdict::Busy(Duration::from_secs(seconds));
        for (status, retry_after, body, expected) in [
            (200, None, "{}".to_owned(), Verdict::Accepted),
            (404, None, fcm("UNREGISTERED", None), Verdict::Dead),
            (400, None, fcm("INVALID_ARGUMENT", None), Verdict::Dead),
            (
                400,
                None,
                fcm("INVALID_ARGUMENT", Some("message.token")),
                Verdict::Dead,
            ),
            (503, None, fcm("UNAVAILABLE", None), busy(0)),
            (500, Some("12"), String::new(), busy(12)),
            (401, None, "{}".to_owned(), Verdict::Unauthorized),
        ] {
            assert_eq!(answer(status, retry_after, &body), expected, "{body}");
        }
        // Faults in the settings or on the way must not cost a phone its token.
        for (status, retry_after, body) in [
            (404, None, String::new()),
            (404, None, r#"{"error":{"status":"NOT_FOUND"}}"#.to_owned()),
            (400, None, String::new()),
            (400, None, fcm("INVALID_ARGUMENT", Some("message.data"))),
            (400, None, fcm("UNREGISTERED", None)),
            (403, None, String::new()),
            (410, None, String::new()),
            (429, Some("60"), fcm("QUOTA_EXCEEDED", None)),
            (503, Some("Wed, 21 Oct 2026 07:28:00 GMT"), String::new()),
            (302, None, String::new()),
        ] {
            let verdict = answer(status, retry_after, &body);
            assert!(matches!(verdict, Verdict::Refused(_)), "{status} {body}");
        }
        for (status, code) in [
            (401, "THIRD_PARTY_AUTH_ERROR"),
            (403, "THIRD_PARTY_PERMISSION_DENIED"),
            (403, "SENDER_ID_MISMATCH"),
        ] {
            let verdict = answer(status, None, &fcm(code, None));
            assert!(matches!(verdict, Verdict::OnlyThisPhone(_)), "{verdict:?}");
        }
    }

    #[test]
    fn google_is_given_the_time_it_asks_for() {
        let asked_for = Duration::from_secs(10);
        let timing = PushTiming::default();
        assert!(timing.google_again >= asked_for);
        assert!(timing.google_answer >= asked_for);
        // And the second attempt gets as much, after a first one without an answer.
        let first = timing.google_answer.max(timing.google_again);
        assert!(first + timing.google_answer <= timing.useful);
    }
}
