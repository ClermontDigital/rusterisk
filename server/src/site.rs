//! Describes the office for the call engine.
//!
//! The engine refuses a site as a whole when a single row in it breaks a rule. So such rows are
//! left out here, and the pages say which. Otherwise a mistake in one row would also block the
//! removal of a stolen phone.

use std::collections::HashMap;

use ::types::{GroupId, OfficeId};
use link::{Broken, FORMAT, Office, Site, Target, check};

use crate::{
    db::{Device, Extension, Stored},
    push::Reach,
    types::{DatabaseId, DisplayName, ExtensionId, ExtensionNumber, SecretHash},
};

/// The formats of a site that this server can write, the newest first.
const FORMATS: [u16; 1] = [FORMAT];

/// How long a phone rings before the caller hears that nobody answers. Nobody can choose it yet.
const RING_SECONDS: u8 = 30;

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
    pub numbers: Numbers,
}

/// The number of each extension. In a site and in what breaks its rules, extensions have IDs that
/// nobody has ever seen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Numbers(HashMap<ExtensionId, ExtensionNumber>);

impl Numbers {
    fn of(site: &Site) -> Self {
        let extensions = site.extensions.iter();
        Self(extensions.map(|it| (it.id, it.number.clone())).collect())
    }

    /// Such as `extension 101` for `extension 4f1d7c0a92be4e35a8d6b3097c21e5f8`.
    pub fn name(&self, broken: Broken) -> Broken {
        let named = broken.row.rsplit_once(' ').and_then(|(what, id)| {
            let number = self.0.get(&ExtensionId::parse(id).ok()?)?;
            Some(format!("{what} {number}").into())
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
    let mut site = whole_site(database, stored.extensions, facts);
    shorten(&mut site, &mut left_out);
    let numbers = Numbers::of(&site);
    let mut described = Described {
        site,
        left_out,
        numbers,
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
            self.left_out.push(self.numbers.name(row));
        }
    }

    /// Once is enough today. A row can need another one, and is then broken in the next round.
    fn leave_out_broken(&mut self) {
        while let Err(broken) = check(&self.site) {
            let before = self.left_out.len();
            for row in broken {
                self.leave_out_row(row);
            }
            if self.left_out.len() == before {
                // Nothing can be left out for this, and the engine will say the same.
                break;
            }
        }
    }
}

/// What the engine would not be told of this, with the rows as people know them.
pub fn left_out(stored: Stored) -> Vec<Broken> {
    let (database, facts) = any_site();
    describe(database, stored, &facts).left_out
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

/// Every rule that these extensions would break, with the rows as people know them. Nothing is left
/// out.
pub fn broken(stored: Stored) -> Vec<Broken> {
    let (database, facts) = any_site();
    let site = whole_site(database, stored.extensions, &facts);
    let numbers = Numbers::of(&site);
    let broken = check(&site).err().unwrap_or_default().into_iter();
    broken.map(|row| numbers.name(row)).collect()
}

fn whole_site(database: DatabaseId, extensions: Vec<Extension>, facts: &Facts) -> Site {
    Site {
        zone: facts.zone.clone(),
        offices: vec![only_office()],
        extensions: extensions
            .into_iter()
            .map(|extension| for_engine(extension, facts))
            .collect(),
        ..Site::empty(database)
    }
}

/// All phones are in one until offices can be set up. Its area code says nothing yet, because no
/// number outside can be dialled.
fn only_office() -> Office {
    Office {
        id: OfficeId(1),
        name: DisplayName::parse("Office").expect("this is a name"),
        networks: Vec::new(),
        area_code: "07".into(),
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
        seconds: RING_SECONDS,
        then: None,
        away: false,
    }
}

/// Leaves out what is too much. The database takes no more than this, unless a release allowed
/// more.
fn shorten(site: &mut Site, left_out: &mut Vec<Broken>) {
    use ::types::limits::{DEVICES, EXTENSIONS};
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
        // There is nothing else yet, and a route to emergency services is never left out silently.
        _ => false,
    }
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
