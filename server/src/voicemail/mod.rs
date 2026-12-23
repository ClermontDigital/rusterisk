//! Messages that callers leave.
//!
//! The engine records them, keeps them as files, and plays them. This service reads the files, and
//! asks the engine to change them. Taking a message and listening with `*97` work without it.

mod keeper;
#[cfg(test)]
pub(crate) mod office;
mod store;

use std::{path::PathBuf, time::Duration};

use jiff::tz::TimeZone;

pub use self::{
    keeper::{
        CarryOut, Health, Keeper, NotDone, NotYet, Voicemail, VoicemailState, VoicemailTiming,
        keep_running,
    },
    store::{Recording, Scan, Store, StoreError},
};

/// What holds for the voicemail of the whole site.
#[derive(Debug, Clone)]
pub struct VoicemailRules {
    /// Whether the engine takes messages, which this release of it cannot do yet. Until then no
    /// phone has a mailbox, and the pages say that voicemail is off. This is not a setting.
    pub is_available: bool,
    /// Where the engine keeps the messages. This service can only read there.
    pub dir: PathBuf,
    /// Whether administrators may play the messages of others.
    pub admins_play: bool,
    /// Messages go after this time, heard or not.
    pub keep_for: Duration,
    /// How many bytes all messages together may take.
    pub space: u64,
    /// With fewer bytes than this free on the disk, no message is taken.
    pub free_to_record: u64,
    /// Where the clocks on the wall of the site are.
    pub zone: TimeZone,
}

pub const DAY: Duration = Duration::from_secs(24 * 60 * 60);
pub const MEGABYTE: u64 = 1_000_000;

impl Default for VoicemailRules {
    fn default() -> Self {
        Self {
            is_available: false,
            dir: "/voicemail".into(),
            admins_play: false,
            keep_for: 90 * DAY,
            space: 2000 * MEGABYTE,
            free_to_record: ::types::limits::DISK_FREE_BYTES,
            zone: TimeZone::UTC,
        }
    }
}
