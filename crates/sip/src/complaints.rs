//! Phones that do something wrong again and again must not fill the log, or nothing else would be
//! left in it.

use std::{collections::BTreeSet, mem, net::IpAddr, time::Duration};

const COMPLAIN_EVERY: Duration = Duration::from_secs(10);
const COUNT_STRANGERS_FOR: Duration = Duration::from_secs(60 * 60);
/// More of them say no more than that the internet is there.
const MOST_ADDRESSES: usize = 100;

/// For one kind of mistake, whoever makes it.
#[derive(Debug)]
pub struct Complaints {
    every: Duration,
    last: Option<Duration>,
    unsaid: u64,
}

impl Default for Complaints {
    fn default() -> Self {
        Self::every(COMPLAIN_EVERY)
    }
}

impl Complaints {
    pub fn every(every: Duration) -> Self {
        Self {
            every,
            last: None,
            unsaid: 0,
        }
    }

    /// Counts one more. If it is time to say it, gives how many were not said since the last time.
    pub fn add(&mut self, now: Duration) -> Option<u64> {
        let is_early = |last: Duration| now.saturating_sub(last) < self.every;
        if self.last.is_some_and(is_early) {
            self.unsaid = self.unsaid.saturating_add(1);
            return None;
        }
        self.last = Some(now);
        Some(mem::take(&mut self.unsaid))
    }
}

/// Packets from networks where no phone may be. On a machine that the internet reaches they never
/// stop, so the log only says how many there are.
#[derive(Debug)]
pub struct Strangers {
    complaints: Complaints,
    addresses: BTreeSet<IpAddr>,
}

impl Default for Strangers {
    fn default() -> Self {
        Self {
            complaints: Complaints::every(COUNT_STRANGERS_FOR),
            addresses: BTreeSet::new(),
        }
    }
}

impl Strangers {
    /// Counts one more. If it is time to say it, gives how many there were since the last time, and
    /// from how many addresses.
    pub fn add(&mut self, now: Duration, address: IpAddr) -> Option<(u64, String)> {
        if self.addresses.len() < MOST_ADDRESSES {
            self.addresses.insert(address);
        }
        let packets = self.complaints.add(now)?.saturating_add(1);
        let addresses = mem::take(&mut self.addresses).len();
        let more = match addresses < MOST_ADDRESSES {
            true => "",
            false => " or more",
        };
        Some((packets, format!("{addresses}{more}")))
    }
}

/// What the log may say of the name of a phone. That is half a secret, so no line has all of it,
/// whether or not the site has such a phone.
pub fn short(name: &str) -> String {
    format!("{}...", clean(name, 4))
}

/// The beginning of a text from outside, without anything that could pass for another line.
pub fn clean(text: &str, most: usize) -> String {
    let safe = |c: char| if c.is_ascii_graphic() { c } else { '?' };
    text.chars().take(most).map(safe).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_how_many_it_has_not_said() {
        let mut complaints = Complaints::default();
        let mut add = |seconds| complaints.add(Duration::from_secs(seconds));
        assert_eq!(add(5), Some(0));
        assert_eq!([add(5), add(14)], [None, None]);
        assert_eq!(add(15), Some(2));
        assert_eq!(add(24), None);
        assert_eq!(add(60), Some(1));
        assert_eq!(add(70), Some(0));
    }

    #[test]
    fn strangers_are_counted() {
        let mut strangers = Strangers::default();
        let mut add = |seconds, from: u8| {
            let said = strangers.add(Duration::from_secs(seconds), [203, 0, 113, from].into());
            said.map(|(packets, addresses)| format!("{packets} from {addresses}"))
        };
        assert_eq!(add(5, 1).as_deref(), Some("1 from 1"));
        for from in [1, 2, 2, 3] {
            assert_eq!(add(3604, from), None);
        }
        assert_eq!(add(3605, 1).as_deref(), Some("5 from 3"));
        for n in 0..1000 {
            assert_eq!(add(3606, (n % 200) as u8), None);
        }
        assert_eq!(add(9000, 1).as_deref(), Some("1001 from 100 or more"));
        assert_eq!(add(20_000, 1).as_deref(), Some("1 from 1"));
    }

    #[test]
    fn text_from_outside_is_short_and_plain() {
        assert_eq!(clean("a b\r\n\u{1b}[31mé", 40), "a?b???[31m?");
        assert_eq!(clean("é€123", 3), "??1");
        assert_eq!(clean("", 3), "");
    }
}
