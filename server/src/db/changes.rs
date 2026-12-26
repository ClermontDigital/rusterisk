//! Changes that need a confirmation. Each can be tried without one, and leaves nothing then.

use std::time::SystemTime;

use ::types::{FullNumber, OfficeId, Origin, TrunkId};
use serde_json::{Value, json};
use sqlx::SqliteConnection;

use super::{
    Action, Caller, Db, DbError, Proof,
    browsers::{add_origin, remove_origin},
    connections::{ConnectionId, NewConnection, add_connection, hand_over, new_secret},
    lines::{
        Given, Limits, LineChange, NewLine, add_line, change_limits, change_line, order_lines,
        remove_line, some_of,
    },
    mail::insert_line_notice,
    newcomers::Newcomer,
    numbers::{NewNumbers, NumbersChange, add_numbers, change_numbers, remove_numbers},
    offices::{
        NewOffice, OfficeChange, add_office, change_office, place_desk_phones, remove_office,
    },
    outside::{Callers, Outside, Unseen, change_outside},
    proof::{is_new_way, prove, take_back},
    routes::{Emergency, EndsCalls, Routes, WhyNoRoute, change_callback},
    sent::ROUTE_REMOVED,
};
use crate::{
    mail::Caretaker,
    types::{DeviceId, ExtensionNumber, SecretHash},
};

#[derive(Debug, Clone)]
pub enum Change {
    AddOffice(NewOffice),
    ChangeOffice {
        office: OfficeId,
        to: OfficeChange,
    },
    RemoveOffice(OfficeId),
    /// In which office these desk phones stand. `None`: nobody knows.
    PlaceDeskPhones {
        phones: Vec<DeviceId>,
        office: Option<OfficeId>,
    },
    AddLine(Box<NewLine>),
    ChangeLine {
        line: TrunkId,
        to: Box<LineChange>,
        /// It may be the last one with a route to emergency services in an office, and go to
        /// another one.
        without_emergency: bool,
    },
    RemoveLine {
        line: TrunkId,
        /// Its numbers go too. Without this, it can only have its main number.
        with_numbers: bool,
        /// It may be the last one with a route to emergency services in its office.
        without_emergency: bool,
    },
    /// Somebody has tried this line as it is now.
    Prove(TrunkId),
    /// It was not right after all.
    TakeBackProof(TrunkId),
    /// Who is rung when emergency services call back. So calls to them try this line first.
    SetRoute {
        line: TrunkId,
        callback: ExtensionNumber,
    },
    RemoveRoute {
        line: TrunkId,
        /// It may be the last one of an office.
        without_emergency: bool,
    },
    /// All lines, in the order in which calls try them.
    OrderLines(Vec<TrunkId>),
    Limits(Limits),
    AddNumbers(NewNumbers),
    ChangeNumbers(NumbersChange),
    RemoveNumbers(Vec<FullNumber>),
    /// What people see whom this extension calls, and for how long it can call them.
    Outside {
        extension: ExtensionNumber,
        to: Outside,
    },
    /// Needs a confirmation only if somebody can call people outside then.
    Newcomer(Newcomer),
    /// Pages from there can be phones.
    AddOrigin(Origin),
    RemoveOrigin(Origin),
    /// Another system can talk to this API with a secret.
    AddConnection(Box<NewConnection>),
    /// It gets another one.
    NewConnectionSecret {
        connection: ConnectionId,
        secret: SecretHash,
        /// The one before ends at once, with every page that came in with it.
        stolen: bool,
    },
    /// The extension belongs to this connection from now on, or to none. Needs a confirmation only
    /// if it goes to one.
    HandOver {
        extension: ExtensionNumber,
        to: Option<ConnectionId>,
    },
}

/// What one has done, for the audit record and for the mail about it. All names are those of then.
#[derive(Debug)]
pub struct Changed {
    pub action: Action,
    pub office: Option<(OfficeId, String)>,
    pub line: Option<LineIs>,
    /// Its number and its name.
    pub extension: Option<(String, String)>,
    /// A phone that is new.
    pub device: Option<DeviceId>,
    /// The numbers that this is about, if they are not all of those on a line.
    pub numbers: Vec<String>,
    /// Only what is different now.
    pub fields: Vec<Field>,
    /// How many extensions and phones can call outside after this that could not before, once lines
    /// are used.
    pub can_call_outside: Option<(i64, i64)>,
    /// Whether an extension can call outside for longer.
    pub has_more_minutes: bool,
    /// The calls of a line that end with this. `None`: none can.
    pub ends_calls: Option<EndsCalls>,
    /// Not everything does: a newcomer may not, and what only makes people more careful does not.
    pub needs_confirmation: bool,
    /// Somebody asked for what there is already, so there is nothing to record.
    pub is_the_same: bool,
    /// What it means for calls to emergency services, if anything.
    pub emergency: Option<Emergency>,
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

/// What is new.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Made {
    Line(NewPort),
    Office(OfficeId),
    Connection(ConnectionId),
}

/// What a new line was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewPort {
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
    /// Of an office.
    PhoneNetworks,
    DeskPhones,
    OfficeOfPhones,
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
    /// Those that have a line with a route to emergency services. Only if one has lost it.
    EmergencyOffices,
    /// Of the main number.
    Target,
    /// Of the numbers that this is about.
    Targets,
    /// The same while hours are closed.
    WhenClosed,
    Line,
    Numbers,
    Order,
    SiteMinutesADay,
    ExtensionMinutesADay,
    Allowed,
    Shows,
    /// Of one extension.
    OwnMinutesADay,
    /// Where pages that can be phones are from.
    PageAddress,
    /// Of another system. Also the one that an extension belongs to.
    Connection,
    /// What it may do.
    Rights,
    /// The extension numbers that it can give to its people.
    NumberRange,
    /// The networks that its requests come from.
    ComesFrom,
    /// What becomes of the secret that it had.
    OldSecret,
}

impl What {
    fn as_str(self) -> &'static str {
        match self {
            Self::AreaCode => "area_code",
            Self::PhoneNetworks => "phone_networks",
            Self::DeskPhones => "desk_phones",
            Self::OfficeOfPhones => "office_of_phones",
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
            Self::EmergencyOffices => "emergency_offices",
            Self::Target | Self::Targets => "target",
            Self::WhenClosed => "when_closed",
            Self::Line => "line",
            Self::Numbers => "numbers",
            Self::Order => "order",
            Self::SiteMinutesADay => "site_minutes_a_day",
            Self::ExtensionMinutesADay => "extension_minutes_a_day",
            Self::Allowed => "allowed",
            Self::Shows => "shows",
            Self::OwnMinutesADay => "own_minutes_a_day",
            Self::PageAddress => "page_address",
            Self::Connection => "connection",
            Self::Rights => "rights",
            Self::NumberRange => "number_range",
            Self::ComesFrom => "comes_from",
            Self::OldSecret => "old_secret",
        }
    }

    /// At the beginning of a line.
    pub fn in_words(self) -> &'static str {
        match self {
            Self::AreaCode => "Area code",
            Self::PhoneNetworks => "Networks of its phones",
            Self::DeskPhones => "Desk phones",
            Self::OfficeOfPhones => "Office where they stand",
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
            Self::EmergencyOffices => "Offices with a line for calls to emergency services",
            Self::Target => "Calls to the main number go to",
            Self::Targets => "Calls to them go to",
            Self::WhenClosed => "While hours are closed, calls to them go to",
            Self::Line => "Line",
            Self::Numbers => "Numbers",
            Self::Order => "Order of the lines",
            Self::SiteMinutesADay => "Minutes a day for all calls to the outside",
            Self::ExtensionMinutesADay => "Minutes a day for one extension",
            Self::Allowed => "Kinds of numbers that can be called",
            Self::Shows => "Number that people see who are called",
            Self::OwnMinutesADay => "Minutes a day for calls to the outside",
            Self::PageAddress => "Address of pages that can be phones",
            Self::Connection => "Connection of another system",
            Self::Rights => "What it may do",
            Self::NumberRange => "Extension numbers that it can give out",
            Self::ComesFrom => "Networks that its requests come from",
            Self::OldSecret => "The secret that it had",
        }
    }

    /// What it means that there is nothing.
    pub fn if_nothing(self) -> &'static str {
        match self {
            Self::Shows => "the main number of the line",
            Self::OwnMinutesADay => "as many as everybody has",
            Self::OfficeOfPhones => "not known",
            Self::Connection | Self::NumberRange => "none",
            Self::ComesFrom => "anywhere",
            _ => "not set",
        }
    }
}

impl Changed {
    pub(super) fn of(action: Action) -> Self {
        Self {
            action,
            office: None,
            line: None,
            extension: None,
            device: None,
            numbers: Vec::new(),
            fields: Vec::new(),
            can_call_outside: None,
            has_more_minutes: false,
            ends_calls: None,
            needs_confirmation: true,
            is_the_same: false,
            emergency: None,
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

    /// Whether there is something to record.
    pub(super) fn is_anything(&self) -> bool {
        let can_be_bare = match self.action {
            Action::RemoveOffice | Action::ProveLine => true,
            // There may have been none.
            Action::TakeBackProof => self.line.is_some(),
            action => action.is_about_a_newcomer(),
        };
        !self.is_the_same && (!self.fields.is_empty() || can_be_bare)
    }

    /// The numbers that this is about. Of many, only the first five.
    pub fn some_numbers(&self) -> Option<String> {
        (!self.numbers.is_empty()).then(|| some_of(self.numbers.clone()))
    }

    pub(super) fn to_json(&self) -> Option<String> {
        if self.fields.is_empty() {
            return None;
        }
        let fields = self.fields.iter();
        let fields = fields.map(
            |Field { what, from, to }| json!({ "what": what.as_str(), "from": from, "to": to }),
        );
        Some(Value::Array(fields.collect()).to_string())
    }
}

/// How saving one has ended.
#[derive(Debug)]
pub enum Saved {
    /// With what is new.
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
            | Self::LastRoute { .. }
            | Self::Line(_)
            | Self::Office(_)
            | Self::Hours(_)
            | Self::TooManyDevices
            | Self::TooManyOrigins
            | Self::TooManyConnections
            | Self::NoBrowser
            | Self::NotInRange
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
    /// Makes it, unless an extension would show a number that nobody can see any more, or an office
    /// would lose its last route to emergency services and nobody has said that this is meant.
    pub(super) async fn make(
        &self,
        connection: &mut SqliteConnection,
        given: &Given<'_>,
    ) -> Result<Changed, DbError> {
        let unseen = Unseen::read(connection).await?;
        let callers = Callers::read(connection).await?;
        // Once, so that a phone that moves meanwhile does not count.
        let says = (given.engine_says)();
        let before = Routes::read(connection, &says.phones_at).await?;
        let mut changed = self.make_alone(connection, given).await?;
        unseen.may_become(Unseen::read(connection).await?)?;
        let news = callers.news(connection).await?;
        // Whoever has just added somebody need not look for them.
        changed.can_call_outside = news.filter(|_| !changed.action.is_about_a_newcomer());
        let after = Routes::read(connection, &says.phones_at).await?;
        for line in before.new_ways(&after) {
            is_new_way(connection, line, given.now).await?;
        }
        changed.ends_calls = says.calls.that_end(&before.ended_by(&after));
        changed.emergency = before.until(&after);
        let lost = changed.emergency.iter().flat_map(|it| &it.offices);
        let lost: Vec<_> = lost.cloned().collect();
        if lost.is_empty() {
            return Ok(changed);
        }
        let (why, is_meant) = self.may_end_routes();
        if !is_meant {
            return Err(DbError::LastRoute { why, offices: lost });
        }
        // The engine hears with the next site that this is no accident.
        sqlx::query(ROUTE_REMOVED).execute(connection).await?;
        let names = |routes: &Routes| {
            let offices = routes.offices().into_iter();
            let names: Vec<_> = offices.map(|(_, name)| name).collect();
            (!names.is_empty()).then(|| names.join(", "))
        };
        changed.note(What::EmergencyOffices, names(&before), names(&after));
        Ok(changed)
    }

    /// How this can take the last route away from an office, and whether somebody has said that it
    /// may.
    fn may_end_routes(&self) -> (WhyNoRoute, bool) {
        match self {
            Self::ChangeLine {
                without_emergency, ..
            } => (WhyNoRoute::LineMoved, *without_emergency),
            Self::RemoveLine {
                without_emergency, ..
            } => (WhyNoRoute::LineRemoved, *without_emergency),
            Self::RemoveRoute {
                without_emergency, ..
            } => (WhyNoRoute::RouteRemoved, *without_emergency),
            // None of these can do that.
            Self::AddOffice(_)
            | Self::ChangeOffice { .. }
            | Self::RemoveOffice(_)
            | Self::PlaceDeskPhones { .. }
            | Self::AddLine(_)
            | Self::Prove(_)
            | Self::TakeBackProof(_)
            | Self::SetRoute { .. }
            | Self::OrderLines(_)
            | Self::Limits(_)
            | Self::AddNumbers(_)
            | Self::ChangeNumbers(_)
            | Self::RemoveNumbers(_)
            | Self::Outside { .. }
            | Self::Newcomer(_)
            | Self::AddOrigin(_)
            | Self::RemoveOrigin(_)
            | Self::AddConnection(_)
            | Self::NewConnectionSecret { .. }
            | Self::HandOver { .. } => (WhyNoRoute::RouteRemoved, false),
        }
    }

    async fn make_alone(
        &self,
        connection: &mut SqliteConnection,
        given: &Given<'_>,
    ) -> Result<Changed, DbError> {
        match self {
            Self::AddOffice(new) => add_office(connection, given, new).await,
            Self::ChangeOffice { office, to } => change_office(connection, *office, to).await,
            Self::RemoveOffice(office) => remove_office(connection, *office).await,
            Self::PlaceDeskPhones { phones, office } => {
                place_desk_phones(connection, phones, *office).await
            }
            Self::AddLine(new) => add_line(connection, given, new).await,
            Self::ChangeLine { line, to, .. } => change_line(connection, given, *line, to).await,
            Self::RemoveLine {
                line, with_numbers, ..
            } => remove_line(connection, *line, *with_numbers).await,
            Self::Prove(line) => prove(connection, given, *line).await,
            Self::TakeBackProof(line) => take_back(connection, *line).await,
            Self::SetRoute { line, callback } => {
                change_callback(connection, *line, Some(callback)).await
            }
            Self::RemoveRoute { line, .. } => change_callback(connection, *line, None).await,
            Self::OrderLines(order) => order_lines(connection, order).await,
            Self::Limits(to) => change_limits(connection, given.rules, to).await,
            Self::AddNumbers(new) => add_numbers(connection, given, new).await,
            Self::ChangeNumbers(to) => change_numbers(connection, to).await,
            Self::RemoveNumbers(numbers) => remove_numbers(connection, numbers).await,
            Self::Outside { extension, to } => {
                change_outside(connection, given, extension, to).await
            }
            Self::Newcomer(newcomer) => newcomer.come(connection, given).await,
            Self::AddOrigin(origin) => add_origin(connection, given, origin).await,
            Self::RemoveOrigin(origin) => remove_origin(connection, origin).await,
            Self::AddConnection(new) => add_connection(connection, given, new).await,
            Self::NewConnectionSecret {
                connection: id,
                secret,
                stolen,
            } => new_secret(connection, given, *id, secret, *stolen).await,
            Self::HandOver { extension, to } => hand_over(connection, extension, *to).await,
        }
    }
}

impl Db {
    /// Makes this change, looks what is wrong with it, and takes it back. Says what it would do.
    pub async fn try_out(&self, by: &Caller, change: &Change) -> Result<Changed, DbError> {
        let mut site = self.begin_site_change(by).await?;
        let given = self.given(by, SystemTime::now());
        let changed = change.make(&mut site.tx, &given).await?;
        site.check().await?;
        site.tx.rollback().await?;
        Ok(changed)
    }

    /// Makes this change, unless somebody has to confirm it. Then nothing has happened, and this
    /// says what it would do.
    pub async fn make_unconfirmed(
        &self,
        by: &Caller,
        change: &Change,
    ) -> Result<Option<Changed>, DbError> {
        let mut site = self.begin_site_change(by).await?;
        let given = self.given(by, SystemTime::now());
        let changed = change.make(&mut site.tx, &given).await?;
        if changed.needs_confirmation {
            site.check().await?;
            site.tx.rollback().await?;
            return Ok(Some(changed));
        }
        if changed.is_anything() {
            self.record_changed(&mut site.tx, by, &changed).await?;
        }
        site.commit().await?;
        Ok(None)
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
            let changed = change.make(&mut site.tx, &self.given(by, now)).await?;
            if changed.is_anything() {
                self.record_changed(&mut site.tx, by, &changed).await?;
                if let Some(caretaker) = caretaker.filter(|_| changed.needs_confirmation) {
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
