//! At which addresses there is somebody whom we know.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    net::IpAddr,
};

use crate::Path;

/// How many of them there are at each address. Several phones can be behind one, and the port does
/// not count.
#[derive(Debug, Default)]
pub struct Known(BTreeMap<IpAddr, usize>);

impl Known {
    pub fn comes(&mut self, path: Path) {
        if let Some(address) = address(path) {
            let count = self.0.entry(address).or_default();
            *count = count.saturating_add(1);
        }
    }

    pub fn goes(&mut self, path: Path) {
        let Some(address) = address(path) else {
            return;
        };
        if let Entry::Occupied(mut entry) = self.0.entry(address) {
            let left = entry.get().saturating_sub(1);
            if left == 0 {
                entry.remove();
            } else {
                entry.insert(left);
            }
        }
    }

    pub fn has(&self, address: IpAddr) -> bool {
        self.0.contains_key(&address.to_canonical())
    }
}

fn address(path: Path) -> Option<IpAddr> {
    path.remote().map(|remote| remote.ip().to_canonical())
}
