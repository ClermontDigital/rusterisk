//! Where the phones are, so that the next start can call them. Otherwise nobody could call a phone
//! before it signs in again, and some of them take an hour.

use std::{io, net::SocketAddr, time::Duration};

use serde::{Deserialize, Serialize};
use types::{DeviceId, Now, Registration, Timestamp};

use crate::files::{self, Files};

const FILE: &str = "registrations.json";
pub const FILE_ASIDE: &str = "registrations.aside.json";
/// It has room for as many phones as there can be, each with the longest contact.
const FILE_BYTES: usize = 4 * 1024 * 1024;
/// Phones have far shorter ones. One that has not comes back when it signs in again.
const CONTACT_BYTES: usize = 1024;
/// If only the times are new. A phone that signs in more often is soon back by itself.
const TIMES_EVERY: Duration = Duration::from_secs(60);
/// If the clock of the machine is off by more seconds than this, somebody has set it.
const CLOCK_IS_OFF: u64 = 10;

/// A newer engine can say more in it.
#[derive(Debug, Serialize, Deserialize)]
struct Content<P> {
    /// By the clock of the machine, which can be wrong. So there is only one such time in it.
    written_at: Timestamp,
    phones: P,
}

struct Found {
    at: Now,
    phones: Vec<Registration>,
}

#[derive(Default)]
pub struct Phones {
    /// What was last found, and whether it is on the disk.
    last: Option<Found>,
    is_saved: bool,
}

impl Phones {
    /// Where the last engine has seen phones, with the time that each of them has left. That time
    /// went on while the engine was gone.
    pub fn read(files: &impl Files, now: Timestamp) -> io::Result<Vec<Registration>> {
        let content: Option<Content<Vec<Registration>>> =
            files::read_json(files, FILE, FILE_BYTES)?;
        let Some(Content { written_at, phones }) = content else {
            return Ok(Vec::new());
        };
        // Below nothing, the clock is wrong, as on a machine that forgets the time without power.
        // Then the phones keep the time they had, which is an hour at most.
        let gone_for = now.duration_since(written_at).as_secs().max(0);
        let gone_for = u32::try_from(gone_for).unwrap_or(u32::MAX);
        let phones = phones.into_iter().filter_map(|phone| {
            let seconds_left = phone.seconds_left.checked_sub(gone_for)?;
            (seconds_left > 0).then_some(Registration {
                seconds_left,
                ..phone
            })
        });
        Ok(phones.collect())
    }

    /// The engine has failed with them again and again.
    pub fn leave_out(files: &impl Files) -> io::Result<()> {
        files::rename(files, FILE, FILE_ASIDE)
    }

    /// What the network knows now. `is_last`: it will not say it again.
    pub fn set(&mut self, at: Now, mut phones: Vec<Registration>, is_last: bool) {
        phones.retain(|phone| phone.contact.len() <= CONTACT_BYTES);
        let found = Found { at, phones };
        let is_old = |last: &Found| !is_last && !found.is_news_after(last);
        if !self.last.as_ref().is_some_and(is_old) {
            self.last = Some(found);
            self.is_saved = false;
        }
    }

    pub fn has_unsaved(&self) -> bool {
        self.last.is_some() && !self.is_saved
    }

    pub fn save(&mut self, files: &impl Files) -> io::Result<()> {
        if let Some(Found { at, phones }) = &self.last
            && !self.is_saved
        {
            let written_at = at.wall;
            files::replace_json(files, FILE, &Content { written_at, phones })?;
            self.is_saved = true;
        }
        Ok(())
    }
}

impl Found {
    fn is_news_after(&self, last: &Self) -> bool {
        let passed = self.at.since_start.saturating_sub(last.at.since_start);
        let by_the_clock = self.at.wall.duration_since(last.at.wall).as_secs();
        let seconds = i64::try_from(passed.as_secs()).unwrap_or(i64::MAX);
        let is_off = by_the_clock.abs_diff(seconds) > CLOCK_IS_OFF;
        let places = self.phones.iter().map(place);
        is_off || passed >= TIMES_EVERY || places.ne(last.phones.iter().map(place))
    }
}

fn place(phone: &Registration) -> (&DeviceId, &str, SocketAddr) {
    (&phone.device, &phone.contact, phone.address)
}

#[cfg(test)]
mod tests {
    use types::Repeatable;

    use super::*;
    use crate::files::made_up::MadeUp;

    const DAY: u64 = 24 * 60 * 60;

    fn phone(n: u8, seconds_left: u32) -> Registration {
        Registration {
            device: DeviceId::parse(&format!("d{n:016x}")).unwrap(),
            contact: format!("sip:{n}@192.168.1.{n}").into(),
            address: ([192, 168, 1, n], 5060).into(),
            seconds_left,
        }
    }

    /// Both in seconds. The wall clock begins with a day.
    fn at(since_start: u64, wall: u64) -> Now {
        Now {
            since_start: Duration::from_secs(since_start),
            wall: Timestamp::from_second(i64::try_from(DAY + wall).unwrap()).unwrap(),
        }
    }

    fn left(files: &MadeUp, wall: u64) -> Vec<u32> {
        let phones = Phones::read(files, at(0, wall).wall).unwrap();
        phones.iter().map(|phone| phone.seconds_left).collect()
    }

    #[test]
    fn the_time_goes_on_while_the_engine_is_gone() {
        let files = MadeUp::default();
        assert!(left(&files, 0).is_empty());
        let mut phones = Phones::default();
        phones.set(at(5, 1000), vec![phone(1, 60), phone(2, 3600)], false);
        phones.save(&files).unwrap();
        let files = files.power_cut(&mut Repeatable::new(1));
        assert_eq!(left(&files, 1000), [60, 3600]);
        assert_eq!(left(&files, 1059), [1, 3541]);
        assert_eq!(left(&files, 1060), [3540]);
        assert!(left(&files, 5000).is_empty());
        assert!(left(&files, 100 * DAY).is_empty());
        // The clock of this machine has lost the time.
        assert_eq!(left(&files, 999), [60, 3600]);
        let found = Phones::read(&files, Timestamp::MIN).unwrap();
        assert_eq!(found, [phone(1, 60), phone(2, 3600)]);
        assert!(Phones::read(&files, Timestamp::MAX).unwrap().is_empty());
    }

    #[test]
    fn it_is_written_when_it_is_news() {
        let files = MadeUp::default();
        let mut phones = Phones::default();
        let mut is_written = |at: Now, all: Vec<Registration>, is_last| {
            phones.set(at, all, is_last);
            let is_news = phones.has_unsaved();
            let before = files.steps();
            phones.save(&files).unwrap();
            assert_eq!(files.steps() > before, is_news);
            assert!(!phones.has_unsaved());
            is_news
        };
        assert!(is_written(at(5, 5), vec![], false));
        assert!(is_written(at(10, 10), vec![phone(1, 60)], false));
        assert!(!is_written(at(15, 15), vec![phone(1, 55)], false));
        // It has only signed in again.
        assert!(!is_written(at(20, 20), vec![phone(1, 60)], false));
        assert!(!is_written(at(69, 69), vec![phone(1, 60)], false));
        assert!(is_written(at(70, 70), vec![phone(1, 59)], false));
        // It is somewhere else.
        let address = ([192, 168, 1, 99], 5060).into();
        let moved = Registration {
            address,
            ..phone(1, 60)
        };
        assert!(is_written(at(75, 75), vec![moved.clone()], false));
        let contact = "sip:other@192.168.1.1".into();
        let other = Registration { contact, ..moved };
        assert!(is_written(at(80, 80), vec![other.clone()], false));
        assert!(is_written(
            at(85, 85),
            vec![other.clone(), phone(2, 60)],
            false
        ));
        assert!(is_written(at(90, 90), vec![other.clone()], false));
        // Somebody has set the clock, one way or the other.
        assert!(is_written(at(95, 5000), vec![other.clone()], false));
        assert!(is_written(at(100, 50), vec![other.clone()], false));
        assert!(!is_written(at(105, 55), vec![other.clone()], false));
        assert!(is_written(at(110, 60), vec![other], true));
        assert_eq!(left(&files, 60), [60]);
    }

    #[test]
    fn as_many_phones_as_there_can_be_have_room() {
        let files = MadeUp::default();
        let numbers = 0..types::limits::DEVICES;
        let mut all: Vec<_> = numbers.map(|_| phone(1, 60)).collect();
        // Each of these characters takes two in the file.
        all.iter_mut()
            .for_each(|phone| phone.contact = "\"".repeat(CONTACT_BYTES).into());
        let mut phones = Phones::default();
        phones.set(at(5, 5), all.clone(), false);
        phones.save(&files).unwrap();
        let found = Phones::read(&files, at(5, 5).wall).unwrap();
        assert_eq!(found, all);

        // A longer one is no use to anyone, and must not keep out the others.
        all[0].contact = "x".repeat(CONTACT_BYTES + 1).into();
        phones.set(at(10, 10), all.clone(), false);
        phones.save(&files).unwrap();
        let found = Phones::read(&files, at(10, 10).wall).unwrap();
        assert_eq!(found, all[1..]);
    }
}
