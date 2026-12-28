//! Who may call what.
//!
//! A route can only be added together with a rule. The guard looks the rule up again for every
//! request and refuses a route that has none, so a route added some other way stays closed.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::Arc,
    time::{Instant, SystemTime},
};

use axum::{
    Router,
    body::Bytes,
    extract::{FromRequest, FromRequestParts, MatchedPath, Request, State},
    handler::Handler,
    http::{HeaderMap, Method, header::AUTHORIZATION, request::Parts},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use tokio::sync::SemaphorePermit;
use tracing::{error, warn};

use super::{
    AppState, cookie,
    door::{Client, Noted},
    error::ApiError,
    limit::{Counted, network},
};
use crate::{
    db::{Asking, Caller, ConnectionId, Refusal, SECRET_MARK, Session, Who},
    types::{DeviceId, SecretHash},
};

/// Marks a request that a page sends by itself, which does not keep a session going.
const BACKGROUND: &str = "x-rusterisk-background";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Anyone,
    /// A command of this program. For everybody else there is no such route.
    Own,
    /// Anyone, a few times a minute. The handler checks the code.
    PairingCode,
    /// The same, with a setup code.
    SetupCode,
    /// Anyone who may still try. The handler checks the password.
    SignIn,
    Admin,
    /// An admin, if the site lets administrators play the messages of others.
    AdminIfAllowed,
    /// An admin who proves it again. The handler takes `Confirmed`, which checks that, or `Asked`,
    /// whose changes cannot be saved without it.
    Confirmed,
    /// An admin, who proves it again if somebody can call people outside after that. The handler
    /// takes `AskedIfNeeded`.
    ConfirmedIfOutside,
    Device,
    /// Anyone with the key from a link in a mail, a few times a minute. The handler takes
    /// `LinkHash`, and checks that.
    MailLink,
    /// An admin, or the connection of another system that has the right `people`. For such a
    /// connection there are only its own extensions, and the database sees to that.
    AdminOrPeople,
    /// The same for what lets somebody in. An admin proves it again if somebody can call people
    /// outside after that, and the handler takes `AskedIfNeeded`. A connection has nothing to
    /// prove again: an admin has confirmed it, and each extension that it was given.
    ConfirmedIfOutsideOrPeople,
    /// Only such a connection.
    People,
    /// Only such a connection that also has the right `messages`.
    Messages,
}

impl Access {
    /// Whether an admin gets in, with a session or with the token of the beginning.
    fn is_for_admins(self) -> bool {
        matches!(
            self,
            Self::Admin
                | Self::AdminIfAllowed
                | Self::Confirmed
                | Self::ConfirmedIfOutside
                | Self::AdminOrPeople
                | Self::ConfirmedIfOutsideOrPeople
        )
    }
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

async fn check(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    let path = request.extensions().get::<MatchedPath>().cloned();
    let access = guard.rule(request.method(), path.as_ref());
    let noted = request.extensions().get::<Noted>().cloned();
    let noted = noted.unwrap_or_default();
    if let Some(path) = path {
        noted.route(path);
    }
    match admit(&guard.state, access, request).await {
        Ok((request, _held)) => {
            if is_signed(&request) {
                noted.is_signed();
            }
            next.run(request).await
        }
        Err(refusal) => refusal.into_response(),
    }
}

/// Whether it came with a session or a token that works.
fn is_signed(request: &Request) -> bool {
    let caller = request.extensions().get::<Caller>();
    caller.is_some_and(|caller| {
        matches!(
            caller.who,
            Who::Account(_) | Who::AdminToken | Who::Device(_) | Who::Connection(_)
        )
    })
}

/// What a request takes up for as long as it takes to answer: one of those of its address, one of
/// those of its connection if another system sends it, and a place in a room.
type Held<'a> = (
    Option<Counted<IpAddr>>,
    Option<Counted<u32>>,
    Option<SemaphorePermit<'a>>,
);

/// Lets a request in once all of it has arrived, or not.
async fn admit(
    state: &AppState,
    access: Option<Access>,
    mut request: Request,
) -> Result<(Request, Held<'_>), ApiError> {
    let client = request.extensions().get::<Client>();
    let Client { address, is_own } = *client.ok_or(ApiError::INTERNAL)?;
    let token = bearer(request.headers());
    let token = token.map(|hash| Presented {
        hash,
        of_connection: is_of_connection(request.headers()),
    });
    let checks_people = matches!(
        access,
        Some(Access::SetupCode | Access::SignIn | Access::Confirmed)
    );
    if checks_people && state.sign_in.checks.is_none() {
        return Err(ApiError::SIGN_IN_OFF);
    }
    refuse_other_sites(state, access, token.is_some(), &request)?;
    let Some(access) = access else {
        error!("refused a route that has no access rule");
        return Err(ApiError::NO_RULE);
    };
    // Whoever is asking, finding that out is work for the database. The commands of this program
    // come from no address.
    let counted = state.at_once.one_more(network(address));
    if counted.is_none() && !is_own {
        return Err(ApiError::TOO_MANY_AT_ONCE);
    }
    let room = match access {
        Access::Own if !is_own => return Err(ApiError::NOT_FOUND),
        Access::Own | Access::Anyone => return Ok((request, (counted, None, None))),
        Access::PairingCode => Some(&state.pairings),
        // They wait for a place where it matters, which is when a password is hashed.
        Access::SetupCode | Access::SignIn => None,
        Access::Admin
        | Access::AdminIfAllowed
        | Access::Confirmed
        | Access::ConfirmedIfOutside
        | Access::AdminOrPeople
        | Access::ConfirmedIfOutsideOrPeople => Some(&state.requests),
        Access::People | Access::Messages => Some(&state.others),
        Access::Device => Some(&state.phones),
        Access::MailLink => Some(&state.links),
    };
    let used = !request.headers().contains_key(BACKGROUND);
    // Before anything is received, so that strangers cannot take the room of others.
    identify(state, access, token.as_ref(), address, used, &mut request).await?;
    // Other systems have a room of their own, so that none of them keeps the administrators out,
    // and each can ask only so often.
    let caller = request.extensions().get::<Caller>();
    let (own, room) = match caller.and_then(|caller| caller.who.connection()) {
        Some(connection) => {
            let counted = count(state, connection, access).await?;
            // What reads leaves no entry, and a ticket and a new person have limits of their own.
            let changes = [Method::PUT, Method::PATCH, Method::DELETE];
            if let Some(caller) = caller.filter(|_| changes.contains(request.method())) {
                state.counts_for_the_day(caller, access == Access::Messages);
            }
            (Some(counted), Some(&state.others))
        }
        None => (None, room),
    };
    // A slow sender takes no room.
    receive_body(state, address, &mut request).await?;
    let Some(room) = room else {
        return Ok((request, (counted, own, None)));
    };
    let room = room.acquire().await.map_err(|_| ApiError::INTERNAL)?;
    // And again, because that can take half a minute. A session can have ended since, and many
    // guesses can have come this far together, of which the first have failed.
    identify(state, access, token.as_ref(), address, false, &mut request).await?;
    Ok((request, (counted, own, Some(room))))
}

/// What came as a token, hashed, and whether it looks like the secret of a connection.
struct Presented {
    hash: SecretHash,
    of_connection: bool,
}

/// Counts a request of the connection of another system, and writes down once a minute that it
/// was used. What it asks about messages is counted apart, so that people who listen cannot keep
/// the pages of others from getting a ticket.
async fn count(
    state: &AppState,
    connection: ConnectionId,
    access: Access,
) -> Result<Counted<u32>, ApiError> {
    let now = Instant::now();
    // Each rule is named, so that a new one for connections is not counted here unseen.
    let (at_once, requests) = match access {
        Access::Messages => (&state.messages_at_once, &state.message_requests),
        Access::People
        | Access::AdminOrPeople
        | Access::ConfirmedIfOutsideOrPeople
        | Access::Anyone
        | Access::Own
        | Access::PairingCode
        | Access::SetupCode
        | Access::SignIn
        | Access::MailLink
        | Access::Admin
        | Access::AdminIfAllowed
        | Access::Confirmed
        | Access::ConfirmedIfOutside
        | Access::Device => (&state.connections_at_once, &state.connection_requests),
    };
    let at_once = at_once.one_more(connection.0);
    let at_once = at_once.ok_or(ApiError::TOO_MANY_AT_ONCE)?;
    let taken = requests.take(&connection.0, now);
    taken.map_err(ApiError::too_many_requests)?;
    if !state.connections_used.has(&connection.0, now) {
        state.connections_used.remember(connection.0, now);
        let used = state.db.connection_used(connection, SystemTime::now());
        if let Err(error) = used.await {
            warn!(%error, "could not write down that a connection was used");
        }
    }
    Ok(at_once)
}

/// The connection of another system whose secret this is, if it comes from where it should and
/// may do what the route is for.
async fn connection(
    state: &AppState,
    presented: Option<&SecretHash>,
    address: IpAddr,
    access: Access,
) -> Result<Who, ApiError> {
    let presented = presented.ok_or(ApiError::UNAUTHORIZED)?;
    // The database compares hashes, so timing says nothing useful about a secret.
    let found = state
        .db
        .connection_with_secret(presented, SystemTime::now());
    let Some(found) = found.await? else {
        state.record_refusal(Refusal::ConnectionSignIn, address);
        return Err(ApiError::UNAUTHORIZED);
    };
    let networks = &found.networks;
    // Messages are never to be had with the secret alone, whatever the data says.
    let from_anywhere = networks.is_empty() && access != Access::Messages;
    if !from_anywhere && !networks.iter().any(|network| network.contains(address)) {
        // One that comes from somewhere else hears no more than one that is wrong. The record
        // says whose secret it was: that is how one shows that somebody else has.
        match networks.is_empty() {
            true => state.record_refusal(Refusal::ConnectionSignIn, address),
            false => state.secret_from_elsewhere(found.id, found.name, address),
        }
        return Err(ApiError::UNAUTHORIZED);
    }
    let rights = found.rights;
    if !rights.people || (access == Access::Messages && !rights.messages) {
        return Err(ApiError::NO_RIGHT);
    }
    Ok(Who::Connection(Asking {
        id: found.id,
        name: found.name,
        secret: presented.clone(),
        hears_messages: rights.messages,
    }))
}

/// Finds out who is asking and puts that with the request, or refuses. `used` says whether this
/// keeps a session going.
async fn identify(
    state: &AppState,
    access: Access,
    token: Option<&Presented>,
    address: IpAddr,
    used: bool,
    request: &mut Request,
) -> Result<(), ApiError> {
    let mut signed_in: Option<Session> = None;
    // Each rule is named, so that a new one cannot get in here unseen.
    let of_connection = match access {
        Access::People | Access::Messages => true,
        Access::AdminOrPeople | Access::ConfirmedIfOutsideOrPeople => {
            token.is_some_and(|token| token.of_connection)
        }
        Access::Anyone
        | Access::Own
        | Access::PairingCode
        | Access::SetupCode
        | Access::SignIn
        | Access::Admin
        | Access::AdminIfAllowed
        | Access::Confirmed
        | Access::ConfirmedIfOutside
        | Access::Device
        | Access::MailLink => false,
    };
    let token = token.map(|token| &token.hash);
    let who = match (access, token) {
        (_, presented) if of_connection => {
            // The API is not for pages, and nobody should have to guess which of the two counts.
            // A cookie alone is no secret, and gets what nobody gets who has none.
            let has_cookie = cookie::read(request.headers(), cookie::SESSION).is_some();
            if presented.is_some() && has_cookie {
                return Err(ApiError::SECRET_AND_COOKIE);
            }
            connection(state, presented, address, access).await?
        }
        (Access::PairingCode, _) => {
            let checked = state.pair_limit.check(address, Instant::now());
            checked.map_err(ApiError::too_many_attempts)?;
            Who::PairingCode
        }
        (Access::Anyone | Access::Own | Access::SetupCode | Access::SignIn, _) => Who::Unknown,
        (access, Some(presented)) if access.is_for_admins() => {
            let right = &state.sign_in.admin_token;
            let is_right = right.as_ref().is_some_and(|right| presented.matches(right));
            // Asked every time, because the token ends with the first account.
            let has_accounts = state.db.has_accounts().await?;
            if !is_right || has_accounts {
                state.record_refusal(Refusal::AdminSignIn, address);
                return Err(if has_accounts {
                    ApiError::ADMIN_TOKEN_ENDED
                } else {
                    ApiError::UNAUTHORIZED
                });
            }
            Who::AdminToken
        }
        (
            Access::Admin
            | Access::AdminIfAllowed
            | Access::Confirmed
            | Access::ConfirmedIfOutside
            | Access::AdminOrPeople
            | Access::ConfirmedIfOutsideOrPeople
            | Access::People
            | Access::Messages,
            _,
        ) => {
            let id = cookie::read(request.headers(), cookie::SESSION);
            let id = id.ok_or(ApiError::UNAUTHORIZED)?;
            let session = state.db.session(&id, used).await?;
            let session = session.ok_or(ApiError::UNAUTHORIZED)?;
            let who = Who::Account(session.name.clone());
            signed_in = Some(session);
            who
        }
        (Access::Device, presented) => {
            let presented = presented.ok_or(ApiError::UNAUTHORIZED)?;
            // The database compares hashes, so timing says nothing useful about a token.
            let device = state.db.device_with_token(presented).await?;
            let Some(device) = device else {
                state.record_refusal(Refusal::DeviceSignIn, address);
                return Err(ApiError::UNAUTHORIZED);
            };
            Who::Device(device)
        }
        (Access::MailLink, presented) => {
            let checked = state.link_limit.check(address, Instant::now());
            checked.map_err(ApiError::too_many_attempts)?;
            let presented = presented.ok_or(ApiError::INVALID_LINK)?;
            let key = LinkHash(presented.clone());
            request.extensions_mut().insert(key);
            Who::MailLink
        }
    };
    // Only now, because it is nobody else's business.
    if access == Access::AdminIfAllowed && !state.voicemail.rules().admins_play {
        return Err(ApiError::NOT_ALLOWED);
    }
    let session = signed_in.as_ref().map(|session| session.id.clone());
    let caller = Caller {
        who,
        address,
        session,
    };
    let extensions = request.extensions_mut();
    extensions.insert(caller);
    if let Some(session) = signed_in {
        extensions.insert(session);
    }
    Ok(())
}

/// Waits until all of the request has arrived. One client cannot have very many that it never
/// finishes.
async fn receive_body(
    state: &AppState,
    address: IpAddr,
    request: &mut Request,
) -> Result<(), ApiError> {
    let arriving = state.arriving.one_more(network(address));
    let _arriving = arriving.ok_or(ApiError::TOO_MANY_AT_ONCE)?;
    let body = std::mem::take(request.body_mut());
    let body = Bytes::from_request(Request::new(body), &()).await;
    let body = body.map_err(|refused| ApiError::from_status(refused.status()))?;
    *request.body_mut() = body.into();
    Ok(())
}

/// A browser sends its cookies along with requests that another site makes it send. It also says
/// which site that was. Tokens are never sent by themselves, so a request with one is exempt, and so
/// is pairing, which uses neither. The key of a link is sent like a token.
fn refuse_other_sites(
    state: &AppState,
    access: Option<Access>,
    has_token: bool,
    request: &Request,
) -> Result<(), ApiError> {
    let from_a_page = match access {
        Some(Access::SetupCode | Access::SignIn) => true,
        Some(access) if access.is_for_admins() => !has_token,
        _ => false,
    };
    let changes = !matches!(*request.method(), Method::GET | Method::HEAD);
    if !(from_a_page && changes) {
        return Ok(());
    }
    match &state.sign_in.site {
        Some(site) if site.sent(request.headers()) => Ok(()),
        Some(_) => Err(ApiError::WRONG_ORIGIN),
        None => Err(ApiError::SIGN_IN_OFF),
    }
}

/// Hashed straight away, so that the token itself is not passed around.
fn bearer(headers: &HeaderMap) -> Option<SecretHash> {
    let (scheme, token) = headers.get(AUTHORIZATION)?.to_str().ok()?.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| SecretHash::of(token.trim()))
}

/// Whether the token begins like the secret of a connection of another system. So a wrong one is
/// not taken for a wrong admin token.
fn is_of_connection(headers: &HeaderMap) -> bool {
    let token = headers.get(AUTHORIZATION).and_then(|it| it.to_str().ok());
    let token = token.and_then(|it| it.split_once(' '));
    token.is_some_and(|(_, token)| token.trim().starts_with(SECRET_MARK))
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

/// The session that the request came with. Handlers for people act on this account.
impl<S: Sync> FromRequestParts<S> for Session {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        // Missing if the caller used the admin token, which belongs to nobody.
        let session = parts.extensions.get::<Self>().cloned();
        session.ok_or(ApiError::NEEDS_ACCOUNT)
    }
}

/// The device whose token came with the request. Device handlers act on this and nothing else.
pub struct SignedIn(pub DeviceId);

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

/// The key of the link that the request came with. It may turn out not to be valid.
#[derive(Clone)]
pub struct LinkHash(pub SecretHash);

impl<S: Sync> FromRequestParts<S> for LinkHash {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        // Only missing if a route for links was given another rule.
        let key = parts.extensions.get::<Self>().cloned();
        key.ok_or(ApiError::INTERNAL)
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, time::Duration};

    use axum::{
        body::{Body, to_bytes},
        http::{StatusCode, header::HOST},
        routing::get,
    };
    use tower::ServiceExt;

    use super::*;
    use crate::{
        api::{
            LINES_FOR_STRANGERS, router, routes,
            tests::{HERE, state},
        },
        db::{Change, ConnectionSecret, NewConnection, Rights, test_lines::make},
        test_log::capture,
        types::DisplayName,
    };

    /// Another system that may do everything that one can be allowed, from anywhere. Returns
    /// its secret.
    async fn platform(state: &AppState) -> String {
        let secret = ConnectionSecret::generate();
        let new = NewConnection {
            name: DisplayName::parse("Platform").unwrap(),
            rights: Rights::named(["calls", "people", "messages"]).unwrap(),
            range: None,
            networks: Vec::new(),
            secret: secret.hash(),
        };
        let added = make(&state.db, &Change::AddConnection(Box::new(new))).await;
        added.unwrap();
        secret.expose().to_owned()
    }

    async fn status(router: &Router, method: Method, path: &str, token: &str) -> (u16, String) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, "test")
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .extension(HERE)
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
                let route = route.split('?').next()?;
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
                    Access::Own => "the server's own command",
                    Access::PairingCode => "anyone holding a code, rate limited",
                    Access::SetupCode => "anyone holding the setup code, rate limited",
                    Access::SignIn => "anyone, rate limited",
                    Access::MailLink => "anyone holding a link, rate limited",
                    Access::Admin => "admin",
                    Access::AdminIfAllowed => "admin, if the site allows",
                    Access::Confirmed => "admin, confirmed",
                    Access::ConfirmedIfOutside => {
                        "admin, confirmed if it lets somebody call outside"
                    }
                    Access::Device => "device",
                    Access::AdminOrPeople => "admin, or a connection with `people`",
                    Access::ConfirmedIfOutsideOrPeople => {
                        "admin, confirmed if it lets somebody call outside, or a connection with \
                         `people`"
                    }
                    Access::People => "a connection with `people`",
                    Access::Messages => "a connection with `people` and `messages`",
                };
                (format!("{method} {path}"), who.into())
            })
            .collect();
        assert!(!documented.is_empty());
        assert_eq!(built, documented);
    }

    /// Anyone can send requests without end, and the log is on the same disk as the database.
    #[tokio::test]
    async fn strangers_cannot_fill_the_log() {
        let (logged, _guard) = capture(tracing::Level::INFO);
        let (_dir, state) = state().await;
        let router = router(state, Duration::from_secs(30));
        let ask = async |path, token| status(&router, Method::GET, path, token).await.0;
        for _ in 0..200 {
            assert_eq!(ask("/api/v1/status", "guess").await, 401);
            assert_eq!(ask("/api/v1/session", "").await, 200);
        }
        let lines = |route: &str| {
            let text = logged.text();
            let lines = text.lines().filter(|line| line.contains(route));
            lines.count()
        };
        let by_strangers = lines("/api/v1/status") + lines("/api/v1/session");
        assert_eq!(by_strangers, LINES_FOR_STRANGERS);
        // They take no room from those who are signed in.
        for _ in 0..LINES_FOR_STRANGERS {
            assert_eq!(ask("/api/v1/extensions", "admin").await, 200);
        }
        assert_eq!(lines("/api/v1/extensions"), LINES_FOR_STRANGERS);
    }

    /// Every closed route, asked with no token, a wrong one, and the other kind. What is not for
    /// other systems is asked with the secret of one as well, which is right and opens nothing.
    #[tokio::test]
    async fn closed_routes_are_closed() {
        let (_dir, state) = state().await;
        let secret = platform(&state).await;
        let rules = routes().rules;
        let router = routes().build(state);
        let (mut for_others, mut not_for_others) = (0, 0);
        for ((method, path), access) in rules {
            let (wrong, is_for_others) = match access {
                // These have no token to be wrong. For links, see `voicemail`.
                Access::Anyone
                | Access::Own
                | Access::PairingCode
                | Access::SetupCode
                | Access::SignIn
                | Access::MailLink => continue,
                Access::Admin
                | Access::AdminIfAllowed
                | Access::Confirmed
                | Access::ConfirmedIfOutside => (["", "wrong", "device", "rsk_wrong"], false),
                Access::AdminOrPeople | Access::ConfirmedIfOutsideOrPeople => {
                    (["", "wrong", "device", "rsk_wrong"], true)
                }
                Access::Device => (["", "wrong", "admin", "rsk_wrong"], false),
                Access::People | Access::Messages => (["", "wrong", "admin", "rsk_wrong"], true),
            };
            match is_for_others {
                true => for_others += 1,
                false => not_for_others += 1,
            }
            let wrong = wrong.into_iter();
            let wrong = wrong.chain((!is_for_others).then_some(secret.as_str()));
            let path = path
                .replace("{number}", "101")
                .replace("{username}", "d0011223344556677")
                .replace("{id}", "v0011223344556677")
                .replace("{name}", "alice");
            for token in wrong {
                let (code, _) = status(&router, method.clone(), &path, token).await;
                assert_eq!(code, 401, "{method} {path} with {token:?}");
            }
        }
        // The secret is one that works.
        let (code, _) = status(&router, Method::GET, "/api/v1/extensions", &secret).await;
        assert_eq!(code, 200);
        assert!(
            for_others > 5 && not_for_others > 40,
            "{for_others} {not_for_others}"
        );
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
