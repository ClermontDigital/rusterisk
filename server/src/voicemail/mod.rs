//! Messages that callers leave.
//!
//! Asterisk records them, keeps them as files, and plays them. This service reads the files, and
//! asks Asterisk to change them. Taking a message and listening with `*97` work without it.

mod callers;
mod keeper;
mod message;
#[cfg(test)]
pub(crate) mod office;
#[cfg(test)]
pub mod sample;
mod store;

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    time::Duration,
};

use jiff::tz::TimeZone;

pub use self::{
    keeper::{Health, Keeper, Voicemail, VoicemailState, VoicemailTiming, keep_running},
    store::{Recording, Scan, Store, StoreError},
};
use crate::types::{CallerNumber, MailboxId};

/// What holds for the voicemail of the whole site.
#[derive(Debug, Clone)]
pub struct VoicemailRules {
    /// Where Asterisk keeps the messages. This service can only read there.
    pub dir: PathBuf,
    /// Whether administrators may play the messages of others.
    pub admins_play: bool,
    /// Messages go after this time, heard or not.
    pub keep_for: Duration,
    /// How many bytes all messages together may take.
    pub space: u64,
    /// With fewer bytes than this free on the disk, no message is taken.
    pub free_to_record: u64,
    /// With fewer than this, nothing is moved: Asterisk loses a message that it cannot copy.
    pub free_to_move: u64,
    /// Where the clocks on the wall of the site are.
    pub zone: TimeZone,
}

pub const DAY: Duration = Duration::from_secs(24 * 60 * 60);
pub const MEGABYTE: u64 = 1_000_000;

impl Default for VoicemailRules {
    fn default() -> Self {
        Self {
            dir: "/voicemail".into(),
            admins_play: false,
            keep_for: 90 * DAY,
            space: 2000 * MEGABYTE,
            free_to_record: 1000 * MEGABYTE,
            free_to_move: 100 * MEGABYTE,
            zone: TimeZone::UTC,
        }
    }
}

/// What the dialplan has to know that is not in the database.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub greetings: HashMap<MailboxId, Greeting>,
    /// Those who have left too many messages, and until when they can leave no more, in seconds
    /// since 1970.
    pub refused_callers: BTreeMap<CallerKey, u64>,
}

/// What a person has recorded for callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Greeting {
    Own,
    /// It counts for as long as it is there, whatever else there is.
    Temporary,
}

impl Greeting {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Own => "yes",
            Self::Temporary => "temporary",
        }
    }
}

/// What the dialplan looks a caller up by. Everyone without a number counts as one caller.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CallerKey(String);

impl CallerKey {
    pub fn of(number: Option<&CallerNumber>) -> Self {
        let digits = number.map(CallerNumber::digits);
        Self(format!("c{}", digits.as_deref().unwrap_or("0")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
