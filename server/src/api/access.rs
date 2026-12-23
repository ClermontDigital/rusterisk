//! Who may call what.
//!
//! A route can only be added together with a rule. The guard looks the rule up again for every
//! request and refuses a route that has none, so a route added some other way stays closed.

use std::{collections::HashMap, net::SocketAddr, sync::Arc, time::Instant};

use axum::{
    Router,
    extract::{ConnectInfo, FromRequestParts, MatchedPath, Request, State},
    handler::Handler,
    http::{HeaderMap, Method, header::AUTHORIZATION, request::Parts},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use tokio::sync::SemaphorePermit;
use tracing::{error, info};

use super::{AppState, error::ApiError};
use crate::{
    db::{Caller, Refusal, Who},
    types::{DeviceUsername, SecretHash},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Anyone,
    /// Anyone, a few times a minute. The handler checks the code.
    PairingCode,
    Admin,
    Device,
}

type Rules = HashMap<(Method, &'static str), Access>;

#[derive(Default)]
pub struct Routes {
    router: Router<AppState>,
    rules: Rules,
}

impl Routes {
    pub fn add<H, T>(
        mut self,
        access: Access,
        method: Method,
        path: &'static str,
        handler: H,
    ) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        let filter = MethodFilter::try_from(method.clone()).expect("a method axum can route");
        self.router = self.router.route(path, on(filter, handler));
        self.rules.insert((method, path), access);
        self
    }

    pub fn build(self, state: AppState) -> Router {
        let guard = Guard {
            state: state.clone(),
            rules: Arc::new(self.rules),
        };
        self.router
            .route_layer(from_fn_with_state(guard, check))
            .fallback(async || ApiError::NOT_FOUND)
            .method_not_allowed_fallback(async || ApiError::METHOD_NOT_ALLOWED)
            .with_state(state)
    }
}

#[derive(Clone)]
struct Guard {
    state: AppState,
    rules: Arc<Rules>,
}

impl Guard {
    fn rule(&self, method: &Method, path: Option<&MatchedPath>) -> Option<Access> {
        // Routes for GET answer HEAD as well.
        let method = if method == Method::HEAD {
            Method::GET
        } else {
            method.clone()
        };
        // The keys hold static paths, so look through them instead of making one.
        let path = path?.as_str();
        self.rules
            .iter()
            .find(|((m, p), _)| *m == method && *p == path)
            .map(|(_, access)| *access)
    }
}

async fn check(State(guard): State<Guard>, mut request: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = request.method().clone();
    let path = request.extensions().get::<MatchedPath>().cloned();
    let access = guard.rule(&method, path.as_ref());
    let response = match admit(&guard.state, access, &mut request).await {
        Ok(_room) => next.run(request).await,
        Err(refusal) => refusal.into_response(),
    };
    // The route as written, because the real path may hold what someone typed by mistake.
    let route = path.as_ref().map_or("", MatchedPath::as_str);
    if route != "/healthz" {
        let status = response.status().as_u16();
        let ms = started.elapsed().as_millis();
        info!(%method, route, status, ms, "request");
    }
    response
}

/// Lets a request in, or not. What it returns is held until the request is answered.
async fn admit<'a>(
    state: &'a AppState,
    access: Option<Access>,
    request: &mut Request,
) -> Result<Option<SemaphorePermit<'a>>, ApiError> {
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
    let ConnectInfo(peer) = peer.ok_or(ApiError::INTERNAL)?;
    let address = state.trusted_proxies.client(peer.ip(), request.headers());
    let (who, room) = match access {
        None => {
            error!("refused a route that has no access rule");
            return Err(ApiError::NO_RULE);
        }
        Some(Access::Anyone) => return Ok(None),
        Some(Access::PairingCode) => {
            state
                .pair_limit
                .check(address, Instant::now())
                .map_err(ApiError::too_many_attempts)?;
            (Who::PairingCode, &state.pairings)
        }
        Some(Access::Admin) => {
            let presented = bearer(request.headers()).ok_or(ApiError::UNAUTHORIZED)?;
            if !presented.matches(&state.admin_token) {
                state.record_refusal(Refusal::AdminSignIn, address);
                return Err(ApiError::UNAUTHORIZED);
            }
            (Who::Admin, &state.requests)
        }
        Some(Access::Device) => {
            let presented = bearer(request.headers()).ok_or(ApiError::UNAUTHORIZED)?;
            // The database compares hashes, so timing says nothing useful about a token.
            let device = state.db.device_with_token(&presented).await?;
            let Some(device) = device else {
                state.record_refusal(Refusal::DeviceSignIn, address);
                return Err(ApiError::UNAUTHORIZED);
            };
            (Who::Device(device), &state.requests)
        }
    };
    request.extensions_mut().insert(Caller { who, address });
    // Only after the check, so that strangers cannot keep the admin out.
    let room = room.acquire().await.map_err(|_| ApiError::INTERNAL)?;
    Ok(Some(room))
}

/// Hashed straight away, so that the token itself is not passed around.
fn bearer(headers: &HeaderMap) -> Option<SecretHash> {
    let (scheme, token) = headers.get(AUTHORIZATION)?.to_str().ok()?.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| SecretHash::of(token.trim()))
}

impl<S: Sync> FromRequestParts<S> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        // Only missing if the route is open to anyone.
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or(ApiError::INTERNAL)
    }
}

/// The device whose token came with the request. Device handlers act on this and nothing else.
pub struct SignedIn(pub DeviceUsername);

impl<S: Sync> FromRequestParts<S> for SignedIn {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        match Caller::from_request_parts(parts, state).await?.who {
            Who::Device(username) => Ok(Self(username)),
            // Only if a route that needs a device was given another rule.
            _ => Err(ApiError::INTERNAL),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use axum::{
        body::{Body, to_bytes},
        http::StatusCode,
        routing::get,
    };
    use tower::ServiceExt;

    use super::*;
    use crate::api::{routes, tests::state};

    async fn status(router: &Router, method: Method, path: &str, token: &str) -> (u16, String) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))))
            .body(Body::empty())
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    /// The test that fails when a route has no rule: it is closed, even to the admin.
    #[tokio::test]
    async fn a_route_without_a_rule_is_refused() {
        let (_dir, state) = state().await;
        let mut routes = Routes::default().add(Access::Admin, Method::GET, "/ruled", async || "in");
        routes.router = routes.router.route("/forgotten", get(async || "in"));
        // A rule for one method says nothing about another.
        routes.router = routes
            .router
            .route("/ruled", axum::routing::post(async || "in"));
        let router = routes.build(state);

        assert_eq!(
            status(&router, Method::GET, "/ruled", "admin").await,
            (200, "in".into())
        );
        for (method, path) in [
            (Method::GET, "/forgotten"),
            (Method::HEAD, "/forgotten"),
            (Method::POST, "/ruled"),
        ] {
            let (code, body) = status(&router, method.clone(), path, "admin").await;
            assert_eq!(code, StatusCode::FORBIDDEN, "{method} {path}");
            assert_ne!(body, "in");
        }
    }

    /// The routes and their rules are exactly those in the contract.
    #[tokio::test]
    async fn rules_match_the_contract() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/ARCHITECTURE.md");
        let contract = std::fs::read_to_string(path).unwrap();
        let documented: BTreeSet<(String, String)> = contract
            .lines()
            .filter_map(|line| {
                let mut cells = line.strip_prefix("| `")?.split(" | ");
                let route = cells.next()?.strip_suffix('`')?;
                let who = cells.next()?;
                route.contains(" /").then(|| (route.into(), who.into()))
            })
            .collect();
        let built: BTreeSet<(String, String)> = routes()
            .rules
            .iter()
            .map(|((method, path), access)| {
                let who = match access {
                    Access::Anyone => "anyone",
                    Access::PairingCode => "anyone holding a code, rate limited",
                    Access::Admin => "admin",
                    Access::Device => "device",
                };
                (format!("{method} {path}"), who.into())
            })
            .collect();
        assert!(!documented.is_empty());
        assert_eq!(built, documented);
    }

    /// Every closed route, asked with no token, a wrong one, and the other kind.
    #[tokio::test]
    async fn closed_routes_are_closed() {
        let (_dir, state) = state().await;
        let rules = routes().rules;
        let router = routes().build(state);
        for ((method, path), access) in rules {
            let wrong = match access {
                Access::Anyone | Access::PairingCode => continue,
                Access::Admin => ["", "wrong", "device"],
                Access::Device => ["", "wrong", "admin"],
            };
            let path = path
                .replace("{number}", "101")
                .replace("{username}", "d0011223344556677");
            for token in wrong {
                let (code, _) = status(&router, method.clone(), &path, token).await;
                assert_eq!(code, 401, "{method} {path} with {token:?}");
            }
        }
    }

    #[test]
    fn bearer_tokens() {
        let read = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(AUTHORIZATION, value.parse().unwrap());
            bearer(&headers).is_some_and(|hash| hash.matches(&SecretHash::of("abc")))
        };
        assert!(read("Bearer abc"));
        assert!(read("bearer abc"));
        assert!(!read("Bearer abcd"));
        assert!(!read("Basic abc"));
        assert!(!read("abc"));
        assert!(bearer(&HeaderMap::new()).is_none());
    }
}
