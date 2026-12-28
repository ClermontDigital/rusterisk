//! The connections of apps and of pages in a browser. Whoever has one has shown who it is before
//! anything of it comes here: an app its key, and a page its ticket.
//!
//! A connection says by itself when it is over. So nobody on one is asked whether they are there,
//! and nobody has to sign in again and again to stay.

use std::{collections::BTreeMap, net::IpAddr, time::Duration};

use types::{
    DeviceId, DeviceKind, Where,
    limits::{BROWSER_CONNECTION_TIME, CONNECTION_LOOKED_AT_AGAIN},
};

use crate::Path;

#[derive(Debug, Clone)]
pub struct Connection {
    pub device: DeviceId,
    pub kind: DeviceKind,
    /// As the front says it. Nobody on a connection is on a local network, whatever this looks like.
    pub address: IpAddr,
    /// When a page has to come in anew. `None`: it only waits for the end of its call.
    ends: Option<Duration>,
    /// Another page of the same person is the phone now.
    pub is_replaced: bool,
    /// Its device may not come in any more: it is gone, has a new password or is of another kind.
    /// The connection stays for the call for help that is on it, can do nothing else, and goes
    /// when that call has ended.
    pub is_leaving: bool,
}

/// Why a connection is closed from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    /// Another page is the phone now. This one must not come back by itself.
    Replaced,
    /// Its time is over, or its device may not come in any more. Whoever comes back is looked at
    /// anew.
    Over,
}

/// A device whose connection has ended, and how it has named its registrations. If it comes back
/// with the same name, it is the same one, and its calls go with it.
#[derive(Debug)]
struct Left {
    call_id: Box<str>,
    path: Path,
}

#[derive(Debug, Default)]
pub struct Connections {
    open: BTreeMap<u64, Connection>,
    /// Never more than there are devices.
    left: BTreeMap<DeviceId, Left>,
    /// Some connection waits for the end of a call.
    look_at: Option<Duration>,
}

impl Connections {
    /// The newest page of somebody is the phone. An app can have more than one connection for a
    /// while, when its network changes. The older ones go once it has signed in through a new one.
    pub fn opened(
        &mut self,
        now: Duration,
        id: u64,
        device: &DeviceId,
        kind: DeviceKind,
        address: IpAddr,
    ) {
        if kind == DeviceKind::Browser {
            for other in self.open.values_mut() {
                other.is_replaced |= other.device == *device;
            }
        }
        let connection = Connection {
            device: device.clone(),
            kind,
            address: address.to_canonical(),
            ends: (kind == DeviceKind::Browser)
                .then(|| now.saturating_add(BROWSER_CONNECTION_TIME)),
            is_replaced: false,
            is_leaving: false,
        };
        self.open.insert(id, connection);
    }

    pub fn get(&self, path: Path) -> Option<&Connection> {
        match path {
            Path::App { connection } => self.open.get(&connection),
            Path::Udp { .. } => None,
        }
    }

    pub fn close(&mut self, id: u64) -> Option<Connection> {
        self.open.remove(&id)
    }

    /// From where a message came. Whatever looks for an office or a home asks here, so nothing else
    /// has to know which way in proves an address.
    pub fn whence(&self, path: Path) -> Option<Where> {
        match path {
            Path::Udp { remote, .. } => Some(Where::Direct(remote.ip().to_canonical())),
            Path::App { .. } => self.get(path).map(|it| Where::Front(it.address)),
        }
    }

    /// Those of these devices, whether they have signed in or not.
    pub fn of(&self, devices: &[DeviceId]) -> Vec<u64> {
        let open = self.open.iter();
        let theirs = open.filter(|(_, it)| devices.contains(&it.device));
        theirs.map(|(id, _)| *id).collect()
    }

    /// This one stays only for its call for help, and is looked at again until that has ended.
    pub fn stays_for_help(&mut self, now: Duration, id: u64) {
        if let Some(it) = self.open.get_mut(&id) {
            it.is_leaving = true;
            let soon = now.saturating_add(CONNECTION_LOOKED_AT_AGAIN);
            self.look_at = Some(self.look_at.map_or(soon, |at| at.min(soon)));
        }
    }

    /// Whether whoever is there may begin something, or only go on with a call that it has.
    pub fn only_goes_on(&self, path: Path) -> bool {
        self.get(path)
            .is_some_and(|it| it.is_replaced || it.is_leaving)
    }

    /// Those that this device had before this one. A later one has a higher number.
    pub fn older(&self, device: &DeviceId, id: u64) -> Vec<u64> {
        let older = self.open.range(..id).filter(|(_, it)| it.device == *device);
        older.map(|(id, _)| *id).collect()
    }

    pub fn has_left(&mut self, device: DeviceId, call_id: Box<str>, path: Path) {
        self.left.insert(device, Left { call_id, path });
    }

    /// Where this device was before, if it is the same one that has come back.
    pub fn is_back(&mut self, device: &DeviceId, call_id: &str) -> Option<Path> {
        let left = self.left.remove(device)?;
        (*left.call_id == *call_id).then_some(left.path)
    }

    /// Nobody has to be known again who has no call any more.
    pub fn forget(&mut self, has_call: impl Fn(Path) -> bool) {
        self.left.retain(|_, left| has_call(left.path));
    }

    /// Those that have to go now. A call that is up holds each of them.
    pub fn over(&mut self, now: Duration, has_call: impl Fn(Path) -> bool) -> Vec<(u64, Closing)> {
        let mut over = Vec::new();
        self.look_at = None;
        for (&connection, it) in &mut self.open {
            it.ends = it.ends.filter(|ends| *ends > now && !it.is_replaced);
            let why = match it.is_replaced {
                true => Closing::Replaced,
                false if it.is_leaving => Closing::Over,
                false if it.kind == DeviceKind::Browser && it.ends.is_none() => Closing::Over,
                false => continue,
            };
            match has_call(Path::App { connection }) {
                true => self.look_at = Some(now.saturating_add(CONNECTION_LOOKED_AT_AGAIN)),
                false => over.push((connection, why)),
            }
        }
        over
    }

    pub fn next_due(&self) -> Option<Duration> {
        let ends = self.open.values().filter_map(|it| it.ends);
        ends.chain(self.look_at).min()
    }
}
