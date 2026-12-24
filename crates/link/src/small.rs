//! What the engine makes of a site when it cannot use the newest one as it is.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use types::{
    DatabaseId, DeviceId, DeviceKind, DisplayName, ExtensionId, ExtensionNumber, FileSum, OfficeId,
    SipDigest, limits,
};

use crate::{Device, Extension, Office, OutsideNumber, Prompt, Site, Spending, Target};

/// How long an extension of the small site rings.
const SECONDS: u8 = 30;

/// The desk phones of the newest site. The engine keeps them on the disk apart from every site,
/// because a phone that is not among them was removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeskPhones {
    /// Of the file with that site. Nothing else says whether a site is this one.
    site: FileSum,
    /// For people who read the file. No program can ask for these two: after a restore of the
    /// database, the older of two sites can have the higher revision.
    database: DatabaseId,
    revision: u64,
    phones: Vec<DeskPhone>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeskPhone {
    id: DeviceId,
    digest: SipDigest,
    extension: ExtensionId,
    number: ExtensionNumber,
    name: DisplayName,
    office: Option<OfficeId>,
}

impl DeskPhones {
    /// `sum` is the one of the file with this site. The site has to come from the server: one from
    /// the disk would bring back phones that were removed since then. `None` if its revision is 0,
    /// because then it is only what was left of another one.
    pub fn of(site: &Site, sum: FileSum) -> Option<Self> {
        if site.revision == 0 {
            return None;
        }
        let phones = site.extensions.iter().flat_map(|extension| {
            let phones = extension.devices.iter();
            phones.filter_map(|phone| {
                let is_desk = phone.kind == DeviceKind::Desk;
                let digest = phone.digest.clone().filter(|_| is_desk)?;
                Some(DeskPhone {
                    id: phone.id.clone(),
                    digest,
                    extension: extension.id,
                    number: extension.number.clone(),
                    name: extension.name.clone(),
                    office: phone.office,
                })
            })
        });
        Some(Self {
            site: sum,
            database: site.database,
            revision: site.revision,
            phones: phones.collect(),
        })
    }
}

impl DeskPhone {
    /// The office that it names, if it is one of these.
    fn office_in(&self, offices: &[Office]) -> Option<OfficeId> {
        let mut offices = offices.iter().map(|office| office.id);
        offices.find(|office| Some(*office) == self.office)
    }
}

/// What counts of a whole site from the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptSite {
    /// All of it, because it is the newest one.
    Newest(Site),
    /// It has no apps, no browsers, and only the desk phones that are still there. Its revision is
    /// 0, so that the server sends its own site. Never write it to the disk, or what is missing in
    /// it would stay away.
    Cut {
        site: Site,
        renumbered: Vec<Renumbered>,
    },
}

/// An extension that got another number, because somebody with a phone has its own by now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renumbered {
    pub extension: ExtensionId,
    pub name: DisplayName,
    pub before: ExtensionNumber,
    pub now: ExtensionNumber,
}

impl Site {
    /// What is left when the engine has failed with the whole site at each start: enough for calls
    /// to emergency services, and for calls back from them. It has no phones, because it can be
    /// older than the removal of one of them.
    ///
    /// It has every trunk, because one without a route is tried as well. Whoever calls back on such
    /// a trunk has to come to an extension too: after a sentence, nobody tries `if_unreachable`.
    /// That is also the only other call to the outside, because no number is allowed.
    ///
    /// A site that follows the rules still does so afterwards. The revision is 0, so the server
    /// hears that its site is not in use.
    pub fn for_emergency(&self) -> Self {
        let mut small = Self {
            zone: self.zone.clone(),
            offices: self.offices.clone(),
            emergency: self.emergency.clone(),
            spending: self.spending.as_ref().map(|it| Spending {
                overseas: Vec::new(),
                ..it.clone()
            }),
            ..Self::empty(self.database)
        };
        let first_route = self.emergency.first().map(|it| it.callback);
        let anybody = first_route.or(self.extensions.first().map(|it| it.id));
        for trunk in &self.trunks {
            let route = self.emergency.iter().find(|it| it.trunk == trunk.id);
            let target = match route.map(|it| it.callback).or(anybody) {
                Some(extension) => Target::Extension(extension),
                None => Target::Say(Prompt::Closed),
            };
            small.trunks.push(trunk.clone());
            let mut numbers = self.numbers.iter();
            let main_number = numbers.find(|it| it.number == trunk.main_number);
            small.numbers.extend(main_number.map(|it| OutsideNumber {
                target,
                ..it.clone()
            }));
        }
        for extension in &self.extensions {
            let mut routes = self.emergency.iter();
            let is_rung = routes.any(|route| route.callback == extension.id);
            if is_rung || anybody == Some(extension.id) {
                small.extensions.push(only_rings(
                    extension.id,
                    extension.number.clone(),
                    extension.name.clone(),
                ));
            }
        }
        small
    }

    /// What `for_emergency` leaves, with these phones, so that they can call emergency services and
    /// be rung when those call back. The phones are of the newest site and this one can be older,
    /// so what they say counts. It follows the rules whatever they say.
    ///
    /// Also gives who got another number for that. Nobody can ring those here, because they have no
    /// phone.
    pub fn with_desk_phones(&self, newest: &DeskPhones) -> (Self, Vec<Renumbered>) {
        let mut small = self.for_emergency();
        let mut known = HashSet::new();
        for phone in newest.phones.iter().take(limits::DEVICES) {
            if !known.insert(&phone.id) {
                continue;
            }
            if let Some(extension) = small.give(phone) {
                extension.number = phone.number.clone();
                extension.name = phone.name.clone();
            }
        }
        let renumbered = small.free_numbers();
        (small, renumbered)
    }

    /// What counts of a whole site from the disk. Each of them has to go through here before anyone
    /// uses it, because it can be older than the removal of a phone, or than a new password.
    ///
    /// `sum` is the one of its file. `None` if this cannot be the newest site, whatever the list
    /// says. `newest`: `None` if there is no list or nobody can read it, and then no phone counts.
    /// Which of the two is older does not matter: what is in only one of them was removed, or waits
    /// for the server.
    ///
    /// A desk phone is in the office that the list says. If it belongs to another extension by now,
    /// it goes there, and that one can call nobody outside but emergency services.
    pub fn without_removed_phones(
        mut self,
        sum: Option<FileSum>,
        newest: Option<&DeskPhones>,
    ) -> KeptSite {
        if sum.is_some() && sum == newest.map(|newest| newest.site) {
            return KeptSite::Newest(self);
        }
        let phones = newest.map(|newest| &*newest.phones).unwrap_or_default();
        let phones: HashMap<_, _> = phones.iter().map(|phone| (&phone.id, phone)).collect();
        let mut moved = Vec::new();
        for extension in &mut self.extensions {
            extension.devices.retain_mut(|device| {
                let phone = phones.get(&device.id).filter(|phone| {
                    device.kind == DeviceKind::Desk && device.digest.as_ref() == Some(&phone.digest)
                });
                let Some(phone) = phone else {
                    return false;
                };
                device.office = phone.office_in(&self.offices);
                let is_here = phone.extension == extension.id;
                if !is_here {
                    moved.push(*phone);
                }
                is_here
            });
        }
        // The number, the line and the minutes of the person before are not for them.
        for phone in moved {
            self.give(phone);
        }
        self.revision = 0;
        let renumbered = self.free_numbers();
        KeptSite::Cut {
            site: self,
            renumbered,
        }
    }

    /// Adds a phone to the extension that it says. From then on, that one can call colleagues and
    /// emergency services, and nobody else. `None`: there is no room for it.
    fn give(&mut self, phone: &DeskPhone) -> Option<&mut Extension> {
        let is_it = |extension: &Extension| extension.id == phone.extension;
        if !self.extensions.iter().any(is_it) && self.extensions.len() < limits::EXTENSIONS {
            let (number, name) = (phone.number.clone(), phone.name.clone());
            let extension = only_rings(phone.extension, number, name);
            self.extensions.push(extension);
        }
        let office = phone.office_in(&self.offices);
        let extension = self.extensions.iter_mut().find(|it| is_it(it))?;
        if extension.devices.len() >= limits::DEVICES_PER_EXTENSION {
            return None;
        }
        extension.minutes_a_day = Some(0);
        extension.devices.push(Device {
            id: phone.id.clone(),
            kind: DeviceKind::Desk,
            digest: Some(phone.digest.clone()),
            connection_key: None,
            can_wake: false,
            office,
        });
        Some(extension)
    }

    /// Of two extensions with the same number, one without a phone gets another one. Groups keep
    /// theirs.
    fn free_numbers(&mut self) -> Vec<Renumbered> {
        let groups = self.groups.iter().filter_map(|it| it.number.clone());
        let mut taken: HashSet<_> = groups.collect();
        let numbers = self.extensions.iter().map(|it| it.number.clone());
        let mut all: HashSet<_> = numbers.chain(taken.iter().cloned()).collect();
        // The highest ones, because those are hardly used.
        let mut free = (100_000..=999_999_u32).rev().filter_map(|number| {
            let number = ExtensionNumber::parse(&number.to_string()).ok()?;
            all.insert(number.clone()).then_some(number)
        });
        let (rung, others): (Vec<_>, Vec<_>) = self
            .extensions
            .iter_mut()
            .partition(|extension| !extension.devices.is_empty());
        let mut renumbered = Vec::new();
        for extension in rung.into_iter().chain(others) {
            if taken.insert(extension.number.clone()) {
                continue;
            }
            let Some(now) = free.next() else {
                continue;
            };
            renumbered.push(Renumbered {
                extension: extension.id,
                name: extension.name.clone(),
                before: std::mem::replace(&mut extension.number, now.clone()),
                now,
            });
        }
        renumbered
    }
}

/// It can be called, and calls nobody outside but emergency services.
fn only_rings(id: ExtensionId, number: ExtensionNumber, name: DisplayName) -> Extension {
    Extension {
        id,
        number,
        name,
        devices: Vec::new(),
        takes_messages: false,
        shows: None,
        minutes_a_day: Some(0),
        seconds: SECONDS,
        then: None,
        away: false,
    }
}

#[cfg(test)]
mod tests;
