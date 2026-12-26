//! What `crates/sip` and `crates/calls` say to each other.

use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{
    CallId, ContactId, DeviceId, Dialled, DigestSum, FullNumber, Lane, LegId, OfferId, RecordId,
    Sdp, ToSend, TrunkId, Where,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub enum Caller {
    Device(DeviceId),
    /// Someone who has not signed in. They can call emergency services and nobody else.
    Stranger(WayIn),
    Trunk(TrunkId),
}

/// How somebody who has not signed in has come to us.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WayIn {
    /// Over UDP. What comes that way from anywhere else is dropped unread.
    LocalNetwork,
    /// Through the front for desk phones, from anywhere on the internet, with the name of a desk
    /// phone of the site.
    Tls(GivenName),
}

/// The name of a desk phone of the site that somebody has given and nobody has proved. It is there
/// to count such callers one by one, because there are only as many names as phones, and to find
/// the office of a call to 000. The call never counts for the phone of that name, and whoever shows
/// it says "gave the name of", never "called".
///
/// A `DeviceId` is what a phone has that has signed in. So nothing turns this into one:
///
/// ```
/// fn shown(given: &types::GivenName) -> &str {
///     given.as_str()
/// }
/// ```
///
/// ```compile_fail,E0308
/// fn phone(given: &types::GivenName) -> &types::DeviceId {
///     given
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GivenName(DeviceId);

impl GivenName {
    /// `listed` is what stands in the list of desk phones, and not what was sent.
    pub fn new(listed: DeviceId) -> Self {
        Self(listed)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// A `Caller` as the journal has it. There was only one way in at first, and its entries are on
/// disks and in databases. So a stranger on a local network is written as then.
#[derive(Serialize, Deserialize)]
#[serde(rename = "Caller")]
enum Written {
    Device(DeviceId),
    Stranger,
    StrangerOverTls(GivenName),
    Trunk(TrunkId),
}

impl From<Written> for Caller {
    fn from(written: Written) -> Self {
        match written {
            Written::Device(device) => Self::Device(device),
            Written::Stranger => Self::Stranger(WayIn::LocalNetwork),
            Written::StrangerOverTls(given) => Self::Stranger(WayIn::Tls(given)),
            Written::Trunk(trunk) => Self::Trunk(trunk),
        }
    }
}

impl From<Caller> for Written {
    fn from(caller: Caller) -> Self {
        match caller {
            Caller::Device(device) => Self::Device(device),
            Caller::Stranger(WayIn::LocalNetwork) => Self::Stranger,
            Caller::Stranger(WayIn::Tls(given)) => Self::StrangerOverTls(given),
            Caller::Trunk(trunk) => Self::Trunk(trunk),
        }
    }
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
        number: ToSend,
    },
}

/// Who is at the other end, as a phone shows it. `None`: hidden. For a trunk, `number` is a
/// `FullNumber`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub number: Option<Box<str>>,
    pub name: Option<Box<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalEvent {
    Called {
        leg: LegId,
        /// Signalling makes it here, for the whole call.
        record: RecordId,
        from: Caller,
        address: Where,
        /// Whether a device calls from its home, for whatever counts by that. `false` for a stranger
        /// and for a trunk.
        is_at_home: bool,
        /// From a trunk, the number of ours that was called.
        dialled: Dialled,
        /// What the trunk has named, if that is no number of the site. Then `dialled` is the main
        /// number of the trunk.
        unknown: Option<Dialled>,
        /// Who is calling, as the trunk says. `None` for a phone.
        shown: Option<Shown>,
        /// `None`: the phone wants our offer first.
        sdp: Option<Sdp>,
    },
    /// The first reply of any kind to our call, also one that only says that it has arrived. It
    /// comes once, and before what that reply means.
    Trying {
        leg: LegId,
    },
    /// Comes the first time that it rings, again with each new sound, and after a sound also if it
    /// says that it rings and has none.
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
    /// What `Ask` has found out. The leg goes on whatever that is.
    Asked {
        leg: LegId,
        phone: Presence,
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
    /// A call to emergency services that could not be taken. It is there for its entry and for
    /// nothing else, so it has no leg and never becomes a call. It can come later than the call.
    InVain {
        record: RecordId,
        from: Caller,
        address: Where,
        /// As in `Called`.
        is_at_home: bool,
        dialled: Dialled,
        /// How many such calls this stands for, with the one that it describes.
        count: u32,
    },
}

impl SignalEvent {
    /// What is left of a call to emergency services that the exchange has not heard of. `None` for
    /// everything else.
    pub fn in_vain(self) -> Option<Self> {
        match self {
            Self::Called {
                leg,
                record,
                from,
                address,
                is_at_home,
                dialled,
                ..
            } if leg.lane == Lane::Emergency => Some(Self::InVain {
                record,
                from,
                address,
                is_at_home,
                dialled,
                count: 1,
            }),
            event @ Self::InVain { .. } => Some(event),
            _ => None,
        }
    }

    /// Both are `InVain`, or nothing changes. This one goes on describing its own call, and those
    /// of the other one are only a number in it.
    pub fn add(&mut self, more: Self) {
        if let (Self::InVain { count, .. }, Self::InVain { count: more, .. }) = (self, more) {
            *count = count.saturating_add(more);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalOrder {
    /// `record` is the one of the whole call. Phones are told of it, and trunks never.
    Call {
        leg: LegId,
        record: RecordId,
        to: Destination,
        shown: Shown,
        call: Option<CallId>,
        /// Whether emergency services may be calling back. Then a phone that has gone silent is rung
        /// as well. It is an ordinary call all the same, and goes in the lane of those.
        may_be_help: bool,
        sdp: Sdp,
    },
    Progress {
        leg: LegId,
        early: Option<Sdp>,
    },
    Answer {
        leg: LegId,
        /// What the phone is to show in place of what it has dialled. `None`: nothing is said of it.
        shown: Option<Shown>,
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
    /// Whether this phone is still there. Gives `Asked`. Before a call is answered, only whoever has
    /// called emergency services is asked, outside of the call. For everybody else nothing comes
    /// back then, and neither does it if the call ends before that.
    Ask {
        leg: LegId,
    },
    /// Calls to these numbers of ours come in also when memory is short, because emergency services
    /// may be calling back. Takes the place of the list before it.
    LetThrough {
        numbers: Vec<FullNumber>,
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

/// Whether another line may take a call that a line has refused with this code before it rang. 0: it
/// has sent no reply at all. That is about the line and not about whoever was called. What says that
/// they are busy, that nobody has the number, or that they do not want to talk is the same on every
/// line.
pub fn is_about_the_line(code: u16) -> bool {
    matches!(code, 0 | 400..=403 | 407 | 408 | 484 | 488 | 500..=599)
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

/// Whether a phone in a call is still there. Some never reply to a question, or not during a call.
/// So only `Gone` can end an ordinary call, or give the place of a call to emergency services to
/// somebody else. For a new call of the same phone, `Outside` or `Mute` is enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Presence {
    /// Whatever it said. Of a line, only a yes counts.
    Replied,
    /// It has replied before, and now it replies neither in the call nor to the usual question
    /// outside it. That one counts only if the phone is signed in at the address that the call
    /// comes from. For everybody else, only the question in the call counts. Or it has left a
    /// question without a reply since the call began, has begun anew, and says that it does not
    /// know this call (481). For somebody without a sign-in, and for a line in a call for help, 481
    /// alone is enough.
    Gone,
    /// No reply in the call, but one outside of it since we asked, at the address of the call.
    /// Signing in there counts as well.
    Outside,
    /// Nothing that counts has come back, and nothing says that it is gone. A no from a line does
    /// not count.
    Mute,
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
    /// It has been heard again after `Failed`, at the same place.
    Alive,
    /// It has replied before, and did not reply to the last question before the next one.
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
    /// The engine has no place for one more, or is about to stop.
    Full,
    /// The phone that dials has as many calls as it may have. For the phone it is the same as
    /// `Full`, and only the record tells them apart.
    DeviceFull,
    NotAllowed,
    NoCodec,
    AnsweredElsewhere,
    TooLong,
    NoTrunk,
    DeviceRemoved,
    Broken,
    /// All the minutes that may be used up in a day.
    LimitReached,
    /// Its trunk was needed for a call to emergency services.
    MadeRoom,
}

/// Where a phone is and for how long, so that it can be called after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub device: DeviceId,
    /// Exactly as the phone sent it, because some phones need it back like that.
    pub contact: Box<str>,
    pub address: SocketAddr,
    pub seconds_left: u32,
    /// The digest that the phone has signed in with. `None`: nobody has written it down, so this
    /// place does not count.
    pub signed_with: Option<DigestSum>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Maker, Repeatable};

    /// Entries with these words are on the disks of engines and in the databases of servers.
    #[test]
    fn who_calls_is_written_in_one_way_and_the_older_one_is_a_local_network() {
        let device = DeviceId::parse("d3f9c2a81b7e4d605").unwrap();
        let given = GivenName::new(device.clone());
        assert_eq!(given.as_str(), device.as_str());
        let over_tls = Caller::Stranger(WayIn::Tls(given));
        for (caller, json) in [
            (Caller::Device(device), r#"{"Device":"d3f9c2a81b7e4d605"}"#),
            (Caller::Stranger(WayIn::LocalNetwork), r#""Stranger""#),
            (over_tls, r#"{"StrangerOverTls":"d3f9c2a81b7e4d605"}"#),
            (Caller::Trunk(TrunkId(1)), r#"{"Trunk":1}"#),
        ] {
            assert_eq!(serde_json::to_string(&caller).unwrap(), json);
            assert_eq!(serde_json::from_str::<Caller>(json).unwrap(), caller);
        }
        // Over TLS there is always a name, and it has the form of ours.
        for other in [
            r#""StrangerOverTls""#,
            r#"{"StrangerOverTls":null}"#,
            r#"{"StrangerOverTls":"101"}"#,
            r#"{"Stranger":"d3f9c2a81b7e4d605"}"#,
            r#""stranger""#,
        ] {
            assert!(serde_json::from_str::<Caller>(other).is_err(), "{other}");
        }
    }

    const HERE: Where = Where::Direct(IpAddr::V4(std::net::Ipv4Addr::new(192, 168, 1, 11)));

    fn device() -> Caller {
        Caller::Device(DeviceId::parse("d3f9c2a81b7e4d605").unwrap())
    }

    fn record(n: u64) -> RecordId {
        RecordId::generate(&mut Repeatable::new(n))
    }

    fn called(lane: Lane, from: Caller, is_at_home: bool) -> SignalEvent {
        let maker = Maker::Signalling;
        SignalEvent::Called {
            leg: LegId { maker, lane, n: 1 },
            record: record(1),
            from,
            address: HERE,
            is_at_home,
            dialled: Dialled::parse("112").unwrap(),
            unknown: None,
            shown: None,
            sdp: None,
        }
    }

    fn in_vain(from: Caller, is_at_home: bool, count: u32) -> SignalEvent {
        SignalEvent::InVain {
            record: record(1),
            from,
            address: HERE,
            is_at_home,
            dialled: Dialled::parse("112").unwrap(),
            count,
        }
    }

    #[test]
    fn only_a_call_for_help_can_be_in_vain() {
        let stranger = Caller::Stranger(WayIn::LocalNetwork);
        for (from, is_at_home) in [(device(), true), (device(), false), (stranger, false)] {
            let help = called(Lane::Emergency, from.clone(), is_at_home);
            let expected = in_vain(from.clone(), is_at_home, 1);
            assert_eq!(help.in_vain(), Some(expected));
            let already = in_vain(from.clone(), is_at_home, 7);
            assert_eq!(already.clone().in_vain(), Some(already));
            let ordinary = called(Lane::Ordinary, from, is_at_home);
            assert_eq!(ordinary.in_vain(), None);
        }
        let (maker, lane) = (Maker::Signalling, Lane::Emergency);
        let leg = LegId { maker, lane, n: 1 };
        for other in [
            SignalEvent::Confirmed { leg },
            SignalEvent::Gone {
                leg,
                why: Gone::HungUp,
            },
        ] {
            assert_eq!(other.in_vain(), None);
        }
    }

    #[test]
    fn calls_in_vain_become_a_number_in_the_first_one() {
        let other = |count| SignalEvent::InVain {
            record: record(2),
            from: Caller::Stranger(WayIn::LocalNetwork),
            address: Where::Direct([192, 168, 1, 12].into()),
            is_at_home: false,
            dialled: Dialled::parse("000").unwrap(),
            count,
        };
        for (count, more, all) in [(1, 1, 2), (3, 7, 10), (7, u32::MAX, u32::MAX)] {
            let mut first = in_vain(device(), true, count);
            first.add(other(more));
            assert_eq!(first, in_vain(device(), true, all));
        }
        // A call that still goes on is no number in another one.
        let help = || called(Lane::Emergency, device(), true);
        let mut first = in_vain(device(), true, 1);
        first.add(help());
        assert_eq!(first, in_vain(device(), true, 1));
        let mut first = help();
        first.add(other(1));
        assert_eq!(first, help());
    }
}
