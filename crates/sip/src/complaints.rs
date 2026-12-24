//! Phones that do something wrong again and again must not fill the log, or nothing else would be
//! left in it.

use std::time::Duration;

const COMPLAIN_EVERY: Duration = Duration::from_secs(10);

/// For one kind of mistake, whoever makes it.
#[derive(Debug, Default)]
pub struct Complaints {
    last: Option<Duration>,
    unsaid: u64,
}

impl Complaints {
    /// Counts one more. If it is time to say it, gives how many were not said since the last time.
    pub fn add(&mut self, now: Duration) -> Option<u64> {
        let is_early = |last: Duration| now.saturating_sub(last) < COMPLAIN_EVERY;
        if self.last.is_some_and(is_early) {
            self.unsaid = self.unsaid.saturating_add(1);
            return None;
        }
        self.last = Some(now);
        Some(std::mem::take(&mut self.unsaid))
    }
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
    fn text_from_outside_is_short_and_plain() {
        assert_eq!(clean("a b\r\n\u{1b}[31mé", 40), "a?b???[31m?");
        assert_eq!(clean("é€123", 3), "??1");
        assert_eq!(clean("", 3), "");
    }
}
