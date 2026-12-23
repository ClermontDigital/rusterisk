//! Everything the engine has to know about an office.

use serde::{Deserialize, Serialize};
use types::{
    DatabaseId, DeviceId, DeviceKind, DisplayName, ExtensionNumber, KeyHash, MailboxId, Net,
    Secret, SipDigest, TrunkId,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub format: u16,
    pub database: DatabaseId,
    pub revision: u64,
    /// Such as `Australia/Brisbane`.
    pub zone: Box<str>,
    pub extensions: Vec<Extension>,
    pub trunks: Vec<Trunk>,
    /// Tried in this order. May be empty.
    pub emergency: Vec<EmergencyRoute>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extension {
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub devices: Vec<Device>,
    /// `None`: takes no messages.
    pub mailbox: Option<MailboxId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub id: DeviceId,
    pub kind: DeviceKind,
    pub digest: SipDigest,
    /// Every app has one, and no desk phone.
    pub connection_key: Option<KeyHash>,
    /// A push can wake it.
    pub can_wake: bool,
    /// It can listen to the messages of its extension without a PIN.
    pub may_listen: bool,
}

/// A line to the outside, from a phone provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trunk {
    pub id: TrunkId,
    pub name: DisplayName,
    /// A host name or an IPv4 address.
    pub server: Box<str>,
    /// `None`: the provider's DNS says which.
    pub port: Option<u16>,
    /// The provider's addresses for messages and sound.
    pub networks: Vec<Net>,
    pub sign_in: Option<TrunkSignIn>,
    /// How many it can take at once.
    pub calls: u16,
    /// What people leave out when they dial a number nearby, such as `07`.
    pub area_code: Box<str>,
    pub sends: NumberFormat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrunkSignIn {
    pub user: Box<str>,
    pub password: Secret,
    pub register: bool,
}

/// How a trunk wants numbers to be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumberFormat {
    /// `0733334444`
    National,
    /// `61733334444`
    International,
    /// `+61733334444`
    InternationalWithPlus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmergencyRoute {
    pub trunk: TrunkId,
    /// The caller number that emergency services see. A real outside number of the site.
    pub shows: Box<str>,
    /// Who is rung when they call back.
    pub callback: ExtensionNumber,
}
