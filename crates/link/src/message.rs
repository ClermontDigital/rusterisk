//! The messages in both directions.
//!
//! Unlike in a site, a field that is not known is ignored. So a newer side can say more in `Hello`
//! and still be understood.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use types::{
    CallId, Caller, Cause, DatabaseId, DeviceId, Dialled, ExtensionNumber, JournalId, RequestId,
    Timestamp, TrunkId, TrunkState, limits,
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
        journal: JournalId,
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
        extension: ExtensionNumber,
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry {
    /// `n` is the same in the `Call` that follows.
    Began {
        n: u64,
        from: Caller,
        dialled: Dialled,
    },
    /// `rang` and `talked` are seconds.
    Call {
        n: u64,
        from: Caller,
        dialled: Dialled,
        answered_by: Option<DeviceId>,
        rang: u32,
        talked: u32,
        why: Cause,
    },
    /// Someone tried to reach emergency services.
    Emergency {
        by: Caller,
        address: IpAddr,
        dialled: Dialled,
        trunk: Option<TrunkId>,
        connected: bool,
    },
    Trunk {
        trunk: TrunkId,
        state: TrunkState,
    },
    LimitReached {
        limit: Box<str>,
        device: Option<DeviceId>,
    },
    /// The server was away.
    RanAlone {
        from: Timestamp,
        to: Timestamp,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineStatus {
    pub version: Box<str>,
    pub revision: u64,
    pub saved: bool,
    pub legs: u16,
    pub emergency_legs: u16,
    pub memory_mb: u32,
    pub registered: Vec<DeviceId>,
    pub emergency: EmergencyState,
    /// The senders outside local networks that try most, and how often.
    pub dropped: Vec<(IpAddr, u32)>,
    pub warnings: Vec<Box<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EmergencyState {
    Ready,
    NoRoute,
    NoTrunkAnswers,
}
