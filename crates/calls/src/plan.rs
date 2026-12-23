//! What happens to a call, by who calls and what they dialled. The order of the rules is here, and
//! the site only fills it in.

use std::collections::VecDeque;

use link::{Device, Extension, Site};
use types::{
    Caller, Cause, DeviceId, DeviceKind, Dialled, EmergencyNumber, ExtensionNumber, Shown,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    Emergency(EmergencyPlan),
    Ordinary(OrdinaryPlan),
    Refuse(Cause),
}

/// A type of its own, so that nothing made for ordinary calls can be applied to it by mistake.
#[derive(Debug, PartialEq, Eq)]
pub struct EmergencyPlan {
    pub number: EmergencyNumber,
}

#[derive(Debug, PartialEq, Eq)]
pub struct OrdinaryPlan {
    /// The caller's phone.
    pub kind: DeviceKind,
    /// What the other phones show.
    pub shown: Shown,
    /// Taken in this order until someone answers.
    pub steps: VecDeque<Step>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// All phones of the extension at once.
    Ring { extension: ExtensionNumber },
}

/// Emergency numbers come before everything else, also before an extension with that number and
/// before the question of who is calling.
pub fn plan(site: &Site, from: &Caller, dialled: &Dialled) -> Plan {
    if let Some(number) = dialled.emergency() {
        return Plan::Emergency(EmergencyPlan { number });
    }
    match ordinary(site, from, dialled) {
        Ok(plan) => Plan::Ordinary(plan),
        Err(why) => Plan::Refuse(why),
    }
}

fn ordinary(site: &Site, from: &Caller, dialled: &Dialled) -> Result<OrdinaryPlan, Cause> {
    let Caller::Device(id) = from else {
        return Err(Cause::NotAllowed);
    };
    // It may have been removed since it signed in.
    let (own, device) = owner(site, id).ok_or(Cause::NotAllowed)?;
    let mut extensions = site.extensions.iter();
    let called = extensions
        .find(|extension| extension.number.as_str() == dialled.as_str())
        .ok_or(Cause::NotFound)?;
    Ok(OrdinaryPlan {
        kind: device.kind,
        shown: Shown {
            number: Some(own.number.as_str().into()),
            name: Some(own.name.as_str().into()),
        },
        steps: VecDeque::from([Step::Ring {
            extension: called.number.clone(),
        }]),
    })
}

fn owner<'a>(site: &'a Site, id: &DeviceId) -> Option<(&'a Extension, &'a Device)> {
    site.extensions.iter().find_map(|extension| {
        let device = extension.devices.iter().find(|device| device.id == *id)?;
        Some((extension, device))
    })
}
