//! How many mails may go out in an hour.

use std::{
    collections::VecDeque,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use crate::types::MailboxId;

const HOUR: Duration = Duration::from_secs(60 * 60);

pub struct Hourly {
    per_mailbox: usize,
    in_all: usize,
    /// The mails of the last hour, oldest first.
    sent: Mutex<VecDeque<(Instant, MailboxId)>>,
}

impl Hourly {
    pub fn new(per_mailbox: usize, in_all: usize) -> Self {
        Self {
            per_mailbox,
            in_all,
            sent: Mutex::default(),
        }
    }

    /// How many more may go out now for this mailbox.
    pub fn left(&self, mailbox: MailboxId, now: Instant) -> usize {
        let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
        while sent.front().is_some_and(|(then, _)| is_old(*then, now)) {
            sent.pop_front();
        }
        let of_mailbox = sent.iter().filter(|(_, of)| *of == mailbox).count();
        let left = self.per_mailbox.saturating_sub(of_mailbox);
        left.min(self.in_all.saturating_sub(sent.len()))
    }

    pub fn count(&self, mailbox: MailboxId, now: Instant) {
        let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
        sent.push_back((now, mailbox));
    }

    /// Takes back the last one that was counted for this mailbox, because it did not go out.
    pub fn give_back(&self, mailbox: MailboxId) {
        let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(last) = sent.iter().rposition(|(_, of)| *of == mailbox) {
            sent.remove(last);
        }
    }

    /// Counts one if there is one left. An error says how long to wait.
    pub fn take(&self, mailbox: MailboxId, now: Instant) -> Result<(), Duration> {
        if self.left(mailbox, now) > 0 {
            self.count(mailbox, now);
            return Ok(());
        }
        let sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
        let is_all = sent.len() >= self.in_all;
        let first = sent.iter().find(|(_, of)| is_all || *of == mailbox);
        let age = first.map(|(then, _)| now.duration_since(*then));
        Err(HOUR.saturating_sub(age.unwrap_or_default()))
    }
}

fn is_old(then: Instant, now: Instant) -> bool {
    now.duration_since(then) >= HOUR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_hour_is_counted_from_every_mail() {
        let limit = Hourly::new(2, 3);
        let [first, second, third] = [1, 2, 3].map(MailboxId);
        let start = Instant::now();
        let after = |minutes: u64| start + Duration::from_secs(minutes * 60);
        assert_eq!(limit.take(first, after(0)), Ok(()));
        assert_eq!(limit.take(first, after(10)), Ok(()));
        let wait = Duration::from_secs(40 * 60);
        assert_eq!(limit.take(first, after(20)), Err(wait));
        assert_eq!(limit.left(second, after(20)), 1);
        assert_eq!(limit.take(second, after(20)), Ok(()));
        // The site has had enough, whoever it is for.
        assert_eq!(limit.take(third, after(20)), Err(wait));
        assert_eq!(limit.left(third, after(59)), 0);
        assert_eq!(limit.left(third, after(60)), 1);
        assert_eq!(limit.left(first, after(60)), 1);
        assert_eq!(limit.left(first, after(80)), 2);
    }

    #[test]
    fn what_did_not_go_out_does_not_count() {
        let limit = Hourly::new(1, 2);
        let (first, second, now) = (MailboxId(1), MailboxId(2), Instant::now());
        for mailbox in [first, second] {
            limit.count(mailbox, now);
        }
        limit.give_back(first);
        assert_eq!((limit.left(first, now), limit.left(second, now)), (1, 0));
        // There is nothing more to give back.
        limit.give_back(first);
        assert_eq!(limit.left(second, now), 0);
    }
}
