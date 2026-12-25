//! Our numbers in the public network, and where calls to them go.

use ::types::{FullNumber, ScheduleId, TrunkId};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    AppState, Body, Outcome,
    credentials::Asked,
    error::{ApiError, Detailed},
    even_null,
    lines::{LinesOutcome, TargetView, goes_to, number},
    to_the_end,
};
use crate::{
    db::{
        Caller, Change, NUMBERS_AT_ONCE, NewNumber, NewNumbers, Number, NumbersChange, Outside,
        Place, Stored, WhenClosed, WhenClosedGoesTo,
    },
    types::{DisplayName, ExtensionNumber, Invalid},
};

const INVALID_NUMBERS: Invalid = Invalid {
    code: "invalid_numbers",
    message: "This is for 1 to 100 numbers at once.",
};

#[derive(Serialize)]
pub struct NumberView {
    number: String,
    name: Option<String>,
    line: u32,
    /// Whether it is what people see who are called over its line. It stays as long as the line.
    is_main: bool,
    target: TargetView,
    /// Null: always the same way.
    when_closed: Option<WhenClosedView>,
    /// The extensions that show it to people whom they call.
    shown_by: Vec<String>,
}

/// Where calls go instead while these hours are closed.
#[derive(Serialize)]
struct WhenClosedView {
    hours: u32,
    target: TargetView,
}

impl WhenClosedView {
    /// With hours that the engine is not told of, calls always go the same way.
    fn of(closed: WhenClosed, stored: &Stored) -> Option<Self> {
        let is_there = stored.hours.iter().any(|it| it.id == closed.hours);
        is_there.then(|| Self {
            hours: closed.hours.0,
            target: TargetView::of(closed.target, stored),
        })
    }
}

impl NumberView {
    fn of(number: &Number, stored: &Stored) -> Self {
        let line = stored.lines.iter().find(|line| line.id == number.line);
        let extensions = stored.extensions.iter();
        let shown_by = extensions.filter(|it| it.shows.as_ref() == Some(&number.number));
        Self {
            number: number.number.to_string(),
            name: number.name.as_ref().map(DisplayName::to_string),
            line: number.line.0,
            is_main: line.is_some_and(|line| line.main_number == number.number),
            target: TargetView::of(number.target, stored),
            when_closed: number
                .when_closed
                .and_then(|closed| WhenClosedView::of(closed, stored)),
            shown_by: shown_by.map(|it| it.number.to_string()).collect(),
        }
    }
}

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<NumberView>>, ApiError> {
    let stored = state.db.stored().await?;
    let numbers = stored.numbers.iter();
    Ok(Json(
        numbers.map(|it| NumberView::of(it, &stored)).collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddNumbers {
    line: u32,
    numbers: Vec<NewNumberFields>,
}

/// As with a line, everything has to be there.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewNumberFields {
    number: String,
    #[serde(deserialize_with = "Option::deserialize")]
    name: Option<String>,
    target: Value,
    #[serde(deserialize_with = "Option::deserialize")]
    when_closed: Option<WhenClosedFields>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WhenClosedFields {
    hours: u32,
    target: Value,
}

impl WhenClosedFields {
    fn goes_to(self, target: Place) -> Result<WhenClosedGoesTo, Detailed> {
        Ok(WhenClosedGoesTo {
            hours: ScheduleId(self.hours),
            target: goes_to(target, self.target)?,
        })
    }
}

pub async fn create(
    State(state): State<AppState>,
    asked: Asked<AddNumbers>,
) -> Result<(StatusCode, Json<LinesOutcome>), Detailed> {
    let AddNumbers { line, numbers } = asked.fields;
    check_how_many(numbers.len())?;
    let numbers = numbers.into_iter().enumerate().map(|(at, new)| {
        let name = new.name.as_deref().map(DisplayName::parse).transpose();
        Ok(NewNumber {
            number: number(Place::at("numbers.number", at), &new.number)?,
            name: name.map_err(|invalid| {
                Detailed::from(ApiError::from(invalid)).at(Place::at("numbers.name", at))
            })?,
            target: goes_to(Place::at("numbers.target", at), new.target)?,
            when_closed: new
                .when_closed
                .map(|closed| closed.goes_to(Place::at("numbers.when_closed.target", at)))
                .transpose()?,
        })
    });
    let change = Change::AddNumbers(NewNumbers {
        line: TrunkId(line),
        numbers: numbers.collect::<Result<_, Detailed>>()?,
    });
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        let outcome = LinesOutcome::of(&state.engine).await;
        Ok((StatusCode::CREATED, Json(outcome)))
    })
    .await
}

/// What is not there stays as it is.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeNumbers {
    numbers: Vec<String>,
    line: Option<u32>,
    target: Option<Value>,
    /// `null`: always the same way.
    #[serde(default, deserialize_with = "even_null")]
    when_closed: Option<Option<WhenClosedFields>>,
}

pub async fn change(
    State(state): State<AppState>,
    asked: Asked<ChangeNumbers>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let target = asked.fields.target;
    let change = Change::ChangeNumbers(NumbersChange {
        numbers: existing(&asked.fields.numbers)?,
        line: asked.fields.line.map(TrunkId),
        target: target
            .map(|target| goes_to(Place::field("target"), target))
            .transpose()?,
        when_closed: match asked.fields.when_closed {
            None => None,
            Some(closed) => Some(
                closed
                    .map(|closed| closed.goes_to(Place::field("when_closed.target")))
                    .transpose()?,
            ),
        },
    });
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveNumbers {
    numbers: Vec<String>,
}

pub async fn delete(
    State(state): State<AppState>,
    asked: Asked<RemoveNumbers>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let change = Change::RemoveNumbers(existing(&asked.fields.numbers)?);
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

/// A number can go without a name.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    #[serde(deserialize_with = "Option::deserialize")]
    name: Option<String>,
}

pub async fn rename(
    State(state): State<AppState>,
    caller: Caller,
    Path(number): Path<String>,
    Body(body): Body<Rename>,
) -> Result<Json<Outcome>, Detailed> {
    let number = FullNumber::parse(&number).map_err(|_| ApiError::NOT_FOUND)?;
    let name = body.name.as_deref().map(super::lines::name).transpose()?;
    to_the_end(async move {
        state
            .db
            .rename_number(&caller, &number, name.as_ref())
            .await?;
        Ok(state.tell_engine().await)
    })
    .await
}

/// What people see whom this extension calls, and for how long it can call them. Both have to be
/// there, so that nobody changes one of them unseen.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutsideFields {
    #[serde(deserialize_with = "Option::deserialize")]
    shows: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    minutes_a_day: Option<i64>,
}

pub async fn change_outside(
    State(state): State<AppState>,
    Path(extension): Path<String>,
    asked: Asked<OutsideFields>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let extension = ExtensionNumber::parse(&extension).map_err(|_| ApiError::NOT_FOUND)?;
    let OutsideFields {
        shows,
        minutes_a_day,
    } = asked.fields;
    let shows = shows.map(|number| {
        FullNumber::parse(&number)
            .map_err(|_| Detailed::from(ApiError::NUMBER_NOT_FOUND).at(Place::field("shows")))
    });
    let minutes_a_day =
        minutes_a_day.map(|minutes| super::lines::minutes("minutes_a_day", minutes));
    let to = Outside {
        shows: shows.transpose()?,
        minutes_a_day: minutes_a_day.transpose()?,
    };
    let change = Change::Outside { extension, to };
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

fn check_how_many(numbers: usize) -> Result<(), Detailed> {
    if (1..=NUMBERS_AT_ONCE).contains(&numbers) {
        Ok(())
    } else {
        Err(Detailed::field("numbers", INVALID_NUMBERS))
    }
}

/// In the form in which the list has them. One that has another form is in no list.
fn existing(numbers: &[String]) -> Result<Vec<FullNumber>, Detailed> {
    check_how_many(numbers.len())?;
    let numbers = numbers.iter().enumerate().map(|(at, number)| {
        FullNumber::parse(number)
            .map_err(|_| Detailed::from(ApiError::NUMBER_NOT_FOUND).at(Place::at("numbers", at)))
    });
    numbers.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_about_the_limit_is_right() {
        let said = format!("1 to {NUMBERS_AT_ONCE} numbers");
        assert!(INVALID_NUMBERS.message.contains(&said));
        for (many, is_right) in [
            (0, false),
            (1, true),
            (NUMBERS_AT_ONCE, true),
            (NUMBERS_AT_ONCE + 1, false),
        ] {
            assert_eq!(check_how_many(many).is_ok(), is_right, "{many}");
        }
    }
}
