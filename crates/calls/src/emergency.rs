//! A call to emergency services.
//!
//! No line can take one yet. Whoever calls from a desk phone hears that from a voice, again and
//! again, because a tone does not tell anybody to use a mobile phone. The phone only has a call
//! with us for that, and once it has one, nothing that goes wrong with its sound ends it.

use std::time::Duration;

use types::{
    Cause, Clip, Sdp, Shown, SignalEvent, SignalOrder, SoundEvent, SoundOrder,
    limits::{SENTENCE_READY_WITHIN, SENTENCE_TIME},
};

use crate::{
    call::{Outcome, cause_of},
    leg::Office,
    places::Listener,
    record::{Record, Whose},
    round::{Party, THEIRS},
};

#[derive(Debug)]
pub struct Help {
    pub record: Record,
    pub listener: Listener,
    /// For whom the time counts in which the sentence is heard. `None`: nobody knows.
    pub whose: Option<Whose>,
    /// What the phone shows once it has our answer. `None`: whatever it wants.
    shown: Option<Shown>,
    caller: Party,
    /// If not, it wants our offer.
    has_offered: bool,
    /// What sound has made for the phone, until the phone gets it.
    ours: Option<Sdp>,
    has_answered: bool,
    /// The sentence has to have begun by then.
    begins_by: Option<Duration>,
    ends: Duration,
}

impl Help {
    pub fn new(
        record: Record,
        caller: Party,
        listener: Listener,
        whose: Option<Whose>,
        shown: Option<Shown>,
    ) -> Self {
        Self {
            record,
            begins_by: Some(listener.since.saturating_add(SENTENCE_READY_WITHIN)),
            ends: listener.since.saturating_add(SENTENCE_TIME),
            listener,
            whose,
            shown,
            caller,
            has_offered: false,
            ours: None,
            has_answered: false,
        }
    }

    pub fn begin(&mut self, sdp: Option<Sdp>, office: &mut Office) -> Outcome {
        self.caller.open(office);
        let (leg, id, like) = (self.caller.leg.id, THEIRS, None);
        if let Some(sdp) = sdp {
            self.has_offered = true;
            office.sound(SoundOrder::TakeOffer { leg, id, sdp });
            office.sound(SoundOrder::MakeAnswer { leg, id, like });
        } else {
            office.sound(SoundOrder::MakeOffer { leg, id, like });
        }
        office.sound(SoundOrder::Play {
            leg,
            clips: vec![Clip::NoEmergency],
            repeat: true,
        });
        Ok(())
    }

    pub fn caller(&self) -> &Party {
        &self.caller
    }

    /// When `due` has to run.
    pub fn until(&self) -> Duration {
        let round = self.caller.next_due(None);
        let times = self.begins_by.into_iter().chain(round);
        times.fold(self.ends, Duration::min)
    }

    pub fn due(&mut self, office: &mut Office) -> Outcome {
        let is_over = |time: Duration| time <= office.now;
        if is_over(self.ends) || self.begins_by.is_some_and(is_over) {
            return Err(Cause::NoTrunk);
        }
        self.caller.due(office);
        self.go_on(office)
    }

    pub fn signal(&mut self, event: SignalEvent, office: &mut Office) -> Outcome {
        match event {
            SignalEvent::Gone { why, .. } => {
                self.caller.leg.in_signalling = false;
                return Err(cause_of(why));
            }
            SignalEvent::Refused { .. } => {
                self.caller.leg.in_signalling = false;
                return Err(Cause::NoTrunk);
            }
            SignalEvent::Offered { id, sdp, .. } => self.caller.offered(id, sdp, office),
            SignalEvent::Accepted { id, sdp, .. } => {
                self.caller.accepted(id, sdp, office);
                if id == THEIRS && self.listener.heard_since.is_none() {
                    // Before that, sound did not know where this phone listens.
                    self.begins_by = Some(office.now.saturating_add(SENTENCE_READY_WITHIN));
                }
            }
            SignalEvent::Rejected { id, why, .. } => self.caller.rejected(id, why, office),
            SignalEvent::Transfer { leg, .. } => {
                let result = Err(Cause::NotAllowed);
                office.signal(SignalOrder::TransferResult { leg, result });
            }
            // Nothing that a phone does that calls us, or nothing about a call.
            SignalEvent::Called { .. }
            | SignalEvent::Trying { .. }
            | SignalEvent::Rings { .. }
            | SignalEvent::Answered { .. }
            | SignalEvent::Confirmed { .. }
            | SignalEvent::Asked { .. }
            | SignalEvent::Registered { .. }
            | SignalEvent::Unregistered { .. }
            | SignalEvent::Contact { .. }
            | SignalEvent::Trunk { .. }
            | SignalEvent::InVain { .. } => {}
        }
        self.go_on(office)
    }

    pub fn sound(&mut self, event: SoundEvent, office: &mut Office) -> Outcome {
        match event {
            SoundEvent::Ours { id, sdp, .. } if self.has_answered => {
                self.caller.ours(None, id, sdp, office);
            }
            SoundEvent::Ours { sdp, .. } => self.ours = Some(sdp),
            SoundEvent::Ready { .. } => {
                self.listener.heard_since = Some(office.now);
                if self.has_answered {
                    self.begins_by = None;
                }
            }
            SoundEvent::NoNews { id, .. } => self.caller.no_news(id),
            SoundEvent::Unusable { id, .. } if self.has_answered => {
                self.caller.unusable(id, office);
            }
            SoundEvent::Unusable { .. } | SoundEvent::Failed { .. } => {
                return Err(Cause::NoTrunk);
            }
            SoundEvent::Quiet { .. } => self.listener.falls_quiet(office.now),
            SoundEvent::FirstSound { .. } => self.listener.is_heard(),
            SoundEvent::Agreed { .. }
            | SoundEvent::Direction { .. }
            | SoundEvent::Played { .. }
            | SoundEvent::Digit { .. } => {}
        }
        self.answer(office);
        self.go_on(office)
    }

    /// The phone gets an answer when the sentence can begin, and until then it can still hear that
    /// we have none. One that wants our offer only says where it listens when it has that, so it
    /// gets it at once.
    fn answer(&mut self, office: &mut Office) {
        let can_begin = self.listener.heard_since.is_some() || !self.has_offered;
        let Some(sdp) = self.ours.take_if(|_| can_begin) else {
            return;
        };
        let leg = self.caller.leg.id;
        office.signal(SignalOrder::Answer {
            leg,
            shown: self.shown.take(),
            sdp,
        });
        self.has_answered = true;
        self.begins_by = None;
        if self.has_offered {
            self.caller.has_agreed(THEIRS, None);
        } else {
            self.caller.has_offer(THEIRS, None, office.now);
        }
    }

    fn go_on(&mut self, office: &mut Office) -> Outcome {
        if !self.has_answered {
            return Ok(());
        }
        if self.caller.is_silent() {
            return Err(Cause::NoTrunk);
        }
        while self.caller.go_on(None, office) {}
        Ok(())
    }
}
