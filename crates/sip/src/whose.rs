//! Calls for help are counted once for a device at its home, once for the same device at all its
//! other addresses together, and once for each address of somebody who has not signed in.

use std::net::IpAddr;

use types::{Caller, DeviceId};

/// With whom a call for help counts. That stays so to its end, wherever its phone signs in
/// meanwhile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whose {
    Home(DeviceId),
    Elsewhere(DeviceId),
    Stranger(IpAddr),
}

impl Whose {
    /// `None` for a trunk. Nobody there calls us for help.
    pub fn new(caller: &Caller, address: IpAddr, is_at_home: bool) -> Option<Self> {
        match caller {
            Caller::Device(device) if is_at_home => Some(Self::Home(device.clone())),
            Caller::Device(device) => Some(Self::Elsewhere(device.clone())),
            Caller::Stranger => Some(Self::Stranger(address.to_canonical())),
            Caller::Trunk(_) => None,
        }
    }
}
