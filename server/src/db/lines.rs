//! Lines to the outside, their numbers, and what can be called over them.
//!
//! Whatever is wrong with a new one is said by the rules in `link::check`, which the engine has as
//! well. Here is only what the engine cannot know, or what a page has to be able to show at the
//! right field.

use std::{net::Ipv4Addr, time::SystemTime};

use ::types::{
    Dialled, FullNumber, GroupId, Net, NumberKind, OfficeId, Private, ScheduleId, Secret, TrunkId,
    limits::{
        CALLS_PER_TRUNK, LOCAL_ADDRESSES_PER_TRUNK, NETWORKS_PER_TRUNK, NUMBERS,
        TRUNK_NETWORK_BITS, TRUNK_PORTS, TRUNKS,
    },
    may_be_named,
};
use link::{Broken, NumberFormat, ShownIn};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::{
    Action, Caller, Db, DbError,
    changes::{Changed, LineIs, Made, NewPort, What},
    connections::ConnectionId,
    extension_id_from, found, from_unix_seconds,
    groups::{Use, User, Uses, Why},
    hours::{self, HoursError},
    offices::{Office, office},
    problem,
    proof::Proven,
    routes::EngineSays,
    text, unix_seconds,
};
use crate::{
    config::MOST_MINUTES,
    signin::vault::{SealedPassword, Vault},
    types::{AreaCode, DisplayName, ExtensionId, ExtensionNumber, Host, LineUser, SecretHash},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub id: TrunkId,
    pub name: DisplayName,
    pub office: OfficeId,
    pub our_port: u16,
    pub main_number: FullNumber,
    pub provider: Provider,
    /// `None` if the provider knows us by our address.
    pub sign_in: Option<LineSignIn>,
    /// How many it takes at once.
    pub calls: u16,
    pub minutes_a_day: u32,
    /// Who is rung when emergency services call back.
    pub callback: Option<ExtensionId>,
    /// `None`: nobody has tried it as it is now.
    pub proven: Option<Proven>,
}

/// How we sign in at the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineSignIn {
    pub user: LineUser,
    /// Whoever wants to know it has to ask the provider. No page and no answer says it.
    pub password: SealedPassword,
    pub password_since: SystemTime,
    /// Whether we tell the provider where we are, or only sign our calls.
    pub register: bool,
}

impl Line {
    /// Whether it has a password that nobody can read any more, because the key of this machine is
    /// gone or is another one.
    pub fn is_unreadable(&self, vault: Option<&Vault>) -> bool {
        let sign_in = self.sign_in.as_ref();
        sign_in.is_some_and(|sign_in| {
            let server = &self.provider.server;
            let opened = vault.and_then(|it| it.open_password(self.id, server, &sign_in.password));
            opened.is_none()
        })
    }
}

/// A line, and the extension without a phone that is to be rung when emergency services call back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NobodyRings {
    pub line: TrunkId,
    pub name: String,
    pub extension: String,
}

/// What stands in the letter of the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub server: Host,
    pub port: Option<u16>,
    pub networks: Vec<Net>,
    pub inside: bool,
    pub domain: Option<Host>,
    pub from_user: Option<LineUser>,
    pub shown_in: ShownIn,
    pub sends: NumberFormat,
}

/// One of our numbers in the public network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Number {
    pub number: FullNumber,
    pub name: Option<DisplayName>,
    pub line: TrunkId,
    pub target: NumberTarget,
    pub when_closed: Option<WhenClosed>,
}

/// Where a call goes instead while these hours are closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WhenClosed {
    pub hours: ScheduleId,
    pub target: NumberTarget,
}

/// The same, as somebody asks for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhenClosedGoesTo {
    pub hours: ScheduleId,
    pub target: NumberGoesTo,
}

/// Where a call to one goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberTarget {
    Extension(ExtensionId),
    Group(GroupId),
    /// The messages of this extension, without ringing.
    Messages(ExtensionId),
    Closed,
    NotInUse,
}

/// The same, as somebody asks for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NumberGoesTo {
    Extension(ExtensionNumber),
    Group(GroupId),
    Messages(ExtensionNumber),
    Closed,
    NotInUse,
}

/// What can be called, and for how many minutes in 24 hours.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Limits {
    pub minutes_a_day: u32,
    pub extension_minutes_a_day: u32,
    pub allowed: Vec<NumberKind>,
}

/// Something with a word of its own, in the database and in the API.
pub trait Word: Copy + 'static {
    const ALL: &'static [Self];

    fn word(self) -> &'static str;

    fn named(word: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|it| it.word() == word)
    }
}

impl Word for ShownIn {
    const ALL: &'static [Self] = &[
        Self::Nowhere,
        Self::From,
        Self::AssertedIdentity,
        Self::RemotePartyId,
    ];

    fn word(self) -> &'static str {
        match self {
            Self::Nowhere => "nowhere",
            Self::From => "from",
            Self::AssertedIdentity => "asserted_identity",
            Self::RemotePartyId => "remote_party_id",
        }
    }
}

impl Word for NumberFormat {
    const ALL: &'static [Self] = &[
        Self::National,
        Self::NationalWithoutZero,
        Self::International,
        Self::InternationalWithPlus,
    ];

    fn word(self) -> &'static str {
        match self {
            Self::National => "national",
            Self::NationalWithoutZero => "national_without_zero",
            Self::International => "international",
            Self::InternationalWithPlus => "international_with_plus",
        }
    }
}

impl Word for NumberKind {
    const ALL: &'static [Self] = &[Self::Landline, Self::Mobile, Self::Shared, Self::Free];

    fn word(self) -> &'static str {
        match self {
            Self::Landline => "landline",
            Self::Mobile => "mobile",
            Self::Shared => "shared",
            Self::Free => "free",
        }
    }
}

/// What the settings of this machine say about lines. No page can change that.
#[derive(Debug, Clone, Default)]
pub struct LineRules {
    /// The settings without which no mail about a change can go out.
    pub no_mail_without: Vec<&'static str>,
    pub most_minutes_a_day: Option<u32>,
}

impl LineRules {
    /// The settings without which nothing can be opened that can cost money.
    pub fn missing(&self) -> Vec<&'static str> {
        let minutes = self.most_minutes_a_day.is_none().then_some(MOST_MINUTES);
        let mail = self.no_mail_without.iter().copied();
        mail.chain(minutes).collect()
    }

    pub(super) fn may_open(&self) -> Result<(), DbError> {
        match &self.missing()[..] {
            [] => Ok(()),
            missing => Err(LineError::SettingMissing(missing.to_vec()).into()),
        }
    }

    /// Without the setting, nothing is allowed. It never means that there is no end.
    pub(super) fn allow_minutes(&self, field: &'static str, minutes: u32) -> Result<(), DbError> {
        let most = self.most_minutes_a_day.unwrap_or_default();
        if minutes > most {
            return Err(LineError::TooManyMinutes { field, most }.into());
        }
        Ok(())
    }
}

/// What a change goes by that is not in the database.
#[derive(Clone, Copy)]
pub(super) struct Given<'a> {
    pub rules: &'a LineRules,
    pub vault: Option<&'a Vault>,
    /// Of whoever makes it.
    pub session: Option<&'a SecretHash>,
    /// That of their account, or nothing.
    pub name: &'a str,
    /// The connection of another system that makes it, which acts on its own extensions alone.
    pub connection: Option<ConnectionId>,
    pub now: SystemTime,
    pub engine_says: &'a (dyn Fn() -> EngineSays + Send + Sync),
}

impl Given<'_> {
    fn seal(
        &self,
        line: TrunkId,
        server: &Host,
        new: &NewSignIn,
        password: &Secret,
    ) -> Result<LineSignIn, DbError> {
        let vault = self.vault.ok_or(LineError::NoKey)?;
        Ok(LineSignIn {
            user: new.user.clone(),
            password: vault.seal_password(line, server, password),
            password_since: self.now,
            register: new.register,
        })
    }

    /// What the line has after this. A password goes only to the provider that it was entered for,
    /// so another server needs it again. So no line is without one, and a slip does not end calls
    /// to emergency services on it.
    fn sign_in_after(
        &self,
        before: &Line,
        server: &Host,
        new: Option<&Option<NewSignIn>>,
    ) -> Result<Option<LineSignIn>, DbError> {
        let is_same_server = before.provider.server.is_same(server);
        let had = before.sign_in.as_ref().filter(|_| is_same_server);
        match new {
            None if before.sign_in.is_some() && !is_same_server => {
                Err(LineError::PasswordNeeded.into())
            }
            None => Ok(before.sign_in.clone()),
            Some(None) => Ok(None),
            Some(Some(new)) => {
                if let Some(password) = &new.password {
                    return Ok(Some(self.seal(before.id, server, new, password)?));
                }
                // The engine goes on with the one that it has only for the same name.
                let is_kept =
                    |had: &&LineSignIn| had.user == new.user || !before.is_unreadable(self.vault);
                let had = had.filter(is_kept).ok_or(LineError::PasswordNeeded)?;
                Ok(Some(LineSignIn {
                    user: new.user.clone(),
                    register: new.register,
                    ..had.clone()
                }))
            }
        }
    }
}

/// Why a change to lines cannot be made. A place in a list is counted from 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineError {
    SettingMissing(Vec<&'static str>),
    TooManyMinutes {
        /// As the API calls it.
        field: &'static str,
        most: u32,
    },
    LinesFull,
    NumbersFull,
    NameExists,
    NumberExists(Place),
    /// None of the site.
    NoSuchNumber(Place),
    /// The request has it more than once.
    NumberTwice(Place),
    NoSuchLine,
    NoSuchOffice,
    NoSuchTarget(Place),
    NoSuchCallback,
    /// The office of the line has none, so nobody would know what eight digits mean.
    NoAreaCode,
    /// The office has another one already.
    OtherAreaCode,
    /// It is none, or an emergency number.
    NotANumber(Place),
    /// It only takes calls.
    NotShowable(Place),
    /// The line of this number always shows its main number.
    NeverShown(Place),
    NotOnThisLine,
    /// No provider can be there.
    Nobody(Place),
    /// This is a network of our own, and nobody has said that the provider is there.
    Private(Place),
    TooManyPrivate,
    /// A provider in a network of our own, by its name.
    NeedsAddress,
    /// It goes to another server, or nobody can read the one that is stored.
    PasswordNeeded,
    /// The key of this machine cannot be read, so nothing can be sealed.
    NoKey,
    /// The first line brings the limits, and no other does.
    Limits,
    /// Not each line once.
    Order,
    /// Nobody has called over the line as it is now, or nobody was heard.
    NoTestCall,
}

/// Where in the request something stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub field: &'static str,
    pub at: Option<usize>,
}

impl Place {
    pub const fn field(field: &'static str) -> Self {
        Self { field, at: None }
    }

    pub const fn at(field: &'static str, at: usize) -> Self {
        Self {
            field,
            at: Some(at),
        }
    }
}

const MAIN_NUMBER: Place = Place::field("main_number");

impl From<LineError> for DbError {
    fn from(error: LineError) -> Self {
        Self::Line(error)
    }
}

/// A line as somebody asks for it. It brings all that it needs, because a code for the confirmation
/// works once, and the next one can take half a minute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLine {
    pub name: DisplayName,
    pub office: OfficeId,
    /// For an office that has none yet.
    pub area_code: Option<AreaCode>,
    pub provider: Provider,
    pub sign_in: Option<NewSignIn>,
    pub calls: u16,
    pub minutes_a_day: u32,
    pub main_number: Dialled,
    pub target: NumberGoesTo,
    pub callback: Option<ExtensionNumber>,
    /// With the first line.
    pub limits: Option<Limits>,
}

/// What a line signs in with from now on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSignIn {
    pub user: LineUser,
    /// `None`: the one that is stored stays. A new line has none yet.
    pub password: Option<Secret>,
    pub register: bool,
}

/// What is `None` stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineChange {
    pub office: Option<OfficeId>,
    pub server: Option<Host>,
    pub port: Option<Option<u16>>,
    pub networks: Option<Vec<Net>>,
    pub inside: Option<bool>,
    pub domain: Option<Option<Host>>,
    pub from_user: Option<Option<LineUser>>,
    pub sign_in: Option<Option<NewSignIn>>,
    pub shown_in: Option<ShownIn>,
    pub sends: Option<NumberFormat>,
    pub calls: Option<u16>,
    pub minutes_a_day: Option<u32>,
    pub main_number: Option<Dialled>,
}

impl LineChange {
    /// All of it but the main number, which has to be looked up, and the sign-in, which has to be
    /// sealed.
    fn apply_to(&self, line: &mut Line) {
        fn put<T: Clone>(to: &mut T, new: Option<&T>) {
            if let Some(new) = new {
                *to = new.clone();
            }
        }
        let provider = &mut line.provider;
        put(&mut provider.server, self.server.as_ref());
        put(&mut provider.port, self.port.as_ref());
        put(&mut provider.networks, self.networks.as_ref());
        put(&mut provider.inside, self.inside.as_ref());
        put(&mut provider.domain, self.domain.as_ref());
        put(&mut provider.from_user, self.from_user.as_ref());
        put(&mut provider.shown_in, self.shown_in.as_ref());
        put(&mut provider.sends, self.sends.as_ref());
        put(&mut line.office, self.office.as_ref());
        put(&mut line.calls, self.calls.as_ref());
        put(&mut line.minutes_a_day, self.minutes_a_day.as_ref());
    }
}

impl Db {
    pub(super) fn given<'a>(&'a self, by: &'a Caller, now: SystemTime) -> Given<'a> {
        Given {
            rules: &self.rules,
            vault: self.vault(),
            session: by.session.as_ref(),
            name: by.who.name(),
            connection: by.who.connection(),
            now,
            engine_says: &*self.engine_says,
        }
    }

    pub async fn lines(&self) -> Result<Vec<Line>, DbError> {
        read_lines(&mut *self.pool.acquire().await?, &mut Vec::new()).await
    }

    /// The lines with a password that nobody can read any more.
    pub async fn lines_without_password(&self) -> Result<Vec<Line>, DbError> {
        let mut lines = self.lines().await?;
        lines.retain(|line| line.is_unreadable(self.vault()));
        Ok(lines)
    }

    /// The lines whose extension for calls back from emergency services has no phone. Its last one
    /// may be stolen, so it can be removed all the same.
    pub async fn callbacks_without_phone(&self) -> Result<Vec<NobodyRings>, DbError> {
        let rows = sqlx::query(
            "SELECT l.id, l.name, e.number FROM lines l JOIN extensions e ON e.id = l.callback \
             WHERE NOT EXISTS (SELECT 1 FROM devices d WHERE d.extension_id = e.id) \
             ORDER BY l.place, l.id",
        )
        .fetch_all(&self.pool)
        .await?;
        let lines = rows.iter().map(|row| {
            let column = |name| {
                let text = row.try_get(name).map(String::from_utf8_lossy);
                text.map(|text| text.into_owned())
            };
            Ok(NobodyRings {
                line: TrunkId(row.try_get("id")?),
                name: column("name")?,
                extension: column("number")?,
            })
        });
        Ok(lines.collect::<Result<_, sqlx::Error>>()?)
    }

    /// The port that a new line would get. `None` if there is no room for one.
    pub async fn next_port(&self) -> Result<Option<u16>, DbError> {
        free_port(&mut *self.pool.acquire().await?).await
    }

    /// Only the name, which nobody has to confirm.
    pub async fn rename_line(
        &self,
        by: &Caller,
        id: TrunkId,
        name: &DisplayName,
    ) -> Result<(), DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        // As it was until now, because that is what people know.
        let before = name_of(tx, id).await?;
        no_other_line_has(tx, name, Some(id)).await?;
        sqlx::query("UPDATE lines SET name = ? WHERE id = ?")
            .bind(name.as_str())
            .bind(id.0)
            .execute(&mut **tx)
            .await?;
        self.record_line(tx, by, Action::RenameLine, id, &before)
            .await?;
        change.commit().await
    }
}

/// Adds one, with its main number, and with what its office and the site need for it.
pub(super) async fn add_line(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    new: &NewLine,
) -> Result<Changed, DbError> {
    let rules = given.rules;
    rules.may_open()?;
    let row = sqlx::query(
        "SELECT (SELECT count(*) FROM lines) AS lines, (SELECT count(*) FROM numbers) AS numbers, \
         (SELECT ifnull(max(place), 0) FROM lines) AS last",
    )
    .fetch_one(&mut *connection)
    .await?;
    let count = |column| Ok::<_, sqlx::Error>(usize::try_from(row.try_get::<i64, _>(column)?).ok());
    if count("lines")?.is_none_or(|lines| lines >= TRUNKS) {
        return Err(LineError::LinesFull.into());
    }
    if count("numbers")?.is_none_or(|numbers| numbers >= NUMBERS) {
        return Err(LineError::NumbersFull.into());
    }
    let place = row.try_get::<i64, _>("last")?.saturating_add(1);
    no_other_line_has(connection, &new.name, None).await?;
    check_provider(&new.provider)?;
    rules.allow_minutes("minutes_a_day", new.minutes_a_day)?;

    let mut changed = Changed::of(Action::AddLine);
    let home = office_of_line(connection, new.office).await?;
    let (area_code, main_number) = numbering(&home, new)?;
    if home.area_code.is_none() {
        sqlx::query("UPDATE offices SET area_code = ? WHERE id = ?")
            .bind(area_code.as_str())
            .bind(home.id.0)
            .execute(&mut *connection)
            .await?;
        let to = Some(area_code.as_str().to_owned());
        changed.note(What::AreaCode, None, to);
    }
    is_new_number(connection, &main_number, Place::field("main_number")).await?;
    put_first_limits(connection, rules, new.limits.as_ref(), &mut changed).await?;

    let id = next_id(connection, given.now).await?;
    let sign_in = new.sign_in.as_ref().map(|new_one| {
        let password = new_one.password.as_ref();
        let password = password.ok_or(LineError::PasswordNeeded)?;
        given.seal(id, &new.provider.server, new_one, password)
    });
    let line = Line {
        id,
        name: new.name.clone(),
        office: home.id,
        our_port: free_port(connection).await?.ok_or(LineError::LinesFull)?,
        main_number,
        provider: new.provider.clone(),
        sign_in: sign_in.transpose()?,
        calls: new.calls,
        minutes_a_day: new.minutes_a_day,
        callback: callback(connection, new.callback.as_ref()).await?,
        proven: None,
    };
    insert_line(connection, place, &line).await?;
    let target = Place::field("target");
    insert_number(
        connection,
        &line.main_number,
        line.id,
        None,
        &new.target,
        target,
    )
    .await?;
    let mut words = InWords { connection };
    let to = words.line(&line, &[]).await?;
    changed.note_all(None, Some(to));
    let goes_to = words.goes_to(&new.target).await?;
    changed.note(What::Target, None, Some(goes_to));
    changed.office = Some((home.id, home.name.to_string()));
    changed.made = Some(Made::Line(NewPort {
        id: line.id,
        our_port: line.our_port,
    }));
    changed.line = Some(LineIs::of(&line));
    Ok(changed)
}

/// What people leave out when they dial from this office, and the main number read with it.
fn numbering(home: &Office, new: &NewLine) -> Result<(AreaCode, FullNumber), DbError> {
    let area_code = match (home.area_code, new.area_code) {
        (Some(has), Some(wanted)) if has != wanted => {
            return Err(LineError::OtherAreaCode.into());
        }
        (has, wanted) => has.or(wanted),
    };
    let place = Place::field("main_number");
    let number = our_number(&new.main_number, area_code, place)?;
    if !number.can_be_shown() {
        return Err(LineError::NotShowable(MAIN_NUMBER).into());
    }
    let area_code = area_code.or_else(|| area_code_in(&number));
    let area_code = area_code.ok_or(LineError::NoAreaCode)?;
    Ok((area_code, number))
}

/// That of a number at a place in Australia. A mobile has none.
fn area_code_in(number: &FullNumber) -> Option<AreaCode> {
    let national = number.national();
    AreaCode::parse(national.get(..2)?).ok()
}

/// One of ours, as somebody has written it.
pub(super) fn our_number(
    written: &Dialled,
    area_code: Option<AreaCode>,
    place: Place,
) -> Result<FullNumber, DbError> {
    let area_code = area_code.map_or("", AreaCode::as_str);
    let number = FullNumber::read(written, area_code);
    number
        .filter(|_| written.emergency().is_none())
        .ok_or_else(|| LineError::NotANumber(place).into())
}

/// Changes what a line has, but not its name.
pub(super) async fn change_line(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    id: TrunkId,
    to: &LineChange,
) -> Result<Changed, DbError> {
    let rules = given.rules;
    let before = line(connection, id).await?;
    let mut after = before.clone();
    to.apply_to(&mut after);
    if opens(&before, &after) {
        rules.may_open()?;
    }
    if after.minutes_a_day > before.minutes_a_day {
        rules.allow_minutes("minutes_a_day", after.minutes_a_day)?;
    }
    if after.provider != before.provider {
        check_provider(&after.provider)?;
    }
    let new = to.sign_in.as_ref();
    after.sign_in = given.sign_in_after(&before, &after.provider.server, new)?;
    let home = office_of_line(connection, after.office).await?;
    if home.area_code.is_none() && after.office != before.office {
        return Err(LineError::NoAreaCode.into());
    }
    if let Some(number) = &to.main_number {
        let place = Place::field("main_number");
        after.main_number = our_number(number, home.area_code, place)?;
        let number = sqlx::query("SELECT 1 FROM numbers WHERE number = ? AND line = ?")
            .bind(after.main_number.as_str())
            .bind(id.0)
            .fetch_optional(&mut *connection)
            .await?;
        if number.is_none() {
            return Err(LineError::NotOnThisLine.into());
        }
        if !after.main_number.can_be_shown() {
            return Err(LineError::NotShowable(MAIN_NUMBER).into());
        }
    }
    update_line(connection, &after).await?;
    let mut changed = Changed::of(Action::ChangeLine);
    let mut words = InWords { connection };
    let from = words.line(&before, &after.provider.networks).await?;
    let to = words.line(&after, &before.provider.networks).await?;
    changed.note_all(Some(from), Some(to));
    if let (Some(before), Some(after)) = (&before.sign_in, &after.sign_in) {
        if before.user != after.user {
            changed.note_only(What::User);
        }
        // Also if it is the same as before, because nobody finds out here what it was.
        if before.password != after.password {
            changed.note_only(What::Password);
        }
    }
    changed.office = Some((home.id, home.name.to_string()));
    changed.line = Some(LineIs::of(&after));
    Ok(changed)
}

/// Whether something can be called, or can call, after this that could not before.
fn opens(before: &Line, after: &Line) -> bool {
    let was_there = |net: &Net| before.provider.networks.iter().any(|it| net.is_inside(it));
    !before.provider.server.is_same(&after.provider.server)
        || !after.provider.networks.iter().all(was_there)
        || after.minutes_a_day > before.minutes_a_day
}

/// Takes one away, with its main number. If it has others, somebody has to say that those go too.
pub(super) async fn remove_line(
    connection: &mut SqliteConnection,
    id: TrunkId,
    with_numbers: bool,
) -> Result<Changed, DbError> {
    let (line, office) = as_stored(connection, id).await?;
    let rows = sqlx::query(
        "SELECT number, name FROM numbers WHERE line = ? AND number <> ? ORDER BY number",
    )
    .bind(id.0)
    .bind(&line.main_number)
    .fetch_all(&mut *connection)
    .await?;
    let others = rows.iter().map(|row| {
        let number = String::from_utf8_lossy(row.try_get("number")?).into_owned();
        let name: Option<&[u8]> = row.try_get("name")?;
        let name = name.map_or_else(|| number.clone(), |it| String::from_utf8_lossy(it).into());
        Ok((number, name))
    });
    let others = others.collect::<Result<Vec<_>, sqlx::Error>>()?;
    if !others.is_empty() && !with_numbers {
        let used = others.into_iter().map(|(number, name)| Use {
            user: User::Number(number),
            name,
            why: Why::Line,
        });
        return Err(DbError::InUse(Uses::of(used.collect())));
    }
    for sql in [
        "DELETE FROM numbers WHERE line = ?",
        "DELETE FROM lines WHERE id = ?",
    ] {
        sqlx::query(sql)
            .bind(id.0)
            .execute(&mut *connection)
            .await?;
    }
    let mut changed = Changed::of(Action::RemoveLine);
    changed.note(What::Server, Some(line.server.clone()), None);
    changed.note(What::MainNumber, Some(line.main_number.clone()), None);
    if !others.is_empty() {
        let numbers = others.into_iter().map(|(number, _)| number).collect();
        changed.note(What::Numbers, Some(some_of(numbers)), None);
    }
    changed.office = Some(office);
    changed.line = Some(line);
    Ok(changed)
}

/// What people know of it, and its office. As they are stored, because one that is not valid must
/// not stay for that.
pub(super) async fn as_stored(
    connection: &mut SqliteConnection,
    id: TrunkId,
) -> Result<(LineIs, (OfficeId, String)), DbError> {
    let row = sqlx::query(
        "SELECT l.name, l.server, l.main_number, l.office, o.name AS office_name FROM lines l \
         JOIN offices o ON o.id = l.office WHERE l.id = ?",
    )
    .bind(id.0)
    .fetch_optional(connection)
    .await?
    .ok_or(DbError::NotFound)?;
    let column =
        |name| Ok::<_, sqlx::Error>(String::from_utf8_lossy(row.try_get(name)?).into_owned());
    let line = LineIs {
        id,
        name: column("name")?,
        server: column("server")?,
        main_number: column("main_number")?,
    };
    let office = OfficeId(row.try_get("office")?);
    Ok((line, (office, column("office_name")?)))
}

/// Calls to the outside try them in this order from now on.
pub(super) async fn order_lines(
    connection: &mut SqliteConnection,
    order: &[TrunkId],
) -> Result<Changed, DbError> {
    let rows = sqlx::query("SELECT id, name FROM lines ORDER BY place, id")
        .fetch_all(&mut *connection)
        .await?;
    let lines = rows.iter().map(|row| {
        let name = String::from_utf8_lossy(row.try_get("name")?).into_owned();
        Ok((row.try_get("id")?, name))
    });
    let lines = lines.collect::<Result<Vec<(i64, String)>, sqlx::Error>>()?;
    let mut names = Vec::new();
    for (place, id) in order.iter().enumerate() {
        let is_twice = order.iter().skip(place + 1).any(|other| other == id);
        let line = lines.iter().find(|(line, _)| *line == i64::from(id.0));
        let (Some((_, name)), false) = (line, is_twice) else {
            return Err(LineError::Order.into());
        };
        names.push(name.clone());
    }
    if order.len() != lines.len() {
        return Err(LineError::Order.into());
    }
    for (place, id) in (1_i64..).zip(order) {
        sqlx::query("UPDATE lines SET place = ? WHERE id = ?")
            .bind(place)
            .bind(id.0)
            .execute(&mut *connection)
            .await?;
    }
    let mut changed = Changed::of(Action::OrderLines);
    let before: Vec<_> = lines.into_iter().map(|(_, name)| name).collect();
    changed.note(What::Order, Some(before.join(", ")), Some(names.join(", ")));
    Ok(changed)
}

/// What can be called, and for how long.
pub(super) async fn change_limits(
    connection: &mut SqliteConnection,
    rules: &LineRules,
    to: &Limits,
) -> Result<Changed, DbError> {
    let before = read_limits(connection, &mut Vec::new()).await?;
    let before = before.ok_or(LineError::Limits)?;
    let is_new = |kind: &NumberKind| !before.allowed.contains(kind);
    let minutes = [
        ("minutes_a_day", before.minutes_a_day, to.minutes_a_day),
        (
            "extension_minutes_a_day",
            before.extension_minutes_a_day,
            to.extension_minutes_a_day,
        ),
    ];
    let more = minutes.iter().filter(|(_, before, to)| to > before);
    if more.clone().count() > 0 || to.allowed.iter().any(is_new) {
        rules.may_open()?;
    }
    for (field, _, to) in more {
        rules.allow_minutes(field, *to)?;
    }
    put_limits(connection, to).await?;
    let mut changed = Changed::of(Action::ChangeLimits);
    changed.note_limits(Some(&before), to);
    Ok(changed)
}

async fn put_first_limits(
    connection: &mut SqliteConnection,
    rules: &LineRules,
    limits: Option<&Limits>,
    changed: &mut Changed,
) -> Result<(), DbError> {
    let before = read_limits(connection, &mut Vec::new()).await?;
    let limits = match (before, limits) {
        (None, Some(limits)) => limits,
        (Some(_), None) => return Ok(()),
        (None, None) | (Some(_), Some(_)) => return Err(LineError::Limits.into()),
    };
    rules.allow_minutes("limits.minutes_a_day", limits.minutes_a_day)?;
    let field = "limits.extension_minutes_a_day";
    rules.allow_minutes(field, limits.extension_minutes_a_day)?;
    put_limits(connection, limits).await?;
    changed.note_limits(None, limits);
    Ok(())
}

async fn put_limits(connection: &mut SqliteConnection, limits: &Limits) -> Result<(), DbError> {
    sqlx::query(
        "REPLACE INTO limits (one, minutes_a_day, extension_minutes_a_day, allowed) \
         VALUES (1, ?, ?, ?)",
    )
    .bind(limits.minutes_a_day)
    .bind(limits.extension_minutes_a_day)
    .bind(words(&limits.allowed).join(" "))
    .execute(connection)
    .await?;
    Ok(())
}

pub(super) fn words<T: Word>(of: &[T]) -> Vec<&'static str> {
    of.iter().map(|it| it.word()).collect()
}

/// What the check of the site does not say, or not for the right field.
fn check_provider(provider: &Provider) -> Result<(), DbError> {
    check_server(provider)?;
    let mut private = 0_u128;
    for (at, net) in provider.networks.iter().enumerate() {
        let place = Place::at("networks", at);
        if net.has_nobody() {
            return Err(LineError::Nobody(place).into());
        }
        let here = net.private_addresses();
        // Whoever is in there counts as the provider, without a password. The usual mistake is to
        // enter the network of the office.
        if here > 0 && !provider.inside {
            return Err(LineError::Private(place).into());
        }
        private = private.saturating_add(here);
    }
    // With more of them, the engine takes all of this for the network of an office.
    if usize::try_from(private).is_ok_and(|private| private <= LOCAL_ADDRESSES_PER_TRUNK) {
        Ok(())
    } else {
        Err(LineError::TooManyPrivate.into())
    }
}

fn check_server(provider: &Provider) -> Result<(), LineError> {
    let place = Place::field("server");
    let Ok(address) = provider.server.as_str().parse::<Ipv4Addr>() else {
        return match (provider.server.leads_nowhere(), provider.inside) {
            (true, _) => Err(LineError::Nobody(place)),
            // Nobody would know which of our networks it is in.
            (false, true) => Err(LineError::NeedsAddress),
            (false, false) => Ok(()),
        };
    };
    let may_be = |private| may_be_named(address.into(), &[], &[], private);
    if !may_be(Private::Allowed) {
        return Err(LineError::Nobody(place));
    }
    if provider.inside || may_be(Private::Refused) {
        Ok(())
    } else {
        Err(LineError::Private(place))
    }
}

/// The clock is in it so that a copy of the database that was put back does not give an ID again
/// that was given after the copy was made. What the engine knows about a line goes by it.
async fn next_id(connection: &mut SqliteConnection, now: SystemTime) -> Result<TrunkId, DbError> {
    let row = sqlx::query("UPDATE site SET last_line = max(last_line + 1, ?) RETURNING last_line")
        .bind(unix_seconds(now))
        .fetch_one(connection)
        .await?;
    let id = u32::try_from(row.try_get::<i64, _>("last_line")?);
    Ok(TrunkId(
        id.map_err(|_| DbError::Corrupt("last ID of a line"))?,
    ))
}

/// The lowest one that no line has. It stays with the line, because the provider and the firewall
/// go by it.
async fn free_port(connection: &mut SqliteConnection) -> Result<Option<u16>, DbError> {
    let rows = sqlx::query("SELECT our_port FROM lines")
        .fetch_all(connection)
        .await?;
    let used = rows.iter().map(|row| row.try_get("our_port"));
    let used = used.collect::<Result<Vec<i64>, _>>()?;
    let mut ports = TRUNK_PORTS;
    Ok(ports.find(|port| !used.contains(&i64::from(*port))))
}

pub(super) async fn office_of_line(
    connection: &mut SqliteConnection,
    id: OfficeId,
) -> Result<Office, DbError> {
    office(connection, id).await.map_err(|error| match error {
        DbError::NotFound => LineError::NoSuchOffice.into(),
        other => other,
    })
}

pub(super) async fn callback(
    connection: &mut SqliteConnection,
    number: Option<&ExtensionNumber>,
) -> Result<Option<ExtensionId>, DbError> {
    let Some(number) = number else {
        return Ok(None);
    };
    let extension = extension(connection, number).await?;
    Ok(Some(extension.ok_or(LineError::NoSuchCallback)?))
}

async fn extension(
    connection: &mut SqliteConnection,
    number: &ExtensionNumber,
) -> Result<Option<ExtensionId>, DbError> {
    let row = sqlx::query("SELECT id FROM extensions WHERE number = ?")
        .bind(number.as_str())
        .fetch_optional(connection)
        .await?;
    match row {
        Some(row) => extension_id_from(&row, "id"),
        None => Ok(None),
    }
}

async fn no_other_line_has(
    connection: &mut SqliteConnection,
    name: &DisplayName,
    except: Option<TrunkId>,
) -> Result<(), DbError> {
    let other = sqlx::query("SELECT 1 FROM lines WHERE name = ? AND id IS NOT ?")
        .bind(name.as_str())
        .bind(except.map(|id| id.0))
        .fetch_optional(connection)
        .await?;
    other.map_or(Ok(()), |_| Err(LineError::NameExists.into()))
}

pub(super) async fn is_new_number(
    connection: &mut SqliteConnection,
    number: &FullNumber,
    place: Place,
) -> Result<(), DbError> {
    let other = sqlx::query("SELECT 1 FROM numbers WHERE number = ?")
        .bind(number.as_str())
        .fetch_optional(connection)
        .await?;
    other.map_or(Ok(()), |_| Err(LineError::NumberExists(place).into()))
}

async fn insert_line(
    connection: &mut SqliteConnection,
    place: i64,
    line: &Line,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO lines (id, place, name, our_port, callback, office, server, networks, inside, \
                            shown_in, sends, main_number, calls, minutes_a_day, as_it_is_since) \
         VALUES (?, ?, ?, ?, ?, ?, '', '', 0, 'nowhere', 'national', ?, 0, 0, 0)",
    )
    .bind(line.id.0)
    .bind(place)
    .bind(line.name.as_str())
    .bind(line.our_port)
    .bind(line.callback.map(|id| id.to_string()))
    .bind(line.office.0)
    .bind(line.main_number.as_str())
    .execute(&mut *connection)
    .await?;
    update_line(connection, line).await
}

/// Everything that can change with a confirmation, apart from who is called back, and what somebody
/// has found out about it.
async fn update_line(connection: &mut SqliteConnection, line: &Line) -> Result<(), DbError> {
    let provider = &line.provider;
    let networks: Vec<_> = provider.networks.iter().map(Net::to_string).collect();
    let sign_in = line.sign_in.as_ref();
    let result = sqlx::query(
        "UPDATE lines SET office = ?, server = ?, port = ?, networks = ?, inside = ?, domain = ?, \
         from_user = ?, user = ?, password = ?, password_since = ?, register = ?, shown_in = ?, \
         sends = ?, main_number = ?, calls = ?, minutes_a_day = ? WHERE id = ?",
    )
    .bind(line.office.0)
    .bind(provider.server.as_str())
    .bind(provider.port)
    .bind(networks.join(" "))
    .bind(provider.inside)
    .bind(provider.domain.as_ref().map(Host::as_str))
    .bind(provider.from_user.as_ref().map(LineUser::as_str))
    .bind(sign_in.map(|it| it.user.as_str()))
    .bind(sign_in.map(|it| it.password.as_bytes()))
    .bind(sign_in.map(|it| unix_seconds(it.password_since)))
    .bind(sign_in.map(|it| it.register))
    .bind(provider.shown_in.word())
    .bind(provider.sends.word())
    .bind(line.main_number.as_str())
    .bind(line.calls)
    .bind(line.minutes_a_day)
    .bind(line.id.0)
    .execute(connection)
    .await?;
    found(result.rows_affected())
}

pub(super) async fn insert_number(
    connection: &mut SqliteConnection,
    number: &FullNumber,
    line: TrunkId,
    name: Option<&DisplayName>,
    target: &NumberGoesTo,
    place: Place,
) -> Result<(), DbError> {
    let (goes_to, extension, group) = resolve(connection, target, place).await?;
    sqlx::query(
        "INSERT INTO numbers (number, line, name, goes_to, extension_id, group_id) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(number.as_str())
    .bind(line.0)
    .bind(name.map(DisplayName::as_str))
    .bind(goes_to)
    .bind(extension.map(|id| id.to_string()))
    .bind(group.map(|id| id.0))
    .execute(connection)
    .await?;
    Ok(())
}

/// What stands in the three columns for it.
pub(super) async fn resolve(
    connection: &mut SqliteConnection,
    target: &NumberGoesTo,
    place: Place,
) -> Result<(&'static str, Option<ExtensionId>, Option<GroupId>), DbError> {
    let missing = || DbError::from(LineError::NoSuchTarget(place));
    Ok(match target {
        NumberGoesTo::Extension(number) => {
            let id = extension(connection, number).await?;
            ("extension", Some(id.ok_or_else(missing)?), None)
        }
        NumberGoesTo::Messages(number) => {
            let id = extension(connection, number).await?;
            ("messages", Some(id.ok_or_else(missing)?), None)
        }
        NumberGoesTo::Group(id) => {
            let group = sqlx::query("SELECT 1 FROM groups WHERE id = ?")
                .bind(id.0)
                .fetch_optional(connection)
                .await?;
            group.ok_or_else(missing)?;
            ("group", None, Some(*id))
        }
        NumberGoesTo::Closed => ("closed", None, None),
        NumberGoesTo::NotInUse => ("not_in_use", None, None),
    })
}

/// The hours, and what stands in the three columns for where calls go while they are closed.
pub(super) struct ClosedColumns {
    pub hours: Option<u32>,
    pub goes_to: Option<&'static str>,
    pub extension: Option<String>,
    pub group: Option<u32>,
}

pub(super) async fn resolve_closed(
    connection: &mut SqliteConnection,
    to: Option<&WhenClosedGoesTo>,
    hours: Place,
    target: Place,
) -> Result<ClosedColumns, DbError> {
    let Some(to) = to else {
        return Ok(ClosedColumns {
            hours: None,
            goes_to: None,
            extension: None,
            group: None,
        });
    };
    hours::name_of(connection, to.hours)
        .await
        .map_err(|error| match error {
            DbError::NotFound => HoursError::NotThere(hours).into(),
            other => other,
        })?;
    let (goes_to, extension, group) = resolve(connection, &to.target, target).await?;
    Ok(ClosedColumns {
        hours: Some(to.hours.0),
        goes_to: Some(goes_to),
        extension: extension.map(|id| id.to_string()),
        group: group.map(|id| id.0),
    })
}

/// For the record and the mail: where calls to a number go. The first is the word that is stored
/// for it, and the second is the number of the extension or the name of the group.
pub(super) fn target_in_words(kind: &str, who: &str) -> String {
    match kind {
        "extension" => format!("extension {who}"),
        "messages" => format!("voicemail of extension {who}"),
        "group" => format!("group {who}"),
        "closed" => "closed".into(),
        _ => "not in use".into(),
    }
}

pub(super) fn closed_in_words(target: &str, hours: &str) -> String {
    format!("{target}, by the hours {hours}")
}

/// The first five, because the others help nobody in a mail.
pub(super) fn some_of(mut all: Vec<String>) -> String {
    const MOST: usize = 5;
    let more = all.len().saturating_sub(MOST);
    all.truncate(MOST);
    let some = all.join(", ");
    if more > 0 {
        format!("{some} and {more} more")
    } else {
        some
    }
}

/// The first five. Those that are not among the others, which it had before or has afterwards, come
/// first, or a list of more than five could change unseen.
pub(super) fn networks_in_words(networks: &[Net], others: &[Net]) -> Option<String> {
    let (new, both): (Vec<_>, Vec<_>) = networks.iter().partition(|net| !others.contains(net));
    let all: Vec<_> = new.into_iter().chain(both).map(Net::to_string).collect();
    (!all.is_empty()).then(|| some_of(all))
}

/// How people know what a line has.
pub(super) struct InWords<'a> {
    pub connection: &'a mut SqliteConnection,
}

impl InWords<'_> {
    /// Each field that a line can have, with nothing where it has nothing.
    /// Networks that are not among the `others` come first.
    async fn line(
        &mut self,
        line: &Line,
        others: &[Net],
    ) -> Result<Vec<(What, Option<String>)>, DbError> {
        let provider = &line.provider;
        let office = office(self.connection, line.office).await?;
        let callback = match line.callback {
            Some(id) => Some(self.extension(id).await?),
            None => None,
        };
        let yes_or_no = |yes: bool| if yes { "yes" } else { "no" };
        let register = line.sign_in.as_ref().map(|it| yes_or_no(it.register));
        Ok(vec![
            (What::Office, Some(office.name.to_string())),
            (What::Server, Some(provider.server.to_string())),
            (What::Port, provider.port.map(|port| port.to_string())),
            (
                What::Networks,
                networks_in_words(&provider.networks, others),
            ),
            (What::Inside, Some(yes_or_no(provider.inside).into())),
            (What::Domain, provider.domain.as_ref().map(Host::to_string)),
            (
                What::FromUser,
                provider.from_user.as_ref().map(LineUser::to_string),
            ),
            (What::SignIn, Some(yes_or_no(line.sign_in.is_some()).into())),
            (What::Register, register.map(Into::into)),
            (What::ShownIn, Some(provider.shown_in.word().into())),
            (What::Sends, Some(provider.sends.word().into())),
            (What::MainNumber, Some(line.main_number.to_string())),
            (What::Calls, Some(line.calls.to_string())),
            (What::MinutesADay, Some(line.minutes_a_day.to_string())),
            (What::Callback, callback),
        ])
    }

    /// One that is there.
    pub async fn goes_to(&mut self, target: &NumberGoesTo) -> Result<String, DbError> {
        Ok(match target {
            NumberGoesTo::Extension(number) => target_in_words("extension", number.as_str()),
            NumberGoesTo::Messages(number) => target_in_words("messages", number.as_str()),
            NumberGoesTo::Group(id) => {
                let row = sqlx::query("SELECT name FROM groups WHERE id = ?")
                    .bind(id.0)
                    .fetch_one(&mut *self.connection)
                    .await?;
                target_in_words("group", &String::from_utf8_lossy(row.try_get("name")?))
            }
            NumberGoesTo::Closed => target_in_words("closed", ""),
            NumberGoesTo::NotInUse => target_in_words("not_in_use", ""),
        })
    }

    /// The same for where they go while hours are closed.
    pub async fn when_closed(&mut self, to: &WhenClosedGoesTo) -> Result<String, DbError> {
        let hours = hours::name_of(&mut *self.connection, to.hours).await?;
        Ok(closed_in_words(&self.goes_to(&to.target).await?, &hours))
    }

    async fn extension(&mut self, id: ExtensionId) -> Result<String, DbError> {
        let row = sqlx::query("SELECT number FROM extensions WHERE id = ?")
            .bind(id.to_string())
            .fetch_one(&mut *self.connection)
            .await?;
        let number = String::from_utf8_lossy(row.try_get("number")?);
        Ok(number.into_owned())
    }
}

impl LineIs {
    pub(super) fn of(line: &Line) -> Self {
        Self {
            id: line.id,
            name: line.name.to_string(),
            server: line.provider.server.to_string(),
            main_number: line.main_number.to_string(),
        }
    }
}

impl Changed {
    fn note_all(
        &mut self,
        from: Option<Vec<(What, Option<String>)>>,
        to: Option<Vec<(What, Option<String>)>>,
    ) {
        let nothing = |other: &Option<Vec<(What, Option<String>)>>| {
            let other = other.iter().flatten();
            other.map(|(what, _)| (*what, None)).collect::<Vec<_>>()
        };
        let (no_from, no_to) = (nothing(&to), nothing(&from));
        let from = from.unwrap_or(no_from);
        let to = to.unwrap_or(no_to);
        for ((what, from), (_, to)) in from.into_iter().zip(to) {
            self.note(what, from, to);
        }
    }

    fn note_limits(&mut self, from: Option<&Limits>, to: &Limits) {
        let allowed = |limits: &Limits| words(&limits.allowed).join(", ");
        self.note(
            What::SiteMinutesADay,
            from.map(|it| it.minutes_a_day.to_string()),
            Some(to.minutes_a_day.to_string()),
        );
        self.note(
            What::ExtensionMinutesADay,
            from.map(|it| it.extension_minutes_a_day.to_string()),
            Some(to.extension_minutes_a_day.to_string()),
        );
        self.note(What::Allowed, from.map(allowed), Some(allowed(to)));
    }
}

/// As it is stored, because an invalid one must not keep a line from being changed.
async fn name_of(connection: &mut SqliteConnection, id: TrunkId) -> Result<String, DbError> {
    let row = sqlx::query("SELECT name FROM lines WHERE id = ?")
        .bind(id.0)
        .fetch_optional(connection)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(String::from_utf8_lossy(row.try_get("name")?).into_owned())
}

/// One that is not valid is not there for anybody who wants to change it.
pub(super) async fn line(connection: &mut SqliteConnection, id: TrunkId) -> Result<Line, DbError> {
    let lines = read_lines(connection, &mut Vec::new()).await?;
    let mut lines = lines.into_iter();
    lines.find(|line| line.id == id).ok_or(DbError::NotFound)
}

/// Those that are valid, in the order in which calls try them. The others go to `unusable`: one
/// that is left out without a word could be the only way to emergency services.
pub(super) async fn read_lines(
    connection: &mut SqliteConnection,
    unusable: &mut Vec<Broken>,
) -> Result<Vec<Line>, DbError> {
    let rows = sqlx::query("SELECT * FROM lines ORDER BY place, id")
        .fetch_all(connection)
        .await?;
    let mut lines = Vec::new();
    for row in &rows {
        match line_from(row)? {
            Ok(line) => lines.push(line),
            Err(what) => {
                let id: i64 = row.try_get("id")?;
                let name = text(row, "name")?.and_then(|name| DisplayName::parse(name).ok());
                let name = name.map_or_else(|| id.to_string(), |name| name.to_string());
                let rule = format!("Its {what} is not valid.");
                unusable.push(problem(format!("line {name}"), &rule));
            }
        }
    }
    Ok(lines)
}

/// What is not valid, if anything is.
fn line_from(row: &SqliteRow) -> Result<Result<Line, &'static str>, DbError> {
    let number = |name| row.try_get::<Option<i64>, _>(name);
    let word = |name| text(row, name);
    let (provider, sign_in) = (provider_from(row)?, sign_in_from(row)?);
    let (id, our_port) = (number("id")?, number("our_port")?);
    let (office, calls) = (number("office")?, number("calls")?);
    let (minutes, callback) = (number("minutes_a_day")?, word("callback")?);
    let (name, main_number) = (word("name")?, word("main_number")?);
    let (proven_at, proven_by) = (number("proven_at")?, word("proven_by")?);
    let small = |value: Option<i64>| value.and_then(|value| u16::try_from(value).ok());
    let whole = |value: Option<i64>| value.and_then(|value| u32::try_from(value).ok());
    let line = || {
        Ok(Line {
            id: TrunkId(whole(id).ok_or("ID")?),
            name: DisplayName::parse(name.unwrap_or_default()).map_err(|_| "name")?,
            office: OfficeId(whole(office).ok_or("office")?),
            our_port: small(our_port).ok_or("port of this machine")?,
            main_number: FullNumber::parse(main_number.unwrap_or_default())
                .map_err(|_| "main number")?,
            provider: provider?,
            sign_in: sign_in?,
            calls: small(calls).ok_or("number of calls")?,
            minutes_a_day: whole(minutes).ok_or("minutes")?,
            callback: match callback {
                Some(id) => Some(ExtensionId::parse(id).map_err(|_| "extension for calls back")?),
                None => None,
            },
            proven: proven_at.zip(proven_by).map(|(at, by)| Proven {
                at: from_unix_seconds(at),
                by: by.to_owned(),
            }),
        })
    };
    Ok(line())
}

/// Whether the password can be read is another question, and never keeps a line out.
fn sign_in_from(row: &SqliteRow) -> Result<Result<Option<LineSignIn>, &'static str>, DbError> {
    let password: Option<Vec<u8>> = row.try_get("password")?;
    let since: Option<i64> = row.try_get("password_since")?;
    let register: Option<bool> = row.try_get("register")?;
    Ok(match (text(row, "user")?, password, since, register) {
        (None, None, None, None) => Ok(None),
        (Some(user), Some(password), Some(since), Some(register)) => match LineUser::parse(user) {
            Ok(user) => Ok(Some(LineSignIn {
                user,
                password: SealedPassword::from_bytes(password),
                password_since: from_unix_seconds(since),
                register,
            })),
            Err(_) => Err("name for signing in"),
        },
        _ => Err("sign-in"),
    })
}

fn provider_from(row: &SqliteRow) -> Result<Result<Provider, &'static str>, DbError> {
    let word = |name| text(row, name);
    let (server, networks) = (word("server")?, word("networks")?);
    let (domain, from_user) = (word("domain")?, word("from_user")?);
    let (shown_in, sends) = (word("shown_in")?, word("sends")?);
    let (port, inside): (Option<i64>, bool) = (row.try_get("port")?, row.try_get("inside")?);
    let provider = || {
        let networks = networks.unwrap_or_default().split_ascii_whitespace();
        Ok(Provider {
            server: Host::parse(server.unwrap_or_default()).map_err(|_| "server")?,
            port: port.map(u16::try_from).transpose().map_err(|_| "port")?,
            networks: networks
                .map(str::parse)
                .collect::<Result<_, _>>()
                .map_err(|_| "list of networks")?,
            inside,
            domain: domain.map(Host::parse).transpose().map_err(|_| "domain")?,
            from_user: from_user
                .map(LineUser::parse)
                .transpose()
                .map_err(|_| "name in front of the @")?,
            shown_in: shown_in
                .and_then(ShownIn::named)
                .ok_or("place for our number")?,
            sends: sends
                .and_then(NumberFormat::named)
                .ok_or("form of numbers")?,
        })
    };
    Ok(provider())
}

/// In the order of the numbers. One that is not valid is left out, and one whose target is not
/// counts as not in use.
pub(super) async fn read_numbers(
    connection: &mut SqliteConnection,
    problems: &mut Vec<Broken>,
) -> Result<Vec<Number>, DbError> {
    let rows = sqlx::query("SELECT * FROM numbers ORDER BY number")
        .fetch_all(connection)
        .await?;
    let mut numbers = Vec::new();
    for row in &rows {
        let stored = String::from_utf8_lossy(row.try_get("number")?);
        let line = u32::try_from(row.try_get::<i64, _>("line")?);
        let (Ok(number), Ok(line)) = (FullNumber::parse(&stored), line) else {
            let row = format!("number {stored}");
            problems.push(problem(row, "Left out: it is not valid."));
            continue;
        };
        let mut problem_with = |rule| problems.push(problem(format!("number {number}"), rule));
        let name = text(row, "name")?.map(DisplayName::parse).transpose();
        let name = name.unwrap_or_else(|_| {
            problem_with("Has no name: that is not valid.");
            None
        });
        let target = target_from(row, "goes_to", "extension_id", "group_id")?;
        let target = target.unwrap_or_else(|| {
            problem_with("Counts as not in use: where calls go is not valid.");
            NumberTarget::NotInUse
        });
        let when_closed = match row.try_get::<Option<i64>, _>("hours")? {
            None => None,
            Some(hours) => {
                let columns = ["closed_goes_to", "closed_extension_id", "closed_group_id"];
                let [goes_to, extension, group] = columns;
                let target = target_from(row, goes_to, extension, group)?;
                let when_closed = u32::try_from(hours).ok().zip(target);
                if when_closed.is_none() {
                    problem_with(
                        "Always goes the same way: where calls go after hours is not valid.",
                    );
                }
                when_closed.map(|(hours, target)| WhenClosed {
                    hours: ScheduleId(hours),
                    target,
                })
            }
        };
        numbers.push(Number {
            number,
            name,
            line: TrunkId(line),
            target,
            when_closed,
        });
    }
    Ok(numbers)
}

/// `None` if what is stored in these columns is not valid.
fn target_from(
    row: &SqliteRow,
    goes_to: &str,
    extension: &str,
    group: &str,
) -> Result<Option<NumberTarget>, DbError> {
    let extension = extension_id_from(row, extension)?;
    let group: Option<i64> = row.try_get(group)?;
    let group = group.and_then(|id| u32::try_from(id).ok()).map(GroupId);
    Ok(match (text(row, goes_to)?, extension, group) {
        (Some("extension"), Some(id), None) => Some(NumberTarget::Extension(id)),
        (Some("messages"), Some(id), None) => Some(NumberTarget::Messages(id)),
        (Some("group"), None, Some(id)) => Some(NumberTarget::Group(id)),
        (Some("closed"), None, None) => Some(NumberTarget::Closed),
        (Some("not_in_use"), None, None) => Some(NumberTarget::NotInUse),
        _ => None,
    })
}

/// `None` until there is a line.
pub(super) async fn read_limits(
    connection: &mut SqliteConnection,
    problems: &mut Vec<Broken>,
) -> Result<Option<Limits>, DbError> {
    let row = sqlx::query("SELECT * FROM limits").fetch_optional(connection);
    let Some(row) = row.await? else {
        return Ok(None);
    };
    let mut minutes = |name, what| {
        let minutes = u32::try_from(row.try_get::<i64, _>(name)?);
        Ok::<_, sqlx::Error>(minutes.unwrap_or_else(|_| {
            // Nobody can say what was meant, and it must not cost anything.
            let rule = format!("Counts as 0: the minutes of a day {what} are not valid.");
            problems.push(problem("limits".into(), &rule));
            0
        }))
    };
    let minutes_a_day = minutes("minutes_a_day", "for the site")?;
    let extension_minutes_a_day = minutes("extension_minutes_a_day", "for an extension")?;
    let mut allowed = Vec::new();
    for word in text(&row, "allowed")?
        .unwrap_or_default()
        .split_ascii_whitespace()
    {
        match NumberKind::named(word) {
            Some(kind) if !allowed.contains(&kind) => allowed.push(kind),
            Some(_) => {}
            None => {
                let rule = "Without a kind of number that is not known.";
                problems.push(problem("limits".into(), rule));
            }
        }
    }
    Ok(Some(Limits {
        minutes_a_day,
        extension_minutes_a_day,
        allowed,
    }))
}

/// Whether a line can have so many networks, and none that is far too large.
pub fn are_networks(networks: &[Net]) -> bool {
    let most = |net: &Net| if net.address.is_ipv4() { 32 } else { 128 };
    let is_right = |net: &Net| (TRUNK_NETWORK_BITS..=most(net)).contains(&net.bits);
    (1..=NETWORKS_PER_TRUNK).contains(&networks.len()) && networks.iter().all(is_right)
}

/// Whether a line can take so many calls at once.
pub fn are_calls(calls: u16) -> bool {
    (1..=CALLS_PER_TRUNK).contains(&calls)
}

#[cfg(test)]
pub mod tests;
