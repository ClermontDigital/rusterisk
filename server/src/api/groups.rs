//! Extensions that ring together, and where a call goes that nobody takes.

use std::collections::{HashMap, HashSet};

use ::types::{GroupId, limits::MEMBERS_PER_GROUP};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    AppState, Body, Outcome,
    admin::existing_number,
    error::{ApiError, Detailed},
    even_null, existing_id, to_the_end,
};
use crate::{
    db::{Caller, Extension, GoesTo, Group, GroupChange, NewGroup, Then},
    site::MESSAGES_OF,
    types::{DisplayName, ExtensionId, ExtensionNumber, Invalid, RingSeconds},
};

#[derive(Serialize)]
pub struct GroupView {
    id: u32,
    name: String,
    number: Option<String>,
    members: Vec<String>,
    seconds: u8,
    /// Where a call goes that nobody has taken by then. Null: it ends.
    next: Option<TargetView>,
}

/// Where a call goes.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TargetView {
    Extension { extension: String },
    Group { group: u32 },
}

/// How people know the extensions.
pub struct Numbers(HashMap<ExtensionId, ExtensionNumber>);

impl Numbers {
    pub fn of(extensions: &[Extension]) -> Self {
        let extensions = extensions.iter();
        Self(extensions.map(|it| (it.id, it.number.clone())).collect())
    }

    /// `None` as well for an extension that the engine is not told of.
    pub fn target(&self, then: Then) -> Option<TargetView> {
        Some(match then {
            Then::Extension(id) => TargetView::Extension {
                extension: self.0.get(&id)?.to_string(),
            },
            Then::Group(id) => TargetView::Group { group: id.0 },
        })
    }

    fn group(&self, group: Group) -> GroupView {
        let members = group.members.iter();
        let members = members.filter_map(|id| self.0.get(id));
        GroupView {
            id: group.id.0,
            name: group.name.to_string(),
            number: group.number.map(|number| number.to_string()),
            members: members.map(ToString::to_string).collect(),
            seconds: group.seconds.get(),
            next: group.then.and_then(|then| self.target(then)),
        }
    }
}

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<GroupView>>, ApiError> {
    let stored = state.db.stored().await?;
    let numbers = Numbers::of(&stored.extensions);
    let groups = stored.groups.into_iter();
    Ok(Json(groups.map(|group| numbers.group(group)).collect()))
}

/// Every field has to be there, so that nobody forgets one unseen.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateGroup {
    name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    number: Option<String>,
    members: Vec<String>,
    seconds: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    next: Option<Value>,
}

#[derive(Serialize)]
pub struct CreatedGroup {
    id: u32,
    applied: bool,
}

pub async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Body(body): Body<CreateGroup>,
) -> Result<(StatusCode, Json<CreatedGroup>), Detailed> {
    let group = NewGroup {
        name: name(&body.name)?,
        number: body.number.as_deref().map(number).transpose()?,
        members: members(&body.members)?,
        seconds: seconds(body.seconds)?,
        then: body.next.map(goes_to).transpose()?,
    };
    to_the_end(async move {
        let id = state.db.create_group(&caller, &group).await?;
        let created = CreatedGroup {
            id: id.0,
            applied: applied(&state, group.name.as_str()).await,
        };
        Ok((StatusCode::CREATED, Json(created)))
    })
    .await
}

/// What is not there stays as it is.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeGroup {
    name: Option<String>,
    /// `null` takes it away.
    #[serde(default, deserialize_with = "even_null")]
    number: Option<Option<String>>,
    members: Option<Vec<String>>,
    seconds: Option<i64>,
    /// The same.
    #[serde(default, deserialize_with = "even_null")]
    next: Option<Option<Value>>,
}

pub async fn change(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Body(body): Body<ChangeGroup>,
) -> Result<Json<Outcome>, Detailed> {
    let id = existing_group(&id)?;
    let to = GroupChange {
        name: body.name.as_deref().map(name).transpose()?,
        number: match body.number {
            Some(new) => Some(new.as_deref().map(number).transpose()?),
            None => None,
        },
        members: body.members.as_deref().map(members).transpose()?,
        seconds: body.seconds.map(seconds).transpose()?,
        then: match body.next {
            Some(next) => Some(next.map(goes_to).transpose()?),
            None => None,
        },
    };
    to_the_end(async move {
        let name = state.db.change_group(&caller, id, &to).await?;
        let applied = applied(&state, &name).await;
        Ok(Json(Outcome { applied }))
    })
    .await
}

pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<Json<Outcome>, Detailed> {
    let id = existing_group(&id)?;
    to_the_end(async move {
        state.db.delete_group(&caller, id).await?;
        Ok(state.tell_engine().await)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unanswered {
    seconds: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    next: Option<Value>,
}

/// How long the phones of an extension ring, and where a call goes then.
pub async fn change_unanswered(
    State(state): State<AppState>,
    caller: Caller,
    Path(number): Path<String>,
    Body(body): Body<Unanswered>,
) -> Result<Json<Outcome>, Detailed> {
    let number = existing_number(&number)?;
    let seconds = seconds(body.seconds)?;
    let then = body.next.map(goes_to).transpose()?;
    to_the_end(async move {
        let changed = state
            .db
            .change_unanswered(&caller, &number, seconds, then.as_ref());
        changed.await?;
        // Without a next one, such calls come to its messages, unless that is one step too many.
        let rows = ["extension ", "then of extension ", MESSAGES_OF];
        let rows = rows.map(|what| format!("{what}{number}"));
        let applied = state.engine.apply_with(&rows).await;
        Ok(Json(Outcome { applied }))
    })
    .await
}

/// Whether the engine uses this group, and all that belongs to it.
async fn applied(state: &AppState, name: &str) -> bool {
    let rows = ["group", "then of group"].map(|what| format!("{what} {name}"));
    state.engine.apply_with(&rows).await
}

/// One that is no number cannot exist, so it is not found.
fn existing_group(id: &str) -> Result<GroupId, ApiError> {
    existing_id(id).map(GroupId)
}

fn name(name: &str) -> Result<DisplayName, Detailed> {
    DisplayName::parse(name).map_err(|invalid| Detailed::field("name", invalid))
}

/// It follows the rules for a new extension, because colleagues dial it in the same way.
fn number(number: &str) -> Result<ExtensionNumber, Detailed> {
    ExtensionNumber::parse_new(number).map_err(|invalid| Detailed::field("number", invalid))
}

fn seconds(seconds: i64) -> Result<RingSeconds, Detailed> {
    RingSeconds::parse(seconds).map_err(|invalid| Detailed::field("seconds", invalid))
}

fn members(members: &[String]) -> Result<Vec<ExtensionNumber>, Detailed> {
    let different: HashSet<_> = members.iter().collect();
    let is_right =
        (1..=MEMBERS_PER_GROUP).contains(&members.len()) && different.len() == members.len();
    if !is_right {
        return Err(Detailed::field(
            "members",
            Invalid {
                code: "invalid_members",
                message: "A group has 1 to 32 members, and each of them once.",
            },
        ));
    }
    let members = (0..).zip(members);
    members
        .map(|(at, number)| {
            ExtensionNumber::parse(number).map_err(|_| Detailed::no_such_member(at))
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Target {
    Extension { extension: String },
    Group { group: u32 },
}

/// The engine cannot do anything else yet with a call that nobody has taken.
fn goes_to(next: Value) -> Result<GoesTo, Detailed> {
    let target = Target::deserialize(next).map_err(|_| Detailed::no_such_target())?;
    Ok(match target {
        Target::Extension { extension } => GoesTo::Extension(
            ExtensionNumber::parse(&extension).map_err(|_| Detailed::no_such_target())?,
        ),
        Target::Group { group } => GoesTo::Group(GroupId(group)),
    })
}

#[cfg(test)]
mod tests {
    use ::types::limits::RING_SECONDS;

    use super::*;

    /// The texts are fixed, and the limits are somewhere else.
    #[test]
    fn what_is_said_about_the_limits_is_right() {
        let (least, most) = RING_SECONDS.into_inner();
        let said = RingSeconds::parse(0).unwrap_err().message;
        assert_eq!(said, format!("Phones ring for {least} to {most} seconds."));
        for wrong in [
            i64::from(least) - 1,
            i64::from(most) + 1,
            -20,
            276,
            i64::MAX,
        ] {
            assert!(RingSeconds::parse(wrong).is_err(), "{wrong}");
        }
        for right in [least, RingSeconds::default().get(), most] {
            assert_eq!(RingSeconds::parse(right.into()).unwrap().get(), right);
        }
        let numbers = |many| (100..100 + many).map(|n| n.to_string()).collect::<Vec<_>>();
        assert!(members(&numbers(MEMBERS_PER_GROUP)).is_ok());
        let Err(refused) = members(&numbers(MEMBERS_PER_GROUP + 1)) else {
            panic!("too many members");
        };
        let said = format!("1 to {MEMBERS_PER_GROUP} members");
        assert!(format!("{refused:?}").contains(&said), "{refused:?}");
    }
}
