//! Where the packets of a phone really come from, which is also where ours have to go. A router can
//! change the port that the phone named.

use std::{net::SocketAddr, time::Duration};

/// A place is sure when a second is over since its first packet, and as many packets have come from
/// there as sound needs in a second. Many can come at once, and a few say little.
const SURE: (Duration, u8) = (Duration::from_secs(1), 50);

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
    /// it has our answer, so these packets are heard but do not say where it is.
    left: Option<SocketAddr>,
}

impl Way {
    /// Another round counts. The next packet shows again where the phone is, also when it names
    /// the same place as before, because a router may have changed the port since.
    pub fn begin(&mut self, named: Option<SocketAddr>) {
        let port = |place: SocketAddr| place.port();
        let has_moved = self.named.is_some() && self.named.map(port) != named.map(port);
        let left = self.found.or(self.named).filter(|_| has_moved);
        *self = Self {
            named,
            left,
            ..Self::default()
        };
    }

    /// `None` as long as nothing has come in this round.
    pub fn found(&self) -> Option<SocketAddr> {
        self.found
    }

    /// Whether a packet from there is one of the phone.
    ///
    /// The first one can be a stray, of an earlier call or of someone who wants to disturb. So a
    /// place that fits better to what the phone said takes over, but only until the first one is
    /// sure. Behind a router, the port that a phone named can belong to someone else, who could
    /// listen in like that at any time.
    pub fn takes(&mut self, now: Duration, from: SocketAddr) -> bool {
        match self.found {
            Some(found) if found == from => self.came = self.came.saturating_add(1),
            Some(found) if self.is_sure(now) || self.fit(from) <= self.fit(found) => return false,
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
