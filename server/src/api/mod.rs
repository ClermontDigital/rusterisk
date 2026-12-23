//! The HTTP API. The routes and their rules are listed in `docs/ARCHITECTURE.md`.

mod access;
mod admin;
pub mod client;
mod device;
mod error;
pub mod limit;

use std::{
    future::Future,
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{FromRequest, Request, rejection::JsonRejection},
    http::{Method, StatusCode},
    middleware::map_response,
};
use serde::{Serialize, de::DeserializeOwned};
use tokio::sync::{Semaphore, watch};
use tower_http::{limit::RequestBodyLimitLayer, timeout::TimeoutLayer};
use tracing::error;

use self::{
    access::{Access, Routes},
    client::TrustedProxies,
    error::ApiError,
    limit::{RateLimit, RefusalLimit},
};
use crate::{
    ami::Status,
    apply::Applier,
    db::{Db, NewDevice, Refusal},
    types::{DeviceUsername, SecretHash, SipDigest, SipPassword},
};

/// Every body this service accepts is a small JSON object.
const MAX_BODY_BYTES: usize = 16 * 1024;

pub struct Service {
    pub db: Db,
    pub applier: Applier,
    pub asterisk: watch::Receiver<Status>,
    pub admin_token: SecretHash,
    pub ws_url: Option<String>,
    pub pairing_code_life: Duration,
    pub pair_limit: RateLimit,
    pub refusal_limit: RefusalLimit,
    pub trusted_proxies: TrustedProxies,
    /// Room for requests at the same time. Pairing has its own, because anyone can fill it.
    pub requests: Semaphore,
    pub pairings: Semaphore,
}

type AppState = Arc<Service>;

pub fn router(service: Service, longest_request: Duration) -> Router {
    routes()
        .build(Arc::new(service))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::SERVICE_UNAVAILABLE,
            longest_request,
        ))
        .layer(map_response(error::shape_errors))
        .layer(map_response(error::protect))
}

fn routes() -> Routes {
    use Access::{Admin, Anyone, Device, PairingCode};
    Routes::default()
        .add(Anyone, Method::GET, "/healthz", healthz)
        .add(Admin, Method::GET, "/api/v1/status", admin::status)
        .add(Admin, Method::GET, "/api/v1/extensions", admin::list)
        .add(Admin, Method::POST, "/api/v1/extensions", admin::create)
        .add(
            Admin,
            Method::DELETE,
            "/api/v1/extensions/{number}",
            admin::delete,
        )
        .add(
            Admin,
            Method::PATCH,
            "/api/v1/extensions/{number}",
            admin::rename,
        )
        .add(
            Admin,
            Method::POST,
            "/api/v1/extensions/{number}/devices",
            admin::add_desk_phone,
        )
        .add(
            Admin,
            Method::POST,
            "/api/v1/extensions/{number}/pairing",
            admin::start_pairing,
        )
        .add(
            Admin,
            Method::DELETE,
            "/api/v1/devices/{username}",
            admin::revoke_device,
        )
        .add(PairingCode, Method::POST, "/api/v1/pair", device::pair)
        .add(
            Device,
            Method::PUT,
            "/api/v1/device/push",
            device::set_push_target,
        )
        .add(Device, Method::DELETE, "/api/v1/device", device::sign_out)
}

/// The answer to a change. Whoever removes a phone has to know if it may still ring.
#[derive(Serialize)]
struct Outcome {
    applied: bool,
}

impl Service {
    async fn tell_asterisk(&self) -> Json<Outcome> {
        let applied = self.applier.apply().await;
        Json(Outcome { applied })
    }

    /// Does not hold up the answer, and is done even if nobody waits for that.
    fn record_refusal(self: &Arc<Self>, refusal: Refusal, address: IpAddr) {
        let now = Instant::now();
        if !self.refusal_limit.is_worth_recording(refusal, address, now) {
            return;
        }
        let service = self.clone();
        tokio::spawn(async move {
            if let Err(error) = service.db.record_refusal(refusal, address).await {
                error!(%error, ?refusal, "a refusal is missing from the audit record");
            }
        });
    }
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

/// Says that this service is up. Asterisk being down is not a reason to restart it.
async fn healthz() -> Json<Health> {
    Json(Health { status: "ok" })
}

/// What a new phone needs to sign in. The password exists only here and in the answer.
struct NewCredentials {
    username: DeviceUsername,
    password: SipPassword,
    digest: SipDigest,
}

impl NewCredentials {
    fn generate() -> Self {
        let username = DeviceUsername::generate();
        let password = SipPassword::generate();
        let digest = SipDigest::new(&username, &password);
        Self {
            username,
            password,
            digest,
        }
    }
}

impl<'a> From<&'a NewCredentials> for NewDevice<'a> {
    fn from(new: &'a NewCredentials) -> Self {
        Self {
            username: &new.username,
            digest: &new.digest,
        }
    }
}

/// A JSON body, with refusals that do not repeat what the parser or the caller said.
struct Body<T>(T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        match Json::from_request(request, state).await {
            Ok(Json(body)) => Ok(Self(body)),
            Err(JsonRejection::JsonSyntaxError(_)) => Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_json",
                "The body is not valid JSON.",
            )),
            Err(JsonRejection::JsonDataError(_)) => Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "The body is missing a field, or a field has the wrong type.",
            )),
            Err(other) => Err(ApiError::from_status(other.status())),
        }
    }
}

/// Runs a change to its end even if the caller hangs up. Otherwise the database could be changed
/// without anyone telling Asterisk.
async fn to_the_end<T: Send + 'static>(
    change: impl Future<Output = Result<T, ApiError>> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::spawn(change)
        .await
        .unwrap_or(Err(ApiError::INTERNAL))
}

#[cfg(test)]
mod tests {
    use std::{net::SocketAddr, time::SystemTime};

    use axum::extract::ConnectInfo;
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
    use tempfile::TempDir;
    use tokio::time::{sleep, timeout};
    use tower::ServiceExt;

    use super::*;
    use crate::{
        ami::{BoxFuture, Control, ControlError, Module},
        apply::ApplyTiming,
        db::{Caller, NewMobile},
        generated::GeneratedFiles,
        types::{DeviceName, DisplayName, ExtensionNumber, PairingCode, Platform},
    };

    struct NoAsterisk(watch::Sender<Status>);

    impl Control for NoAsterisk {
        fn reload(&self, _: Module) -> BoxFuture<'_, Result<(), ControlError>> {
            Box::pin(async { Err(ControlError::Unreachable) })
        }

        fn status(&self) -> watch::Receiver<Status> {
            self.0.subscribe()
        }
    }

    /// A service with the admin token `admin` and one phone with the token `device`.
    pub async fn state() -> (TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        let number = ExtensionNumber::parse("101").unwrap();
        let desk = NewCredentials::generate();
        let phone = NewCredentials::generate();
        let code = SecretHash::of(PairingCode::generate().expose());
        let by = Caller::admin();
        db.create_extension(
            &by,
            &number,
            &DisplayName::parse("Reception").unwrap(),
            NewDevice::from(&desk),
        )
        .await
        .unwrap();
        let later = SystemTime::now() + Duration::from_secs(60);
        db.create_pairing_code(&by, &number, &code, later)
            .await
            .unwrap();
        db.pair(
            &by,
            &code,
            NewMobile {
                device: NewDevice::from(&phone),
                name: &DeviceName::parse("Phone").unwrap(),
                platform: Platform::Android,
                token_hash: &SecretHash::of("device"),
            },
        )
        .await
        .unwrap();

        let control = Arc::new(NoAsterisk(watch::channel(Status::Unreachable).0));
        let asterisk = control.status();
        let files = GeneratedFiles::new(dir.path().join("generated")).unwrap();
        let timing = ApplyTiming::default();
        let (applier, _) = Applier::start(db.clone(), files, "abab".into(), control, timing)
            .await
            .unwrap();
        let service = Service {
            db,
            applier,
            asterisk,
            admin_token: SecretHash::of("admin"),
            ws_url: Some("wss://pbx.example/ws".into()),
            pairing_code_life: Duration::from_secs(600),
            pair_limit: RateLimit::new(10),
            refusal_limit: RefusalLimit::new(60),
            trusted_proxies: TrustedProxies::default(),
            requests: Semaphore::new(64),
            pairings: Semaphore::new(16),
        };
        (dir, Arc::new(service))
    }

    /// When a connection closes, its request is dropped wherever it was. Here that is while the
    /// change waits for the database, which another program has locked.
    #[tokio::test]
    async fn a_change_goes_on_when_the_caller_hangs_up() {
        let new = r#"{"number":"102","name":"New"}"#;
        let phone = r#"{"code":"spare","device_name":"New","platform":"ios"}"#;
        let extension = "/api/v1/extensions/101";
        let devices = "/api/v1/extensions/101/devices";
        for (method, path, token, body, text, expected) in [
            (Method::POST, "/api/v1/extensions", "admin", new, "[102]", 1),
            (
                Method::PATCH,
                extension,
                "admin",
                r#"{"name":"New"}"#,
                "name=New",
                1,
            ),
            (Method::DELETE, extension, "admin", "", "[101]", 0),
            (Method::POST, devices, "admin", "", "extension=101", 3),
            (Method::POST, "/api/v1/pair", "", phone, "extension=101", 3),
            (
                Method::DELETE,
                "/api/v1/device",
                "device",
                "",
                "extension=101",
                1,
            ),
        ] {
            let (dir, state) = state().await;
            let number = ExtensionNumber::parse("101").unwrap();
            let later = SystemTime::now() + Duration::from_secs(60);
            state
                .db
                .create_pairing_code(&Caller::admin(), &number, &SecretHash::of("spare"), later)
                .await
                .unwrap();
            let directory = dir.path().join("generated/directory.conf");
            let changed = || {
                let directory = std::fs::read_to_string(&directory).unwrap();
                directory.matches(text).count() == expected
            };
            assert!(!changed(), "{method} {path}");

            let options = SqliteConnectOptions::new().filename(dir.path().join("test.db"));
            let mut other = options.connect().await.unwrap();
            sqlx::query("BEGIN IMMEDIATE")
                .execute(&mut other)
                .await
                .unwrap();
            let request = Request::builder()
                .method(method.clone())
                .uri(path)
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))))
                .body(axum::body::Body::from(body))
                .unwrap();
            let answer = routes().build(state).oneshot(request);
            let answer = timeout(Duration::from_millis(300), answer).await;
            assert!(answer.is_err(), "{method} {path} was answered: {answer:?}");
            sqlx::query("ROLLBACK").execute(&mut other).await.unwrap();

            timeout(Duration::from_secs(20), async {
                while !changed() {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{method} {path} was left undone"));
        }
    }
}
