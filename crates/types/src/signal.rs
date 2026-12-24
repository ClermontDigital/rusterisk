//! What `crates/sip` and `crates/calls` say to each other.

use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{CallId, ContactId, DeviceId, Dialled, Lane, LegId, OfferId, Sdp, TrunkId};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Caller {
    Device(DeviceId),
    /// Someone who has not signed in. They can call emergency services and nobody else.
    Stranger,
    Trunk(TrunkId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// `contact` is where the exchange saw this phone last. If it has moved since then, it rings
    /// where it is now.
    Contact {
        device: DeviceId,
        contact: ContactId,
    },
    Trunk {
        trunk: TrunkId,
        number: Box<str>,
    },
}

/// Who is calling, as the other phone shows it. `None`: hidden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub number: Option<Box<str>>,
    pub name: Option<Box<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalEvent {
    Called {
        leg: LegId,
        from: Caller,
        address: IpAddr,
        dialled: Dialled,
        /// `None`: the phone wants our offer first.
        sdp: Option<Sdp>,
    },
    /// May come several times.
    Rings {
        leg: LegId,
        early: Option<Sdp>,
    },
    /// Without `sdp`, what the phone said while it rang holds.
    Answered {
        leg: LegId,
        sdp: Option<Sdp>,
    },
    /// `code` is 0 when no reply came at all.
    Refused {
        leg: LegId,
        code: u16,
        why: Refusal,
    },
    /// The phone knows that its call was answered: the ACK is here.
    Confirmed {
        leg: LegId,
    },
    Gone {
        leg: LegId,
        why: Gone,
    },
    Registered {
        device: DeviceId,
        contact: ContactId,
        address: IpAddr,
    },
    Unregistered {
        device: DeviceId,
    },
    /// A new round. Without `sdp`, the phone wants our offer.
    Offered {
        leg: LegId,
        id: OfferId,
        sdp: Option<Sdp>,
    },
    /// Also when the answer comes in an ACK.
    Accepted {
        leg: LegId,
        id: OfferId,
        sdp: Sdp,
    },
    Rejected {
        leg: LegId,
        id: OfferId,
        why: Rejection,
    },
    Contact {
        contact: ContactId,
        state: ContactState,
    },
    Trunk {
        trunk: TrunkId,
        state: TrunkState,
    },
    /// With `joining`, the other call of the same device takes this one over.
    Transfer {
        leg: LegId,
        to: Dialled,
        joining: Option<LegId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalOrder {
    Call {
        leg: LegId,
        to: Destination,
        shown: Shown,
        call: Option<CallId>,
        sdp: Sdp,
    },
    Progress {
        leg: LegId,
        early: Option<Sdp>,
    },
    Answer {
        leg: LegId,
        sdp: Sdp,
    },
    /// Picks the message by itself. The leg does not exist any more after this.
    End {
        leg: LegId,
        why: Cause,
    },
    Offer {
        leg: LegId,
        id: OfferId,
        sdp: Sdp,
    },
    Accept {
        leg: LegId,
        id: OfferId,
        sdp: Sdp,
    },
    Reject {
        leg: LegId,
        id: OfferId,
        why: Rejection,
    },
    /// All the legs of this lane that the exchange knows.
    Check {
        lane: Lane,
        legs: Vec<LegId>,
    },
    TransferResult {
        leg: LegId,
        result: Result<(), Cause>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Refusal {
    Busy,
    Declined,
    NotFound,
    NotAllowed,
    NoCodec,
    Full,
    Unavailable,
    NoReply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gone {
    HungUp,
    Cancelled,
    Lost,
    Broken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rejection {
    /// Both sides made an offer at once (491). Try again after `wait`.
    Crossed {
        wait: Duration,
    },
    NotAcceptable,
    NoReply,
    /// Too many rounds are waiting. `limits::ROUNDS_WAITING` says how many can.
    TooOften,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContactState {
    Alive,
    Failed,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrunkState {
    Ready,
    SignInFailed,
    NoReply,
    NoAddress,
}

/// Why a call or a leg ended. `crates/sip` turns it into a SIP message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Cause {
    HungUp,
    NotFound,
    Busy,
    NoAnswer,
    Offline,
    Full,
    NotAllowed,
    NoCodec,
    AnsweredElsewhere,
    TooLong,
    NoTrunk,
    DeviceRemoved,
    Broken,
}

/// Where a phone is and for how long, so that it can be called after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub device: DeviceId,
    /// Exactly as the phone sent it, because some phones need it back like that.
    pub contact: Box<str>,
    pub address: SocketAddr,
    pub seconds_left: u32,
}
