//! One call, from the first message to the last.
//!
//! Every step takes the call and gives it back, unless it is over.

use std::{collections::VecDeque, iter, net::IpAddr, time::Duration};

use link::Entry;
use types::{
    CallId, Caller, Cause, ContactId, Destination, DeviceId, Dialled, ExtensionNumber, Gone, LegId,
    OfferId, Refusal, Sdp, Shown, Side, SignalOrder, SoundOrder,
};

use crate::{
    leg::{Leg, Office},
    plan::{OrdinaryPlan, Step},
};

/// The offer in the first message of a phone that calls us.
const THEIRS: OfferId = OfferId {
    by: Side::Them,
    n: 0,
};
/// The offer in our first message to a phone.
const OURS: OfferId = OfferId { by: Side::Us, n: 0 };

/// What came with a new call.
#[derive(Debug)]
pub struct Arrival {
    pub leg: LegId,
    pub from: Caller,
    pub address: IpAddr,
    pub dialled: Dialled,
    pub sdp: Option<Sdp>,
}

#[derive(Debug)]
pub struct Call {
    /// Its number in the journal.
    pub n: u64,
    from: Caller,
    dialled: Dialled,
    shown: Shown,
    began: Duration,
    caller: Leg,
    /// What is still to come if nobody answers.
    steps: VecDeque<Step>,
    ringing: Vec<Phone>,
    /// Why no phone has answered that has stopped ringing. The reason that says most.
    unanswered: Cause,
    hears_ringing: bool,
    answered: Option<Answered>,
    /// When `due` has to run.
    pub until: Duration,
}

/// Rings, or is going to as soon as its offer is ready.
#[derive(Debug)]
struct Phone {
    leg: Leg,
    device: DeviceId,
    contact: ContactId,
    call: CallId,
    /// What it said about its sound while it rang.
    early: Option<Sdp>,
}

#[derive(Debug)]
struct Answered {
    leg: Leg,
    device: DeviceId,
    at: Duration,
    /// Whether the caller's phone has been told, and the two are joined.
    is_joined: bool,
}

impl Call {
    pub fn begin(
        n: u64,
        arrival: Arrival,
        plan: OrdinaryPlan,
        office: &mut Office,
    ) -> Option<Self> {
        let Arrival {
            leg,
            from,
            address,
            dialled,
            sdp,
        } = arrival;
        office.journal(Entry::Began {
            n,
            from: from.clone(),
            dialled: dialled.clone(),
        });
        let call = Self {
            n,
            from,
            dialled,
            shown: plan.shown,
            began: office.now,
            caller: Leg::of_caller(leg, plan.kind, address, office),
            steps: plan.steps,
            ringing: Vec::new(),
            unanswered: Cause::Offline,
            hears_ringing: false,
            answered: None,
            until: office.now,
        };
        let Some(sdp) = sdp else {
            // The phone wants an offer from us, and we cannot make one for it yet.
            return call.finish(Cause::NoCodec, office);
        };
        office.sound(SoundOrder::TakeOffer {
            leg,
            id: THEIRS,
            sdp,
        });
        call.next(office)
    }

    pub fn legs(&self) -> impl Iterator<Item = &Leg> {
        iter::once(&self.caller)
            .chain(self.ringing.iter().map(|phone| &phone.leg))
            .chain(self.answered.iter().map(|answered| &answered.leg))
    }

    /// Takes the next step of the plan. Without one, the call is over.
    fn next(mut self, office: &mut Office) -> Option<Self> {
        while let Some(step) = self.steps.pop_front() {
            let begun = match step {
                Step::Ring { extension } => self.ring(&extension, office),
            };
            match begun {
                Ok(()) => return Some(self),
                Err(why) => self.unanswered = why,
            }
        }
        let why = self.unanswered;
        self.finish(why, office)
    }

    fn ring(&mut self, extension: &ExtensionNumber, office: &mut Office) -> Result<(), Cause> {
        let (site, places, from) = (office.site, office.places, &self.from);
        let mut extensions = site.extensions.iter();
        let extension = extensions
            .find(|known| known.number == *extension)
            .ok_or(Cause::NotFound)?;
        let phones: Vec<_> = extension
            .devices
            .iter()
            // Someone who dials their own number is looking for their other phones.
            .filter(|device| !matches!(from, Caller::Device(id) if *id == device.id))
            .filter_map(|device| Some((device, places.get(&device.id)?)))
            .collect();
        if phones.is_empty() {
            return Err(Cause::Offline);
        }
        if phones.len() > office.room {
            return Err(Cause::Full);
        }
        let call = CallId::generate(office.random);
        for (device, place) in phones {
            let leg = Leg::of_called(self.caller.id.lane, device.kind, place.address, office);
            office.sound(SoundOrder::MakeOffer {
                leg: leg.id,
                id: OURS,
                like: Some(self.caller.id),
            });
            self.ringing.push(Phone {
                leg,
                device: device.id.clone(),
                contact: place.contact,
                call,
                early: None,
            });
        }
        self.unanswered = Cause::Offline;
        self.until = office.now.saturating_add(office.settings.ring);
        Ok(())
    }

    pub fn ours(mut self, leg: LegId, id: OfferId, sdp: Sdp, office: &mut Office) -> Option<Self> {
        if leg == self.caller.id {
            if let Some(answered) = &mut self.answered
                && !answered.is_joined
                && id == THEIRS
            {
                answered.is_joined = true;
                office.signal(SignalOrder::Answer { leg, sdp });
                office.sound(SoundOrder::Join {
                    a: leg,
                    b: answered.leg.id,
                });
            }
        } else if let Some(phone) = self.ringing.iter_mut().find(|phone| phone.leg.id == leg)
            && !phone.leg.in_signalling
            && id == OURS
        {
            phone.leg.in_signalling = true;
            office.signal(SignalOrder::Call {
                leg,
                to: Destination::Contact {
                    device: phone.device.clone(),
                    contact: phone.contact,
                },
                shown: self.shown.clone(),
                call: Some(phone.call),
                sdp,
            });
        }
        Some(self)
    }

    pub fn rings(mut self, leg: LegId, early: Option<Sdp>, office: &mut Office) -> Option<Self> {
        let mut ringing = self.ringing.iter_mut();
        if let Some(phone) = ringing.find(|phone| phone.leg.id == leg) {
            phone.early = early.or(phone.early.take());
            if !self.hears_ringing {
                self.hears_ringing = true;
                office.signal(SignalOrder::Progress {
                    leg: self.caller.id,
                    early: None,
                });
            }
        }
        Some(self)
    }

    /// The first one wins.
    pub fn answered(mut self, leg: LegId, sdp: Option<Sdp>, office: &mut Office) -> Option<Self> {
        let mut ringing = self.ringing.iter();
        let Some(place) = ringing.position(|phone| phone.leg.id == leg) else {
            return Some(self);
        };
        let phone = self.ringing.remove(place);
        let Some(sdp) = sdp.or(phone.early) else {
            // It has never said where its sound goes, so nobody can talk to it.
            phone.leg.end(Cause::NoCodec, office);
            return self.one_less(Cause::NoCodec, office);
        };
        office.sound(SoundOrder::TakeAnswer { leg, id: OURS, sdp });
        office.sound(SoundOrder::MakeAnswer {
            leg: self.caller.id,
            id: THEIRS,
            like: Some(leg),
        });
        self.stop_ringing(Cause::AnsweredElsewhere, office);
        self.answered = Some(Answered {
            leg: phone.leg,
            device: phone.device,
            at: office.now,
            is_joined: false,
        });
        self.until = office.now.saturating_add(office.settings.longest_call);
        Some(self)
    }

    pub fn refused(mut self, leg: LegId, why: Refusal, office: &mut Office) -> Option<Self> {
        self.not_in_signalling(leg);
        let why = match why {
            Refusal::Busy | Refusal::Declined => Cause::Busy,
            Refusal::NoCodec => Cause::NoCodec,
            Refusal::NotFound
            | Refusal::NotAllowed
            | Refusal::Full
            | Refusal::Unavailable
            | Refusal::NoReply => Cause::Offline,
        };
        self.lost(leg, why, office)
    }

    pub fn gone(mut self, leg: LegId, why: Gone, office: &mut Office) -> Option<Self> {
        self.not_in_signalling(leg);
        let why = match why {
            Gone::HungUp | Gone::Cancelled => Cause::HungUp,
            Gone::Lost | Gone::Broken => Cause::Broken,
        };
        self.lost(leg, why, office)
    }

    fn not_in_signalling(&mut self, leg: LegId) {
        let phones = self.ringing.iter_mut().map(|phone| &mut phone.leg);
        let answered = self.answered.iter_mut().map(|answered| &mut answered.leg);
        let mut legs = iter::once(&mut self.caller).chain(phones).chain(answered);
        if let Some(leg) = legs.find(|known| known.id == leg) {
            leg.in_signalling = false;
        }
    }

    /// This leg cannot go on. A phone that only rings leaves the others ringing.
    pub fn lost(mut self, leg: LegId, why: Cause, office: &mut Office) -> Option<Self> {
        let mut ringing = self.ringing.iter();
        let Some(place) = ringing.position(|phone| phone.leg.id == leg) else {
            return self.finish(why, office);
        };
        self.ringing.remove(place).leg.end(why, office);
        self.one_less(why, office)
    }

    fn one_less(mut self, why: Cause, office: &mut Office) -> Option<Self> {
        if says(why) > says(self.unanswered) {
            self.unanswered = why;
        }
        if self.ringing.is_empty() {
            self.next(office)
        } else {
            Some(self)
        }
    }

    pub fn due(mut self, office: &mut Office) -> Option<Self> {
        if self.answered.is_some() {
            return self.finish(Cause::TooLong, office);
        }
        self.stop_ringing(Cause::NoAnswer, office);
        self.unanswered = Cause::NoAnswer;
        self.next(office)
    }

    fn stop_ringing(&mut self, why: Cause, office: &mut Office) {
        for phone in self.ringing.drain(..) {
            phone.leg.end(why, office);
        }
    }

    /// Ends every leg.
    pub fn finish(mut self, why: Cause, office: &mut Office) -> Option<Self> {
        self.caller.end(why, office);
        for phone in self.ringing.drain(..) {
            phone.leg.end(why, office);
        }
        let (answered_by, rang_until) = match self.answered {
            Some(answered) => {
                answered.leg.end(why, office);
                (Some(answered.device), answered.at)
            }
            None => (None, office.now),
        };
        office.journal(Entry::Call {
            n: self.n,
            from: self.from,
            dialled: self.dialled,
            answered_by,
            rang: seconds(self.began, rang_until),
            talked: seconds(rang_until, office.now),
            why,
        });
        None
    }
}

/// How much a reason tells the caller when several phones had different ones.
fn says(why: Cause) -> u8 {
    match why {
        Cause::Busy => 3,
        Cause::NoCodec => 2,
        Cause::Broken => 1,
        _ => 0,
    }
}

fn seconds(from: Duration, to: Duration) -> u32 {
    u32::try_from(to.saturating_sub(from).as_secs()).unwrap_or(u32::MAX)
}
