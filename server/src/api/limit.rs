use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use crate::db::Refusal;

const WINDOW: Duration = Duration::from_secs(60);

/// Addresses remembered at once. Bounded, because an attacker can have very many of them.
const MAX_ADDRESSES: usize = 10_000;

/// Allows each address a number of failures a minute.
#[derive(Debug)]
pub struct RateLimit {
    per_minute: u32,
    seen: Mutex<HashMap<IpAddr, Window>>,
}

#[derive(Debug)]
struct Window {
    started: Instant,
    failures: u32,
}

impl RateLimit {
    pub fn new(per_minute: u32) -> Self {
        Self {
            per_minute,
            seen: Mutex::default(),
        }
    }

    /// Whether this address may try. An error says how long to wait first.
    ///
    /// Attempts at the same moment can all pass before the first has failed, so a few more than
    /// the limit get through. Holding them up instead would stop an office from pairing its
    /// phones together.
    pub fn check(&self, address: IpAddr, now: Instant) -> Result<(), Duration> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(window) = seen.get(&network(address)) {
            let age = now.duration_since(window.started);
            if age < WINDOW && window.failures >= self.per_minute {
                return Err(WINDOW - age);
            }
        } else if seen.len() >= MAX_ADDRESSES {
            // There is no room to remember a failure, so do not allow one.
            seen.retain(|_, window| now.duration_since(window.started) < WINDOW);
            if seen.len() >= MAX_ADDRESSES {
                return Err(WINDOW);
            }
        }
        Ok(())
    }

    pub fn count_failure(&self, address: IpAddr, now: Instant) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let address = network(address);
        if seen.len() >= MAX_ADDRESSES && !seen.contains_key(&address) {
            return;
        }
        let window = seen.entry(address).or_insert(Window {
            started: now,
            failures: 0,
        });
        if now.duration_since(window.started) >= WINDOW {
            *window = Window {
                started: now,
                failures: 0,
            };
        }
        window.failures += 1;
    }
}

/// Decides which refusals go into the audit record. Each one is a write to the disk, so a flood of
/// them must not cause a flood of those.
#[derive(Debug)]
pub struct RefusalLimit {
    admin_sign_in: RateLimit,
    device_sign_in: RateLimit,
    pair: RateLimit,
    together: RateLimit,
}

impl RefusalLimit {
    pub fn new(per_minute: u32) -> Self {
        Self {
            admin_sign_in: RateLimit::new(1),
            device_sign_in: RateLimit::new(1),
            pair: RateLimit::new(1),
            together: RateLimit::new(per_minute),
        }
    }

    /// Says yes once a minute for the same refusal of the same address, until there are too many
    /// in all.
    pub fn is_worth_recording(&self, refusal: Refusal, address: IpAddr, now: Instant) -> bool {
        const EVERYONE: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
        let same = match refusal {
            Refusal::AdminSignIn => &self.admin_sign_in,
            Refusal::DeviceSignIn => &self.device_sign_in,
            Refusal::Pair => &self.pair,
        };
        let yes = same.check(address, now).is_ok() && self.together.check(EVERYONE, now).is_ok();
        if yes {
            same.count_failure(address, now);
            self.together.count_failure(EVERYONE, now);
        }
        yes
    }
}

/// One IPv6 customer usually has 2^64 addresses, so they count as one.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(v6) => {
            let [a, b, c, d, ..] = v6.segments();
            Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0).into()
        }
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn fail(limit: &RateLimit, address: &str, now: Instant) {
        limit.check(ip(address), now).unwrap();
        limit.count_failure(ip(address), now);
    }

    #[test]
    fn each_address_has_its_own_count_and_gets_it_back() {
        let limit = RateLimit::new(2);
        let start = Instant::now();
        fail(&limit, "192.0.2.1", start);
        fail(&limit, "::ffff:192.0.2.1", start);
        let later = start + Duration::from_secs(20);
        assert_eq!(
            limit.check(ip("192.0.2.1"), later),
            Err(Duration::from_secs(40))
        );
        assert!(limit.check(ip("192.0.2.2"), later).is_ok());
        for _ in 0..2 {
            fail(&limit, "192.0.2.1", start + WINDOW);
        }
        assert!(limit.check(ip("192.0.2.1"), start + WINDOW).is_err());
    }

    #[test]
    fn attempts_that_do_not_fail_are_free() {
        let limit = RateLimit::new(1);
        for _ in 0..100 {
            assert!(limit.check(ip("192.0.2.1"), Instant::now()).is_ok());
        }
    }

    #[test]
    fn one_ipv6_network_is_one_address() {
        let limit = RateLimit::new(1);
        let now = Instant::now();
        fail(&limit, "2001:db8:0:1::1", now);
        assert!(limit.check(ip("2001:db8:0:1:ffff::2"), now).is_err());
        assert!(limit.check(ip("2001:db8:0:2::1"), now).is_ok());
    }

    #[test]
    fn a_flood_of_refusals_is_recorded_as_a_few() {
        let limit = RefusalLimit::new(3);
        let now = Instant::now();
        let record = |refusal, address, now| limit.is_worth_recording(refusal, ip(address), now);
        assert!(record(Refusal::Pair, "192.0.2.1", now));
        assert!(!record(Refusal::Pair, "192.0.2.1", now));
        // Something else from the same address is news.
        assert!(record(Refusal::AdminSignIn, "192.0.2.1", now));
        assert!(record(Refusal::Pair, "192.0.2.2", now));
        // That was enough for all addresses together.
        assert!(!record(Refusal::Pair, "192.0.2.3", now));
        assert!(record(Refusal::Pair, "192.0.2.1", now + WINDOW));
    }

    #[test]
    fn memory_is_bounded() {
        let limit = RateLimit::new(1);
        let now = Instant::now();
        for n in 0..u32::try_from(MAX_ADDRESSES).unwrap() + 100 {
            limit.count_failure(IpAddr::from(n.to_be_bytes()), now);
        }
        assert_eq!(limit.seen.lock().unwrap().len(), MAX_ADDRESSES);
        assert!(limit.check(ip("192.0.2.1"), now).is_err());
        assert!(limit.check(ip("192.0.2.1"), now + WINDOW).is_ok());
    }
}
