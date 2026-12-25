//! What a page shows in place of a password: a ticket that its own server has asked ours for.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use types::{
    DeviceId, KeyHash,
    limits::{TICKET_TIME, TICKETS, TICKETS_PER_DEVICE},
};

/// Why the server cannot have one more.
pub const TOO_MANY: &str =
    "There are too many tickets that nobody has used. Try again in a minute.";

/// The tickets that are good now. Only their hashes are here, and only in memory. So whoever reads
/// the disk or the memory of this engine cannot come in with one.
#[derive(Debug, Clone, Default)]
pub struct Tickets(Arc<Mutex<Book>>);

/// Of each page, the oldest one first.
type Book = BTreeMap<DeviceId, VecDeque<Ticket>>;

#[derive(Debug)]
struct Ticket {
    hash: KeyHash,
    /// Counted from the start.
    until: Duration,
}

impl Tickets {
    /// One more of the same page pushes out its oldest one. A page asks for one each time that it
    /// connects, and what it has not used by then it does not need any more.
    pub fn add(&self, now: Duration, device: DeviceId, hash: KeyHash) -> Result<(), &'static str> {
        let mut book = self.open(now);
        let all: usize = book.values().map(VecDeque::len).sum();
        let own = book.get(&device).map_or(0, VecDeque::len);
        if own < TICKETS_PER_DEVICE && all >= TICKETS {
            return Err(TOO_MANY);
        }
        let own = book.entry(device).or_default();
        // The same one twice would be good twice.
        own.retain(|ticket| ticket.hash != hash);
        if own.len() >= TICKETS_PER_DEVICE {
            own.pop_front();
        }
        let until = now.saturating_add(TICKET_TIME);
        own.push_back(Ticket { hash, until });
        Ok(())
    }

    /// Whose ticket this is. It is used up by that.
    pub fn take(&self, now: Duration, hash: KeyHash) -> Option<DeviceId> {
        let mut book = self.open(now);
        book.iter_mut().find_map(|(device, own)| {
            let place = own.iter().position(|ticket| ticket.hash == hash)?;
            own.remove(place)?;
            Some(device.clone())
        })
    }

    /// Without those whose time is over.
    fn open(&self, now: Duration) -> MutexGuard<'_, Book> {
        let mut book = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for own in book.values_mut() {
            own.retain(|ticket| ticket.until > now);
        }
        book.retain(|_, own| !own.is_empty());
        book
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: Duration = Duration::from_secs(1000);

    fn page(n: usize) -> DeviceId {
        DeviceId::parse(&format!("d{n:016x}")).unwrap()
    }

    fn hash(n: usize) -> KeyHash {
        KeyHash::of(&n.to_string())
    }

    #[test]
    fn a_ticket_is_good_once_and_for_a_minute() {
        let tickets = Tickets::default();
        tickets.add(T0, page(1), hash(1)).unwrap();
        tickets.add(T0, page(2), hash(2)).unwrap();
        assert_eq!(tickets.take(T0, hash(3)), None);
        assert_eq!(tickets.take(T0, hash(2)), Some(page(2)));
        assert_eq!(tickets.take(T0, hash(2)), None);
        let last = T0 + TICKET_TIME - Duration::from_millis(1);
        assert_eq!(tickets.take(last, hash(1)), Some(page(1)));
        tickets.add(T0, page(1), hash(1)).unwrap();
        assert_eq!(tickets.take(T0 + TICKET_TIME, hash(1)), None);
        // The server asks again if it has heard no answer.
        for _ in 0..2 {
            tickets.add(T0, page(1), hash(1)).unwrap();
        }
        assert_eq!(tickets.take(T0, hash(1)), Some(page(1)));
        assert_eq!(tickets.take(T0, hash(1)), None);
    }

    #[test]
    fn one_more_of_a_page_pushes_out_its_oldest() {
        let tickets = Tickets::default();
        tickets.add(T0, page(9), hash(0)).unwrap();
        for n in 1..=TICKETS_PER_DEVICE + 1 {
            tickets.add(T0, page(1), hash(n)).unwrap();
        }
        assert_eq!(tickets.take(T0, hash(1)), None);
        for n in 2..=TICKETS_PER_DEVICE + 1 {
            assert_eq!(tickets.take(T0, hash(n)), Some(page(1)), "{n}");
        }
        assert_eq!(tickets.take(T0, hash(0)), Some(page(9)));
    }

    #[test]
    fn there_are_never_more_than_a_fixed_number() {
        let tickets = Tickets::default();
        for n in 0..TICKETS {
            let page = page(n / TICKETS_PER_DEVICE);
            tickets.add(T0, page, hash(n)).unwrap();
        }
        let other = page(TICKETS);
        let later = T0 + TICKET_TIME;
        let again = tickets.add(T0, other.clone(), hash(TICKETS));
        assert_eq!(again, Err(TOO_MANY));
        // Whoever has some already takes no room from anybody.
        tickets.add(T0, page(0), hash(TICKETS)).unwrap();
        assert_eq!(tickets.take(T0, hash(0)), None);
        // One that is used makes room, and so does the time.
        assert_eq!(tickets.take(T0, hash(TICKETS)), Some(page(0)));
        tickets.add(T0, other.clone(), hash(TICKETS)).unwrap();
        assert_eq!(tickets.add(T0, page(TICKETS + 1), hash(1)), Err(TOO_MANY));
        tickets.add(later, page(TICKETS + 1), hash(1)).unwrap();
        assert_eq!(tickets.0.lock().unwrap().len(), 1);
    }
}
