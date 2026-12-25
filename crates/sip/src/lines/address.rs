//! Where the provider of each line is.
//!
//! A line names its server by an address or by a name. Nothing here looks a name up, and no call
//! waits for that: `crates/engine` does it once a minute and says what came of it.
//!
//! Nobody signs what a name server says. So an answer can add an address and takes none away, and
//! one that is not in the networks of the line gets nothing but questions and calls for help, once
//! all others are silent.

use std::{
    cmp::Reverse,
    collections::BTreeMap,
    mem,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use link::Trunk;
use types::{Lane, Net, Private, TrunkId, limits, may_be_named};

use super::socket;
use crate::{Path, message::SIP_PORT};

/// Where a line is, as its name has said or to keep for a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineAt {
    pub line: TrunkId,
    /// As the site says it. The addresses count only for the same two.
    pub server: Box<str>,
    pub port: Option<u16>,
    /// The one that leads comes first, and the others stand in the order of their numbers. So this
    /// is the same as before until something has changed.
    pub addresses: Vec<SocketAddr>,
}

/// The addresses of all lines of the site.
#[derive(Debug)]
pub struct Places {
    lines: BTreeMap<TrunkId, Place>,
    /// Where phones may be. No name leads there.
    local: Vec<Net>,
    /// The addresses of this machine. No line can be at one of them, whatever it names.
    ours: Vec<IpAddr>,
}

#[derive(Debug)]
struct Place {
    server: Box<str>,
    port: Option<u16>,
    networks: Vec<Net>,
    /// Those of the newest answer in its order, then those from before. If the site names an
    /// address, only that one.
    known: Vec<Known>,
    /// The one that replies. `None` once it is silent, and before anything has come.
    leads: Option<SocketAddr>,
}

#[derive(Debug, Clone, Copy)]
struct Known {
    address: SocketAddr,
    /// When something came from there.
    replied: Option<Duration>,
    /// When that was, or when an answer has last named it.
    good_at: Duration,
    /// When it last did not reply for too long, and nothing has come since then.
    silent: Option<Duration>,
}

impl Known {
    fn new(address: SocketAddr, now: Duration) -> Self {
        Self {
            address,
            replied: None,
            good_at: now,
            silent: None,
        }
    }
}

impl Place {
    fn new(line: &Trunk) -> Self {
        let written = line.server.parse::<Ipv4Addr>().ok();
        let written = written.map(|server| (server, line.port.unwrap_or(SIP_PORT)).into());
        let known = written.map(|address| Known::new(address, Duration::ZERO));
        Self {
            server: line.server.clone(),
            port: line.port,
            networks: line.networks.clone(),
            known: known.into_iter().collect(),
            leads: None,
        }
    }

    /// Whether this is about the same server.
    fn is_for(&self, server: &str, port: Option<u16>) -> bool {
        self.server.eq_ignore_ascii_case(server) && self.port == port
    }

    fn is_by_name(&self) -> bool {
        self.server.parse::<Ipv4Addr>().is_err()
    }

    fn is_inside(&self, address: SocketAddr) -> bool {
        self.networks.iter().any(|net| net.contains(address.ip()))
    }

    /// Brings the list into its order, and makes it short enough. `named`: those of the newest
    /// answer.
    fn order(&mut self, named: Vec<Known>) {
        let from_before = mem::take(&mut self.known);
        let is_named = |it: &Known| named.iter().any(|named| named.address == it.address);
        let mut from_before: Vec<Known> =
            from_before.into_iter().filter(|it| !is_named(it)).collect();
        // One that has replied is worth more than one that was only named.
        from_before.sort_by_key(|it| (it.replied.is_none(), Reverse(it.replied)));
        let mut all = named;
        all.append(&mut from_before);
        all.sort_by_key(|it| (!self.is_inside(it.address), self.leads != Some(it.address)));
        all.truncate(limits::ADDRESSES_PER_LINE);
        self.known = all;
    }
}

impl Places {
    pub fn new(local: Vec<Net>, ours: Vec<IpAddr>) -> Self {
        let mut places = Self {
            lines: BTreeMap::new(),
            local,
            ours: Vec::new(),
        };
        places.set_ours(ours);
        places
    }

    pub fn set_ours(&mut self, ours: Vec<IpAddr>) {
        self.ours = ours.iter().map(IpAddr::to_canonical).collect();
    }

    /// All lines of the site. What is known of one stays, unless it has another server now.
    pub fn set_lines(&mut self, lines: &[Trunk]) {
        let mut before = mem::take(&mut self.lines);
        let place = |line: &Trunk| {
            let place = before.remove(&line.id);
            let place = place.filter(|it| it.is_for(&line.server, line.port));
            let mut place = place.unwrap_or_else(|| Place::new(line));
            place.networks.clone_from(&line.networks);
            (line.id, place)
        };
        self.lines = lines.iter().map(place).collect();
    }

    /// Whether this is about a line of the site and the server that it has there.
    pub fn is_about(&self, found: &LineAt) -> bool {
        let place = self.lines.get(&found.line);
        place.is_some_and(|place| place.is_for(&found.server, found.port))
    }

    /// The name of its server leads there now, in this order. An answer that does not come changes
    /// nothing, however old the last one is, so nobody calls this then. Whether this is the first
    /// address that the line has.
    pub fn answered(&mut self, now: Duration, line: TrunkId, answer: &[SocketAddr]) -> bool {
        let answer = self.fit(answer);
        let place = self.lines.get_mut(&line);
        let Some(place) = place.filter(|place| place.is_by_name()) else {
            return false;
        };
        let (inside, outside): (Vec<_>, Vec<_>) =
            answer.into_iter().partition(|it| place.is_inside(*it));
        // One answer never takes all places, or a wrong one could push out those that are right.
        let most = limits::ADDRESSES_FROM_ONE_ANSWER;
        let named = inside.into_iter().take(most);
        let named = named.chain(outside.into_iter().take(most));
        let known = |address| {
            let mut known = place.known.iter().filter(|it| it.address == address);
            let known = known.next().copied();
            Known {
                good_at: now,
                ..known.unwrap_or_else(|| Known::new(address, now))
            }
        };
        let named: Vec<Known> = named.map(known).collect();
        if named.is_empty() {
            return false;
        }
        let is_first = place.known.is_empty();
        // One outside of the networks that is not named any more goes at once, unless it replies.
        let mut known = mem::take(&mut place.known);
        known.retain(|it| {
            let is_new_enough = now.saturating_sub(it.good_at) < limits::ADDRESS_KEPT;
            place.leads == Some(it.address) || (place.is_inside(it.address) && is_new_enough)
        });
        place.known = known;
        place.order(named);
        is_first
    }

    /// Those that a name may lead to, each of them once.
    fn fit(&self, addresses: &[SocketAddr]) -> Vec<SocketAddr> {
        let mut fit = Vec::new();
        for address in addresses {
            let ip = address.ip();
            let may_be = || may_be_named(ip, &self.ours, &self.local, Private::Refused);
            let is_new = !fit.contains(address);
            if ip.is_ipv4() && address.port() != 0 && is_new && may_be() {
                fit.push(*address);
            }
        }
        fit
    }

    /// Where a call on this line goes. The error says why it cannot go out.
    pub fn path(&self, line: &Trunk, lane: Lane) -> Result<Path, &'static str> {
        // One for help is worth a try without it.
        if line.lacks_password() && lane == Lane::Ordinary {
            return Err("its password is missing");
        }
        let socket = socket(line.our_port).ok_or("its port is not one for lines")?;
        let remote =
            self.best(line.id, lane)
                .ok_or_else(|| match self.best(line.id, Lane::Emergency) {
                    Some(_) => "its server is not in its networks, so only calls for help go there",
                    None => "it is not known where its server is",
                })?;
        Ok(Path::Udp { socket, remote })
    }

    /// The one whose turn it is. One that is not in the networks of the line gets no ordinary call,
    /// and one for help only while all others are silent. If all of them are, it is the one that
    /// was asked the longest ago.
    fn best(&self, line: TrunkId, lane: Lane) -> Option<SocketAddr> {
        let place = self.lines.get(&line)?;
        let may_have = |it: &Known| match lane {
            Lane::Ordinary => place.is_inside(it.address),
            Lane::Emergency => true,
        };
        let known = place.known.iter();
        let known = known.filter(|it| !self.is_ours(it) && may_have(it));
        let best = known.min_by_key(|it| {
            let is_outside = !place.is_inside(it.address);
            (it.silent, is_outside, place.leads != Some(it.address))
        });
        best.map(|it| it.address)
    }

    /// The addresses of this line that are not in its networks. From there come only replies, and
    /// what belongs to a call.
    pub fn outside(&self, line: TrunkId) -> Vec<IpAddr> {
        let Some(place) = self.lines.get(&line) else {
            return Vec::new();
        };
        let addresses = place.known.iter().map(|it| it.address);
        let outside = addresses.filter(|it| !place.is_inside(*it));
        let mut outside: Vec<IpAddr> = outside.map(|it| it.ip()).collect();
        outside.sort_unstable();
        outside.dedup();
        outside
    }

    /// Something came from there, so this address leads, unless another one does already. Whether
    /// it is one of this line.
    pub fn has_replied(&mut self, now: Duration, line: TrunkId, address: SocketAddr) -> bool {
        let Some(place) = self.lines.get_mut(&line) else {
            return false;
        };
        let is_inside = place.is_inside(address);
        let leads = place.leads.map(|leads| place.is_inside(leads));
        let mut known = place.known.iter_mut();
        let Some(known) = known.find(|it| it.address == address) else {
            return false;
        };
        known.replied = Some(now);
        known.good_at = now;
        known.silent = None;
        if leads.is_none_or(|leads_inside| is_inside && !leads_inside) {
            place.leads = Some(address);
        }
        true
    }

    /// The line is signed in there, so its calls go there as well. Another address may have had no
    /// time for us.
    pub fn takes_us(&mut self, line: TrunkId, address: SocketAddr) {
        if let Some(place) = self.lines.get_mut(&line)
            && place.known.iter().any(|it| it.address == address)
        {
            place.leads = Some(address);
        }
    }

    /// Whom to ask next in a round in which these were asked already, and whether it is in the
    /// networks of the line. Another one has its turn only once all of those are silent.
    pub fn to_ask(&self, line: TrunkId, asked: &[SocketAddr]) -> Option<(SocketAddr, bool)> {
        let place = self.lines.get(&line)?;
        let known = || place.known.iter().filter(|it| !self.is_ours(it));
        let mut inside = known().filter(|it| place.is_inside(it.address));
        let is_anybody_there = inside.any(|it| it.silent.is_none());
        let next = known().filter(|it| {
            let is_its_turn = place.is_inside(it.address) || !is_anybody_there;
            is_its_turn && !asked.contains(&it.address)
        });
        let next = next.min_by_key(|it| {
            let is_outside = !place.is_inside(it.address);
            (is_outside, place.leads != Some(it.address), it.silent)
        });
        next.map(|it| (it.address, place.is_inside(it.address)))
    }

    fn is_ours(&self, known: &Known) -> bool {
        self.ours.contains(&known.address.ip())
    }

    /// Nothing has come from there for so long that the next address has its turn.
    pub fn is_silent(&mut self, now: Duration, line: TrunkId, address: SocketAddr) {
        let Some(place) = self.lines.get_mut(&line) else {
            return;
        };
        let mut known = place.known.iter_mut();
        if let Some(known) = known.find(|it| it.address == address) {
            known.silent = Some(now);
            place.leads = place.leads.filter(|leads| *leads != address);
        }
    }

    /// What is worth keeping for a restart: of each line that has a name, the addresses in its
    /// networks.
    pub fn to_keep(&self) -> Vec<LineAt> {
        let keep = |(line, place): (&TrunkId, &Place)| {
            let addresses = place.known.iter().map(|it| it.address);
            let inside = addresses.filter(|it| place.is_inside(*it));
            let mut addresses: Vec<SocketAddr> = inside.collect();
            addresses.sort_by_key(|it| (place.leads != Some(*it), *it));
            (place.is_by_name() && !addresses.is_empty()).then(|| LineAt {
                line: *line,
                server: place.server.clone(),
                port: place.port,
                addresses,
            })
        };
        self.lines.iter().filter_map(keep).collect()
    }

    /// What was kept can be old or damaged, so each address is looked at again. An answer that has
    /// come since then knows better.
    pub fn restore(&mut self, now: Duration, kept: &LineAt) {
        let addresses = self.fit(&kept.addresses);
        let place = self.lines.get_mut(&kept.line);
        let place = place.filter(|it| it.is_by_name() && it.is_for(&kept.server, kept.port));
        let Some(place) = place else { return };
        for address in addresses {
            let is_known = place.known.iter().any(|it| it.address == address);
            if !is_known && place.is_inside(address) {
                place.known.push(Known::new(address, now));
            }
        }
        place.order(Vec::new());
    }
}

#[cfg(test)]
mod tests;
