//! At which addresses there is somebody whom we know.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    mem,
    net::IpAddr,
};

use types::limits;

use crate::Path;

#[derive(Debug, Default)]
pub struct Known {
    /// How many of them there are at each address. Several phones can be behind one, and the port
    /// does not count.
    counts: BTreeMap<IpAddr, usize>,
    /// Where nobody is any more since somebody last asked for this. Never more than there can be
    /// phones, so that it stays small if nobody asks.
    gone: BTreeSet<IpAddr>,
}

impl Known {
    pub fn comes(&mut self, path: Path) {
        if let Some(address) = address(path) {
            let count = self.counts.entry(address).or_default();
            *count = count.saturating_add(1);
            self.gone.remove(&address);
        }
    }

    pub fn goes(&mut self, path: Path) {
        let Some(address) = address(path) else {
            return;
        };
        if let Entry::Occupied(mut entry) = self.counts.entry(address) {
            let left = entry.get().saturating_sub(1);
            if left > 0 {
                entry.insert(left);
                return;
            }
            entry.remove();
            if self.gone.len() < limits::PHONES_SIGNED_IN {
                self.gone.insert(address);
            }
        }
    }

    pub fn has(&self, address: IpAddr) -> bool {
        self.counts.contains_key(&address.to_canonical())
    }

    /// Where the last one has left since this was last asked.
    pub fn gone(&mut self) -> BTreeSet<IpAddr> {
        mem::take(&mut self.gone)
    }
}

fn address(path: Path) -> Option<IpAddr> {
    path.remote().map(|remote| remote.ip().to_canonical())
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    fn at(n: usize) -> Path {
        let n = u32::try_from(n).unwrap();
        Path::Udp {
            socket: 0,
            remote: (Ipv4Addr::from(0x0a00_0000 | n), 5060).into(),
        }
    }

    #[test]
    fn an_address_that_comes_back_is_not_gone() {
        let mut known = Known::default();
        let remote = "[::ffff:10.0.0.1]:5060".parse().unwrap();
        known.comes(Path::Udp { socket: 0, remote });
        assert!(known.gone().is_empty());
        known.goes(at(1));
        known.comes(at(1));
        assert!(known.gone().is_empty());
        known.comes(at(1));
        known.goes(at(1));
        assert!(known.gone().is_empty());
        known.goes(Path::Udp { socket: 0, remote });
        let address: IpAddr = "10.0.0.1".parse().unwrap();
        assert_eq!(known.gone(), BTreeSet::from([address]));
        assert!(known.gone().is_empty());
    }

    #[test]
    fn nobody_has_to_ask_who_is_gone() {
        let mut known = Known::default();
        for n in 0..limits::PHONES_SIGNED_IN + 5 {
            known.comes(at(n));
            known.goes(at(n));
        }
        assert_eq!(known.gone().len(), limits::PHONES_SIGNED_IN);
        assert!(known.gone().is_empty());
        // What did not fit is only left out.
        known.comes(at(1));
        known.goes(at(1));
        assert_eq!(known.gone().len(), 1);
    }
}
