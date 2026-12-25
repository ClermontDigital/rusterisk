//! Calls for help are counted once for a device at its home, and once for the same device at all its
//! other addresses together. Of those who have not signed in, each address on a local network is
//! counted, and over TLS each name that was given.

use std::net::IpAddr;

use types::{Caller, DeviceId, GivenName, WayIn, Where};

/// With whom a call for help counts. That stays so to its end, wherever its phone signs in
/// meanwhile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Whose {
    Home(DeviceId),
    Elsewhere(DeviceId),
    Local(IpAddr),
    Tls(GivenName),
}

impl Whose {
    /// `None` for a trunk. Nobody there calls us for help.
    pub fn new(caller: &Caller, address: Where, is_at_home: bool) -> Option<Self> {
        match caller {
            Caller::Device(device) if is_at_home => Some(Self::Home(device.clone())),
            Caller::Device(device) => Some(Self::Elsewhere(device.clone())),
            Caller::Stranger(WayIn::LocalNetwork) => Some(Self::Local(address.ip().to_canonical())),
            Caller::Stranger(WayIn::Tls(given)) => Some(Self::Tls(given.clone())),
            Caller::Trunk(_) => None,
        }
    }
}
