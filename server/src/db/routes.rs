//! Routes for calls to emergency services: which lines have one, and what a change means for them.
//!
//! A line has a route if it says who is rung when emergency services call back. Lines without one are
//! tried as well, after the others of the same office. So an office without a route has nobody who
//! has thought about this, and one without a line shows the number of another office.

use std::{
    collections::{BTreeMap, HashMap},
    net::IpAddr,
};

use ::types::{FullNumber, Net, OfficeId, TrunkId};
use link::{NumberFormat, ShownIn, Trunk};
use sqlx::{Row, SqliteConnection};

use super::{
    Action, DbError,
    changes::{Changed, What},
    lines::{Line, LineSignIn, Provider, as_stored, callback, read_lines},
    offices::{Office, read_offices},
};
use crate::{
    signin::vault::SealedPassword,
    site::line_for_engine,
    types::{ExtensionNumber, Host, LineUser},
};

/// What a change means for calls to emergency services.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emergency {
    /// The names of lines that had a route or have one now, and over which such a call goes another
    /// way. What somebody has found out about them does not count any more.
    pub lines: Vec<String>,
    /// These had a line with a route, and have none any more.
    pub offices: Vec<NoRoute>,
    /// How many phones show emergency services a number of these offices from now on, and until now
    /// that of another one. So these can go to another address.
    pub phones: Vec<(OfficeId, String, usize)>,
    /// The names of lines that somebody had tried as they were. They have to be tried again.
    pub proofs: Vec<String>,
}

/// Where phones on our own networks are, by their usernames, as the call engine has said it last.
pub type PhonesAt = HashMap<String, IpAddr>;

/// What a change goes by that only the call engine knows, as it has said it last.
#[derive(Debug, Clone, Default)]
pub struct EngineSays {
    pub phones_at: PhonesAt,
    pub calls: CallsNow,
}

/// How many calls are on each line.
#[derive(Debug, Clone, Default)]
pub enum CallsNow {
    /// The engine does not use any line.
    #[default]
    NoLines,
    /// It is away, or does not have the newest change.
    NotKnown,
    On(HashMap<TrunkId, u16>),
}

impl CallsNow {
    /// Those on these lines, if there is any line.
    pub fn that_end(&self, lines: &[TrunkId]) -> Option<EndsCalls> {
        if lines.is_empty() {
            return None;
        }
        let calls = match self {
            Self::NoLines => return None,
            Self::NotKnown => None,
            Self::On(calls) => {
                let calls = lines.iter().map(|line| calls.get(line).copied());
                calls.sum()
            }
        };
        Some(calls.map_or(EndsCalls::NotKnown, EndsCalls::Now))
    }
}

/// So many calls end with a change. One to emergency services goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndsCalls {
    Now(u16),
    NotKnown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoRoute {
    pub id: OfficeId,
    pub name: String,
    /// The office whose number emergency services see from now on, and so its address. `None` if
    /// there is no line at all.
    pub shown: Option<(OfficeId, String)>,
}

/// What takes the last route away from an office.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhyNoRoute {
    RouteRemoved,
    LineRemoved,
    /// To another office.
    LineMoved,
}

pub(super) struct Routes {
    /// All, in the order in which calls try them.
    lines: Vec<OnALine>,
    /// The office of each phone, by its username. Nothing as long as there is no line.
    homes: HashMap<Vec<u8>, OfficeId>,
}

struct OnALine {
    id: TrunkId,
    name: String,
    office: (OfficeId, String),
    has_route: bool,
    is_proven: bool,
    /// `None` if the line is not valid.
    is: Option<Is>,
}

struct Is {
    way: Way,
    /// The same, as the engine gets it.
    trunk: Trunk,
}

/// What decides whether a call gets through, and what the other side sees of it.
#[derive(Debug, PartialEq, Eq)]
struct Way {
    office: OfficeId,
    main_number: FullNumber,
    server: Host,
    port: Option<u16>,
    networks: Vec<Net>,
    inside: bool,
    domain: Option<Host>,
    from_user: Option<LineUser>,
    shown_in: ShownIn,
    sends: NumberFormat,
    sign_in: Option<(LineUser, SealedPassword, bool)>,
}

impl OnALine {
    fn way(&self) -> Option<&Way> {
        self.is.as_ref().map(|is| &is.way)
    }
}

impl Way {
    /// Whoever gives a line another field decides here whether it belongs to this.
    fn of(line: Line) -> Self {
        let Line {
            id: _,
            name: _,
            office,
            our_port: _,
            main_number,
            provider,
            sign_in,
            calls: _,
            minutes_a_day: _,
            callback: _,
            proven: _,
        } = line;
        let Provider {
            server,
            port,
            networks,
            inside,
            domain,
            from_user,
            shown_in,
            sends,
        } = provider;
        let sign_in = sign_in.map(|sign_in| {
            let LineSignIn {
                user,
                password,
                password_since: _,
                register,
            } = sign_in;
            (user, password, register)
        });
        Self {
            office,
            main_number,
            server,
            port,
            networks,
            inside,
            domain,
            from_user,
            shown_in,
            sends,
            sign_in,
        }
    }
}

impl Routes {
    /// Also of lines that are not valid, because those can be removed as well.
    pub async fn read(
        connection: &mut SqliteConnection,
        phones_at: &PhonesAt,
    ) -> Result<Self, DbError> {
        let mut valid = read_lines(connection, &mut Vec::new()).await?;
        let rows = sqlx::query(
            "SELECT l.id, l.name, l.office, o.name AS office_name, l.callback IS NOT NULL AS \
             has_route, l.proven_at IS NOT NULL AS is_proven FROM lines l JOIN offices o ON o.id = l.office ORDER BY l.place, l.id",
        )
        .fetch_all(&mut *connection)
        .await?;
        let mut lines = Vec::new();
        for row in &rows {
            let text = |name| {
                let text = row.try_get(name).map(String::from_utf8_lossy);
                text.map(|text| text.into_owned())
            };
            let (Ok(id), Ok(office)) = (row.try_get("id"), row.try_get("office")) else {
                // Nobody can name it, so no change is about it.
                continue;
            };
            let id = TrunkId(id);
            let place = valid.iter().position(|line| line.id == id);
            lines.push(OnALine {
                id,
                name: text("name")?,
                office: (OfficeId(office), text("office_name")?),
                has_route: row.try_get("has_route")?,
                is_proven: row.try_get("is_proven")?,
                is: place.map(|place| {
                    let line = valid.swap_remove(place);
                    let trunk = line_for_engine(line.clone());
                    Is {
                        way: Way::of(line),
                        trunk,
                    }
                }),
            });
        }
        let homes = if lines.is_empty() {
            HashMap::new()
        } else {
            homes(connection, phones_at).await?
        };
        Ok(Self { lines, homes })
    }

    /// The offices that have one.
    pub fn offices(&self) -> Vec<(OfficeId, String)> {
        let mut offices: Vec<_> = self.with_route().map(|line| line.office.clone()).collect();
        offices.sort();
        offices.dedup();
        offices
    }

    fn with_route(&self) -> impl Iterator<Item = &OnALine> {
        self.lines.iter().filter(|line| line.has_route)
    }

    fn line(&self, id: TrunkId) -> Option<&OnALine> {
        self.lines.iter().find(|line| line.id == id)
    }

    /// The lines that are new, or over which calls go another way afterwards.
    pub fn new_ways(&self, after: &Self) -> Vec<TrunkId> {
        let is_new = |line: &&OnALine| {
            let was = self.line(line.id);
            was.is_none_or(|was| was.way() != line.way())
        };
        let lines = after.lines.iter().filter(is_new);
        lines.map(|line| line.id).collect()
    }

    /// The lines whose ordinary calls the engine ends with this.
    pub fn ended_by(&self, after: &Self) -> Vec<TrunkId> {
        let ends = |line: &&OnALine| {
            let Some(is) = after.line(line.id) else {
                return true;
            };
            let both = line.is.as_ref().zip(is.is.as_ref());
            both.is_some_and(|(was, is)| was.trunk.loses_its_calls(&is.trunk))
        };
        let lines = self.lines.iter().filter(ends);
        lines.map(|line| line.id).collect()
    }

    /// What is different afterwards. `None` if nothing is that matters for such a call.
    pub fn until(&self, after: &Self) -> Option<Emergency> {
        let in_both = |line: &&OnALine| {
            let had = |routes: &Self| routes.line(line.id).is_some_and(|it| it.has_route);
            had(self) && had(after)
        };
        let order = |routes: &Self| -> Vec<_> {
            let lines = routes.with_route().filter(in_both);
            lines.map(|line| line.id).collect()
        };
        let is_other_order = order(self) != order(after);
        let is_new = |line: &&OnALine| match (self.line(line.id), after.line(line.id)) {
            (Some(was), Some(is)) => {
                let has_one = was.has_route || is.has_route;
                let is_same = was.has_route == is.has_route && was.way() == is.way();
                has_one && (is_other_order || !is_same)
            }
            _ => line.has_route,
        };
        let gone = self
            .lines
            .iter()
            .filter(|line| after.line(line.id).is_none());
        let lines = after.lines.iter().chain(gone).filter(is_new);
        let left = after.offices();
        let offices = self.offices().into_iter().filter(|it| !left.contains(it));
        let emergency = Emergency {
            lines: lines.map(|line| line.name.clone()).collect(),
            offices: offices
                .map(|(id, name)| NoRoute {
                    id,
                    name,
                    shown: after.shown_from(id),
                })
                .collect(),
            phones: self.phones_until(after),
            proofs: self.proofs_until(after),
        };
        let is_nothing = emergency.lines.is_empty()
            && emergency.offices.is_empty()
            && emergency.phones.is_empty()
            && emergency.proofs.is_empty();
        (!is_nothing).then_some(emergency)
    }

    /// The lines that somebody had tried, and that are not as they were then.
    fn proofs_until(&self, after: &Self) -> Vec<String> {
        let new = self.new_ways(after);
        let had_one = |line: &&OnALine| {
            let was = self.line(line.id);
            was.is_some_and(|was| was.is_proven) && new.contains(&line.id)
        };
        let lines = after.lines.iter().filter(had_one);
        lines.map(|line| line.name.clone()).collect()
    }

    /// The office of the line that the engine tries first for a call from this one.
    fn shown_from(&self, office: OfficeId) -> Option<(OfficeId, String)> {
        let first = |line: &&OnALine| (line.office.0 != office, !line.has_route);
        let first = self.lines.iter().min_by_key(first);
        first.map(|line| line.office.clone())
    }

    fn phones_until(&self, after: &Self) -> Vec<(OfficeId, String, usize)> {
        let mut phones: BTreeMap<OfficeId, (String, usize)> = BTreeMap::new();
        for (phone, home) in &self.homes {
            let is = after
                .homes
                .get(phone)
                .and_then(|home| after.shown_from(*home));
            // One that is new is no surprise, and without a line there is another warning.
            let (Some((was, _)), Some((is, name))) = (self.shown_from(*home), is) else {
                continue;
            };
            if was != is {
                phones.entry(is).or_insert((name, 0)).1 += 1;
            }
        }
        let phones = phones.into_iter();
        phones.map(|(id, (name, many))| (id, name, many)).collect()
    }
}

/// In which office the call engine looks for each phone when it calls emergency services. The first of
/// these that there is: the one whose network the phone is in, the one that a desk phone names, the
/// one of the number that the extension shows, and the first one of the site.
async fn homes(
    connection: &mut SqliteConnection,
    phones_at: &PhonesAt,
) -> Result<HashMap<Vec<u8>, OfficeId>, DbError> {
    let offices = read_offices(connection, &mut Vec::new()).await?;
    let rows = sqlx::query(
        "SELECT d.username, coalesce(d.office, l.office) AS office FROM devices d \
         JOIN extensions e ON e.id = d.extension_id LEFT JOIN numbers n ON n.number = e.shows \
         LEFT JOIN lines l ON l.id = n.line",
    )
    .fetch_all(connection)
    .await?;
    let mut homes = HashMap::with_capacity(rows.len());
    for row in &rows {
        let username: &[u8] = row.try_get("username")?;
        let said: Option<i64> = row.try_get("office")?;
        let address = std::str::from_utf8(username).ok();
        let address = address.and_then(|username| phones_at.get(username));
        let is_there = |office: &&Office| {
            address.is_some_and(|it| office.networks.iter().any(|net| net.contains(*it)))
        };
        let there = offices.iter().find(is_there).map(|office| office.id);
        let said = said.and_then(|id| u32::try_from(id).ok()).map(OfficeId);
        let first = || offices.first().map(|office| office.id);
        if let Some(home) = there.or(said).or_else(first) {
            homes.insert(username.to_owned(), home);
        }
    }
    Ok(homes)
}

/// Says who is rung when emergency services call back, or that nobody is.
pub(super) async fn change_callback(
    connection: &mut SqliteConnection,
    id: TrunkId,
    to: Option<&ExtensionNumber>,
) -> Result<Changed, DbError> {
    let (line, office) = as_stored(connection, id).await?;
    let row = sqlx::query(
        "SELECT e.number FROM lines l JOIN extensions e ON e.id = l.callback WHERE l.id = ?",
    )
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await?;
    let before = row.map(|row| {
        let number = row.try_get("number").map(String::from_utf8_lossy);
        number.map(|number| number.into_owned())
    });
    let before = before.transpose()?;
    let extension = callback(connection, to).await?;
    sqlx::query("UPDATE lines SET callback = ? WHERE id = ?")
        .bind(extension.map(|id| id.to_string()))
        .bind(id.0)
        .execute(connection)
        .await?;
    let mut changed = Changed::of(match to {
        Some(_) => Action::SetEmergencyRoute,
        None => Action::RemoveEmergencyRoute,
    });
    changed.note(What::Callback, before, to.map(ExtensionNumber::to_string));
    changed.office = Some(office);
    changed.line = Some(line);
    Ok(changed)
}

#[cfg(test)]
mod tests;
