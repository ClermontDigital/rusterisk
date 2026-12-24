//! Who has a place.
//!
//! Before its handshake has ended, a connection is a stranger's, and there are few places for
//! those. A new one always gets a place: if none is free, the address that holds the most gives
//! one up. So a crowd from a few addresses cannot keep everybody else out, and each address has
//! only so many handshakes in store.
//!
//! After the handshake, the engine decides which desk phone stays, so the places there are a wall
//! that it does not reach. Pages have nobody behind them who decides, so there the address that
//! holds the most gives one up as well.

use std::{
    collections::{BTreeMap, HashMap},
    net::Ipv4Addr,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::task::AbortHandle;

use crate::limits;

/// What a connection and the table both know about it.
#[derive(Debug, Default)]
pub struct Mark {
    pushed_out: AtomicBool,
    /// When a byte last passed, in milliseconds since the table was made.
    passed: AtomicU64,
}

impl Mark {
    /// Whether its place was given to somebody else.
    pub fn pushed_out(&self) -> bool {
        self.pushed_out.load(Ordering::Relaxed)
    }

    /// A byte has passed.
    pub fn passes(&self, at: u64) {
        self.passed.store(at, Ordering::Relaxed);
    }
}

/// There is no place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooMany;

struct Held {
    address: Ipv4Addr,
    /// Whether its handshake has ended.
    finished: bool,
    mark: Arc<Mark>,
    /// Ends the connection. A test has none.
    task: Option<AbortHandle>,
}

/// The handshakes that one address has left.
struct Store {
    address: Ipv4Addr,
    /// In thousandths of a handshake.
    left: u64,
    /// Until when what came back is counted.
    counted: Instant,
    /// When it was last asked, as a number that grows.
    asked: u64,
}

/// One handshake, in thousandths.
const ONE: u64 = 1000;
const FULL: u64 = limits::STORE * ONE;
/// Microseconds until a thousandth of a handshake is back.
const EACH: u64 = 1_000_000 / (limits::STORE_BACK * ONE);

#[derive(Default)]
struct Table {
    /// The number of the next connection. A later one has a higher number.
    next: u64,
    held: BTreeMap<u64, Held>,
    unfinished: usize,
    finished: usize,
    stores: Vec<Store>,
    asked: u64,
}

impl Table {
    /// Takes one handshake out of the store of an address. `false` if it is empty.
    fn take(&mut self, address: Ipv4Addr, now: Instant) -> bool {
        self.asked += 1;
        let asked = self.asked;
        let known = self.stores.iter_mut().find(|s| s.address == address);
        let Some(store) = known else {
            let new = Store {
                address,
                left: FULL - ONE,
                counted: now,
                asked,
            };
            if self.stores.len() < limits::STORES {
                self.stores.push(new);
            } else if let Some(longest) = self.stores.iter_mut().min_by_key(|s| s.asked) {
                // Whoever has not come for the longest time is forgotten.
                *longest = new;
            }
            return true;
        };
        store.asked = asked;
        let since = now.saturating_duration_since(store.counted);
        let back = u64::try_from(since.as_micros()).unwrap_or(u64::MAX) / EACH;
        if store.left.saturating_add(back) >= FULL {
            store.left = FULL;
            store.counted = now;
        } else {
            store.left += back;
            // Not until now, so that the rest of a thousandth is not lost each time.
            store.counted += Duration::from_micros(back * EACH);
        }
        if store.left < ONE {
            return false;
        }
        store.left -= ONE;
        true
    }

    fn remove(&mut self, id: u64) -> Option<Held> {
        let held = self.held.remove(&id)?;
        let count = if held.finished {
            &mut self.finished
        } else {
            &mut self.unfinished
        };
        *count = count.saturating_sub(1);
        Some(held)
    }

    /// Takes the place away, and ends the connection.
    fn push_out(&mut self, id: u64) {
        if let Some(held) = self.remove(id) {
            held.mark.pushed_out.store(true, Ordering::Relaxed);
            if let Some(task) = held.task {
                task.abort();
            }
        }
    }

    /// Who gives up a place: of the address that holds the most, the oldest one before the end of
    /// the handshake, and after it the one on which nothing has passed for the longest time. If
    /// several addresses hold the most, it is the oldest or the most silent of all of them.
    fn who_goes(&self, finished: bool) -> Option<u64> {
        let mut holds: HashMap<Ipv4Addr, usize> = HashMap::new();
        for held in self.held.values() {
            if held.finished == finished {
                *holds.entry(held.address).or_default() += 1;
            }
        }
        let most = holds.values().copied().max()?;
        let mut of_those = self.held.iter().filter(|(_, held)| {
            held.finished == finished && holds.get(&held.address) == Some(&most)
        });
        if finished {
            of_those
                .min_by_key(|(id, held)| (held.mark.passed.load(Ordering::Relaxed), **id))
                .map(|(id, _)| *id)
        } else {
            // They stand in the order in which they came.
            of_those.next().map(|(id, _)| *id)
        }
    }
}

pub struct Places {
    table: Mutex<Table>,
    /// How many connections may have ended their handshake.
    places: usize,
    /// Whether one of them goes when another one comes and all places are taken.
    gives_way: bool,
    began: Instant,
}

impl Places {
    pub fn new(places: usize, gives_way: bool) -> Self {
        Self {
            table: Mutex::default(),
            places,
            gives_way,
            began: Instant::now(),
        }
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        // The table is whole after every step, also if somebody failed while holding it.
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The time for [`Mark::passes`] and [`Places::finish`].
    pub fn since(&self) -> u64 {
        u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// A place for a connection that has just come, and its number. There is none only if its
    /// address has used up its store of handshakes.
    pub fn enter(&self, address: Ipv4Addr, now: Instant) -> Result<(u64, Arc<Mark>), TooMany> {
        let mut table = self.table();
        if !table.take(address, now) {
            return Err(TooMany);
        }
        if table.unfinished >= limits::UNFINISHED
            && let Some(other) = table.who_goes(false)
        {
            table.push_out(other);
        }
        let id = table.next;
        table.next += 1;
        let mark = Arc::new(Mark::default());
        let held = Held {
            address,
            finished: false,
            mark: Arc::clone(&mark),
            task: None,
        };
        table.held.insert(id, held);
        table.unfinished += 1;
        Ok((id, mark))
    }

    /// Says how the connection can be ended when its place goes to somebody else.
    pub fn attach(&self, id: u64, task: AbortHandle) {
        match self.table().held.get_mut(&id) {
            Some(held) => held.task = Some(task),
            // It has lost its place already.
            None => task.abort(),
        }
    }

    /// The handshake has ended, at this time. There is no place behind it if the connection has
    /// lost its own already, or if all are taken and nobody gives way.
    pub fn finish(&self, id: u64, at: u64) -> Result<(), TooMany> {
        let mut table = self.table();
        if table.held.get(&id).is_none_or(|held| held.finished) {
            return Err(TooMany);
        }
        if table.finished >= self.places {
            if !self.gives_way {
                return Err(TooMany);
            }
            if let Some(other) = table.who_goes(true) {
                table.push_out(other);
            }
        }
        if let Some(held) = table.held.get_mut(&id) {
            held.finished = true;
            held.mark.passes(at);
            table.unfinished = table.unfinished.saturating_sub(1);
            table.finished += 1;
        }
        Ok(())
    }

    /// Gives the place back. Does nothing if it was taken away before.
    pub fn leave(&self, id: u64) {
        self.table().remove(id);
    }

    /// How many places are taken, before and after the end of the handshake.
    pub fn taken(&self) -> (usize, usize) {
        let table = self.table();
        (table.unfinished, table.finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
    const B: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 2);
    const C: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 3);

    fn other(number: u32) -> Ipv4Addr {
        Ipv4Addr::from(0xc633_6400 + number)
    }

    #[test]
    fn a_new_connection_always_gets_a_place() {
        let places = Places::new(450, false);
        let now = Instant::now();
        // Two addresses take every place. The first has more of them.
        let mut held = Vec::new();
        for number in 0..limits::UNFINISHED {
            let address = if number % 5 < 3 { A } else { B };
            held.push((address, places.enter(address, now).unwrap()));
        }
        assert_eq!(places.taken(), (limits::UNFINISHED, 0));
        assert!(held.iter().all(|(_, (_, mark))| !mark.pushed_out()));

        // Somebody else comes, and the oldest one of the first address goes.
        let (id, mark) = places.enter(C, now).unwrap();
        assert_eq!(places.taken(), (limits::UNFINISHED, 0));
        assert!(!mark.pushed_out());
        let gone: Vec<usize> = (0..held.len())
            .filter(|number| held[*number].1.1.pushed_out())
            .collect();
        assert_eq!(gone, [0]);
        assert_eq!(held[0].0, A);
        // Whoever was pushed out gives nothing back, and whoever leaves does.
        places.leave(held[0].1.0);
        assert_eq!(places.taken(), (limits::UNFINISHED, 0));
        places.leave(id);
        places.leave(id);
        assert_eq!(places.taken(), (limits::UNFINISHED - 1, 0));
    }

    #[test]
    fn of_addresses_that_hold_the_same_the_oldest_connection_goes() {
        let places = Places::new(450, false);
        let now = Instant::now();
        let mut held = Vec::new();
        for number in 0..u32::try_from(limits::UNFINISHED).unwrap() {
            held.push(places.enter(other(number), now).unwrap());
        }
        // The first one leaves, so the second one is the oldest.
        places.leave(held[0].0);
        places.enter(A, now).unwrap();
        assert!(held.iter().all(|(_, mark)| !mark.pushed_out()));
        places.enter(B, now).unwrap();
        let gone: Vec<usize> = (0..held.len())
            .filter(|number| held[*number].1.pushed_out())
            .collect();
        assert_eq!(gone, [1]);
        assert_eq!(places.taken(), (limits::UNFINISHED, 0));
    }

    #[test]
    fn one_address_has_so_many_handshakes_in_store() {
        let places = Places::new(450, false);
        let start = Instant::now();
        let enter = |address, after: u64| {
            let entered = places.enter(address, start + Duration::from_millis(after));
            entered.map(|(id, _)| places.leave(id))
        };
        for _ in 0..limits::STORE {
            assert_eq!(enter(A, 0), Ok(()));
        }
        assert_eq!(enter(A, 0), Err(TooMany));
        // Another address has a store of its own.
        assert_eq!(enter(B, 0), Ok(()));
        // One comes back every twentieth of a second, and parts of one add up.
        assert_eq!(enter(A, 49), Err(TooMany));
        assert_eq!(enter(A, 50), Ok(()));
        assert_eq!(enter(A, 80), Err(TooMany));
        assert_eq!(enter(A, 99), Err(TooMany));
        assert_eq!(enter(A, 100), Ok(()));
        // A clock that goes back gives nothing.
        assert_eq!(enter(A, 0), Err(TooMany));
        // After a second there are twenty, and never more than the store holds.
        for _ in 0..limits::STORE_BACK {
            assert_eq!(enter(A, 1100), Ok(()));
        }
        assert_eq!(enter(A, 1100), Err(TooMany));
        for _ in 0..limits::STORE {
            assert_eq!(enter(A, 1_000_000), Ok(()));
        }
        assert_eq!(enter(A, 1_000_000), Err(TooMany));
    }

    #[test]
    fn the_stores_are_counted_for_the_last_addresses() {
        let places = Places::new(450, false);
        let now = Instant::now();
        let enter = |address| {
            let entered = places.enter(address, now);
            entered.map(|(id, _)| places.leave(id))
        };
        let others = u32::try_from(limits::STORES).unwrap() - 1;
        for _ in 0..limits::STORE {
            assert_eq!(enter(A), Ok(()));
        }
        for number in 0..others {
            assert_eq!(enter(other(number)), Ok(()));
        }
        // It is still among the last ones, and asking has made it the newest of them.
        assert_eq!(enter(A), Err(TooMany));
        for number in 0..others {
            assert_eq!(enter(other(2000 + number)), Ok(()));
        }
        assert_eq!(enter(A), Err(TooMany));
        // One more address than are counted, and the one that came longest ago is forgotten.
        for number in 0..=others {
            assert_eq!(enter(other(5000 + number)), Ok(()));
        }
        assert_eq!(enter(A), Ok(()));
        assert_eq!(places.table().stores.len(), limits::STORES);
    }

    #[test]
    fn behind_the_handshake_desk_phones_have_a_wall() {
        let places = Places::new(3, false);
        let now = Instant::now();
        let mut held = Vec::new();
        for _ in 0..4 {
            held.push(places.enter(A, now).unwrap());
        }
        for (id, _) in &held[..3] {
            assert_eq!(places.finish(*id, 0), Ok(()));
        }
        assert_eq!(places.taken(), (1, 3));
        // Nobody goes for the fourth one. It keeps the place that it had until it leaves.
        assert_eq!(places.finish(held[3].0, 0), Err(TooMany));
        assert_eq!(places.taken(), (1, 3));
        assert!(held.iter().all(|(_, mark)| !mark.pushed_out()));
        // A handshake ends once.
        assert_eq!(places.finish(held[0].0, 0), Err(TooMany));
        places.leave(held[3].0);
        places.leave(held[0].0);
        assert_eq!(places.taken(), (0, 2));
        let (id, _) = places.enter(B, now).unwrap();
        assert_eq!(places.finish(id, 0), Ok(()));
        assert_eq!(places.taken(), (0, 3));
    }

    #[test]
    fn behind_the_handshake_pages_push_out_the_most_silent_of_the_address_with_the_most() {
        let places = Places::new(4, true);
        let now = Instant::now();
        let finished = |address, at| {
            let (id, mark) = places.enter(address, now).unwrap();
            places.finish(id, at).unwrap();
            (id, mark)
        };
        // One address holds three, and the second of them was silent for the longest time.
        let first = [finished(A, 30), finished(A, 10), finished(A, 20)];
        let second = finished(B, 5);
        assert_eq!(places.taken(), (0, 4));
        let third = finished(C, 40);
        assert_eq!(places.taken(), (0, 4));
        let gone = |held: &[(u64, Arc<Mark>)]| -> Vec<bool> {
            held.iter().map(|(_, mark)| mark.pushed_out()).collect()
        };
        assert_eq!(gone(&first), [false, true, false]);
        assert!(!second.1.pushed_out() && !third.1.pushed_out());
        // A byte passes on the one that would go next, so the other one goes.
        first[2].1.passes(50);
        finished(other(1), 60);
        assert_eq!(gone(&first), [true, true, false]);
        assert!(!second.1.pushed_out() && !third.1.pushed_out());
        // Now every address holds one, and the most silent of all of them goes.
        finished(other(2), 70);
        assert!(second.1.pushed_out() && !third.1.pushed_out());
        assert_eq!(gone(&first), [true, true, false]);
        assert_eq!(places.taken(), (0, 4));
        // One that was pushed out has no place to end its handshake in.
        let (id, mark) = places.enter(A, now).unwrap();
        places.table().push_out(id);
        assert!(mark.pushed_out());
        assert_eq!(places.finish(id, 80), Err(TooMany));
        assert_eq!(places.taken(), (0, 4));
    }
}
