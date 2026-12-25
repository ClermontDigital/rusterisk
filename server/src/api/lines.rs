//! Lines to the outside, and what can be called over them.
//!
//! No answer says more of a line than the engine and an administrator have found out about it.

use std::net::IpAddr;

use ::types::{Dialled, GroupId, Net, NumberKind, OfficeId, Secret, TrunkId, TrunkState};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use link::LineStatus;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    AppState, Body, Outcome,
    credentials::Asked,
    error::{ApiError, Detailed},
    even_null, to_the_end,
};
use crate::{
    db::{
        Caller, Change, Extension, Limits, Line, LineChange, Made, NewLine, NewSignIn, Number,
        NumberGoesTo, NumberTarget, Place, Proven, Provider, Stored, Word, are_calls, are_networks,
    },
    engine::{Engine, LinesNow},
    signin::vault::Vault,
    time::rfc3339,
    types::{AreaCode, DisplayName, ExtensionId, ExtensionNumber, Host, Invalid, LineUser},
};

/// What the engine makes of lines, or null while nobody knows.
type Lines = Option<&'static str>;

fn lines_in(engine: &Engine) -> Lines {
    engine.uses_lines().map(|yes| match yes {
        true => "used",
        false => NOT_USED_YET,
    })
}

const NOT_USED_YET: &str = "not_used_yet";

/// The answer to a change that is about lines.
#[derive(Serialize)]
pub struct LinesOutcome {
    applied: bool,
    lines: Lines,
}

impl LinesOutcome {
    pub async fn of(engine: &Engine) -> Self {
        Self {
            applied: engine.apply().await,
            lines: lines_in(engine),
        }
    }
}

#[derive(Serialize)]
pub struct LineList {
    lines: Lines,
    /// Without these, nothing can be added or raised that can cost money.
    settings_missing: Vec<&'static str>,
    most_minutes_a_day: Option<u32>,
    /// Of the call engine, as the internet sees it.
    our_address: Option<String>,
    /// That of a line that is added now. Null: there is no room for one.
    next_port: Option<u16>,
    /// Of all calls to the outside in the last 24 hours together. Null while nobody knows.
    minutes_used: Option<u32>,
    items: Vec<LineView>,
}

#[derive(Serialize)]
pub struct LineView {
    id: u32,
    /// Counted from 1. Calls to the outside try the first one first.
    place: usize,
    name: String,
    office: u32,
    server: String,
    port: Option<u16>,
    networks: Vec<String>,
    inside: bool,
    domain: Option<String>,
    from_user: Option<String>,
    shown_in: &'static str,
    sends: &'static str,
    calls: u16,
    minutes_a_day: u32,
    our_port: u16,
    /// Null: the provider knows us by our address.
    sign_in: Option<SignInView>,
    main_number: String,
    /// Where calls to the main number go.
    target: TargetView,
    /// Who is rung when emergency services call back.
    callback: Option<String>,
    /// Null while nobody knows.
    state: Option<&'static str>,
    /// Null while nobody knows, and as long as no line is used.
    now: Option<NowView>,
    /// Who has tried it as it is, with a call to a mobile phone. Null: nobody.
    proof: Option<ProofView>,
    /// Why nobody can count on calls to emergency services over it. If there is nothing, all is done
    /// that can be done before such a call.
    emergency_missing: Vec<&'static str>,
}

/// What the call engine says of it.
#[derive(Serialize)]
struct NowView {
    /// When its state has become this one.
    since: String,
    calls: u16,
    /// Within the last 24 hours.
    minutes: u32,
    /// Where the provider sees us, if it says so.
    seen_at: Option<String>,
    seen_port: Option<u16>,
    signed_in_elsewhere: bool,
    held_back: bool,
    why_failed: Option<String>,
    /// Addresses that the provider uses and that are not in its networks.
    unlisted: Vec<String>,
    /// Numbers that were called on it and are none of ours.
    unknown: Vec<String>,
}

impl From<&LineStatus> for NowView {
    fn from(now: &LineStatus) -> Self {
        Self {
            since: rfc3339(now.since.into()),
            calls: now.calls,
            minutes: now.minutes,
            seen_at: now.seen_at.as_ref().map(IpAddr::to_string),
            seen_port: now.seen_port,
            signed_in_elsewhere: now.signed_in_elsewhere,
            held_back: now.held_back,
            why_failed: now.why_failed.as_ref().map(|why| why.to_string()),
            unlisted: now.unlisted.iter().map(IpAddr::to_string).collect(),
            unknown: now.unknown.iter().map(|it| it.as_str().into()).collect(),
        }
    }
}

#[derive(Serialize)]
struct ProofView {
    at: String,
    by: String,
}

impl From<&Proven> for ProofView {
    fn from(proven: &Proven) -> Self {
        Self {
            at: rfc3339(proven.at),
            by: proven.by.clone(),
        }
    }
}

/// The password is never in it.
#[derive(Serialize)]
struct SignInView {
    user: String,
    register: bool,
    /// `set`, or `unreadable` if somebody has to enter it again.
    password: &'static str,
    password_since: String,
}

impl SignInView {
    fn of(line: &Line, vault: Option<&Vault>) -> Option<Self> {
        let sign_in = line.sign_in.as_ref()?;
        Some(Self {
            user: sign_in.user.to_string(),
            register: sign_in.register,
            password: if line.is_unreadable(vault) {
                "unreadable"
            } else {
                "set"
            },
            password_since: rfc3339(sign_in.password_since),
        })
    }
}

/// Where calls to a number go.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TargetView {
    Extension { extension: String },
    Group { group: u32 },
    Messages { extension: String },
    Closed,
    NotInUse,
}

impl TargetView {
    /// One that leads to something that the engine is not told of counts as not in use there too.
    pub fn of(target: NumberTarget, stored: &Stored) -> Self {
        let number = |id| Some(extension(stored, id)?.number.to_string());
        let view = match target {
            NumberTarget::Extension(id) => {
                number(id).map(|extension| Self::Extension { extension })
            }
            NumberTarget::Messages(id) => number(id).map(|extension| Self::Messages { extension }),
            NumberTarget::Group(id) => {
                let group = stored.groups.iter().find(|group| group.id == id);
                group.map(|group| Self::Group { group: group.id.0 })
            }
            NumberTarget::Closed => Some(Self::Closed),
            NumberTarget::NotInUse => None,
        };
        view.unwrap_or(Self::NotInUse)
    }
}

fn extension(stored: &Stored, id: ExtensionId) -> Option<&Extension> {
    stored.extensions.iter().find(|it| it.id == id)
}

/// What a line is seen with.
struct Around<'a> {
    stored: &'a Stored,
    lines: Lines,
    now: Option<LinesNow>,
    vault: Option<&'a Vault>,
}

impl<'a> Around<'a> {
    fn of(state: &'a AppState, stored: &'a Stored) -> Self {
        Self {
            stored,
            lines: lines_in(&state.engine),
            now: state.engine.lines(),
            vault: state.db.vault(),
        }
    }

    /// In the order in which calls try them.
    fn views(&self) -> Vec<LineView> {
        let lines = (1..).zip(&self.stored.lines);
        let views = lines.map(|(place, line)| LineView::of(place, line, self));
        views.collect()
    }

    fn now(&self, line: TrunkId) -> Option<&LineStatus> {
        let mut lines = self.now.iter().flat_map(|now| &now.lines);
        lines.find(|now| now.trunk == line)
    }
}

impl LineView {
    fn of(place: usize, line: &Line, around: &Around<'_>) -> Self {
        let Around {
            stored,
            lines,
            vault,
            ..
        } = *around;
        let now = around.now(line.id);
        let main_number = |it: &&Number| it.number == line.main_number;
        let target = stored.numbers.iter().find(main_number);
        let callback = line.callback.and_then(|id| extension(stored, id));
        let provider = &line.provider;
        Self {
            id: line.id.0,
            place,
            name: line.name.to_string(),
            office: line.office.0,
            server: provider.server.to_string(),
            port: provider.port,
            networks: provider.networks.iter().map(Net::to_string).collect(),
            inside: provider.inside,
            domain: provider.domain.as_ref().map(Host::to_string),
            from_user: provider.from_user.as_ref().map(LineUser::to_string),
            shown_in: provider.shown_in.word(),
            sends: provider.sends.word(),
            calls: line.calls,
            minutes_a_day: line.minutes_a_day,
            our_port: line.our_port,
            sign_in: SignInView::of(line, vault),
            main_number: line.main_number.to_string(),
            target: target.map_or(TargetView::NotInUse, |it| TargetView::of(it.target, stored)),
            callback: callback.map(|extension| extension.number.to_string()),
            state: match lines {
                Some(NOT_USED_YET) => lines,
                _ => now.map(|now| word_for(now.state)),
            },
            now: now.map(NowView::from),
            proof: line.proven.as_ref().map(ProofView::from),
            emergency_missing: emergency_missing(line, callback, lines, now),
        }
    }
}

const READY: &str = "ready";

fn word_for(state: TrunkState) -> &'static str {
    match state {
        TrunkState::Ready => READY,
        TrunkState::SignInFailed => "sign_in_failed",
        TrunkState::NoReply => "no_reply",
        TrunkState::NoAddress => "no_address",
    }
}

fn emergency_missing(
    line: &Line,
    callback: Option<&Extension>,
    lines: Lines,
    now: Option<&LineStatus>,
) -> Vec<&'static str> {
    let mut missing = Vec::new();
    match now {
        _ if lines == Some(NOT_USED_YET) => missing.push(NOT_USED_YET),
        None => missing.push("not_known"),
        Some(now) => {
            if now.state != TrunkState::Ready {
                missing.push("no_answer");
            }
            // Calls back from emergency services may not get here.
            if now.held_back {
                missing.push("held_back");
            }
            if now.signed_in_elsewhere {
                missing.push("signed_in_elsewhere");
            }
        }
    }
    match callback {
        None => missing.push("route"),
        Some(extension) if extension.devices.is_empty() => missing.push("callback_has_no_phone"),
        Some(_) => {}
    }
    if line.proven.is_none() {
        missing.push("proof");
    }
    missing
}

/// The offices from which a call to emergency services goes over a line of their own on which nothing
/// is missing. That is the first one with a route that answers.
pub fn ready_offices(state: &AppState, stored: &Stored) -> Vec<OfficeId> {
    let mut seen = Vec::new();
    let mut ready = Vec::new();
    for line in Around::of(state, stored).views() {
        let is_tried_first = line.callback.is_some() && line.state == Some(READY);
        if !is_tried_first || seen.contains(&line.office) {
            continue;
        }
        seen.push(line.office);
        if line.emergency_missing.is_empty() {
            ready.push(OfficeId(line.office));
        }
    }
    ready
}

pub async fn list(State(state): State<AppState>) -> Result<Json<LineList>, ApiError> {
    let stored = state.db.stored().await?;
    let around = Around::of(&state, &stored);
    Ok(Json(LineList {
        lines: around.lines,
        settings_missing: state.db.line_rules().missing(),
        most_minutes_a_day: state.db.line_rules().most_minutes_a_day,
        our_address: state.external_address.map(|address| address.to_string()),
        next_port: state.db.next_port().await?,
        minutes_used: around.now.as_ref().map(|now| now.minutes),
        items: around.views(),
    }))
}

/// Every field has to be there, so that nobody forgets one unseen. Only those that a line may not
/// need are missing then.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddLine {
    name: String,
    office: u32,
    /// Only if the office has none and the main number does not say it.
    area_code: Option<String>,
    server: String,
    #[serde(deserialize_with = "Option::deserialize")]
    port: Option<i64>,
    networks: Vec<String>,
    inside: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    domain: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    from_user: Option<String>,
    shown_in: String,
    sends: String,
    calls: i64,
    minutes_a_day: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    sign_in: Option<SignInFields>,
    main_number: String,
    target: Value,
    #[serde(deserialize_with = "Option::deserialize")]
    callback: Option<String>,
    /// Only with the first line.
    limits: Option<LimitFields>,
}

impl AddLine {
    fn check(self) -> Result<NewLine, Detailed> {
        let area_code = self.area_code.as_deref().map(AreaCode::parse).transpose();
        let callback = self.callback.as_deref().map(callback).transpose()?;
        Ok(NewLine {
            name: name(&self.name)?,
            office: OfficeId(self.office),
            area_code: area_code.map_err(|invalid| Detailed::field("area_code", invalid))?,
            provider: Provider {
                server: host("server", &self.server)?,
                port: self.port.map(port).transpose()?,
                networks: networks(&self.networks)?,
                inside: self.inside,
                domain: self.domain.map(|it| host("domain", &it)).transpose()?,
                from_user: self.from_user.as_deref().map(from_user).transpose()?,
                shown_in: word(Place::field("shown_in"), &self.shown_in)?,
                sends: word(Place::field("sends"), &self.sends)?,
            },
            sign_in: self.sign_in.map(SignInFields::check).transpose()?,
            calls: calls(self.calls)?,
            minutes_a_day: minutes_of_line(self.minutes_a_day)?,
            main_number: number(Place::field("main_number"), &self.main_number)?,
            target: goes_to(Place::field("target"), self.target)?,
            callback,
            limits: self.limits.map(|it| it.check(IN_A_LINE)).transpose()?,
        })
    }
}

/// What a line signs in with. Whoever changes only something else in it leaves the password out.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignInFields {
    user: String,
    password: Option<String>,
    register: bool,
}

impl SignInFields {
    fn check(self) -> Result<NewSignIn, Detailed> {
        let user = LineUser::parse(&self.user);
        let password = self.password.as_deref().map(Secret::parse).transpose();
        Ok(NewSignIn {
            user: user.map_err(|invalid| Detailed::field("sign_in.user", invalid))?,
            password: password.map_err(|invalid| Detailed::field("sign_in.password", invalid))?,
            register: self.register,
        })
    }
}

#[derive(Serialize)]
pub struct AddedLine {
    id: u32,
    our_port: u16,
    #[serde(flatten)]
    outcome: LinesOutcome,
}

pub async fn create(
    State(state): State<AppState>,
    asked: Asked<AddLine>,
) -> Result<(StatusCode, Json<AddedLine>), Detailed> {
    let change = Change::AddLine(Box::new(asked.fields.check()?));
    to_the_end(async move {
        let made = asked.confirmation.save(&state, &change).await?;
        let Some(Made::Line(made)) = made else {
            return Err(ApiError::INTERNAL.into());
        };
        let added = AddedLine {
            id: made.id.0,
            our_port: made.our_port,
            outcome: LinesOutcome::of(&state.engine).await,
        };
        Ok((StatusCode::CREATED, Json(added)))
    })
    .await
}

/// What is not there stays as it is. `null` takes away what a line may not need.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeLine {
    office: Option<u32>,
    server: Option<String>,
    #[serde(default, deserialize_with = "even_null")]
    port: Option<Option<i64>>,
    networks: Option<Vec<String>>,
    inside: Option<bool>,
    #[serde(default, deserialize_with = "even_null")]
    domain: Option<Option<String>>,
    #[serde(default, deserialize_with = "even_null")]
    from_user: Option<Option<String>>,
    #[serde(default, deserialize_with = "even_null")]
    sign_in: Option<Option<SignInFields>>,
    shown_in: Option<String>,
    sends: Option<String>,
    calls: Option<i64>,
    minutes_a_day: Option<i64>,
    main_number: Option<String>,
    /// Whether an office can be left without a route to emergency services, when the line goes to
    /// another one.
    #[serde(default)]
    without_emergency: bool,
}

/// The same for something that may be `null`.
fn if_any<T, U>(
    new: Option<Option<T>>,
    check: impl FnOnce(T) -> Result<U, Detailed>,
) -> Result<Option<Option<U>>, Detailed> {
    match new {
        Some(new) => Ok(Some(new.map(check).transpose()?)),
        None => Ok(None),
    }
}

impl ChangeLine {
    fn check(self) -> Result<LineChange, Detailed> {
        let shown_in = self.shown_in.as_deref();
        let sends = self.sends.as_deref();
        let main_number = self.main_number.as_deref();
        Ok(LineChange {
            office: self.office.map(OfficeId),
            server: self.server.map(|it| host("server", &it)).transpose()?,
            port: if_any(self.port, port)?,
            networks: self.networks.as_deref().map(networks).transpose()?,
            inside: self.inside,
            domain: if_any(self.domain, |it| host("domain", &it))?,
            from_user: if_any(self.from_user, |it| from_user(&it))?,
            sign_in: if_any(self.sign_in, SignInFields::check)?,
            shown_in: shown_in
                .map(|it| word(Place::field("shown_in"), it))
                .transpose()?,
            sends: sends
                .map(|it| word(Place::field("sends"), it))
                .transpose()?,
            calls: self.calls.map(calls).transpose()?,
            minutes_a_day: self.minutes_a_day.map(minutes_of_line).transpose()?,
            main_number: main_number
                .map(|it| number(Place::field("main_number"), it))
                .transpose()?,
        })
    }
}

pub async fn change(
    State(state): State<AppState>,
    Path(id): Path<String>,
    asked: Asked<ChangeLine>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let without_emergency = asked.fields.without_emergency;
    let change = Change::ChangeLine {
        line: existing_line(&id)?,
        to: Box::new(asked.fields.check()?),
        without_emergency,
    };
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveLine {
    /// Whether numbers other than the main number go too.
    #[serde(default)]
    with_numbers: bool,
    /// Whether its office can be left without a route to emergency services.
    #[serde(default)]
    without_emergency: bool,
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
    asked: Asked<RemoveLine>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let change = Change::RemoveLine {
        line: existing_line(&id)?,
        with_numbers: asked.fields.with_numbers,
        without_emergency: asked.fields.without_emergency,
    };
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

/// Who is rung when emergency services call back. A line with such an extension is tried first for
/// calls to them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    callback: String,
}

pub async fn set_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    asked: Asked<Route>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let change = Change::SetRoute {
        line: existing_line(&id)?,
        callback: callback(&asked.fields.callback)?,
    };
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveRoute {
    /// Whether its office can be left without one.
    #[serde(default)]
    without_emergency: bool,
}

pub async fn remove_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    asked: Asked<RemoveRoute>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let change = Change::RemoveRoute {
        line: existing_line(&id)?,
        without_emergency: asked.fields.without_emergency,
    };
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

/// What only a person can find out: they have called a mobile phone over this line, and it was all as
/// it should be. Each stands here on its own, so that nobody says it without having looked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tried {
    both_heard: bool,
    /// The mobile phone showed the main number of the line.
    number_shown: bool,
    /// The provider has the address of the office for that number, and it is right.
    address_right: bool,
}

pub async fn prove(
    State(state): State<AppState>,
    Path(id): Path<String>,
    asked: Asked<Tried>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let change = Change::Prove(existing_line(&id)?);
    let Tried {
        both_heard,
        number_shown,
        address_right,
    } = asked.fields;
    if !(both_heard && number_shown && address_right) {
        return Err(ApiError::NOT_PROVEN.into());
    }
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

pub async fn take_back_proof(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let change = Change::TakeBackProof(existing_line(&id)?);
    to_the_end(async move {
        state.db.make_unconfirmed(&caller, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    lines: Vec<u32>,
}

pub async fn order(
    State(state): State<AppState>,
    asked: Asked<Order>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let lines = asked.fields.lines.into_iter().map(TrunkId);
    let change = Change::OrderLines(lines.collect());
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

/// A name costs nothing and changes no call, so nobody has to confirm it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    pub name: String,
}

pub async fn rename(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Body(body): Body<Rename>,
) -> Result<Json<Outcome>, Detailed> {
    let id = existing_line(&id)?;
    let name = name(&body.name)?;
    to_the_end(async move {
        state.db.rename_line(&caller, id, &name).await?;
        Ok(state.tell_engine().await)
    })
    .await
}

#[derive(Serialize)]
pub struct LimitsView {
    minutes_a_day: u32,
    extension_minutes_a_day: u32,
    allowed: Vec<&'static str>,
}

/// Null until there is a line.
pub async fn limits(State(state): State<AppState>) -> Result<Json<Option<LimitsView>>, ApiError> {
    let limits = state.db.stored().await?.limits;
    Ok(Json(limits.map(|limits| LimitsView {
        minutes_a_day: limits.minutes_a_day,
        extension_minutes_a_day: limits.extension_minutes_a_day,
        allowed: limits.allowed.iter().map(|kind| kind.word()).collect(),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitFields {
    minutes_a_day: i64,
    extension_minutes_a_day: i64,
    allowed: Vec<String>,
}

/// How a mistake in each of them is called, on their own and in the body of a line.
struct LimitNames {
    minutes_a_day: &'static str,
    extension_minutes_a_day: &'static str,
    allowed: &'static str,
}

const ON_THEIR_OWN: LimitNames = LimitNames {
    minutes_a_day: "minutes_a_day",
    extension_minutes_a_day: "extension_minutes_a_day",
    allowed: "allowed",
};

const IN_A_LINE: LimitNames = LimitNames {
    minutes_a_day: "limits.minutes_a_day",
    extension_minutes_a_day: "limits.extension_minutes_a_day",
    allowed: "limits.allowed",
};

impl LimitFields {
    fn check(self, names: LimitNames) -> Result<Limits, Detailed> {
        let mut allowed: Vec<NumberKind> = Vec::new();
        for (at, kind) in self.allowed.iter().enumerate() {
            let place = Place::at(names.allowed, at);
            let kind = word(place, kind)?;
            if allowed.contains(&kind) {
                return Err(Detailed::from(ApiError::from(NO_SUCH_CHOICE)).at(place));
            }
            allowed.push(kind);
        }
        Ok(Limits {
            minutes_a_day: minutes(names.minutes_a_day, self.minutes_a_day)?,
            extension_minutes_a_day: minutes(
                names.extension_minutes_a_day,
                self.extension_minutes_a_day,
            )?,
            allowed,
        })
    }
}

pub async fn change_limits(
    State(state): State<AppState>,
    asked: Asked<LimitFields>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let change = Change::Limits(asked.fields.check(ON_THEIR_OWN)?);
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

/// One that is no number cannot exist, so it is not found.
fn existing_line(id: &str) -> Result<TrunkId, ApiError> {
    id.parse().map(TrunkId).map_err(|_| ApiError::NOT_FOUND)
}

pub fn name(name: &str) -> Result<DisplayName, Detailed> {
    DisplayName::parse(name).map_err(|invalid| Detailed::field("name", invalid))
}

fn host(field: &'static str, host: &str) -> Result<Host, Detailed> {
    Host::parse(host).map_err(|invalid| Detailed::field(field, invalid))
}

fn port(port: i64) -> Result<u16, Detailed> {
    let port = u16::try_from(port).ok().filter(|port| *port != 0);
    port.ok_or_else(|| {
        let invalid = Invalid {
            code: "invalid_port",
            message: "A port is a number from 1 to 65535.",
        };
        Detailed::field("port", invalid)
    })
}

fn networks(networks: &[String]) -> Result<Vec<Net>, Detailed> {
    let nets = nets(networks)?;
    if are_networks(&nets) {
        Ok(nets)
    } else {
        Err(Detailed::field("networks", INVALID_NETWORKS))
    }
}

/// Each of them alone.
pub fn nets(networks: &[String]) -> Result<Vec<Net>, Detailed> {
    let nets = networks.iter().enumerate().map(|(at, network)| {
        let net: Result<Net, Invalid> = network.parse();
        net.map_err(|invalid| Detailed::from(ApiError::from(invalid)).at(Place::at("networks", at)))
    });
    nets.collect()
}

const INVALID_NETWORKS: Invalid = Invalid {
    code: "invalid_networks",
    message: "A line has 1 to 50 addresses or networks of its provider, and none is larger than /8.",
};

fn from_user(user: &str) -> Result<LineUser, Detailed> {
    LineUser::parse(user).map_err(|invalid| Detailed::field("from_user", invalid))
}

fn callback(number: &str) -> Result<ExtensionNumber, Detailed> {
    let number = ExtensionNumber::parse(number);
    number.map_err(|_| Detailed::from(ApiError::INVALID_CALLBACK).at(Place::field("callback")))
}

fn calls(calls: i64) -> Result<u16, Detailed> {
    let calls = u16::try_from(calls).ok().filter(|calls| are_calls(*calls));
    calls.ok_or_else(|| Detailed::field("calls", INVALID_CALLS))
}

const INVALID_CALLS: Invalid = Invalid {
    code: "invalid_calls",
    message: "A line takes 1 to 100 calls at once.",
};

/// 0 is allowed: then nobody outside can be called but emergency services.
pub fn minutes(field: &'static str, minutes: i64) -> Result<u32, Detailed> {
    u32::try_from(minutes).map_err(|_| Detailed::field(field, INVALID_MINUTES))
}

fn minutes_of_line(minutes: i64) -> Result<u32, Detailed> {
    let minutes = u32::try_from(minutes).ok().filter(|minutes| *minutes != 0);
    minutes.ok_or_else(|| {
        let invalid = Invalid {
            code: "invalid_minutes",
            message: "A line needs at least one minute a day.",
        };
        Detailed::field("minutes_a_day", invalid)
    })
}

const INVALID_MINUTES: Invalid = Invalid {
    code: "invalid_minutes",
    message: "This is not a number of minutes.",
};

const NO_SUCH_CHOICE: Invalid = Invalid {
    code: "invalid_choice",
    message: "This is none of the words that can be here, or it is here twice.",
};

fn word<T: Word>(place: Place, word: &str) -> Result<T, Detailed> {
    let known = T::named(word);
    known.ok_or_else(|| Detailed::from(ApiError::from(NO_SUCH_CHOICE)).at(place))
}

/// As people write it. What it means depends on the office.
pub fn number(place: Place, number: &str) -> Result<Dialled, Detailed> {
    let number = Dialled::parse(number);
    number.ok_or_else(|| Detailed::from(ApiError::INVALID_OUTSIDE_NUMBER).at(place))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Target {
    Extension { extension: String },
    Group { group: u32 },
    Messages { extension: String },
    Closed {},
    NotInUse {},
}

pub fn goes_to(place: Place, target: Value) -> Result<NumberGoesTo, Detailed> {
    let nowhere = || Detailed::no_such_number_target(place);
    let number = |number: String| ExtensionNumber::parse(&number).map_err(|_| nowhere());
    Ok(match Target::deserialize(target).map_err(|_| nowhere())? {
        Target::Extension { extension } => NumberGoesTo::Extension(number(extension)?),
        Target::Messages { extension } => NumberGoesTo::Messages(number(extension)?),
        Target::Group { group } => NumberGoesTo::Group(GroupId(group)),
        Target::Closed {} => NumberGoesTo::Closed,
        Target::NotInUse {} => NumberGoesTo::NotInUse,
    })
}

#[cfg(test)]
mod tests {
    use ::types::limits::{
        CALLS_PER_TRUNK, LOCAL_ADDRESSES_PER_TRUNK, NETWORKS_PER_TRUNK, TRUNK_NETWORK_BITS,
    };

    use super::*;

    /// The texts are fixed, and the limits are somewhere else.
    #[test]
    fn what_is_said_about_the_limits_is_right() {
        let said = format!("1 to {CALLS_PER_TRUNK} calls");
        assert!(INVALID_CALLS.message.contains(&said));
        let most = i64::from(CALLS_PER_TRUNK);
        for (many, is_right) in [(0, false), (1, true), (most, true), (most + 1, false)] {
            assert_eq!(calls(many).is_ok(), is_right, "{many}");
        }

        let said = format!("1 to {NETWORKS_PER_TRUNK} addresses");
        assert!(INVALID_NETWORKS.message.contains(&said));
        let said = format!("larger than /{TRUNK_NETWORK_BITS}.");
        assert!(INVALID_NETWORKS.message.contains(&said));
        let many = |many| vec!["203.0.113.7".to_owned(); many];
        assert!(networks(&many(0)).is_err());
        assert!(networks(&many(NETWORKS_PER_TRUNK)).is_ok());
        assert!(networks(&many(NETWORKS_PER_TRUNK + 1)).is_err());
        let large = |bits| [format!("203.0.0.0/{bits}")];
        assert!(networks(&large(TRUNK_NETWORK_BITS)).is_ok());
        assert!(networks(&large(TRUNK_NETWORK_BITS - 1)).is_err());

        let most = LOCAL_ADDRESSES_PER_TRUNK;
        let said = format!("{:?}", ApiError::TOO_MANY_PRIVATE);
        assert!(said.contains(&format!("has {most} addresses at most")));
    }
}
