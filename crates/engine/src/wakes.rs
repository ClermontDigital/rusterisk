//! What the exchange tells the server at once: whose apps a push has to wake for a call, and when
//! that ringing is over.
//!
//! Nothing of it is kept. A server that was away has nobody to wake any more, so whatever waits
//! is forgotten when the server goes, and when one comes.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use link::Event;
use tokio::sync::Notify;

/// So many can wait for the thread that talks to the server, which takes them as fast as the
/// server reads. A call has two for each person whose app it wakes.
pub const ROOM: usize = 256;

#[derive(Default)]
struct Waiting {
    events: VecDeque<Event>,
    /// How many found no room since somebody asked.
    lost: u64,
}

/// The exchange has a copy, and so does the thread that talks to the server.
#[derive(Clone, Default)]
pub struct Wakes {
    waiting: Arc<Mutex<Waiting>>,
    news: Arc<Notify>,
}

impl Wakes {
    fn open(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Never waits. Without room the server does not hear of this one: then an app rings only
    /// where it is, and late, and the server forgets a ringing by itself.
    pub fn add(&self, event: Event) {
        let mut waiting = self.open();
        if waiting.events.len() >= ROOM {
            waiting.lost = waiting.lost.saturating_add(1);
            return;
        }
        waiting.events.push_back(event);
        drop(waiting);
        self.news.notify_one();
    }

    /// The oldest that waits.
    pub fn next(&self) -> Option<Event> {
        self.open().events.pop_front()
    }

    /// Waits until there may be something for `next`.
    pub async fn news(&self) {
        self.news.notified().await;
    }

    /// How many found no room since the last time that this was asked.
    pub fn lost(&self) -> u64 {
        std::mem::take(&mut self.open().lost)
    }

    /// The server is gone, or one has come. What waited was for the one before, or for nobody.
    pub fn forget(&self) {
        *self.open() = Waiting::default();
    }
}

#[cfg(test)]
mod tests {
    use types::{CallId, ExtensionId};

    use super::*;

    fn ring(n: u8) -> Event {
        Event::Ring {
            call: CallId::parse(&format!("0b7e5f1c-3f5e-4c3f-9a51-6f0a1d2c3b{n:02x}")).unwrap(),
            extension: ExtensionId::parse(&"7".repeat(32)).unwrap(),
        }
    }

    #[test]
    fn they_leave_in_the_order_in_which_they_came() {
        let wakes = Wakes::default();
        let other = wakes.clone();
        wakes.add(ring(1));
        wakes.add(ring(2));
        assert_eq!(other.next(), Some(ring(1)));
        assert_eq!(other.next(), Some(ring(2)));
        assert_eq!(other.next(), None);
        assert_eq!(other.lost(), 0);
    }

    #[test]
    fn without_room_the_newest_is_lost_and_counted_once() {
        let wakes = Wakes::default();
        for _ in 0..ROOM {
            wakes.add(ring(1));
        }
        wakes.add(ring(2));
        wakes.add(ring(3));
        assert_eq!((wakes.lost(), wakes.lost()), (2, 0));
        assert_eq!(wakes.next(), Some(ring(1)));
        wakes.add(ring(4));
        assert_eq!(wakes.lost(), 0);
        let mut left = std::iter::from_fn(|| wakes.next());
        assert_eq!(left.by_ref().count(), ROOM);
    }

    #[test]
    fn what_waited_for_a_server_that_is_gone_is_forgotten() {
        let wakes = Wakes::default();
        for _ in 0..=ROOM {
            wakes.add(ring(1));
        }
        wakes.forget();
        assert_eq!((wakes.next(), wakes.lost()), (None, 0));
        wakes.add(ring(2));
        assert_eq!(wakes.next(), Some(ring(2)));
    }

    /// Whoever waits hears of one that came before it began to wait.
    #[tokio::test]
    async fn news_of_one_that_is_there_already_comes_at_once() {
        let wakes = Wakes::default();
        wakes.add(ring(1));
        tokio::time::timeout(std::time::Duration::from_secs(5), wakes.news())
            .await
            .unwrap();
    }
}
