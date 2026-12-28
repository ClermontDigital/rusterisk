//! Apps that a push has to wake before they can ring.
//!
//! A phone in a pocket has no connection. So while a call rings somebody who has such an app, the
//! server is to send it a push. The app wakes up and signs in, and then it rings like any other
//! phone. To wait for it takes no leg.
//!
//! An app that sleeps can look as if it were there. So at first it rings only where it signs in
//! after the ringing has begun, and later wherever it has signed in last. Without the server no
//! push goes out, and then nobody is waited for.
//!
//! The call only says for whom it wants that, in `wakes`. The exchange looks at that after each
//! step and tells the server what has changed. So the server hears of the end also if a step
//! breaks.

use std::collections::BTreeMap;

use link::{Device, Extension};
use types::{CallId, Cause, ContactId, Destination, DeviceId, ExtensionId, Shown, limits};

use super::{Call, Called, Outcome};
use crate::{
    leg::{Office, Place},
    plan::owner,
};

/// The apps of one person that a push is to wake.
#[derive(Debug)]
pub(super) struct Waking {
    pub extension: ExtensionId,
    /// What the push says, and the name of the call where it rings.
    call: CallId,
    apps: BTreeMap<DeviceId, App>,
    /// What these phones are shown, if that is not what every other phone is. So it is for a call
    /// that comes back.
    shown: Option<Shown>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum App {
    /// It rings, or it has not rung yet. Then it rings where it signs in next, or where it is once
    /// it has had its time to wake up.
    Waits,
    /// It has rung and could not be reached. It rings again only where it signs in next.
    Tried,
    /// It was busy, or somebody has declined there. That is final.
    Refused,
}

/// The name under which an app knows a call, and what it is shown if that is its own.
type Named = (CallId, Option<Shown>);

/// Whether a push can wake this phone now.
pub(super) fn can_wake(device: &Device, office: &Office) -> bool {
    office.can_push && device.can_wake
}

impl Waking {
    /// `None`: this person has nothing to wake.
    pub fn new(extension: ExtensionId, call: CallId, apps: &[&Device]) -> Option<Self> {
        let apps = apps.iter().map(|app| (app.id.clone(), App::Waits));
        let apps: BTreeMap<_, _> = apps.collect();
        (!apps.is_empty()).then_some(Self {
            extension,
            call,
            apps,
            shown: None,
        })
    }

    /// Their phones are shown this.
    pub fn shows(mut self, shown: Shown) -> Self {
        self.shown = Some(shown);
        self
    }

    /// One more app of the same person.
    pub fn add(&mut self, app: &Device) {
        self.apps.insert(app.id.clone(), App::Waits);
    }
}

impl Called {
    fn is_at(&self, device: &DeviceId) -> bool {
        self.party.end.device() == Some(device)
    }

    fn rings_at(&self, place: ContactId) -> bool {
        matches!(&self.to, Some(Destination::Contact { contact, .. }) if *contact == place)
    }
}

impl Call {
    /// For whom the server is to wake apps now, and under which name each of them knows the call.
    pub fn wakes(&self) -> Vec<(CallId, ExtensionId)> {
        let waking = self.waking.iter();
        waking.map(|it| (it.call, it.extension)).collect()
    }

    /// Whether it can matter to this call that the phone has signed in.
    pub fn wakes_app(&self, device: &DeviceId) -> bool {
        self.waking.iter().any(|it| it.apps.contains_key(device))
    }

    /// An app rings, or can still wake up and ring.
    pub(super) fn waits_for_an_app(&self) -> bool {
        let mut apps = self.waking.iter().flat_map(|it| it.apps.values());
        apps.any(|app| *app != App::Refused)
    }

    /// From now on the server wakes these. `ring_for` says how long it rings then.
    pub(super) fn wake(&mut self, waking: Vec<Waking>, office: &Office) {
        let rings = self.ring_for.unwrap_or(limits::RINGS_WITHIN);
        let asleep_at = office.now.saturating_add(limits::awake_only(rings));
        self.rings_asleep_at = (!waking.is_empty()).then_some(asleep_at);
        self.waking = waking;
    }

    pub(super) fn wakes_nobody(&mut self) {
        self.waking.clear();
        self.rings_asleep_at = None;
    }

    fn app(&mut self, device: &DeviceId) -> Option<&mut App> {
        let mut waking = self.waking.iter_mut();
        waking.find_map(|it| it.apps.get_mut(device))
    }

    /// Whether this app still may ring, and for whom, under which name of the call, and with what
    /// on its screen.
    fn may_ring(&self, device: &DeviceId) -> Option<(ExtensionId, Named)> {
        let mut waking = self.waking.iter();
        let (app, waking) = waking.find_map(|it| Some((it.apps.get(device)?, it)))?;
        (*app != App::Refused).then(|| (waking.extension, (waking.call, waking.shown.clone())))
    }

    /// Rings an app that is woken.
    fn ring_app(
        &mut self,
        phone: (&Extension, &Device),
        place: Place,
        (call, shown): Named,
        office: &mut Office,
    ) {
        self.ring_phone(phone, place, call, office);
        if let (Some(shown), Some(phone)) = (shown, self.ringing.last_mut()) {
            phone.shown = shown;
        }
    }

    /// A phone has signed in. If it is an app that this call wakes, it is awake now, and rings
    /// where it is. An app has one connection at a time. So where it rang before, nobody is any
    /// more, and the app takes the new call for the old one, by its name.
    pub fn has_signed_in(&mut self, device: &DeviceId, office: &mut Office) -> Outcome {
        let Some((extension, named)) = self.may_ring(device) else {
            return Ok(());
        };
        let place = office.places.get(device).copied();
        let phone = owner(office.site, device).filter(|(whose, _)| whose.id == extension);
        let (Some(place), Some(phone)) = (place, phone) else {
            return Ok(());
        };
        if self.first.as_ref().is_some_and(|it| it.is_at(device)) {
            return Ok(());
        }
        let mut ringing = self.ringing.iter();
        if let Some(old) = ringing.position(|it| it.is_at(device)) {
            let stays = |it: &Called| it.rings_at(place.contact) || it.answer.is_some();
            if self.ringing.get(old).is_some_and(stays) {
                return Ok(());
            }
            let old = self.ringing.remove(old);
            office.end(old.party.leg, Cause::Offline);
        }
        // Without room it has not rung, and still can.
        if office.room > 0 {
            self.ring_app(phone, place, named, office);
        }
        Ok(())
    }

    /// The time in which an app rings only if it is awake is over, or no push goes out any more.
    /// Now each one that has not rung rings where it has signed in last. If it wakes up after all,
    /// it rings where it is then.
    pub(super) fn ring_asleep(&mut self, office: &mut Office) {
        self.rings_asleep_at = None;
        if self.first.is_some() {
            return;
        }
        let waiting = self.waking.iter().flat_map(|it| {
            let apps = it.apps.iter().filter(|(_, app)| **app == App::Waits);
            let named = (it.call, it.shown.clone());
            apps.map(move |(device, _)| (device.clone(), it.extension, named.clone()))
        });
        let waiting: Vec<_> = waiting.collect();
        for (device, extension, named) in waiting {
            let place = office.places.get(&device).copied();
            let phone = owner(office.site, &device).filter(|(whose, _)| whose.id == extension);
            let (Some(place), Some(phone)) = (place, phone) else {
                continue;
            };
            // It can ring already: it has signed in meanwhile, or emergency services may be calling
            // back.
            if office.room == 0 || self.ringing.iter().any(|it| it.is_at(&device)) {
                continue;
            }
            self.ring_app(phone, place, named, office);
        }
    }

    /// The server is gone, so no push goes out for this call any more.
    pub fn push_is_off(&mut self, office: &mut Office) -> Outcome {
        self.ring_asleep(office);
        Ok(())
    }

    /// A phone has not taken the call. An app that could not be reached rings again where it signs
    /// in next. One that was busy, or where somebody has declined, does not.
    pub(super) fn may_ring_again(&mut self, phone: &Called, why: Cause) {
        let Some(device) = phone.party.end.device() else {
            return;
        };
        let Some(app) = self.app(device) else {
            return;
        };
        *app = match why {
            Cause::Offline | Cause::Broken => App::Tried,
            _ => App::Refused,
        };
    }
}
