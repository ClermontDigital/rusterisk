//! One end of a call, and what a call can see and do while it takes a step.

use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    panic::{AssertUnwindSafe, catch_unwind},
    time::Duration,
};

use link::{Budget, Entry, Site, Store};
use types::{
    Cause, ContactId, DeviceId, DeviceKind, FullNumber, Lane, LegId, Maker, MessageOrder, Random,
    ScheduleId, SignalOrder, SoundKind, SoundOrder, TrunkId,
};

use crate::{Output, Settings, minutes::Minutes, plan::For};

/// Where a phone has signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub contact: ContactId,
    pub address: IpAddr,
    /// It has not replied to our last question, and it did before that. This can be old, because the
    /// word that the phone is back has to wait when much is going on. Until it is here, the phone
    /// comes last, and it is not called when few places are free.
    pub seems_gone: bool,
}

/// What a line is good for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineNow {
    pub has_room: bool,
    /// The last call or question there has failed. It comes after the others and is not left out,
    /// because this can be old.
    pub is_down: bool,
}

pub struct Office<'a> {
    pub now: Duration,
    pub settings: &'a Settings,
    pub site: &'a Site,
    /// The schedules that are closed now.
    pub closed: &'a BTreeSet<ScheduleId>,
    pub places: &'a BTreeMap<DeviceId, Place>,
    /// The lines of the site, if the call may want one.
    pub lines: &'a BTreeMap<TrunkId, LineNow>,
    /// Somebody keeps the messages that callers leave.
    pub takes_messages: bool,
    /// The server is there, so a push can go out to an app that it can wake.
    pub can_push: bool,
    /// For whom another call is passed on to a number outside just now.
    pub passed_on: &'a BTreeSet<For>,
    pub minutes: &'a Minutes,
    pub random: &'a mut dyn Random,
    /// How many more legs there can be.
    pub room: usize,
    pub last_leg: &'a mut u64,
    pub out: &'a mut Vec<Output>,
    /// The legs that this step has ended, and why.
    pub ended: Vec<(LegId, Cause)>,
    /// Something has broken that the step can do without.
    pub has_caught: bool,
    /// How much more a step can do before it breaks.
    #[cfg(test)]
    pub fuse: &'a mut Option<u32>,
}

impl Office<'_> {
    pub fn signal(&mut self, order: SignalOrder) {
        #[cfg(test)]
        self.burn();
        self.out.push(Output::Signal(order));
    }

    pub fn sound(&mut self, order: SoundOrder) {
        #[cfg(test)]
        self.burn();
        self.out.push(Output::Sound(order));
    }

    pub fn message(&mut self, order: MessageOrder) {
        #[cfg(test)]
        self.burn();
        self.out.push(Output::Message(order));
    }

    pub fn journal(&mut self, entry: Entry) {
        #[cfg(test)]
        self.burn();
        self.out.push(Output::Journal(Store::Calls, entry));
    }

    pub fn end(&mut self, leg: Leg, why: Cause) {
        #[cfg(test)]
        self.burn();
        self.room = self.room.saturating_add(1);
        self.ended.push((leg.id, why));
        leg.end(why, self.out);
    }

    /// Does `work`, which has no part in the orders. `None`: that broke, and the step goes on.
    pub fn catch<T>(&mut self, work: impl FnOnce() -> T) -> Option<T> {
        let work = || {
            #[cfg(test)]
            self.burn();
            let result = work();
            #[cfg(test)]
            self.burn();
            result
        };
        let result = catch_unwind(AssertUnwindSafe(work)).ok();
        self.has_caught |= result.is_none();
        result
    }

    /// Lets a test break a step at any place where it does something.
    #[cfg(test)]
    pub fn burn(&mut self) {
        burn(self.fuse);
    }
}

#[cfg(test)]
pub fn burn(fuse: &mut Option<u32>) {
    match fuse {
        Some(0) => {
            *fuse = None;
            // Like a panic, but nothing is printed.
            std::panic::resume_unwind(Box::new("the fuse has burnt down"));
        }
        Some(left) => *left -= 1,
        None => {}
    }
}

/// What is at one end of a call, whichever of the two it is.
#[derive(Debug)]
pub struct End {
    /// As the journal has it: a device of an extension, somebody who has not signed in, or a line.
    pub who: link::Party,
    /// Where its sound comes from: a desk phone, an app, a browser or a line.
    pub sound: SoundKind,
    /// Whose minutes are used up while it is in a call. Empty for whatever costs nothing.
    pub pays: Vec<Budget>,
    /// Of a line: which of our numbers it shows, or which one was called. A phone has none.
    pub ours: Option<FullNumber>,
}

/// The sound of a device that has signed in from there.
pub fn sound_of(kind: DeviceKind, address: IpAddr) -> SoundKind {
    match kind {
        DeviceKind::Desk => SoundKind::Desk {
            signed_in_from: address,
        },
        DeviceKind::App => SoundKind::App { browser_at: None },
        DeviceKind::Browser => SoundKind::App {
            browser_at: Some(address),
        },
    }
}

impl End {
    pub fn of_device(who: link::Party, kind: DeviceKind, address: IpAddr) -> Self {
        let (sound, pays) = (sound_of(kind, address), Vec::new());
        Self {
            who,
            sound,
            pays,
            ours: None,
        }
    }

    pub fn device(&self) -> Option<&DeviceId> {
        match &self.who {
            link::Party::Extension { device, .. } => Some(device),
            link::Party::Line { .. } | link::Party::Stranger(_) => None,
        }
    }
}

/// What the others have of a phone. The exchange keeps a copy apart from the call, to end it if the
/// call breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leg {
    pub id: LegId,
    /// Not before `Call`, and not after `Gone` or `Refused`.
    pub in_signalling: bool,
    pub in_sound: bool,
    /// Whoever keeps the messages was asked about it.
    pub in_messages: bool,
}

impl Leg {
    /// Of a phone that calls us.
    pub fn of_caller(id: LegId) -> Self {
        Self {
            id,
            in_signalling: true,
            in_sound: false,
            in_messages: false,
        }
    }

    /// Of a phone that we are going to call.
    pub fn of_called(lane: Lane, office: &mut Office) -> Self {
        *office.last_leg += 1;
        office.room = office.room.saturating_sub(1);
        let id = LegId {
            maker: Maker::Exchange,
            lane,
            n: *office.last_leg,
        };
        Self {
            id,
            in_signalling: false,
            in_sound: false,
            in_messages: false,
        }
    }

    /// With `wait`, it hears nothing before `Start`.
    pub fn open(&mut self, kind: SoundKind, wait: bool, office: &mut Office) {
        self.in_sound = true;
        let leg = self.id;
        office.sound(SoundOrder::Open { leg, kind, wait });
    }

    /// Tells everyone who has it that it is over. It takes the leg, so nothing can end twice or be
    /// used afterwards.
    pub fn end(self, why: Cause, out: &mut Vec<Output>) {
        let leg = self.id;
        if self.in_signalling {
            out.push(Output::Signal(SignalOrder::End { leg, why }));
        }
        if self.in_sound {
            out.push(Output::Sound(SoundOrder::Close { leg }));
        }
        if self.in_messages {
            out.push(Output::Message(MessageOrder::End { leg }));
        }
    }
}
