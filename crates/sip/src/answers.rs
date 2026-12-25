//! The answers to our challenges. Each is good for one request, also a wrong one.

use types::limits;

/// Which challenge somebody has answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    /// A later one has a higher number.
    pub challenge: u64,
    /// Goes up with each request that answers the same challenge.
    pub count: u32,
}

/// The challenges that somebody has answered, each with the highest count.
#[derive(Debug, Clone, Default)]
pub struct Used {
    answers: Vec<Answer>,
    /// This challenge and all before it are not remembered any more, so they are not accepted.
    forgotten: Option<u64>,
}

impl Used {
    /// Every count of a challenge is good for one request, and only upwards.
    pub fn take(&mut self, answer: Answer) -> bool {
        let Answer { challenge, count } = answer;
        if self.forgotten.is_some_and(|last| challenge <= last) {
            return false;
        }
        let mut known = self.answers.iter_mut();
        if let Some(known) = known.find(|known| known.challenge == challenge) {
            let is_new = count > known.count;
            known.count = known.count.max(count);
            return is_new;
        }
        if self.answers.len() < limits::CHALLENGES_PER_DEVICE {
            self.answers.push(answer);
            return true;
        }
        // The oldest one of all is forgotten, and that can be this one.
        let mut oldest = answer;
        let known = self.answers.iter_mut().min_by_key(|it| it.challenge);
        if let Some(known) = known.filter(|known| known.challenge < challenge) {
            oldest = std::mem::replace(known, answer);
        }
        self.forgotten = Some(oldest.challenge);
        true
    }

    /// How much memory it takes up, apart from itself.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.answers.capacity() * size_of::<Answer>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOST: u64 = limits::CHALLENGES_PER_DEVICE as u64;

    #[test]
    fn an_answer_is_good_once() {
        let mut used = Used::default();
        let mut take = |challenge, count| used.take(Answer { challenge, count });
        assert!(take(5, 1));
        assert!(!take(5, 1));
        assert!(take(5, 3));
        assert!(!take(5, 2));
        assert!(!take(5, 3));
        // From a phone that does not count.
        assert!(take(4, 0));
        assert!(!take(4, 0));
    }

    #[test]
    fn a_challenge_that_is_forgotten_counts_as_used() {
        let mut used = Used::default();
        let mut take = |challenge, count| used.take(Answer { challenge, count });
        for challenge in 10..10 + 2 * MOST {
            assert!(take(challenge, 1));
        }
        for challenge in 0..10 + MOST {
            assert!(!take(challenge, 9), "{challenge}");
        }
        for challenge in 10 + MOST..10 + 2 * MOST {
            assert!(!take(challenge, 1) && take(challenge, 2), "{challenge}");
        }
    }

    #[test]
    fn an_old_challenge_that_is_answered_late() {
        let mut used = Used::default();
        let mut take = |challenge, count| used.take(Answer { challenge, count });
        assert!((10..10 + MOST).all(|challenge| take(challenge, 1)));
        assert!(take(6, 1));
        assert!(!take(6, 2), "it was the oldest of nine");
        // It takes the place of none.
        assert!((10..10 + MOST).all(|challenge| take(challenge, 2)));
        let bytes = limits::CHALLENGES_PER_DEVICE * size_of::<Answer>();
        assert_eq!(used.bytes(), bytes);
    }
}
