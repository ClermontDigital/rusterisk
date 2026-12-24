use std::time::Duration;

use tokio::time::Instant;

/// Waits that double each time, up to a limit.
#[derive(Debug)]
pub struct Backoff {
    first: Duration,
    longest: Duration,
    next: Duration,
    /// When the wait ends that `next_try` has begun last.
    due: Option<Instant>,
}

impl Backoff {
    pub fn new(first: Duration, longest: Duration) -> Self {
        Self {
            first,
            longest,
            next: first,
            due: None,
        }
    }

    pub fn next_wait(&mut self) -> Duration {
        let wait = self.next.min(self.longest);
        self.next = wait * 2;
        wait
    }

    /// When to try again, after a try that began then has failed. If it began before the last wait
    /// was over, that wait goes on. So whoever tries early never puts off the next try.
    pub fn next_try(&mut self, began: Instant) -> Instant {
        if let Some(due) = self.due.filter(|due| began < *due) {
            return due;
        }
        let due = Instant::now() + self.next_wait();
        self.due = Some(due);
        due
    }

    pub fn reset(&mut self) {
        self.next = self.first;
        self.due = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_up_to_the_limit() {
        let ms = Duration::from_millis;
        let mut backoff = Backoff::new(ms(100), ms(350));
        assert_eq!(backoff.next_wait(), ms(100));
        assert_eq!(backoff.next_wait(), ms(200));
        assert_eq!(backoff.next_wait(), ms(350));
        assert_eq!(backoff.next_wait(), ms(350));
        backoff.reset();
        assert_eq!(backoff.next_wait(), ms(100));
    }

    #[test]
    fn a_try_before_its_time_does_not_put_off_the_next() {
        let minute = Duration::from_secs(60);
        let began = Instant::now();
        let mut backoff = Backoff::new(minute, 10 * minute);
        let first = backoff.next_try(began);
        for _ in 0..5 {
            assert_eq!(backoff.next_try(began), first);
        }
        let second = backoff.next_try(first);
        assert!(second >= began + 2 * minute);
        assert_eq!(backoff.next_try(first), second);
        backoff.reset();
        assert!(backoff.next_try(began) < second);
    }
}
