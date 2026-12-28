//! Somebody gives a call to somebody else.
//!
//! Whoever transfers a call is out of it at once. Whoever is left over goes on as its caller, as if
//! they had dialled the number themselves, only that they have had our answer and hear music or a
//! tone of ours until somebody takes the call. If nobody does, the phone rings that has transferred
//! it. So nobody who waits is ever lost because a number was wrong or a colleague was away.

use std::{collections::BTreeSet, mem};

use types::{
    CallId, Cause, Clip, DeviceId, ExtensionId, LegId, OfferId, Shown, SignalOrder, limits,
};

use super::{Call, Called, OURS, Outcome, Reply, Waking, join, wake};
use crate::{
    leg::Office,
    plan::{OurNumber, Step, owner, shown_of},
    round::Party,
};

/// Who has transferred a call.
#[derive(Debug)]
pub struct Left {
    pub who: link::Party,
    device: DeviceId,
    /// Their phone has not rung since then.
    can_come_back: bool,
}

/// How far a call has come, for somebody who wants to give it to somebody else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Connected to somebody.
    Talks,
    /// They have called, and nobody has answered.
    Rings,
    /// They have called, and hear or leave a message for this extension.
    AtMessages(ExtensionId),
    /// Anything else. That is over in a moment.
    Between,
}

impl Call {
    /// The next step hands it over, so it has to know how the lines are.
    pub fn is_about_to_be_handed_over(&mut self) {
        self.is_handed_over = true;
    }

    /// How far it has come for whoever has this leg.
    pub fn stage_for(&self, leg: LegId) -> Stage {
        let is_caller = leg == self.caller.leg.id;
        match &self.machine {
            _ if self.is_joined => Stage::Talks,
            Some(machine) if is_caller && machine.has_answered() => match machine.extension {
                Some(extension) => Stage::AtMessages(extension),
                // A sound check, which is over in a moment.
                None => Stage::Between,
            },
            None if is_caller && !self.has_answer && self.first.is_none() => Stage::Rings,
            _ => Stage::Between,
        }
    }

    /// Whose phone this leg is.
    pub fn device_at(&self, leg: LegId) -> Option<&DeviceId> {
        let mut parties = self.parties();
        parties.find(|party| party.leg.id == leg)?.end.device()
    }

    /// Whether this phone has transferred it and is not in it again.
    pub fn is_left_by(&self, device: &DeviceId) -> bool {
        let has_left = self
            .left
            .as_ref()
            .is_some_and(|left| left.device == *device);
        has_left
            && !self
                .parties()
                .any(|party| party.end.device() == Some(device))
    }

    /// Whether somebody of ours pays for one of its lines.
    pub fn costs_something(&self) -> bool {
        self.parties().any(|party| !party.end.pays.is_empty())
    }

    /// Whose wish it is that it goes where it goes now: whoever has transferred it, or whoever has
    /// called.
    pub(super) fn who_dialled(&self) -> Option<&DeviceId> {
        let left = self.left.as_ref().map(|left| &left.device);
        left.or(self.caller.end.device())
    }

    /// Whether this phone has transferred the call to where it rings now, and so does not want it.
    pub(super) fn has_just_left(&self, device: &DeviceId) -> bool {
        self.is_first_step()
            && self
                .left
                .as_ref()
                .is_some_and(|left| left.device == *device)
    }

    // The three ways to hand it over. `asks` is the leg that has asked for it.

    /// To wherever this leads, without asking there first.
    pub fn goes_to(
        &mut self,
        (leg, asks): (LegId, LegId),
        (first, ours): (Step, Option<OurNumber>),
        office: &mut Office,
    ) -> Outcome {
        self.lets_go(leg, asks, office);
        self.next = Some(first);
        self.ours = ours;
        self.steps = limits::TARGET_STEPS;
        self.unanswered = Cause::Offline;
        (self.has_rung_phones, self.goes_out) = (false, false);
        (self.then_of, self.ring_for) = (None, None);
        self.caller.hears(Some(Clip::Hold), office);
        // What whoever is left has asked for while the other one led a round gets its answer now,
        // and not only when a phone rings.
        self.agree(office)?;
        self.go_on(office)
    }

    /// To the other one of their own two calls, in which they talk as well. The two that are left
    /// over go on in this one.
    pub fn joins(
        &mut self,
        (leg, asks): (LegId, LegId),
        (mut other, second): (Self, LegId),
        office: &mut Office,
    ) -> Outcome {
        let had_no_end = self.may_be_help || other.may_be_help;
        self.lets_go(leg, asks, office);
        other.lets_go(second, asks, office);
        self.longest = match had_no_end {
            true => Some(office.now.saturating_add(office.settings.longest_call)),
            false => self.longest.min(other.longest),
        };
        self.kept_until = self.kept_until.max(other.kept_until);
        office.journal(self.record.joined(&other.record));
        let party = other.caller;
        join(&self.caller, &party, office);
        self.first = Some(Called {
            party,
            to: None,
            whose: None,
            shown: Shown {
                number: None,
                name: None,
            },
            call: None,
            early: None,
            looks: 0,
            answer: None,
        });
        self.is_connected(office)
    }

    /// To the other one of their own two calls, in which nobody has answered yet. Whoever is left
    /// over takes their place there.
    pub fn waits_in_place(
        &mut self,
        (leg, asks): (LegId, LegId),
        other: Self,
        office: &mut Office,
    ) -> Outcome {
        self.lets_go(leg, asks, office);
        agrees(other.caller.leg.id, asks, office);
        office.journal(self.record.joined(&other.record));
        let has_heard_it_ring = other.hears_ringing || other.heard.is_some();
        let next = Self {
            record: self.record,
            shown: self.shown.clone(),
            is_confirmed: self.is_confirmed,
            hears_us: self.hears_us,
            has_answer: true,
            kept_until: self.kept_until,
            longest: self.longest,
            left: self.left.take(),
            // What sound makes for whoever has gone is for nobody.
            reply: Reply::NotAsked,
            asked: 0,
            goes_out: false,
            ..other
        };
        let mut before = mem::replace(self, next);
        mem::swap(&mut self.caller, &mut before.caller);
        office.end(before.caller.leg, Cause::HungUp);
        let clip = match has_heard_it_ring {
            true => Clip::Ringing,
            false => Clip::Hold,
        };
        self.caller.hears(Some(clip), office);
        self.agree(office)
    }

    /// Whoever has this leg is out of the call, and whoever they have talked to is its caller from
    /// now on.
    fn lets_go(&mut self, leg: LegId, asks: LegId, office: &mut Office) {
        self.is_handed_over = false;
        agrees(leg, asks, office);
        let Some(mut other) = self.first.take() else {
            return;
        };
        if leg == self.caller.leg.id {
            mem::swap(&mut self.caller, &mut other.party);
            self.shown = shown_of(office.site, &self.caller.end.who);
            (self.is_confirmed, self.hears_us) = (true, true);
        }
        let Party { leg, end, .. } = other.party;
        self.left = end.device().cloned().map(|device| Left {
            device,
            who: end.who,
            can_come_back: true,
        });
        office.end(leg, Cause::HungUp);
        self.is_joined = false;
        self.caller.is_left_alone();
        // From here on it is a call like any other, so it has an end. One that has an end already
        // keeps it, or passing it to and fro would put that off again and again.
        self.may_be_help = false;
        let longest = office.now.saturating_add(office.settings.longest_call);
        self.longest.get_or_insert(longest);
    }

    // Until somebody takes it.

    /// This phone has answered, and is out of `ringing`. Before the two are joined, sound has to say
    /// whether it can use the answer, or the one who waits could be cut off by a phone that nobody
    /// can hear. Of a line it says so in any case, and of a phone when it is asked what that has to
    /// be told. A line cannot be asked before, because its first round is open as long as nobody can
    /// use what it says.
    pub(super) fn looks_at(&mut self, mut phone: Called, office: &mut Office) {
        phone.party.has_agreed(OURS, None);
        if !phone.is_line() {
            phone.party.asks_about(&self.caller, office);
        }
        self.first = Some(phone);
    }

    /// Whether this is what sound says to that.
    pub(super) fn is_looked_at(&self, leg: LegId, id: OfferId) -> bool {
        let first = self.first.as_ref();
        self.is_alone() && id != OURS && first.is_some_and(|phone| phone.party.leg.id == leg)
    }

    /// Sound can use what this phone has said.
    pub(super) fn is_taken(&mut self, office: &mut Office) -> Outcome {
        if let Some(phone) = &self.first {
            join(&self.caller, &phone.party, office);
        }
        self.is_connected(office)
    }

    /// Nobody takes the call, so the phone rings that has transferred it. Its owner may be `away`
    /// for everybody else. An app that a push can wake is woken, and with it every other app of
    /// that person, because the push goes to all of them. Each rings when it has signed in after
    /// that, see `wake`. `false`: nobody has transferred it, or that was tried already, or the
    /// phone is not there.
    pub(super) fn comes_back(&mut self, office: &mut Office) -> bool {
        let is_alone = self.is_alone();
        let left = self.left.as_mut();
        let Some(left) = left.filter(|left| is_alone && left.can_come_back) else {
            return false;
        };
        left.can_come_back = false;
        self.ours = None;
        let (site, places) = (office.site, office.places);
        let Some(phone) = owner(site, &left.device) else {
            return false;
        };
        let place = places.get(&left.device).copied();
        let shown = comes_back_from(&self.shown);
        if wake::can_wake(phone.1, office) {
            // To wait for it takes no leg, and it need not have a place now.
            let call = CallId::generate(office.random);
            let apps = phone.0.devices.iter();
            let apps: Vec<_> = apps.filter(|it| wake::can_wake(it, office)).collect();
            let waking = Waking::new(phone.0.id, call, &apps);
            let waking = waking.map(|waking| waking.shows(shown));
            office.journal(self.record.rings(vec![phone.0.id]));
            self.ring_for = Some(limits::COMES_BACK_RINGS);
            self.ring_until = office.now.saturating_add(limits::RINGS_WITHIN);
            self.wake(waking.into_iter().collect(), office);
            return true;
        }
        let Some(place) = place.filter(|_| office.room > 0) else {
            return false;
        };
        office.journal(self.record.rings(vec![phone.0.id]));
        let call = CallId::generate(office.random);
        self.ring_phone(phone, place, call, office);
        if let Some(phone) = self.ringing.last_mut() {
            phone.shown = shown;
        }
        self.ring_for = Some(limits::COMES_BACK_RINGS);
        self.ring_until = office.now.saturating_add(limits::RINGS_WITHIN);
        true
    }

    /// If two lines talk and nobody of ours, that is the wish of whoever has joined them. It ends
    /// when that phone may not have calls any more. `devices` are those that still may.
    pub(super) fn is_still_left(&mut self, devices: &BTreeSet<&DeviceId>) -> Outcome {
        let left = self.left.as_mut();
        let Some(left) = left.filter(|left| !devices.contains(&left.device)) else {
            return Ok(());
        };
        left.can_come_back = false;
        let is_line = |party: &Party| matches!(party.end.who, link::Party::Line { .. });
        let lines = self.parties().filter(|party| is_line(party)).count();
        match lines > 1 && lines == self.parties().count() {
            true => Err(Cause::DeviceRemoved),
            false => Ok(()),
        }
    }
}

/// Before the leg ends that has asked for it.
fn agrees(leg: LegId, asks: LegId, office: &mut Office) {
    if leg == asks {
        let result = Ok(());
        office.signal(SignalOrder::TransferResult { leg, result });
    }
}

/// So that nobody greets a caller for the second time.
fn comes_back_from(shown: &Shown) -> Shown {
    let who = shown.name.as_deref().or(shown.number.as_deref());
    Shown {
        number: shown.number.clone(),
        name: Some(format!("Back: {}", who.unwrap_or("unknown")).into()),
    }
}
