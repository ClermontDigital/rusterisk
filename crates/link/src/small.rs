//! What the engine makes of a site when it cannot use the newest one as it is.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use types::{
    DeviceId, DeviceKind, DisplayName, ExtensionId, ExtensionNumber, OfficeId, SipDigest, limits,
};

use crate::{Device, Extension, OutsideNumber, Prompt, Site, Spending, Target};

/// How long an extension of the small site rings.
const SECONDS: u8 = 30;

/// A desk phone of the newest site. The engine keeps a list of them apart from every site, because
/// a phone that is not in it was removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeskPhone {
    pub id: DeviceId,
    pub digest: SipDigest,
    pub extension: ExtensionId,
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub office: Option<OfficeId>,
}

/// An extension of the small site whose number somebody else has by now.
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

    /// All its desk phones, for `with_desk_phones` and `keep_only_phones_in`.
    pub fn desk_phones(&self) -> Vec<DeskPhone> {
        let phones = self.extensions.iter().flat_map(|extension| {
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
        phones.collect()
    }

    /// The site of `for_emergency` with these phones, so that they can call emergency services and
    /// be rung when those call back. The phones are of the newest site and this one can be older, so
    /// what they say counts. It follows the rules whatever they say.
    ///
    /// Also gives who got another number for that. Nobody can ring those here, because they have no
    /// phone.
    pub fn with_desk_phones(mut self, phones: &[DeskPhone]) -> (Self, Vec<Renumbered>) {
        let offices: HashSet<_> = self.offices.iter().map(|office| office.id).collect();
        let mut known = HashSet::new();
        for phone in phones.iter().take(limits::DEVICES) {
            let is_it = |extension: &Extension| extension.id == phone.extension;
            if !self.extensions.iter().any(is_it) && self.extensions.len() < limits::EXTENSIONS {
                let number = phone.number.clone();
                let extension = only_rings(phone.extension, number, phone.name.clone());
                self.extensions.push(extension);
            }
            let mut extensions = self.extensions.iter_mut();
            let Some(extension) = extensions.find(|it| it.id == phone.extension) else {
                continue;
            };
            let has_room = extension.devices.len() < limits::DEVICES_PER_EXTENSION;
            if !has_room || !known.insert(&phone.id) {
                continue;
            }
            extension.number = phone.number.clone();
            extension.name = phone.name.clone();
            extension.devices.push(Device {
                id: phone.id.clone(),
                kind: DeviceKind::Desk,
                digest: Some(phone.digest.clone()),
                connection_key: None,
                can_wake: false,
                office: phone.office.filter(|office| offices.contains(office)),
            });
        }
        let renumbered = self.free_numbers();
        (self, renumbered)
    }

    /// Of two extensions with the same number, one without a phone gets another one.
    fn free_numbers(&mut self) -> Vec<Renumbered> {
        let numbers = self.extensions.iter().map(|it| it.number.clone());
        let mut all: HashSet<_> = numbers.collect();
        // The highest ones, because those are hardly used.
        let mut free = (100_000..=999_999_u32).rev().filter_map(|number| {
            let number = ExtensionNumber::parse(&number.to_string()).ok()?;
            all.insert(number.clone()).then_some(number)
        });
        let (rung, others): (Vec<_>, Vec<_>) = self
            .extensions
            .iter_mut()
            .partition(|extension| !extension.devices.is_empty());
        let mut taken = HashSet::new();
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

    /// For a site from the disk that is not the newest one: a phone that was removed since then, or
    /// got a new password, does not come back. Apps and browsers go as well, because nobody can tell
    /// whether they were removed.
    pub fn keep_only_phones_in(&mut self, phones: &[DeskPhone]) {
        let phones = phones.iter().map(|phone| (&phone.id, &phone.digest));
        let phones: HashMap<_, _> = phones.collect();
        for extension in &mut self.extensions {
            extension.devices.retain(|device| {
                let digest = phones.get(&device.id).copied();
                device.kind == DeviceKind::Desk
                    && digest.is_some_and(|digest| device.digest.as_ref() == Some(digest))
            });
        }
    }
}

fn only_rings(id: ExtensionId, number: ExtensionNumber, name: DisplayName) -> Extension {
    Extension {
        id,
        number,
        name,
        devices: Vec::new(),
        takes_messages: false,
        shows: None,
        minutes_a_day: None,
        seconds: SECONDS,
        then: None,
        away: false,
    }
}

#[cfg(test)]
mod tests;
