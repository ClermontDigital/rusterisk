//! The record of who changed what, and from where.

use std::net::IpAddr;

use crate::types::DeviceUsername;

/// Who is asking, and from where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub who: Who,
    pub address: IpAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    Admin,
    Device(DeviceUsername),
    /// Someone with a pairing code, or without a valid one.
    PairingCode,
}
