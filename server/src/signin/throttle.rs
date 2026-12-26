//! Slows down whoever keeps trying wrong passwords or codes. Nobody is ever locked out: the wait
//! grows to a minute and no further.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    api::limit::network,
    types::{AccountName, SecretHash},
};

/// Wrong attempts that cost nothing, because everyone mistypes.
const FREE: u32 = 3;
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// After this long without an attempt, the count starts again.
const FORGET_AFTER: Duration = Duration::from_secs(15 * 60);
/// Remembered at once. When it is full, the one that has been quiet the longest is dropped. To
/// refuse new ones instead would let a flood keep everyone out.
const MAX_KEYS: usize = 20_000;

/// Who is slowed down.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    /// Everyone at this address who uses a browser that is not known.
    Address(IpAddr),
    /// The same for this name, whether an account has it or not.
    Name(AccountName),
    /// One browser that someone has signed in with before. It has only this count, so that
    /// strangers cannot keep the owner of an account waiting.
    Browser(String),
}

impl Key {
    pub fn address(address: IpAddr) -> Self {
        Self::Address(network(address))
    }

    pub fn browser(browser: &SecretHash) -> Self {
        Self::Browser(browser.to_hex())
    }
}

#[derive(Debug)]
struct Count {
    /// Another one for each time that a count begins.
    id: u64,
    wrong: u32,
    last: Instant,
}

impl Count {
    fn wait(&self, now: Instant) -> Duration {
        let Some(doublings) = self.wrong.checked_sub(FREE) else {
            return Duration::ZERO;
        };
        let wait = Duration::from_secs(1 << doublings.min(6)).min(LONGEST_WAIT);
        wait.saturating_sub(now.duration_since(self.last))
    }

    fn is_forgotten(&self, now: Instant) -> bool {
        now.duration_since(self.last) >= FORGET_AFTER
    }
}

#[derive(Debug, Default)]
pub struct Throttle {
    counts: Mutex<HashMap<Key, Count>>,
    begun: AtomicU64,
}

/// An attempt that has been let through. It counts as wrong unless it is said to be right, so
/// that many at the same moment, or ones that are broken off, gain nothing.
#[derive(Debug)]
#[must_use]
pub struct Attempt<'a> {
    throttle: &'a Throttle,
    /// Each with the count that this one was added to.
    keys: Vec<(Key, u64)>,
}

impl Throttle {
    /// Lets an attempt through, or says how long to wait first. An attempt that comes too early
    /// is not counted, so it does not make the wait longer.
    pub fn attempt(&self, keys: Vec<Key>, now: Instant) -> Result<Attempt<'_>, Duration> {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let waits = keys.iter().filter_map(|key| counts.get(key));
        let wait = waits.map(|count| count.wait(now)).max().unwrap_or_default();
        if !wait.is_zero() {
            return Err(wait);
        }
        let add = |key: Key| {
            make_room(&mut counts, &key, now);
            let begin = || Count {
                id: self.begun.fetch_add(1, Ordering::Relaxed),
                wrong: 0,
                last: now,
            };
            let count = counts.entry(key.clone()).or_insert_with(begin);
            if count.is_forgotten(now) {
                *count = begin();
            }
            count.wrong = count.wrong.saturating_add(1);
            count.last = now;
            (key, count.id)
        };
        Ok(Attempt {
            throttle: self,
            keys: keys.into_iter().map(add).collect(),
        })
    }
}

impl Attempt<'_> {
    /// The count starts again.
    pub fn was_right(self) {
        let counts = self.throttle.counts.lock();
        let mut counts = counts.unwrap_or_else(PoisonError::into_inner);
        for (key, _) in &self.keys {
            counts.remove(key);
        }
    }

    /// As if it had never been. Others can have been right or wrong meanwhile, and that stays.
    pub fn take_back(self) {
        let counts = self.throttle.counts.lock();
        let mut counts = counts.unwrap_or_else(PoisonError::into_inner);
        for (key, id) in &self.keys {
            if let Some(count) = counts.get_mut(key).filter(|count| count.id == *id) {
                count.wrong = count.wrong.saturating_sub(1);
            }
        }
    }
}

fn make_room(counts: &mut HashMap<Key, Count>, key: &Key, now: Instant) {
    if counts.len() < MAX_KEYS || counts.contains_key(key) {
        return;
    }
    counts.retain(|_, count| !count.is_forgotten(now));
    if counts.len() >= MAX_KEYS {
        let oldest = counts.iter().min_by_key(|(_, count)| count.last);
        if let Some(oldest) = oldest.map(|(key, _)| key.clone()) {
            counts.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> Key {
        Key::Name(AccountName::parse(text).unwrap())
    }

    fn address(text: &str) -> Key {
        Key::address(text.parse().unwrap())
    }

    fn wrong(throttle: &Throttle, key: &Key, now: Instant) -> Result<(), Duration> {
        throttle.attempt(vec![key.clone()], now).map(|_| ())
    }

    #[test]
    fn the_wait_doubles_up_to_a_minute_and_never_becomes_a_lock() {
        let throttle = Throttle::default();
        let key = name("alice");
        let mut now = Instant::now();
        let mut waits = Vec::new();
        for _ in 0..14 {
            if let Err(wait) = wrong(&throttle, &key, now) {
                waits.push(wait.as_secs());
                // Asking again changes nothing.
                assert_eq!(wrong(&throttle, &key, now), Err(wait));
                now += wait;
                assert_eq!(wrong(&throttle, &key, now), Ok(()));
            }
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60, 60, 60, 60]);
    }

    #[test]
    fn a_name_an_address_and_a_known_browser_are_counted_apart() {
        let throttle = Throttle::default();
        let now = Instant::now();
        for _ in 0..FREE {
            let keys = vec![name("alice"), address("192.0.2.1")];
            assert!(throttle.attempt(keys, now).is_ok());
        }
        for keys in [
            vec![name("alice"), address("192.0.2.2")],
            vec![name("bob"), address("192.0.2.1")],
        ] {
            assert!(throttle.attempt(keys, now).is_err());
        }
        assert!(
            throttle
                .attempt(vec![name("bob"), address("192.0.2.2")], now)
                .is_ok()
        );
        let browser = Key::browser(&SecretHash::of("browser"));
        assert!(throttle.attempt(vec![browser], now).is_ok());
    }

    #[test]
    fn a_right_attempt_starts_the_count_again() {
        let throttle = Throttle::default();
        let now = Instant::now();
        for _ in 0..20 {
            let attempt = throttle.attempt(vec![name("alice")], now);
            attempt.unwrap().was_right();
        }
    }

    #[test]
    fn one_that_is_taken_back_leaves_what_others_have_counted() {
        let throttle = Throttle::default();
        let now = Instant::now();
        let key = name("alice");
        let attempt = || throttle.attempt(vec![key.clone(), address("192.0.2.1")], now);
        let count = || throttle.counts.lock().unwrap().get(&key).map(|c| c.wrong);
        // However often: it costs nothing, and clears nothing.
        wrong(&throttle, &key, now).unwrap();
        for _ in 0..10 {
            attempt().unwrap().take_back();
        }
        assert_eq!(count(), Some(1));
        // Somebody was wrong meanwhile.
        let mine = attempt().unwrap();
        wrong(&throttle, &key, now).unwrap();
        mine.take_back();
        assert_eq!(count(), Some(2));
        // Somebody was right, and then somebody was wrong.
        let mine = attempt().unwrap();
        // The count is full now, so the one that is right comes later.
        let later = now + Duration::from_secs(1);
        let right = throttle.attempt(vec![key.clone()], later);
        right.unwrap().was_right();
        wrong(&throttle, &key, later).unwrap();
        mine.take_back();
        assert_eq!(count(), Some(1));
        // The same after a count that was forgotten.
        let mine = throttle.attempt(vec![key.clone()], later).unwrap();
        wrong(&throttle, &key, later + FORGET_AFTER).unwrap();
        mine.take_back();
        assert_eq!(count(), Some(1));
    }

    #[test]
    fn attempts_at_the_same_moment_are_counted_before_they_are_answered() {
        let throttle = Throttle::default();
        let now = Instant::now();
        let attempts: Vec<_> = (0..10)
            .map(|_| throttle.attempt(vec![name("alice")], now))
            .collect();
        assert_eq!(attempts.iter().filter(|a| a.is_ok()).count(), 3);
    }

    #[test]
    fn a_quiet_quarter_of_an_hour_is_forgotten() {
        let throttle = Throttle::default();
        let now = Instant::now();
        for _ in 0..FREE {
            wrong(&throttle, &name("alice"), now).unwrap();
        }
        let later = now + FORGET_AFTER;
        for _ in 0..FREE {
            wrong(&throttle, &name("alice"), later).unwrap();
        }
        assert!(wrong(&throttle, &name("alice"), later).is_err());
    }

    #[test]
    fn a_flood_of_names_takes_bounded_memory_and_keeps_nobody_out() {
        let throttle = Throttle::default();
        let start = Instant::now();
        for n in 0..MAX_KEYS + 10 {
            let now = start + Duration::from_millis(u64::try_from(n).unwrap());
            wrong(&throttle, &name(&format!("n{n}")), now).unwrap();
        }
        assert_eq!(throttle.counts.lock().unwrap().len(), MAX_KEYS);
        assert!(!throttle.counts.lock().unwrap().contains_key(&name("n0")));
        assert!(throttle.counts.lock().unwrap().contains_key(&name("n10")));
    }
}
