//! Where the packets of a phone or a line may come from, and where they really do, which is also
//! where ours have to go. A router can change the port that a phone named.

use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use sealed::{Door, Words};
use types::{Net, Private, Unusable, may_be_named};

use crate::sdp::Theirs;

/// A place is sure when a second is over since its first packet, and as many packets have come from
/// there as sound needs in a second. Many can come at once, and a few say little.
const SURE: (Duration, u8) = (Duration::from_secs(1), 50);

/// Who is at the other end of a leg, and which addresses count for it.
#[derive(Debug)]
pub enum Peer {
    Desk {
        signed_in_from: IpAddr,
        /// Where else a phone may be, if it says so.
        local: Arc<[Net]>,
    },
    Line {
        /// By the site. Too much can be in it, such as a whole office.
        networks: Vec<Net>,
        /// In a call to 000, the address that the line names counts as well, because it must not
        /// stay silent only because `networks` is not complete.
        is_emergency: bool,
        /// The addresses of this machine. Never one of these, also if it is in `networks`.
        ours: Arc<[IpAddr]>,
        /// Where phones are. A line can be there only if that is in `networks`.
        local: Arc<[Net]>,
    },
    /// An app or a browser. What it names does not count at all: it shows where it is.
    App {
        door: Box<Door>,
        /// Another address of ours beside the first one. An app is told both.
        also: Option<IpAddr>,
    },
}

impl Peer {
    /// Where it is by what it has said. Anyone can write anything there, so not each address
    /// counts.
    pub fn named(&self, address: Option<IpAddr>) -> Option<IpAddr> {
        match self {
            Self::Desk {
                signed_in_from,
                local,
            } => {
                let address = address.filter(|ip| is_in(local, *ip));
                Some(address.unwrap_or(*signed_in_from))
            }
            Self::Line {
                is_emergency,
                ours,
                local,
                ..
            } => address.filter(|ip| {
                let may_be = || may_be_named(*ip, ours, local, Private::Refused);
                self.is_listed(*ip) || *is_emergency && may_be()
            }),
            Self::App { .. } => None,
        }
    }

    /// Whether somebody has written down that it can be there. For a phone nobody has to.
    ///
    /// A line can be in a private network, such as an adapter in the office or a provider with a
    /// connection of its own to us. But nothing in the list makes it one of our own addresses, or
    /// one that no other machine has.
    pub fn is_listed(&self, address: IpAddr) -> bool {
        match self {
            Self::Desk { .. } | Self::App { .. } => true,
            Self::Line { networks, .. } => is_in(networks, address) && self.can_be_listed(address),
        }
    }

    /// Whether it would help to write it down.
    fn can_be_listed(&self, address: IpAddr) -> bool {
        match self {
            Self::Desk { .. } | Self::App { .. } => true,
            Self::Line { ours, .. } => may_be_named(address, ours, &[], Private::Listed),
        }
    }

    /// What an app says about itself in its SDP. `fresh` are words of ours, in case that it looks
    /// for the way anew.
    pub fn is_told(&mut self, theirs: &Theirs, fresh: Option<Words>) {
        if let (Self::App { door, .. }, Some(sealed)) = (self, &theirs.sealed) {
            if let Some(fresh) = fresh.filter(|_| door.is_restart(&sealed.words)) {
                door.restart(fresh);
            }
            door.knows(sealed.words.clone(), sealed.print);
        }
    }

    /// This machine has other addresses now.
    pub fn is_not_at(&mut self, addresses: &Arc<[IpAddr]>) {
        if let Self::Line { ours, .. } = self {
            *ours = Arc::clone(addresses);
        }
    }

    /// Whether this can stand in an SDP as its address, and what is wrong with it if not. A phone
    /// can write anything.
    ///
    /// With 0.0.0.0 a line puts the call on hold, so it has to be up. In a call to 000 it can also
    /// be any other address that does not count, if we know where the line is all the same.
    pub fn may_say(
        &self,
        address: Option<IpAddr>,
        is_up: bool,
        is_found: bool,
    ) -> Result<(), Unusable> {
        let Self::Line { is_emergency, .. } = self else {
            return Ok(());
        };
        let is_hold = address.is_some_and(|address| address.is_unspecified());
        let is_good = match is_hold {
            true => is_up,
            false => self.named(address).is_some() || *is_emergency && is_found,
        };
        if is_good {
            return Ok(());
        }
        let unlisted = address.filter(|address| self.can_be_listed(*address));
        Err(unlisted.map_or(Unusable::Malformed, Unusable::Unlisted))
    }

    /// Where its sound goes as long as none has come from it. `named` is what `named` has given.
    pub fn at_first(&self, named: Option<IpAddr>) -> Option<IpAddr> {
        match self {
            Self::Desk { signed_in_from, .. } => Some(*signed_in_from),
            Self::Line { .. } => named,
            Self::App { .. } => None,
        }
    }

    /// Whether its sound may come from there.
    pub fn may_be_at(&self, address: IpAddr, named: Option<IpAddr>) -> bool {
        let is_known = match self {
            Self::Desk { signed_in_from, .. } => *signed_in_from == address,
            Self::Line { .. } => self.is_listed(address),
            // The door has seen to that.
            Self::App { .. } => true,
        };
        is_known || named == Some(address)
    }
}

fn is_in(networks: &[Net], address: IpAddr) -> bool {
    networks.iter().any(|net| net.contains(address))
}

/// There is one for sound and one for reports.
#[derive(Debug, Default)]
pub struct Way {
    /// By the SDP.
    named: Option<SocketAddr>,
    /// Where the first packet of this round came from. It stays until the next round, so that
    /// nobody else at the address of the phone can take the sound away.
    found: Option<SocketAddr>,
    /// When the first packet came from there, and how many there were. That stops at the highest
    /// number.
    since: Duration,
    came: u8,
    /// Where they came from until the phone named another port. It goes on sending from there until
    /// it has our answer, so these packets are heard but do not say where it is. The same if the
    /// address that a line names does not count.
    left: Option<SocketAddr>,
    /// Nobody knows where a line is now, so ours still goes to where it was. That is never so for a
    /// phone, because it could have named a place from which nothing has ever come.
    is_lost: bool,
}

impl Way {
    /// Another round counts. The next packet shows again where the phone is, also when it names
    /// the same place as before, because a router may have changed the port since.
    ///
    /// Reports can be without a place although the address counts: there is no port behind the
    /// last one. Then they go nowhere until one has come, and nobody is lost.
    pub fn begin(&mut self, named: Option<SocketAddr>, is_lost: bool) {
        let port = |place: SocketAddr| place.port();
        let has_moved = self.named.is_some() && self.named.map(port) != named.map(port);
        let left = self.found().or(self.named);
        let left = left.filter(|_| has_moved || named.is_none());
        *self = Self {
            named,
            left,
            is_lost,
            ..Self::default()
        };
    }

    /// `None` as long as nothing has come in this round. But if nobody knows where a line is now,
    /// this is where it was before.
    pub fn found(&self) -> Option<SocketAddr> {
        self.found.or_else(|| self.before())
    }

    /// Where a line was before it named an address that does not count. `None` if its last one
    /// does.
    pub fn before(&self) -> Option<SocketAddr> {
        self.left.filter(|_| self.is_lost)
    }

    /// Whether a packet from there is one of the phone.
    ///
    /// The first one can be a stray, of an earlier call or of someone who wants to disturb. So a
    /// place that fits better to what the phone said takes over, but only until the first one is
    /// sure. Behind a router, the port that a phone named can belong to someone else, who could
    /// listen in like that at any time.
    ///
    /// No router is in front of a line, so there the place that it has named takes over at any
    /// time. Whoever forges a packet from there only brings our sound to where the line wants it.
    /// Otherwise a late stream of an older call could keep the line out.
    pub fn takes(&mut self, now: Duration, from: SocketAddr, is_line: bool) -> bool {
        let is_open = is_line && self.named == Some(from) || !self.is_sure(now);
        match self.found {
            Some(found) if found == from => self.came = self.came.saturating_add(1),
            Some(found) if !is_open || self.fit(from) <= self.fit(found) => return false,
            None if self.left == Some(from) && self.fit(from) == 0 => {}
            _ => {
                self.found = Some(from);
                (self.since, self.came) = (now, 1);
            }
        }
        true
    }

    fn is_sure(&self, now: Duration) -> bool {
        let (long, many) = SURE;
        now.saturating_sub(self.since) >= long && self.came >= many
    }

    /// The port counts for more than the address, because phones often have several of those.
    fn fit(&self, place: SocketAddr) -> u8 {
        self.named.map_or(0, |named| {
            u8::from(named.port() == place.port()) + u8::from(named == place)
        })
    }
}
