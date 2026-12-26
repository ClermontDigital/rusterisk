//! What comes from a provider and is not in the site. Whoever looks after the office can see from it
//! what is missing there.

use std::{collections::BTreeMap, net::IpAddr};

use link::Site;
use types::{Dialled, TrunkId, limits::STRANGE_THINGS_TOLD};

use crate::plan::is_ours;

/// The last ones of each line, each of them once.
#[derive(Debug, Default)]
pub struct Strange(BTreeMap<TrunkId, OfLine>);

#[derive(Debug, Default)]
struct OfLine {
    numbers: Vec<Dialled>,
    addresses: Vec<IpAddr>,
}

impl Strange {
    /// Somebody has called this number there, and it is none of ours.
    pub fn number(&mut self, trunk: TrunkId, number: Dialled) {
        keep(&mut self.0.entry(trunk).or_default().numbers, number);
    }

    /// Sound is wanted at this address, and it is in no network of the line.
    pub fn address(&mut self, trunk: TrunkId, address: IpAddr) {
        keep(&mut self.0.entry(trunk).or_default().addresses, address);
    }

    pub fn of(&self, trunk: TrunkId) -> (Vec<Dialled>, Vec<IpAddr>) {
        let line = self.0.get(&trunk);
        line.map_or_else(Default::default, |line| {
            (line.numbers.clone(), line.addresses.clone())
        })
    }

    /// Forgets what is in the site by now, and the lines that are not.
    pub fn keep_only(&mut self, site: &Site) {
        self.0.retain(|trunk, it| {
            let mut lines = site.trunks.iter();
            let Some(line) = lines.find(|line| line.id == *trunk) else {
                return false;
            };
            it.numbers.retain(|number| !is_ours(site, *trunk, number));
            it.addresses
                .retain(|address| !line.networks.iter().any(|net| net.contains(*address)));
            true
        });
    }
}

fn keep<T: PartialEq>(last: &mut Vec<T>, new: T) {
    last.retain(|it| *it != new);
    if last.len() >= STRANGE_THINGS_TOLD {
        last.remove(0);
    }
    last.push(new);
}
