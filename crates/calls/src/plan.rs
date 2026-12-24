//! What happens to a call, by who calls and what they dialled. The order of the rules is here, and
//! the site only fills it in.

use std::net::IpAddr;

use link::{Device, Extension, Site, Target};
use types::{Caller, Cause, DeviceId, DeviceKind, Dialled, EmergencyNumber, OfficeId, Shown};

/// A type of its own, so that nothing made for ordinary calls can be applied to it by mistake.
#[derive(Debug, PartialEq, Eq)]
pub struct EmergencyPlan {
    pub number: EmergencyNumber,
}

/// A call that is not for help. Only `emergency` makes one, so nobody can forget to ask it first.
#[derive(Debug, Clone, Copy)]
pub struct Ordinary<'a> {
    from: &'a Caller,
    dialled: &'a Dialled,
}

#[derive(Debug, PartialEq, Eq)]
pub struct OrdinaryPlan {
    /// The caller's phone.
    pub kind: DeviceKind,
    /// What the other phones show.
    pub shown: Shown,
    pub first: Step,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    To(Target),
    /// Something breaks here, to see what a fault does.
    #[cfg(any(test, feature = "faults"))]
    Break,
    /// The same in `crates/sound`.
    #[cfg(any(test, feature = "faults"))]
    BreakSound,
}

/// For every phone, emergency numbers come before everything else, also before an extension with
/// that number and before the question of whose phone it is. The site is not asked, so nothing that
/// is wrong there can matter to whoever calls for help.
///
/// Only phones call for help. A call on a line comes in, whatever number it is for.
pub fn emergency<'a>(
    from: &'a Caller,
    dialled: &'a Dialled,
) -> Result<EmergencyPlan, Ordinary<'a>> {
    let number = match from {
        Caller::Device(_) | Caller::Stranger => dialled.emergency(),
        Caller::Trunk(_) => None,
    };
    let number = number.ok_or(Ordinary { from, dialled })?;
    Ok(EmergencyPlan { number })
}

/// The error is why nobody rings.
pub fn plan(site: &Site, call: Ordinary<'_>) -> Result<OrdinaryPlan, Cause> {
    let Ordinary { from, dialled } = call;
    let Caller::Device(id) = from else {
        return Err(Cause::NotAllowed);
    };
    // It may have been removed since it signed in.
    let (own, device) = owner(site, id).ok_or(Cause::NotAllowed)?;
    let first = fault(dialled).or_else(|| inside(site, dialled).map(Step::To));
    Ok(OrdinaryPlan {
        kind: device.kind,
        shown: Shown {
            number: Some(own.number.as_str().into()),
            name: Some(own.name.as_str().into()),
        },
        first: first.ok_or(Cause::NotFound)?,
    })
}

/// Who has this number in the office.
fn inside(site: &Site, dialled: &Dialled) -> Option<Target> {
    let mut extensions = site.extensions.iter();
    if let Some(extension) = extensions.find(|it| it.number.as_str() == dialled.as_str()) {
        return Some(Target::Extension(extension.id));
    }
    let mut groups = site.groups.iter();
    let group = groups.find(|it| {
        let number = it.number.as_ref();
        number.is_some_and(|number| number.as_str() == dialled.as_str())
    })?;
    Some(Target::Group(group.id))
}

/// Numbers that make something break. A release does not know them.
#[cfg(any(test, feature = "faults"))]
fn fault(dialled: &Dialled) -> Option<Step> {
    match dialled.as_str() {
        "*990" => Some(Step::Break),
        "*992" => Some(Step::BreakSound),
        "*994" => panic!("the fault that someone has dialled"),
        _ => None,
    }
}

/// After this one, the next search for an office breaks. Nobody has the number, and the phone hears
/// that.
#[cfg(any(test, feature = "faults"))]
pub fn breaks_an_office(dialled: &Dialled) -> bool {
    dialled.as_str() == "*995"
}

#[cfg(not(any(test, feature = "faults")))]
fn fault(_: &Dialled) -> Option<Step> {
    None
}

/// Where someone calls from: the office whose network it is, or else the one that the phone names,
/// or else the one of the number that this person shows, or else the first one. `None`: the site has
/// none.
pub fn office(site: &Site, from: &Caller, address: IpAddr) -> Option<OfficeId> {
    let there_is = |id: &OfficeId| site.offices.iter().any(|office| office.id == *id);
    let of_person = || {
        let Caller::Device(id) = from else {
            return None;
        };
        let (extension, device) = owner(site, id)?;
        let of_number = || {
            let shows = extension.shows.as_ref()?;
            let number = site.numbers.iter().find(|it| it.number == *shows)?;
            let trunk = site.trunks.iter().find(|it| it.id == number.trunk)?;
            Some(trunk.office).filter(there_is)
        };
        device.office.filter(there_is).or_else(of_number)
    };
    let office = site.office_at(address).or_else(of_person);
    office.or(site.offices.first().map(|office| office.id))
}

/// Whose phone this is. `None`: it is not in the site.
pub fn owner<'a>(site: &'a Site, id: &DeviceId) -> Option<(&'a Extension, &'a Device)> {
    site.extensions.iter().find_map(|extension| {
        let device = extension.devices.iter().find(|device| device.id == *id)?;
        Some((extension, device))
    })
}
