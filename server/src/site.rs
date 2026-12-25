//! Describes the office for the call engine.
//!
//! The engine refuses a site as a whole when a single row in it breaks a rule. So such rows are
//! left out here, and the pages say which. Otherwise a mistake in one row would also block the
//! removal of a stolen phone.

use std::collections::{HashMap, HashSet};

use ::types::{GroupId, OfficeId};
use link::{Broken, FORMAT, Site, Target, check};

use crate::{
    db::{Device, Extension, Group, Office, Stored, Then},
    push::Reach,
    types::{AreaCode, DatabaseId, DisplayName, ExtensionId, ExtensionNumber, SecretHash},
};

/// The formats of a site that this server can write, the newest first.
const FORMATS: [u16; 1] = [FORMAT];

/// Of an office where nobody has said it yet. It makes no difference until a number outside can be
/// dialled.
const ANY_AREA_CODE: &str = "07";

/// What the engine has to know that is not in the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The name of the time zone, such as `Australia/Brisbane`.
    pub zone: Box<str>,
    /// Whose phones a push can wake.
    pub reach: Reach,
    /// Whether the engine takes messages.
    pub has_voicemail: bool,
}

/// A site that follows the rules, and what had to be left out for that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    pub site: Site,
    /// As people know the rows.
    pub left_out: Vec<Broken>,
    /// The same for what is broken and cannot be left out. The engine would refuse this site.
    pub unusable: Vec<Broken>,
    pub names: Names,
}

/// How people know what a site has. In there and in what breaks its rules, extensions, groups and
/// offices have IDs that nobody has ever seen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    extensions: HashMap<ExtensionId, ExtensionNumber>,
    groups: HashMap<GroupId, DisplayName>,
    offices: HashMap<OfficeId, DisplayName>,
}

impl Names {
    fn of(site: &Site) -> Self {
        let extensions = site.extensions.iter();
        let groups = site.groups.iter();
        let offices = site.offices.iter();
        Self {
            extensions: extensions.map(|it| (it.id, it.number.clone())).collect(),
            groups: groups.map(|it| (it.id, it.name.clone())).collect(),
            offices: offices.map(|it| (it.id, it.name.clone())).collect(),
        }
    }

    /// Such as `extension 101` for `extension 4f1d7c0a92be4e35a8d6b3097c21e5f8`, and `office
    /// Brisbane` for `office 1`.
    pub fn name(&self, broken: Broken) -> Broken {
        let named = broken.row.rsplit_once(' ').and_then(|(what, id)| {
            let name = match what {
                "office" => self.offices.get(&OfficeId(id.parse().ok()?))?.to_string(),
                "group" | "then of group" => {
                    self.groups.get(&GroupId(id.parse().ok()?))?.to_string()
                }
                _ => self
                    .extensions
                    .get(&ExtensionId::parse(id).ok()?)?
                    .to_string(),
            };
            Some(format!("{what} {name}").into())
        });
        match named {
            Some(row) => Broken { row, ..broken },
            None => broken,
        }
    }
}

/// The newest format that both sides know, or `None` if there is none.
pub fn format_for(engine_reads: &[u16]) -> Option<u16> {
    let mut formats = FORMATS.into_iter();
    formats.find(|format| engine_reads.contains(format))
}

/// The revision is still 0.
pub fn describe(database: DatabaseId, stored: Stored, facts: &Facts) -> Described {
    let mut left_out = stored.problems;
    let unusable = stored.unusable;
    let rows = (stored.offices, stored.extensions, stored.groups);
    let mut site = whole_site(database, rows, facts);
    shorten(&mut site, &mut left_out);
    let names = Names::of(&site);
    let mut described = Described {
        site,
        left_out,
        unusable,
        names,
    };
    described.leave_out_broken();
    described
}

impl Described {
    /// Says what is in the site. Two sites that differ only in their revision have the same.
    pub fn content(&self) -> serde_json::Result<String> {
        let site = Site {
            revision: 0,
            ..self.site.clone()
        };
        Ok(SecretHash::of(&serde_json::to_string(&site)?).to_hex())
    }

    /// Without rows that the engine did not take although they follow our rules, because it is
    /// older or newer than this server.
    pub fn leave_out(&mut self, refused: &[Broken]) {
        for row in refused {
            self.leave_out_row(row.clone());
        }
        self.leave_out_broken();
    }

    fn leave_out_row(&mut self, row: Broken) {
        if remove(&mut self.site, &row.row) {
            self.left_out.push(self.names.name(row));
        }
    }

    /// A row can need another one, and is then broken in the next round.
    fn leave_out_broken(&mut self) {
        while let Err(broken) = check(&self.site) {
            let before = self.left_out.len();
            for row in &broken {
                self.leave_out_row(row.clone());
            }
            if self.left_out.len() == before {
                // Nothing can be left out for this, and the engine would say the same. If a row was
                // not even valid, this only follows from that.
                if self.unusable.is_empty() {
                    let named = broken.into_iter().map(|row| self.names.name(row));
                    self.unusable = named.collect();
                }
                break;
            }
        }
    }
}

/// The site that the engine would be told of this, for a look at what is wrong with it.
pub fn describe_any(stored: Stored) -> Described {
    let (database, facts) = any_site();
    describe(database, stored, &facts)
}

/// For questions to which none of this makes a difference.
fn any_site() -> (DatabaseId, Facts) {
    let database = DatabaseId::parse(&"0".repeat(32)).expect("an ID is 32 digits");
    let facts = Facts {
        zone: "UTC".into(),
        reach: Reach::default(),
        has_voicemail: true,
    };
    (database, facts)
}

/// Every rule that this would break, and how people know the rows. Nothing is left out.
pub fn broken(stored: Stored) -> (Vec<Broken>, Names) {
    let (database, facts) = any_site();
    let rows = (stored.offices, stored.extensions, stored.groups);
    let site = whole_site(database, rows, &facts);
    (check(&site).err().unwrap_or_default(), Names::of(&site))
}

fn whole_site(
    database: DatabaseId,
    (offices, extensions, groups): (Vec<Office>, Vec<Extension>, Vec<Group>),
    facts: &Facts,
) -> Site {
    Site {
        zone: facts.zone.clone(),
        offices: offices.into_iter().map(office_for_engine).collect(),
        extensions: extensions
            .into_iter()
            .map(|extension| for_engine(extension, facts))
            .collect(),
        groups: groups.into_iter().map(group_for_engine).collect(),
        ..Site::empty(database)
    }
}

fn office_for_engine(office: Office) -> link::Office {
    let area_code = office.area_code.map_or(ANY_AREA_CODE, AreaCode::as_str);
    link::Office {
        id: office.id,
        name: office.name,
        networks: Vec::new(),
        area_code: area_code.into(),
    }
}

fn group_for_engine(group: Group) -> link::Group {
    link::Group {
        id: group.id,
        number: group.number,
        name: group.name,
        members: group.members,
        seconds: group.seconds.get(),
        then: group.then.map(target),
    }
}

fn target(then: Then) -> Target {
    match then {
        Then::Extension(id) => Target::Extension(id),
        Then::Group(id) => Target::Group(id),
    }
}

fn for_engine(extension: Extension, facts: &Facts) -> link::Extension {
    let device = |device: &Device| link::Device {
        id: device.username.clone(),
        kind: device.kind,
        digest: Some(device.digest.clone()),
        connection_key: device.connection_key,
        can_wake: device
            .woken_by
            .is_some_and(|provider| facts.reach.covers(provider)),
        office: None,
    };
    link::Extension {
        id: extension.id,
        devices: extension.devices.iter().map(device).collect(),
        number: extension.number,
        name: extension.name,
        takes_messages: extension.takes_messages && facts.has_voicemail,
        shows: None,
        minutes_a_day: None,
        seconds: extension.seconds.get(),
        then: extension.then.map(target),
        away: false,
    }
}

/// Leaves out what is too much. The database takes no more than this, unless a release allowed
/// more.
fn shorten(site: &mut Site, left_out: &mut Vec<Broken>) {
    use ::types::limits::{DEVICES, EXTENSIONS, GROUPS, MEMBERS_PER_GROUP};
    let mut leave_out = |row: String, most: usize, what: &str| {
        left_out.push(Broken {
            row: row.into(),
            rule: format!("There can be at most {most} {what}.").into(),
        });
    };
    for extension in site
        .extensions
        .drain(EXTENSIONS.min(site.extensions.len())..)
    {
        let row = format!("extension {}", extension.number);
        leave_out(row, EXTENSIONS, "extensions");
    }
    let mut room = DEVICES;
    for extension in &mut site.extensions {
        for device in extension.devices.drain(room.min(extension.devices.len())..) {
            leave_out(format!("device {}", device.id), DEVICES, "devices");
        }
        room -= extension.devices.len();
    }
    for group in site.groups.drain(GROUPS.min(site.groups.len())..) {
        leave_out(format!("group {}", group.name), GROUPS, "groups");
    }
    for group in &mut site.groups {
        if group.members.len() > MEMBERS_PER_GROUP {
            group.members.truncate(MEMBERS_PER_GROUP);
            let row = format!("group {}", group.name);
            leave_out(row, MEMBERS_PER_GROUP, "members");
        }
    }
}

/// Takes out the last row with this name, because the last one of two that clash is the broken
/// one. Says if there was one.
fn remove(site: &mut Site, row: &str) -> bool {
    if let Some(row) = row.strip_prefix("then of ") {
        // Whoever has it stays, with all phones.
        return then_of(site, row).is_some_and(|then| then.take().is_some());
    }
    let Some((kind, name)) = row.split_once(' ') else {
        return false;
    };
    match kind {
        "extension" => {
            let id = ExtensionId::parse(name).ok();
            let is_it = |extension: &link::Extension| Some(extension.id) == id;
            let place = site.extensions.iter().rposition(is_it);
            place.map(|place| site.extensions.remove(place)).is_some()
        }
        "device" => site.extensions.iter_mut().rev().any(|extension| {
            let is_it = |device: &link::Device| device.id.as_str() == name;
            let place = extension.devices.iter().rposition(is_it);
            place.map(|place| extension.devices.remove(place)).is_some()
        }),
        "group" => name
            .parse()
            .is_ok_and(|id| remove_from_groups(site, GroupId(id))),
        // An office is never left out, and neither is a route to emergency services.
        _ => false,
    }
}

/// Takes the members out of this group that are not there any more. If that is not what is wrong
/// with it, or if nobody is left, the group goes. Says if there was one.
fn remove_from_groups(site: &mut Site, id: GroupId) -> bool {
    let Some(place) = site.groups.iter().rposition(|group| group.id == id) else {
        return false;
    };
    let extensions: HashSet<_> = site.extensions.iter().map(|it| it.id).collect();
    let has_someone = site.groups.get_mut(place).is_some_and(|group| {
        let before = group.members.len();
        group.members.retain(|member| extensions.contains(member));
        !group.members.is_empty() && group.members.len() < before
    });
    if !has_someone {
        site.groups.remove(place);
    }
    true
}

/// Where calls go that nobody takes in this row, which is `extension <id>` or `group <id>`.
fn then_of<'a>(site: &'a mut Site, row: &str) -> Option<&'a mut Option<Target>> {
    match row.split_once(' ')? {
        ("extension", id) => {
            let id = ExtensionId::parse(id).ok()?;
            let mut extensions = site.extensions.iter_mut();
            Some(&mut extensions.rfind(|it| it.id == id)?.then)
        }
        ("group", id) => {
            let id = GroupId(id.parse().ok()?);
            let mut groups = site.groups.iter_mut();
            Some(&mut groups.rfind(|it| it.id == id)?.then)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
