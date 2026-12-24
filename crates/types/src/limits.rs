//! Every limit in one place, so that nobody types a number twice. `docs/ARCHITECTURE.md` says what
//! each of them is for.

use std::{ops::RangeInclusive, time::Duration};

const KB: usize = 1024;
const MB: usize = 1024 * KB;
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);

// What a phone can send.

pub const SIP_BYTES_UDP: usize = 8 * KB;
pub const SIP_BYTES_APP: usize = 32 * KB;
pub const SIP_HEADERS: usize = 100;
pub const SDP_BYTES: usize = 16 * KB;
pub const DIALLED_CHARACTERS: usize = 32;

// Connections of apps. Those without a key have not shown yet who they are.

pub const APP_CONNECTIONS: usize = 200;
pub const APP_CONNECTIONS_PER_KEY: usize = 3;
pub const KEYLESS_CONNECTIONS: usize = 100;
pub const KEYLESS_CONNECTIONS_PER_ADDRESS: usize = 10;
pub const KEYLESS_TIME: Duration = Duration::from_secs(10);
pub const KEYLESS_HEADER_BYTES: usize = 8 * KB;

// Pages in a browser. Each connection takes a ticket.

/// One more pushes out the oldest one of that device.
pub const TICKETS_PER_DEVICE: usize = 5;
pub const TICKETS: usize = 500;
pub const TICKET_TIME: Duration = MINUTE;

// Signing in.

pub const PASSWORD_CHARACTERS: usize = 32;
pub const CHALLENGE_TIME: Duration = Duration::from_secs(5 * 60);
/// How many challenges are remembered for each device, with their counters.
pub const CHALLENGES_PER_DEVICE: usize = 8;
/// After this many failures within `FAILURES_WITHIN`, a device gets one answer in `FAILED_WAIT` at
/// that address.
pub const FAILURES: usize = 10;
pub const FAILURES_WITHIN: Duration = MINUTE;
pub const FAILED_WAIT: Duration = Duration::from_secs(5);
/// What a phone may ask for. More or less becomes the nearest of these. Short, so that a phone that
/// we have lost rings again within minutes.
pub const REGISTRATION_TIME: RangeInclusive<Duration> = MINUTE..=Duration::from_secs(5 * 60);
/// How long a removed device can still be there.
pub const REMOVED_WITHIN: Duration = Duration::from_secs(5);

// Calls. A leg is one phone in one call.

pub const LEGS: usize = 200;
/// Beyond `LEGS`, for calls to emergency services only: 20 calls that each try two trunks.
pub const EMERGENCY_LEGS: usize = 60;
pub const EMERGENCY_CALLS: usize = 20;
pub const LEG_BYTES: usize = 512 * KB;
pub const ROUNDS_WAITING: usize = 20;
/// `BYE` and `CANCEL` are not counted.
pub const REQUESTS_PER_SECOND: usize = 20;
pub const PHONES_PER_CALL: usize = 32;
/// The time for ringing begins when the first phone rings, but not later than this. A push needs a
/// while to wake an app.
pub const RINGS_WITHIN: Duration = Duration::from_secs(15);
pub const CALLS_STARTED_PER_DEVICE: usize = 4;
pub const LONGEST_CALL: Duration = Duration::from_secs(4 * 60 * 60);
/// After this long without sound, the engine asks the phone whether it is still there.
pub const QUIET_BEFORE_ASKING: Duration = MINUTE;
/// An emergency call ends by itself only when neither end could be reached for this long.
pub const EMERGENCY_UNREACHABLE: Duration = Duration::from_secs(10 * 60);
/// What is left of a call after its end, to finish its messages.
pub const ENDED_BYTES: usize = 4 * KB;
pub const ENDED_TIME: Duration = Duration::from_secs(32);
pub const ENDED_CALLS: usize = 500;

// Calls to emergency services.

/// One more ends the oldest one of that device.
pub const EMERGENCY_CALLS_PER_DEVICE: usize = 2;
/// Of someone who has not signed in. A new call replaces the old one.
pub const STRANGER_CALLS_PER_ADDRESS: usize = 1;
pub const STRANGER_CALLS: usize = 4;
/// How often someone who has not signed in can end another call to free a trunk.
pub const STRANGER_DISPLACES_EVERY: Duration = MINUTE;

/// After this long without ringing, the lines of other offices are tried too.
pub const OTHER_OFFICES_AFTER: Duration = Duration::from_secs(10);

// Calls to the outside.

pub const OUTSIDE_CALLS_PER_DEVICE: usize = 2;
/// Without a reply of any kind for this long, the next line is tried.
pub const GIVE_UP_LINE: Duration = Duration::from_secs(4);
/// Never for a call to emergency services, or for one that has been transferred to them.
pub const OUTSIDE_RINGS: Duration = Duration::from_secs(2 * 60);
/// What an answered call counts at least, however short it is. A call to a 13 number costs the same
/// after a second.
pub const LEAST_MINUTES: u32 = 2;
/// A request of ours that is larger would arrive in pieces, and some networks lose those.
pub const OWN_REQUEST_BYTES: usize = 1300;
/// Of a number that is sent to a trunk. A `+` in front is not counted.
pub const SENT_DIGITS: usize = 20;

// Sound.

pub const SOUND_PACKET_BYTES: usize = 1500;
pub const SOUND_PACKETS_PER_SECOND: usize = 150;
/// To an address of an app that has not answered our check yet.
pub const UNPROVEN_PACKETS: usize = 10;
pub const APP_ADDRESSES_PER_LEG: usize = 20;

// Voicemail.

pub const LONGEST_MESSAGE: Duration = Duration::from_secs(3 * 60);
pub const NEW_MESSAGES: usize = 50;
pub const HEARD_MESSAGES: usize = 50;
/// All callers without a number count as one.
pub const MESSAGES_PER_CALLER: usize = 10;
pub const MESSAGES_PER_CALLER_WITHIN: Duration = HOUR;
/// One caller can fill one part in this many of a mailbox.
pub const MAILBOX_SHARE_OF_CALLER: usize = 2;
pub const VOICEMAIL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// A mailbox below this takes messages even when `VOICEMAIL_BYTES` are used up.
pub const SMALL_MAILBOX_BYTES: u64 = 20 * 1024 * 1024;
pub const DISK_FREE_BYTES: u64 = 1024 * 1024 * 1024;
pub const RECORDINGS_PER_MAILBOX: usize = 2;
pub const RECORDINGS_PER_CALLER: usize = 2;
pub const RECORDINGS: usize = 20;

// The site.

pub const EXTENSIONS: usize = 500;
pub const DEVICES: usize = 1000;
pub const DEVICES_PER_EXTENSION: usize = 10;
/// Of what a phone says about itself.
pub const MODEL_CHARACTERS: usize = 60;
/// Two for each office.
pub const TRUNKS: usize = 20;
pub const NETWORKS_PER_TRUNK: usize = 50;
/// The shortest prefix that a provider's network can have. A typing mistake such as `/0` would let
/// everyone in.
pub const TRUNK_NETWORK_BITS: u8 = 8;
/// The largest network that desk phones can be on. A larger one has strangers in it, and is most
/// likely a typing mistake.
pub const LOCAL_NETWORK_BITS: u8 = 8;
/// Every call through a trunk needs a second leg for the phone.
pub const CALLS_PER_TRUNK: u16 = 100;
pub const OFFICES: usize = 10;
pub const NETWORKS_PER_OFFICE: usize = 50;
/// Of the public network.
pub const NUMBERS: usize = 500;
pub const GROUPS: usize = 50;
pub const MEMBERS_PER_GROUP: usize = 32;
/// How long an extension, a group or a number outside rings.
pub const RING_SECONDS: RangeInclusive<u8> = 5..=120;
pub const SCHEDULES: usize = 50;
/// Three for each day of a week.
pub const OPENINGS_PER_WEEK: usize = 21;
pub const OPENINGS_PER_DAY: usize = 3;
pub const SPECIAL_DAYS: usize = 50;
/// How many steps a call can go, from a number through hours and groups to a phone or an
/// announcement.
pub const TARGET_STEPS: usize = 5;
/// Of pages that can open a connection.
pub const ORIGINS: usize = 10;
/// Of a site. After the highest number there is, no change could get to the engine any more.
pub const LAST_REVISION: u64 = 1 << 53;

// The connection between the engine and the server.

/// The largest site takes 2.4 MB: 1.0 for 500 numbers that each go five steps, 0.8 for 500 extensions
/// with 1,000 devices, 0.4 for 50 schedules, and 0.2 for groups, trunks and all the rest.
pub const APPLY_BYTES: usize = 3 * MB;
pub const MESSAGE_BYTES: usize = 256 * KB;
pub const ALIVE_EVERY: Duration = Duration::from_secs(2);
pub const SILENT_AFTER: Duration = Duration::from_secs(5);
/// How many broken rows the engine names when it refuses a site.
pub const BROKEN_ROWS_TOLD: usize = 100;
/// How many senders the status names that were dropped.
pub const DROPPED_SENDERS_TOLD: usize = 10;
/// How many addresses and how many numbers the status names for each line that are not in the site.
pub const STRANGE_THINGS_TOLD: usize = 10;

// The machine.

pub const JOURNAL_ENTRIES: usize = 10_000;
pub const MEMORY_BYTES: usize = 512 * MB;

/// Between two threads, one queue for each lane. Every phone can sign in at once after a power cut.
pub const QUEUE_MESSAGES: usize = 2048;
pub const EMERGENCY_QUEUE_MESSAGES: usize = 512;

pub const PHONE_PORT: u16 = 5060;
/// Each trunk has one of its own as long as it exists.
pub const TRUNK_PORTS: RangeInclusive<u16> = 5062..=5081;
/// Two for each leg.
pub const SOUND_PORTS: RangeInclusive<u16> = 10000..=10519;
pub const APP_SOUND_PORT: u16 = 3478;

pub const SERVER_USER: u32 = 10001;
pub const ENGINE_USER: u32 = 10002;
pub const PROXY_USER: u32 = 10003;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_leg_has_two_ports() {
        assert_eq!(SOUND_PORTS.len(), 2 * (LEGS + EMERGENCY_LEGS));
        assert_eq!(SOUND_PORTS.start() % 2, 0);
    }

    #[test]
    fn ports_do_not_meet() {
        assert_eq!(TRUNK_PORTS.len(), TRUNKS);
        assert!(PHONE_PORT < *TRUNK_PORTS.start());
        assert!(TRUNK_PORTS.end() < SOUND_PORTS.start());
        assert!(!SOUND_PORTS.contains(&APP_SOUND_PORT));
    }
}
