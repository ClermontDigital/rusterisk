use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(60);

/// Addresses remembered at once. Bounded, because an attacker can have very many of them.
const MAX_ADDRESSES: usize = 10_000;

/// Allows each address a number of attempts a minute.
#[derive(Debug)]
pub struct RateLimit {
    per_minute: u32,
    seen: Mutex<HashMap<IpAddr, Window>>,
}

#[derive(Debug)]
struct Window {
    started: Instant,
    attempts: u32,
}

impl RateLimit {
    pub fn new(per_minute: u32) -> Self {
        Self {
            per_minute,
            seen: Mutex::default(),
        }
    }

    /// Counts an attempt. An error says how long to wait before the next.
    pub fn take(&self, address: IpAddr, now: Instant) -> Result<(), Duration> {
        let address = network(address);
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.len() >= MAX_ADDRESSES && !seen.contains_key(&address) {
            seen.retain(|_, window| now.duration_since(window.started) < WINDOW);
            if seen.len() >= MAX_ADDRESSES {
                return Err(WINDOW);
            }
        }
        let window = seen.entry(address).or_insert(Window {
            started: now,
            attempts: 0,
        });
        let age = now.duration_since(window.started);
        if age >= WINDOW {
            *window = Window {
                started: now,
                attempts: 0,
            };
        }
        if window.attempts >= self.per_minute {
            return Err(WINDOW.saturating_sub(age));
        }
        window.attempts += 1;
        Ok(())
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

    #[test]
    fn each_address_has_its_own_count_and_gets_it_back() {
        let limit = RateLimit::new(2);
        let start = Instant::now();
        assert!(limit.take(ip("192.0.2.1"), start).is_ok());
        assert!(limit.take(ip("::ffff:192.0.2.1"), start).is_ok());
        let later = start + Duration::from_secs(20);
        assert_eq!(
            limit.take(ip("192.0.2.1"), later),
            Err(Duration::from_secs(40))
        );
        assert!(limit.take(ip("192.0.2.2"), later).is_ok());
        assert!(limit.take(ip("192.0.2.1"), start + WINDOW).is_ok());
    }

    #[test]
    fn one_ipv6_network_is_one_address() {
        let limit = RateLimit::new(1);
        let now = Instant::now();
        assert!(limit.take(ip("2001:db8:0:1::1"), now).is_ok());
        assert!(limit.take(ip("2001:db8:0:1:ffff::2"), now).is_err());
        assert!(limit.take(ip("2001:db8:0:2::1"), now).is_ok());
    }

    #[test]
    fn memory_is_bounded() {
        let limit = RateLimit::new(1);
        let now = Instant::now();
        for n in 0..u32::try_from(MAX_ADDRESSES).unwrap() + 100 {
            let _ = limit.take(IpAddr::from(n.to_be_bytes()), now);
        }
        assert_eq!(limit.seen.lock().unwrap().len(), MAX_ADDRESSES);
        assert!(limit.take(ip("192.0.2.1"), now).is_err());
        assert!(limit.take(ip("192.0.2.1"), now + WINDOW).is_ok());
    }
}
