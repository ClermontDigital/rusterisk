//! Changes that need a confirmation. Each can be tried without one, and leaves nothing then.

use std::time::SystemTime;

use ::types::{FullNumber, OfficeId, TrunkId};
use serde_json::{Value, json};
use sqlx::SqliteConnection;

use super::{
    Action, Caller, Db, DbError, Proof, found,
    lines::{
        Given, Limits, LineChange, LineError, NewLine, add_line, change_limits, change_line,
        needs_area_code, order_lines, remove_line, some_of,
    },
    mail::insert_line_notice,
    numbers::{NewNumbers, NumbersChange, add_numbers, change_numbers, remove_numbers},
    offices::office,
};
use crate::{mail::Caretaker, types::AreaCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    AreaCode {
        office: OfficeId,
        to: Option<AreaCode>,
    },
    AddLine(Box<NewLine>),
    ChangeLine {
        line: TrunkId,
        to: Box<LineChange>,
    },
    RemoveLine {
        line: TrunkId,
        /// Its numbers go too. Without this, it can only have its main number.
        with_numbers: bool,
    },
    /// All lines, in the order in which calls try them.
    OrderLines(Vec<TrunkId>),
    Limits(Limits),
    AddNumbers(NewNumbers),
    ChangeNumbers(NumbersChange),
    RemoveNumbers(Vec<FullNumber>),
}

/// What one has done, for the audit record and for the mail about it. All names are those of then.
#[derive(Debug)]
pub struct Changed {
    pub action: Action,
    pub office: Option<(OfficeId, String)>,
    pub line: Option<LineIs>,
    /// The numbers that this is about, if they are not all of those on a line.
    pub numbers: Vec<String>,
    /// Only what is different now.
    pub fields: Vec<Field>,
    /// How many extensions and phones can call outside with the first line, once it is used.
    pub can_call_outside: Option<(i64, i64)>,
    pub made: Option<Made>,
}

/// The line that this is about. A person who reads of it may not know its name.
#[derive(Debug, Clone)]
pub struct LineIs {
    pub id: TrunkId,
    pub name: String,
    pub server: String,
    pub main_number: String,
}

/// What a new line was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Made {
    pub id: TrunkId,
    pub our_port: u16,
}

#[derive(Debug)]
pub struct Field {
    pub what: What,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    AreaCode,
    Office,
    Server,
    Port,
    Networks,
    Inside,
    Domain,
    FromUser,
    SignIn,
    Register,
    /// Only that it is another one. What it is stands nowhere.
    User,
    Password,
    ShownIn,
    Sends,
    MainNumber,
    Calls,
    MinutesADay,
    Callback,
    /// Of the main number.
    Target,
    /// Of the numbers that this is about.
    Targets,
    Line,
    Numbers,
    Order,
    SiteMinutesADay,
    ExtensionMinutesADay,
    Allowed,
}

impl What {
    fn as_str(self) -> &'static str {
        match self {
            Self::AreaCode => "area_code",
            Self::Office => "office",
            Self::Server => "server",
            Self::Port => "port",
            Self::Networks => "networks",
            Self::Inside => "inside",
            Self::Domain => "domain",
            Self::FromUser => "from_user",
            Self::SignIn => "sign_in",
            Self::Register => "register",
            Self::User => "user",
            Self::Password => "password",
            Self::ShownIn => "shown_in",
            Self::Sends => "sends",
            Self::MainNumber => "main_number",
            Self::Calls => "calls",
            Self::MinutesADay => "minutes_a_day",
            Self::Callback => "callback",
            Self::Target | Self::Targets => "target",
            Self::Line => "line",
            Self::Numbers => "numbers",
            Self::Order => "order",
            Self::SiteMinutesADay => "site_minutes_a_day",
            Self::ExtensionMinutesADay => "extension_minutes_a_day",
            Self::Allowed => "allowed",
        }
    }

    /// At the beginning of a line.
    pub fn in_words(self) -> &'static str {
        match self {
            Self::AreaCode => "Area code",
            Self::Office => "Office",
            Self::Server => "Server of the provider",
            Self::Port => "Port of the provider",
            Self::Networks => "Networks of the provider",
            Self::Inside => "Reached through a network of the office",
            Self::Domain => "Domain in our address",
            Self::FromUser => "Name in our address",
            Self::SignIn => "Signs in with a name and a password",
            Self::Register => "Tells the provider where we are",
            Self::User => "Name for signing in",
            Self::Password => "Password for signing in",
            Self::ShownIn => "Where our number is shown",
            Self::Sends => "Form of the numbers",
            Self::MainNumber => "Main number",
            Self::Calls => "Calls at once",
            Self::MinutesADay => "Minutes a day on this line",
            Self::Callback => "Rung when emergency services call back",
            Self::Target => "Calls to the main number go to",
            Self::Targets => "Calls to them go to",
            Self::Line => "Line",
            Self::Numbers => "Numbers",
            Self::Order => "Order of the lines",
            Self::SiteMinutesADay => "Minutes a day for all calls to the outside",
            Self::ExtensionMinutesADay => "Minutes a day for one extension",
            Self::Allowed => "Kinds of numbers that can be called",
        }
    }
}

impl Changed {
    pub(super) fn of(action: Action) -> Self {
        Self {
            action,
            office: None,
            line: None,
            numbers: Vec::new(),
            fields: Vec::new(),
            can_call_outside: None,
            made: None,
        }
    }

    pub(super) fn note(&mut self, what: What, from: Option<String>, to: Option<String>) {
        if from != to {
            self.fields.push(Field { what, from, to });
        }
    }

    /// Says that it is new, and neither what it is nor what it was.
    pub(super) fn note_only(&mut self, what: What) {
        let (from, to) = (None, None);
        self.fields.push(Field { what, from, to });
    }

    /// The numbers that this is about. Of many, only the first five.
    pub fn some_numbers(&self) -> Option<String> {
        (!self.numbers.is_empty()).then(|| some_of(self.numbers.clone()))
    }

    pub(super) fn to_json(&self) -> String {
        let fields = self.fields.iter();
        let fields = fields.map(
            |Field { what, from, to }| json!({ "what": what.as_str(), "from": from, "to": to }),
        );
        Value::Array(fields.collect()).to_string()
    }
}

/// How saving one has ended.
#[derive(Debug)]
pub enum Saved {
    /// With what a new line was given.
    Done(Option<Made>),
    /// The proof was used by somebody else meanwhile, or is none any more.
    NotConfirmed,
    /// The proof was right, but the change cannot be made any more. Nothing has happened, and the
    /// proof can be used again.
    Refused(DbError),
}

impl DbError {
    /// Whether the change itself is what is wrong.
    fn is_about_the_change(&self) -> bool {
        match self {
            Self::NotFound
            | Self::AlreadyExists
            | Self::Taken(_)
            | Self::NoSuchMember(_)
            | Self::NoSuchTarget
            | Self::InUse(_)
            | Self::Line(_)
            | Self::TooManyDevices
            | Self::LastAccount
            | Self::BreaksRule(_) => true,
            Self::NotLetIn
            | Self::InvalidLink
            | Self::LinkExpired
            | Self::Create(_)
            | Self::Migrate(_)
            | Self::FromNewerRelease
            | Self::BrokenReferences(_)
            | Self::Held
            | Self::Sql(_)
            | Self::Corrupt(_)
            | Self::LastRevision => false,
        }
    }
}

impl Change {
    pub(super) async fn make(
        &self,
        connection: &mut SqliteConnection,
        given: &Given<'_>,
    ) -> Result<Changed, DbError> {
        match self {
            Self::AreaCode { office, to } => change_area_code(connection, *office, *to).await,
            Self::AddLine(new) => add_line(connection, given, new).await,
            Self::ChangeLine { line, to } => change_line(connection, given, *line, to).await,
            Self::RemoveLine { line, with_numbers } => {
                remove_line(connection, *line, *with_numbers).await
            }
            Self::OrderLines(order) => order_lines(connection, order).await,
            Self::Limits(to) => change_limits(connection, given.rules, to).await,
            Self::AddNumbers(new) => add_numbers(connection, given, new).await,
            Self::ChangeNumbers(to) => change_numbers(connection, to).await,
            Self::RemoveNumbers(numbers) => remove_numbers(connection, numbers).await,
        }
    }
}

async fn change_area_code(
    connection: &mut SqliteConnection,
    id: OfficeId,
    to: Option<AreaCode>,
) -> Result<Changed, DbError> {
    let before = office(connection, id).await?;
    if to.is_none() && needs_area_code(connection, id).await? {
        return Err(LineError::NoAreaCode.into());
    }
    let word = |code: AreaCode| code.as_str().to_owned();
    let to = to.map(word);
    let result = sqlx::query("UPDATE offices SET area_code = ? WHERE id = ?")
        .bind(&to)
        .bind(id.0)
        .execute(connection)
        .await?;
    found(result.rows_affected())?;
    let mut changed = Changed::of(Action::ChangeOffice);
    changed.note(What::AreaCode, before.area_code.map(word), to);
    changed.office = Some((id, before.name.to_string()));
    Ok(changed)
}

impl Db {
    /// Makes this change, looks what is wrong with it, and takes it back. Says what it would do.
    pub async fn try_out(&self, by: &Caller, change: &Change) -> Result<Changed, DbError> {
        let mut site = self.begin_site_change(by).await?;
        let given = self.given(SystemTime::now());
        let changed = change.make(&mut site.tx, &given).await?;
        site.check().await?;
        site.tx.rollback().await?;
        Ok(changed)
    }

    /// Uses the proof up and makes this change, or does neither. The proof comes first, so that a
    /// change that is refused says nothing about one that is not right.
    pub async fn save(
        &self,
        by: &Caller,
        change: &Change,
        proof: &Proof,
        caretaker: Option<&Caretaker>,
    ) -> Result<Saved, DbError> {
        let now = SystemTime::now();
        self.save_at(by, change, proof, caretaker, now).await
    }

    async fn save_at(
        &self,
        by: &Caller,
        change: &Change,
        proof: &Proof,
        caretaker: Option<&Caretaker>,
        now: SystemTime,
    ) -> Result<Saved, DbError> {
        let Some(session) = &by.session else {
            return Ok(Saved::NotConfirmed);
        };
        let mut site = match self.begin_site_change(by).await {
            Err(DbError::NotLetIn) => return Ok(Saved::NotConfirmed),
            begun => begun?,
        };
        if !self.confirm_in(&mut site.tx, by, proof, session).await? {
            return Ok(Saved::NotConfirmed);
        }
        let saved = async {
            let changed = change.make(&mut site.tx, &self.given(now)).await?;
            if !changed.fields.is_empty() {
                self.record_changed(&mut site.tx, by, &changed).await?;
                if let Some(caretaker) = caretaker {
                    let letter = caretaker.changed(&proof.name, by.address, &changed);
                    insert_line_notice(&mut site.tx, &caretaker.address, &letter).await?;
                }
            }
            site.commit().await?;
            Ok(changed.made)
        };
        match saved.await {
            Ok(made) => Ok(Saved::Done(made)),
            Err(error) if DbError::is_about_the_change(&error) => Ok(Saved::Refused(error)),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests;
