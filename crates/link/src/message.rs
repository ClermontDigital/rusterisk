//! The messages in both directions.
//!
//! Unlike in a site, a field that is not known is ignored. So a newer side can say more in `Hello`
//! and still be understood.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use types::{
    CallId, Caller, Cause, DatabaseId, DeviceId, Dialled, ExtensionId, ExtensionNumber, FullNumber,
    GivenName, JournalId, KeyHash, MessageId, OfficeId, PhoneModel, RecordId, RequestId, Timestamp,
    TrunkId, TrunkState, UseId, WayIn, Where, limits,
};

use crate::{Broken, Site};

/// What is usually an accident, so the server has to say that it is meant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allow {
    pub remove_all_phones: bool,
    pub other_database: bool,
    pub remove_emergency: bool,
}

/// Each has its own numbers, which only go up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Store {
    Calls,
    Emergency,
    /// Every use of a trunk, also by a call to emergency services.
    Lines,
}

/// From the server to the engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Order {
    /// The answer to the engine's `Hello`. Says which entries of each store are saved already. They
    /// count only for `journal`. If the engine has another one, it begins with its first entry.
    Hello {
        protocol: u16,
        journal: Option<JournalId>,
        calls_seen: u64,
        emergency_seen: u64,
        /// 0 from a server that does not know this store.
        #[serde(default)]
        lines_seen: u64,
    },
    Alive,
    Apply {
        site: Box<Site>,
        allow: Allow,
    },
    Status,
    /// Everything up to and including `seq` is saved.
    Seen {
        store: Store,
        seq: u64,
    },
    /// Whoever comes with the key of this hash is this browser, once and for a minute. The answer
    /// is `Done`.
    Ticket {
        request: RequestId,
        device: DeviceId,
        hash: KeyHash,
    },
    /// Somebody has listened to it. The answer is `Done`, once that is on the disk. The same again
    /// does nothing, and neither does one about a message that is gone.
    MarkHeard {
        request: RequestId,
        extension: ExtensionId,
        message: MessageId,
    },
    /// The same holds as for `MarkHeard`.
    DeleteMessage {
        request: RequestId,
        extension: ExtensionId,
        message: MessageId,
    },
    /// All messages of an extension, also those that somebody is leaving now. The same holds as for
    /// `MarkHeard`.
    EraseMessages {
        request: RequestId,
        extension: ExtensionId,
    },
}

/// From the engine to the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// The first message of a connection. `database` and `revision` are those of the site in use.
    Hello {
        protocol: u16,
        formats: Vec<u16>,
        database: Option<DatabaseId>,
        revision: u64,
        /// The revision of a site that is not in use, because the engine has failed with it. The
        /// server never sends that one again by itself. This stays until that site or one that came
        /// after it has run for a minute, also when either of the two programs starts again.
        set_aside: Option<u64>,
        journal: JournalId,
        /// Whether it can make and take calls on every trunk that `check` accepts. An engine that
        /// says nothing about it cannot. This is about the program and not about any trunk, so it
        /// stays the same as long as the engine runs. How each trunk is comes in `EngineStatus`.
        #[serde(default)]
        uses_lines: bool,
    },
    Alive,
    /// `saved` is false when the site is in use but could not be written to the disk.
    Applied {
        revision: u64,
        saved: bool,
    },
    /// The site before this one stays in use. `Event::rejected` makes this message.
    Rejected {
        revision: u64,
        why: Vec<Broken>,
    },
    Status(Box<EngineStatus>),
    Done {
        request: RequestId,
        failed: Option<Box<str>>,
    },
    /// This extension has an app that a push has to wake.
    Ring {
        call: CallId,
        extension: ExtensionId,
    },
    RingOver {
        call: CallId,
        answered: bool,
    },
    Journal {
        store: Store,
        seq: u64,
        at: Timestamp,
        entry: Entry,
    },
}

impl Event {
    /// Leaves out what would not fit into a message.
    pub fn rejected(revision: u64, mut why: Vec<Broken>) -> Self {
        why.truncate(limits::BROKEN_ROWS_TOLD);
        Self::Rejected { revision, why }
    }
}

/// Something that happened, for the record.
///
/// `record` is the same in all entries about one call, and in every store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry {
    /// The first entry in `Calls` and in `Lines` after each start. What has no end by now was cut
    /// off.
    Started,
    Began {
        record: RecordId,
        from: Party,
        /// A number of the public network has the form of `FullNumber`.
        dialled: Dialled,
    },
    /// The phones of these extensions are called now. Whether one of them does ring is not said.
    Rings {
        record: RecordId,
        extensions: Vec<ExtensionId>,
    },
    /// Comes again for whoever has the call after a transfer.
    Answered {
        record: RecordId,
        by: Party,
        /// Who has left the call for that. `None` for the first answer.
        instead_of: Option<Party>,
    },
    /// Nobody has answered, and whoever called has left this message for the extension. Its files are
    /// on the disk by now.
    MessageLeft {
        record: RecordId,
        extension: ExtensionId,
        message: MessageId,
        seconds: u32,
    },
    /// The two calls of whoever has transferred are one now, and `into` is its name.
    Joined {
        record: RecordId,
        into: RecordId,
    },
    /// `rang` and `talked` are seconds.
    Ended {
        record: RecordId,
        rang: u32,
        talked: u32,
        why: Cause,
    },
    LineBegan {
        id: UseId,
        record: RecordId,
        trunk: TrunkId,
        way: Way,
        /// The number at the other end, as `FullNumber` if it is one. `None`: it was hidden.
        outside: Option<Dialled>,
        /// What we show, or what was called.
        ours: FullNumber,
        /// Whose minutes these are.
        extension: Option<ExtensionId>,
        emergency: bool,
    },
    LineEnded {
        id: UseId,
        /// Somebody else may have the call by now.
        extension: Option<ExtensionId>,
        answered: Option<Timestamp>,
        /// From the answer on.
        seconds: u32,
        /// Whether any sound has come from outside.
        heard: bool,
        why: Cause,
        /// The number in the provider's reply if it has refused, such as 403.
        code: Option<u16>,
        /// Where the line wanted its sound, if that is not in its `networks`. An ordinary call ends
        /// because of it, and one to emergency services goes on.
        unlisted: Option<IpAddr>,
    },
    /// Someone tried to reach emergency services. Once for each trunk when it is tried, and again
    /// for the one that has answered. If no trunk could be tried, once.
    Emergency {
        record: RecordId,
        by: Caller,
        /// In JSON it is `address` and `encrypted`.
        #[serde(flatten)]
        address: Where,
        dialled: Dialled,
        /// Where the phone was. `None`: the engine has no site, or the search for the office broke.
        office: Option<OfficeId>,
        tried: Option<Tried>,
        connected: bool,
        /// How many calls have no entry since the last entry of the same device at its home, of the
        /// same device anywhere else, or of those who have not signed in.
        #[serde(default)]
        more: u32,
        /// How many of `more` had reached a line.
        #[serde(default)]
        more_tried: u32,
        /// How many calls were answered whose entry about that was left out. Such a call can have
        /// an entry for its line, and then it is not in `more`.
        #[serde(default)]
        more_connected: u32,
        /// The seconds from when the exchange heard of this until it was written down.
        #[serde(default)]
        waited: u32,
    },
    Trunk {
        trunk: TrunkId,
        state: TrunkState,
    },
    LimitReached {
        limit: Box<str>,
        device: Option<DeviceId>,
    },
    /// So much of what may be used up in 24 hours is used up: 80, 100 or 120 percent.
    Spent {
        what: Budget,
        percent: u8,
    },
    /// The server was away.
    RanAlone {
        from: Timestamp,
        to: Timestamp,
    },
}

/// One end of a call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub enum Party {
    /// `number` is the one of that moment, because it can change.
    Extension {
        id: ExtensionId,
        number: ExtensionNumber,
        device: DeviceId,
    },
    /// Someone outside. `None`: the number was hidden.
    Line {
        trunk: TrunkId,
        number: Option<Dialled>,
    },
    /// Someone who has not signed in, or whose phone was removed a moment before. With a name, this
    /// is no call of the phone of that name, and a search for the calls of that phone leaves it out.
    Stranger(WayIn),
}

/// A `Party` as the journal has it. A stranger is written as in a `Caller`.
#[derive(Serialize, Deserialize)]
#[serde(rename = "Party")]
enum Written {
    Extension {
        id: ExtensionId,
        number: ExtensionNumber,
        device: DeviceId,
    },
    Line {
        trunk: TrunkId,
        number: Option<Dialled>,
    },
    Stranger,
    StrangerOverTls(GivenName),
}

impl From<Written> for Party {
    fn from(written: Written) -> Self {
        match written {
            Written::Extension { id, number, device } => Self::Extension { id, number, device },
            Written::Line { trunk, number } => Self::Line { trunk, number },
            Written::Stranger => Self::Stranger(WayIn::LocalNetwork),
            Written::StrangerOverTls(given) => Self::Stranger(WayIn::Tls(given)),
        }
    }
}

impl From<Party> for Written {
    fn from(party: Party) -> Self {
        match party {
            Party::Extension { id, number, device } => Self::Extension { id, number, device },
            Party::Line { trunk, number } => Self::Line { trunk, number },
            Party::Stranger(WayIn::LocalNetwork) => Self::Stranger,
            Party::Stranger(WayIn::Tls(given)) => Self::StrangerOverTls(given),
        }
    }
}

/// The trunk that a call to emergency services went to, and the number that it showed. For 24 hours,
/// a call to that number may be emergency services calling back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tried {
    pub trunk: TrunkId,
    pub shown: FullNumber,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Way {
    In,
    Out,
}

/// What has a number of minutes to the outside that may be used up in 24 hours.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Budget {
    Site,
    Overseas,
    Line(TrunkId),
    Extension(ExtensionId),
    /// Calls to this number of ours that we pass on to a number outside.
    Diversion(FullNumber),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineStatus {
    pub version: Box<str>,
    pub revision: u64,
    pub saved: bool,
    /// Whether it lets apps connect. An engine that says nothing about it takes none. This is for
    /// showing, never for deciding: an app can be connected all the same. So one that is removed
    /// loses its connection and its password, whatever this says.
    #[serde(default)]
    pub takes_apps: bool,
    /// Whether callers can leave messages. An engine that says nothing about it takes none.
    #[serde(default)]
    pub takes_messages: bool,
    pub legs: u16,
    pub emergency_legs: u16,
    pub memory_kb: u32,
    /// How long processors have worked for the engine since it started.
    pub processor_ms: u64,
    /// Those that are signed in, at most `limits::DEVICES`.
    pub phones: Vec<PhoneStatus>,
    pub lines: Vec<LineStatus>,
    pub offices: Vec<OfficeStatus>,
    /// To the outside, within the last 24 hours. Those overseas are in both.
    pub minutes: u32,
    pub overseas_minutes: u32,
    /// The senders outside local networks that try most, and how often.
    pub dropped: Vec<(IpAddr, u32)>,
    pub warnings: Vec<Box<str>>,
}

/// A phone that is signed in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneStatus {
    pub device: DeviceId,
    /// In JSON it is `address` and `encrypted`, whether what it sends and gets on its way to us is
    /// encrypted.
    #[serde(flatten)]
    pub address: Where,
    /// For desk phones only: the other address, once the phone has come back twice within
    /// `limits::SECOND_PLACE_WITHIN` to one that it had left, with the `Call-ID` that it had there
    /// and with another one in between at the other address. The same `Call-ID` counts as another
    /// one if its `CSeq` does not go up, and so does a call from an address where the phone has not
    /// signed in. It stays until `limits::SECOND_PLACE_WITHIN` has passed without that, the phone
    /// has a new password or the engine starts again. An engine that does not count this says
    /// nothing.
    ///
    /// At most `limits::SECOND_PLACES_TOLD` phones have one, and the others have no word about it,
    /// or the longest status would not fit into a message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub also_at: Option<IpAddr>,
    /// When it came to this place. Signing in again there changes nothing.
    pub since: Timestamp,
    pub model: Option<PhoneModel>,
    /// Whether it still replies when the engine asks. `None`: it has not replied yet, or not since
    /// it was silent. Some phones never do, and work all the same.
    pub replies: Option<bool>,
}

/// How a trunk is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineStatus {
    pub trunk: TrunkId,
    pub state: TrunkState,
    /// When it changed to this.
    pub since: Timestamp,
    pub calls: u16,
    /// Within the last 24 hours.
    pub minutes: u32,
    /// Where the provider sees us, if it says so.
    pub seen_at: Option<IpAddr>,
    /// And at which port. Some providers say only one of the two.
    #[serde(default)]
    pub seen_port: Option<u16>,
    /// Addresses of the provider that are missing in the networks of the trunk. The last ones. The
    /// server sends one mail a day for each trunk with all of them, and not one for each address.
    pub unlisted: Vec<IpAddr>,
    /// Numbers that were called and are none of the site. The last ones.
    pub unknown: Vec<Dialled>,
    /// See `Trunk::lacks_password`. The server sends the password once it can read it again.
    #[serde(default)]
    pub lacks_password: bool,
    /// The provider says that somebody else is signed in with the same name. Calls ring there too,
    /// or only there.
    #[serde(default)]
    pub signed_in_elsewhere: bool,
    /// It does not sign in, because this machine may be a copy of the one that does. No call comes
    /// in then. Calls to the outside go on, also those to emergency services.
    #[serde(default)]
    pub held_back: bool,
    /// Why `state` is `SignInFailed`: words of ours, at most `limits::WHY_FAILED_CHARACTERS`. Of
    /// what the provider has said, only the code is in it.
    #[serde(default)]
    pub why_failed: Option<Box<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficeStatus {
    pub office: OfficeId,
    pub emergency: EmergencyState,
}

/// What a call to emergency services from an office would find now. "Ready" would say too much:
/// whether the call shows the right address, only a person can find out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EmergencyState {
    /// One of its own trunks.
    LineAnswers,
    /// Only a trunk of another office, so the address would be the wrong one.
    OtherOffice,
    NoTrunkAnswers,
    /// No trunk of the site has a route. Those that it has are tried all the same, but nobody has
    /// thought about their address, or about who is rung when emergency services call back.
    NoRoute,
}
