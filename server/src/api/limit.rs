use std::{
    collections::{HashMap, VecDeque},
    hash::Hash,
    net::{IpAddr, Ipv6Addr},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use crate::db::Refusal;

const WINDOW: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);

/// Addresses remembered at once. Bounded, because an attacker can have very many of them.
const MAX_ADDRESSES: usize = 10_000;

/// Allows each address a number of failures a minute. When there is no room for one more address, it
/// forgets the one that has been quiet the longest, so that nobody new has to wait for the others.
#[derive(Debug)]
pub struct RateLimit {
    per_minute: u32,
    seen: Mutex<HashMap<IpAddr, Window>>,
}

#[derive(Debug)]
struct Window {
    started: Instant,
    last: Instant,
    failures: u32,
}

impl Window {
    fn new(now: Instant) -> Self {
        Self {
            started: now,
            last: now,
            failures: 0,
        }
    }

    fn is_over(&self, now: Instant) -> bool {
        now.duration_since(self.started) >= WINDOW
    }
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
        let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        match seen.get(&network(address)) {
            Some(window) if !window.is_over(now) && window.failures >= self.per_minute => {
                Err(WINDOW - now.duration_since(window.started))
            }
            _ => Ok(()),
        }
    }

    pub fn count_failure(&self, address: IpAddr, now: Instant) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let address = network(address);
        if seen.len() >= MAX_ADDRESSES && !seen.contains_key(&address) {
            make_room(&mut seen, now);
        }
        let window = seen.entry(address).or_insert_with(|| Window::new(now));
        if window.is_over(now) {
            *window = Window::new(now);
        }
        window.failures += 1;
        window.last = now;
    }
}

fn make_room(seen: &mut HashMap<IpAddr, Window>, now: Instant) {
    seen.retain(|_, window| !window.is_over(now));
    if seen.len() >= MAX_ADDRESSES {
        let quiet = seen.iter().min_by_key(|(_, window)| window.last);
        if let Some(quiet) = quiet.map(|(address, _)| *address) {
            seen.remove(&quiet);
        }
    }
}

/// Allows each key something at most so many times in any minute, or in another time.
#[derive(Debug)]
pub struct Budget<K> {
    at_most: usize,
    within: Duration,
    taken: Mutex<HashMap<K, VecDeque<Instant>>>,
}

impl<K: Clone + Eq + Hash> Budget<K> {
    pub fn new(per_minute: usize) -> Self {
        Self::every(per_minute, WINDOW)
    }

    /// So many in any time of this length. It starts anew with the program.
    pub fn every(at_most: usize, within: Duration) -> Self {
        Self {
            at_most,
            within,
            taken: Mutex::default(),
        }
    }

    /// An error says how long to wait.
    pub fn take(&self, key: &K, now: Instant) -> Result<(), Duration> {
        let within = self.within;
        let is_old = |then: &Instant| now.duration_since(*then) >= within;
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        if !taken.contains_key(key) {
            // Someone new is the occasion to forget the others.
            taken.retain(|_, times| times.back().is_some_and(|last| !is_old(last)));
            if taken.len() >= MAX_ADDRESSES {
                return Err(within);
            }
        }
        let times = taken.entry(key.clone()).or_default();
        while times.front().is_some_and(is_old) {
            times.pop_front();
        }
        if times.len() >= self.at_most {
            let first = times.front().map(|first| now.duration_since(*first));
            return Err(within.saturating_sub(first.unwrap_or_default()));
        }
        times.push_back(now);
        Ok(())
    }
}

/// Remembers for a while what has been.
#[derive(Debug)]
pub struct Recent<K> {
    remember_for: Duration,
    seen: Mutex<HashMap<K, Instant>>,
}

impl<K: Eq + Hash> Recent<K> {
    pub fn new(remember_for: Duration) -> Self {
        Self {
            remember_for,
            seen: Mutex::default(),
        }
    }

    pub fn has(&self, key: &K, now: Instant) -> bool {
        let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.get(key)
            .is_some_and(|then| now.duration_since(*then) < self.remember_for)
    }

    /// When there is no room, it forgets this one rather than an earlier one.
    pub fn remember(&self, key: K, now: Instant) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.len() >= MAX_ADDRESSES {
            seen.retain(|_, then| now.duration_since(*then) < self.remember_for);
        }
        if seen.len() < MAX_ADDRESSES {
            seen.insert(key, now);
        }
    }
}

/// Allows each key a number of something at the same time.
#[derive(Debug)]
pub struct AtOnce<K: Eq + Hash> {
    per_key: usize,
    /// Only keys that have some, so it is never larger than the number of connections.
    now: Arc<Mutex<HashMap<K, usize>>>,
}

/// One of them, until this is dropped.
#[derive(Debug)]
pub struct Counted<K: Eq + Hash> {
    now: Arc<Mutex<HashMap<K, usize>>>,
    key: K,
}

impl<K: Clone + Eq + Hash> AtOnce<K> {
    pub fn new(per_key: usize) -> Self {
        Self {
            per_key,
            now: Arc::default(),
        }
    }

    /// `None` if the key has as many as it can have.
    pub fn one_more(&self, key: K) -> Option<Counted<K>> {
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        let count = now.get(&key).copied().unwrap_or_default();
        if count >= self.per_key {
            return None;
        }
        now.insert(key.clone(), count + 1);
        Some(Counted {
            now: self.now.clone(),
            key,
        })
    }
}

impl<K: Eq + Hash> Drop for Counted<K> {
    fn drop(&mut self) {
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = now.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                now.remove(&self.key);
            }
        }
    }
}

/// Decides which refusals go into the audit record. Each one is a write to the disk, so a flood of
/// them must not cause a flood of those.
#[derive(Debug)]
pub struct RefusalLimit {
    recorded: Mutex<HashMap<(Refusal, IpAddr), Instant>>,
    /// One for the serious ones, one for the others, and one for the secret of another system
    /// that came from outside its networks, which is serious and takes no room from the rest.
    together: Budget<(bool, bool)>,
}

impl RefusalLimit {
    pub fn new(per_minute: usize) -> Self {
        Self {
            recorded: Mutex::default(),
            together: Budget::new(per_minute),
        }
    }

    /// Says yes once in a while for the same refusal of the same address, until there are too many
    /// in all. Those that anyone can cause take no room from the serious ones.
    pub fn is_worth_recording(&self, refusal: Refusal, address: IpAddr, now: Instant) -> bool {
        let is_recent = |refusal: Refusal, then: Instant| {
            let quiet = match refusal {
                // People do not type tokens. A script or a removed phone tries again and again,
                // and would fill the record within a day.
                Refusal::AdminSignIn
                | Refusal::DeviceSignIn
                | Refusal::ConnectionSignIn
                | Refusal::ConnectionElsewhere => HOUR,
                // Each one counts for the warning that somebody else may know a password. The wait
                // for each name keeps them few.
                Refusal::SecondFactor => Duration::ZERO,
                _ => WINDOW,
            };
            now.duration_since(then) < quiet
        };
        let mut recorded = self.recorded.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (refusal, network(address));
        if let Some(then) = recorded.get(&key) {
            if is_recent(refusal, *then) {
                return false;
            }
        } else if recorded.len() >= MAX_ADDRESSES {
            recorded.retain(|(refusal, _), then| is_recent(*refusal, *then));
            if recorded.len() >= MAX_ADDRESSES {
                return false;
            }
        }
        let apart = (
            refusal.is_serious(),
            refusal == Refusal::ConnectionElsewhere,
        );
        let yes = self.together.take(&apart, now).is_ok();
        if yes {
            recorded.insert(key, now);
        }
        yes
    }
}

/// Lets so many lines a minute into the log, and counts the others.
#[derive(Debug)]
pub struct LogLimit {
    lines: Budget<()>,
    left_out: AtomicU64,
}

impl LogLimit {
    pub fn new(per_minute: usize) -> Self {
        Self {
            lines: Budget::new(per_minute),
            left_out: AtomicU64::new(0),
        }
    }

    /// With the line comes how many were left out before it, if any were. `None`: leave this one
    /// out as well.
    pub fn line(&self, now: Instant) -> Option<Option<u64>> {
        if self.lines.take(&(), now).is_err() {
            self.left_out.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let left_out = self.left_out.swap(0, Ordering::Relaxed);
        Some((left_out > 0).then_some(left_out))
    }
}

/// One IPv6 customer usually has 2^64 addresses, so they count as one.
pub fn network(address: IpAddr) -> IpAddr {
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
    fn what_has_been_is_remembered_for_a_while() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let recent = Recent::new(Duration::from_secs(600));
        assert!(!recent.has(&"a", start));
        recent.remember("a", start);
        assert!(recent.has(&"a", after(599)));
        assert!(!recent.has(&"b", after(599)));
        assert!(!recent.has(&"a", after(600)));
    }

    #[test]
    fn what_has_been_has_a_limit() {
        let start = Instant::now();
        let recent = Recent::new(WINDOW);
        for n in 0..=MAX_ADDRESSES {
            recent.remember(n, start);
        }
        assert!(recent.has(&0, start));
        assert!(!recent.has(&MAX_ADDRESSES, start));
        // Later there is room again.
        recent.remember(MAX_ADDRESSES, start + WINDOW);
        assert!(recent.has(&MAX_ADDRESSES, start + WINDOW));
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
    fn a_budget_holds_in_every_minute() {
        let budget = Budget::new(3);
        let start = Instant::now();
        let take = |key, seconds| budget.take(&key, start + Duration::from_secs(seconds));
        for seconds in [0, 50, 59] {
            assert_eq!(take("a", seconds), Ok(()));
        }
        // A count that starts again every minute would allow three more here.
        assert_eq!(take("a", 59), Err(Duration::from_secs(1)));
        assert_eq!(take("a", 60), Ok(()));
        assert_eq!(take("a", 61), Err(Duration::from_secs(49)));
        assert_eq!(take("b", 61), Ok(()));
        // Nothing is kept about those who have not been here for a minute.
        assert_eq!(take("c", 200), Ok(()));
        assert_eq!(budget.taken.lock().unwrap().len(), 1);
    }

    #[test]
    fn what_goes_on_at_once_is_counted_for_each_address() {
        let limit = AtOnce::new(2);
        let one_more = |address: &str| limit.one_more(network(ip(address)));
        let first = one_more("2001:db8:0:1::1").unwrap();
        let _second = one_more("2001:db8:0:1::2").unwrap();
        assert!(one_more("2001:db8:0:1::3").is_none(), "one network");
        let other = one_more("192.0.2.1").unwrap();
        drop(first);
        let _third = one_more("2001:db8:0:1::3").unwrap();
        assert!(one_more("2001:db8:0:1::1").is_none());
        drop(other);
        assert_eq!(
            limit.now.lock().unwrap().len(),
            1,
            "nothing is left of others"
        );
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
    fn the_log_says_how_much_was_left_out() {
        let limit = LogLimit::new(2);
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(limit.line(start), Some(None));
        assert_eq!(limit.line(after(30)), Some(None));
        for _ in 0..1_000 {
            assert_eq!(limit.line(after(59)), None);
        }
        assert_eq!(limit.line(after(60)), Some(Some(1_000)));
        assert_eq!(limit.line(after(90)), Some(None));
    }

    #[test]
    fn strangers_cannot_hide_a_serious_refusal() {
        let limit = RefusalLimit::new(3);
        let now = Instant::now();
        let record = |refusal, n: u8| {
            let address = IpAddr::from([192, 0, 2, n]);
            limit.is_worth_recording(refusal, address, now)
        };
        assert!((0..3).all(|n| record(Refusal::SignIn, n)));
        assert!(!record(Refusal::SignIn, 3));
        for n in 0..3 {
            let refusal = [Refusal::SecondFactor, Refusal::Confirm][usize::from(n % 2)];
            assert!(record(refusal, n));
        }
        assert!(!record(Refusal::Confirm, 4), "they have a limit too");
    }

    #[test]
    fn each_wrong_code_with_the_right_password_is_recorded() {
        let limit = RefusalLimit::new(60);
        let now = Instant::now();
        let record = |refusal| limit.is_worth_recording(refusal, ip("192.0.2.1"), now);
        assert!((0..60).all(|_| record(Refusal::SecondFactor)));
        assert!(record(Refusal::SignIn));
        assert!(!record(Refusal::SignIn));
    }

    /// Whoever has the secret of another system and many addresses takes no room from a wrong
    /// second factor or a wrong confirmation, and those take none from it.
    #[test]
    fn a_secret_from_elsewhere_hides_no_other_serious_refusal() {
        let limit = RefusalLimit::new(3);
        let now = Instant::now();
        let record = |refusal, n: u8| {
            let address = IpAddr::from([192, 0, 2, n]);
            limit.is_worth_recording(refusal, address, now)
        };
        assert!((0..3).all(|n| record(Refusal::ConnectionElsewhere, n)));
        assert!(!record(Refusal::ConnectionElsewhere, 3), "it has a limit");
        assert!((0..3).all(|n| record(Refusal::SecondFactor, n)));
        assert!(!record(Refusal::Confirm, 4));
        assert!(record(Refusal::SignIn, 0));
    }

    /// Otherwise one forgotten script would push out everything else in 17 hours.
    #[test]
    fn a_script_with_an_old_token_is_recorded_once_an_hour() {
        let limit = RefusalLimit::new(60);
        let start = Instant::now();
        for refusal in [Refusal::AdminSignIn, Refusal::DeviceSignIn] {
            let recorded = (0..180).filter(|minutes| {
                let now = start + WINDOW * *minutes;
                limit.is_worth_recording(refusal, ip("192.0.2.1"), now)
            });
            assert_eq!(recorded.count(), 3, "{refusal:?}");
        }
    }

    #[test]
    fn refusals_from_too_many_addresses_are_left_out_until_there_is_room() {
        let limit = RefusalLimit::new(usize::MAX);
        let now = Instant::now();
        for n in 0..u32::try_from(MAX_ADDRESSES).unwrap() {
            assert!(limit.is_worth_recording(Refusal::Pair, n.to_be_bytes().into(), now));
        }
        assert!(!limit.is_worth_recording(Refusal::Pair, ip("192.0.2.1"), now));
        assert!(limit.is_worth_recording(Refusal::Pair, ip("192.0.2.1"), now + WINDOW));
        assert_eq!(limit.recorded.lock().unwrap().len(), 1);
    }

    #[test]
    fn many_addresses_take_bounded_memory_and_keep_nobody_out() {
        let limit = RateLimit::new(2);
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let address = |n: u32| IpAddr::from(n.to_be_bytes());
        let many = u32::try_from(MAX_ADDRESSES).unwrap();
        for n in 0..many {
            limit.count_failure(address(n), start + Duration::from_millis(n.into()));
        }
        limit.count_failure(address(0), after(20));
        for n in many..many + 10 {
            assert_eq!(limit.check(address(n), after(30)), Ok(()));
            limit.count_failure(address(n), after(30));
        }
        // The ten that have been quiet the longest are forgotten, and nobody else.
        let is_known = |n| limit.seen.lock().unwrap().contains_key(&address(n));
        assert_eq!(limit.seen.lock().unwrap().len(), MAX_ADDRESSES);
        assert!((1..=10).all(|n| !is_known(n)));
        assert!([0, 11, many - 1, many, many + 9].into_iter().all(is_known));
        assert!(limit.check(address(0), after(30)).is_err());
        // Whoever is new has no more tries than the others.
        limit.count_failure(address(many), after(31));
        assert!(limit.check(address(many), after(31)).is_err());

        limit.count_failure(address(many + 10), after(120));
        assert_eq!(limit.seen.lock().unwrap().len(), 1);
    }
}
