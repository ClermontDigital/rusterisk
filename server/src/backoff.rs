use std::time::Duration;

/// Waits that double each time, up to a limit.
#[derive(Debug)]
pub struct Backoff {
    first: Duration,
    longest: Duration,
    next: Duration,
}

impl Backoff {
    pub fn new(first: Duration, longest: Duration) -> Self {
        Self {
            first,
            longest,
            next: first,
        }
    }

    pub fn next_wait(&mut self) -> Duration {
        let wait = self.next.min(self.longest);
        self.next = wait * 2;
        wait
    }

    pub fn reset(&mut self) {
        self.next = self.first;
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
}
