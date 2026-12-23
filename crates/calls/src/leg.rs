//! One phone in one call, and what a call can see and do while it takes a step.

use std::{collections::BTreeMap, net::IpAddr, time::Duration};

use link::{Entry, Site, Store};
use types::{
    Cause, ContactId, DeviceId, DeviceKind, Lane, LegId, Maker, Random, SignalOrder, SoundKind,
    SoundOrder,
};

use crate::{Output, Settings};

/// Where a phone has signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub contact: ContactId,
    pub address: IpAddr,
}

pub struct Office<'a> {
    pub now: Duration,
    pub settings: &'a Settings,
    pub site: &'a Site,
    pub places: &'a BTreeMap<DeviceId, Place>,
    pub random: &'a mut dyn Random,
    /// How many more legs there can be.
    pub room: usize,
    pub last_leg: &'a mut u64,
    pub out: &'a mut Vec<Output>,
}

impl Office<'_> {
    pub fn signal(&mut self, order: SignalOrder) {
        self.out.push(Output::Signal(order));
    }

    pub fn sound(&mut self, order: SoundOrder) {
        self.out.push(Output::Sound(order));
    }

    pub fn journal(&mut self, entry: Entry) {
        self.out.push(Output::Journal(Store::Calls, entry));
    }
}

/// Has a place in `crates/sound` from the beginning to the end. `end` takes it, so nothing can end
/// twice or be used afterwards.
#[derive(Debug)]
pub struct Leg {
    pub id: LegId,
    /// Whether `crates/sip` has it. Not before `Call`, and not after `Gone` or `Refused`.
    pub in_signalling: bool,
}

impl Leg {
    /// Of a phone that calls us.
    pub fn of_caller(id: LegId, kind: DeviceKind, address: IpAddr, office: &mut Office) -> Self {
        Self::open(id, true, kind, address, office)
    }

    /// Of a phone that we are going to call.
    pub fn of_called(lane: Lane, kind: DeviceKind, address: IpAddr, office: &mut Office) -> Self {
        *office.last_leg += 1;
        let id = LegId {
            maker: Maker::Exchange,
            lane,
            n: *office.last_leg,
        };
        Self::open(id, false, kind, address, office)
    }

    fn open(
        id: LegId,
        in_signalling: bool,
        kind: DeviceKind,
        address: IpAddr,
        office: &mut Office,
    ) -> Self {
        let kind = match kind {
            DeviceKind::Desk => SoundKind::Desk {
                signed_in_from: address,
            },
            DeviceKind::App => SoundKind::App,
        };
        office.sound(SoundOrder::Open {
            leg: id,
            kind,
            wait: false,
        });
        Self { id, in_signalling }
    }

    pub fn end(self, why: Cause, office: &mut Office) {
        if self.in_signalling {
            office.signal(SignalOrder::End { leg: self.id, why });
        }
        office.sound(SoundOrder::Close { leg: self.id });
    }
}
