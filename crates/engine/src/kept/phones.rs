//! Where the phones are, so that the next start can call them. Otherwise nobody could call a phone
//! before it signs in again, and some of them take an hour. Also where each desk phone is at home,
//! because another start changes nothing about that, and where the servers of lines are, because a
//! call for help must not wait for a name server.

use std::{io, net::SocketAddr, time::Duration};

use serde::{Deserialize, Serialize};
use sip::{Home, LineAt};
use types::{DeviceId, DigestSum, Now, Registration, Timestamp, TrunkId, Where, limits};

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

/// What the network knows, and the next engine needs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    /// Those that are signed in.
    pub phones: Vec<Registration>,
    /// Also of phones that are signed in elsewhere or nowhere.
    pub homes: Vec<Home>,
    /// The addresses of the servers that have a name. Whoever uses them looks at them again.
    pub lines: Vec<LineAt>,
}

impl Places {
    /// The time that each phone has left went on for so long while nobody looked. For how long one
    /// was missing at its home did not.
    pub fn go_on(&mut self, time: Duration) {
        let seconds = u32::try_from(time.as_secs()).unwrap_or(u32::MAX);
        self.phones.retain_mut(|phone| {
            phone.seconds_left = phone.seconds_left.saturating_sub(seconds);
            phone.seconds_left > 0
        });
    }
}

/// A newer engine can say more in it.
#[derive(Debug, Serialize, Deserialize)]
struct Content<P> {
    /// By the clock of the machine, which can be wrong. So there is only one such time in it.
    written_at: Timestamp,
    phones: P,
    /// `None`: it is from an engine that did not know of homes.
    homes: Option<Vec<HomeInFile>>,
    /// An engine that did not know of lines says nothing.
    #[serde(default)]
    lines: Vec<LineInFile>,
}

#[derive(Debug, Serialize, Deserialize)]
struct LineInFile {
    line: TrunkId,
    server: Box<str>,
    port: Option<u16>,
    addresses: Vec<SocketAddr>,
}

impl From<&LineAt> for LineInFile {
    fn from(line: &LineAt) -> Self {
        Self {
            line: line.line,
            server: line.server.clone(),
            port: line.port,
            addresses: line.addresses.clone(),
        }
    }
}

impl From<LineInFile> for LineAt {
    fn from(line: LineInFile) -> Self {
        let mut addresses = line.addresses;
        addresses.truncate(limits::ADDRESSES_PER_LINE);
        Self {
            line: line.line,
            server: line.server,
            port: line.port,
            addresses,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct HomeInFile {
    device: DeviceId,
    /// An engine that did not know of TLS has written only `address`.
    #[serde(flatten)]
    address: Where,
    missing_seconds: u64,
}

impl From<&Home> for HomeInFile {
    fn from(home: &Home) -> Self {
        Self {
            device: home.device.clone(),
            address: home.address,
            missing_seconds: home.missing.as_secs(),
        }
    }
}

impl From<HomeInFile> for Home {
    fn from(home: HomeInFile) -> Self {
        Self {
            device: home.device,
            address: home.address,
            missing: Duration::from_secs(home.missing_seconds),
        }
    }
}

struct Found {
    at: Now,
    places: Places,
}

#[derive(Default)]
pub struct Phones {
    /// What was last found, and whether it is on the disk.
    last: Option<Found>,
    is_saved: bool,
}

impl Phones {
    /// Where the last engine has seen phones, with the time that each of them has left.
    pub fn read(files: &impl Files, now: Timestamp) -> io::Result<Places> {
        let content: Option<Content<Vec<Registration>>> =
            files::read_json(files, FILE, FILE_BYTES)?;
        let Some(content) = content else {
            return Ok(Places::default());
        };
        let Content {
            written_at,
            phones,
            homes,
            lines,
        } = content;
        let homes = match homes {
            Some(homes) => homes.into_iter().map(Home::from).collect(),
            // Then each of them is at home where it was, also if its time is over.
            None => phones.iter().map(was_at_home).collect(),
        };
        // Below nothing, the clock is wrong, as on a machine that forgets the time without power.
        // Then the phones keep the time they had, which is an hour at most.
        let gone_for = Duration::try_from(now.duration_since(written_at)).unwrap_or_default();
        let lines = lines.into_iter().take(limits::TRUNKS).map(LineAt::from);
        let mut places = Places {
            phones,
            homes,
            lines: lines.collect(),
        };
        places.go_on(gone_for);
        Ok(places)
    }

    /// The engine has failed with them again and again.
    pub fn leave_out(files: &impl Files) -> io::Result<()> {
        files::rename(files, FILE, FILE_ASIDE)
    }

    /// What the network knows now. `is_last`: it will not say it again.
    pub fn set(&mut self, at: Now, mut places: Places, is_last: bool) {
        let phones = &mut places.phones;
        phones.retain(|phone| phone.contact.len() <= CONTACT_BYTES);
        let found = Found { at, places };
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
        if let Some(Found { at, places }) = &self.last
            && !self.is_saved
        {
            let content = Content {
                written_at: at.wall,
                phones: &places.phones,
                homes: Some(places.homes.iter().map(HomeInFile::from).collect()),
                lines: places.lines.iter().map(LineInFile::from).collect(),
            };
            files::replace_json(files, FILE, &content)?;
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
        let [new, old] = [&self.places, &last.places];
        let has_moved = new
            .phones
            .iter()
            .map(place)
            .ne(old.phones.iter().map(place));
        let is_elsewhere = new
            .homes
            .iter()
            .map(address)
            .ne(old.homes.iter().map(address));
        let is_other_line = new.lines != old.lines;
        is_off || passed >= TIMES_EVERY || has_moved || is_elsewhere || is_other_line
    }
}

fn place(phone: &Registration) -> (&DeviceId, &str, SocketAddr, Option<DigestSum>) {
    let (device, contact) = (&phone.device, &phone.contact);
    (device, contact, phone.address, phone.signed_with)
}

fn address(home: &Home) -> (&DeviceId, Where) {
    (&home.device, home.address)
}

fn was_at_home(phone: &Registration) -> Home {
    Home {
        device: phone.device.clone(),
        // Whoever came over TLS is not in the file.
        address: Where::Direct(phone.address.ip()),
        missing: Duration::ZERO,
    }
}

#[cfg(test)]
mod tests {
    use types::{Repeatable, SipDigest};

    use super::*;
    use crate::files::made_up::MadeUp;

    const DAY: u64 = 24 * 60 * 60;

    fn password(n: u8) -> Option<DigestSum> {
        let digest = SipDigest::parse(&format!("{n:032x}")).unwrap();
        Some(DigestSum::of(&digest))
    }

    fn phone(n: u8, seconds_left: u32) -> Registration {
        Registration {
            device: DeviceId::parse(&format!("d{n:016x}")).unwrap(),
            contact: format!("sip:{n}@192.168.1.{n}").into(),
            address: ([192, 168, 1, n], 5060).into(),
            seconds_left,
            signed_with: password(n),
        }
    }

    fn home(n: u8, missing: u64) -> Home {
        Home {
            device: phone(n, 0).device,
            address: Where::Direct([192, 168, 1, 100 + n].into()),
            missing: Duration::from_secs(missing),
        }
    }

    fn line(n: u32, server: &str, addresses: u8) -> LineAt {
        let addresses = (1..=addresses).map(|last| ([203, 0, 113, last], 5060).into());
        LineAt {
            line: TrunkId(n),
            server: server.into(),
            port: Some(5060),
            addresses: addresses.collect(),
        }
    }

    fn only(phones: Vec<Registration>) -> Places {
        Places {
            phones,
            ..Places::default()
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
        let phones = Phones::read(files, at(0, wall).wall).unwrap().phones;
        phones.iter().map(|phone| phone.seconds_left).collect()
    }

    #[test]
    fn the_time_goes_on_while_the_engine_is_gone() {
        let files = MadeUp::default();
        assert!(left(&files, 0).is_empty());
        let mut phones = Phones::default();
        phones.set(at(5, 1000), only(vec![phone(1, 60), phone(2, 3600)]), false);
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
        assert_eq!(found, only(vec![phone(1, 60), phone(2, 3600)]));
        let found = Phones::read(&files, Timestamp::MAX).unwrap();
        assert_eq!(found, Places::default());
    }

    /// A phone need not be signed in for that.
    #[test]
    fn homes_stay_as_they_are_while_the_engine_is_gone() {
        let files = MadeUp::default();
        let mut phones = Phones::default();
        let homes = vec![home(1, 0), home(2, 2_591_999), home(3, u64::MAX)];
        let places = Places {
            phones: vec![phone(2, 60)],
            homes: homes.clone(),
            lines: Vec::new(),
        };
        phones.set(at(5, 1000), places, false);
        phones.save(&files).unwrap();
        for wall in [0, 1000, 1060, 1000 + 40 * DAY] {
            let found = Phones::read(&files, at(0, wall).wall).unwrap();
            assert_eq!(found.homes, homes);
        }
    }

    #[test]
    fn in_a_file_without_homes_each_phone_was_at_home() {
        let phones = serde_json::to_value([phone(1, 60), phone(2, 3600)]).unwrap();
        let written_at = at(0, 1000).wall;
        for homes in [None, Some(vec![HomeInFile::from(&home(3, 7))])] {
            let files = MadeUp::default();
            let mut content = serde_json::json!({ "written_at": written_at, "phones": phones });
            if let Some(homes) = &homes {
                content["homes"] = serde_json::to_value(homes).unwrap();
            }
            files::replace_json(&files, FILE, &content).unwrap();
            // The first one was not there in time.
            let found = Phones::read(&files, at(0, 1060).wall).unwrap();
            assert_eq!(found.phones, [phone(2, 3540)]);
            let expected = match homes {
                None => [phone(1, 0), phone(2, 0)].iter().map(was_at_home).collect(),
                Some(_) => vec![home(3, 7)],
            };
            assert_eq!(found.homes, expected);
        }
    }

    #[test]
    fn a_home_over_tls_is_still_one_after_a_start_and_the_older_form_is_none() {
        let direct = home(1, 7);
        let front = Home {
            address: Where::Front(direct.address.ip()),
            ..home(2, 7)
        };
        let files = MadeUp::default();
        let mut phones = Phones::default();
        let homes = vec![direct, front];
        let places = Places {
            homes: homes.clone(),
            ..Places::default()
        };
        phones.set(at(5, 1000), places, false);
        phones.save(&files).unwrap();
        let read = |files: &MadeUp| Phones::read(files, at(0, 1000).wall).unwrap().homes;
        assert_eq!(read(&files), homes);
        let content: Option<serde_json::Value> =
            files::read_json(&files, FILE, FILE_BYTES).unwrap();
        let mut content = content.unwrap();
        for home in content["homes"].as_array_mut().unwrap() {
            let removed = home.as_object_mut().unwrap().remove("encrypted");
            assert!(removed.is_some());
        }
        files::replace_json(&files, FILE, &content).unwrap();
        let older = read(&files);
        assert_eq!(older[0], homes[0]);
        assert_eq!(older[1].address, homes[0].address);
    }

    /// Somebody can have changed the file, so there are never more than there can be.
    #[test]
    fn the_next_engine_knows_where_the_lines_are() {
        let files = MadeUp::default();
        let mut phones = Phones::default();
        let mut write = |seconds, lines: &[LineAt]| {
            let places = Places {
                lines: lines.to_vec(),
                ..Places::default()
            };
            phones.set(at(seconds, seconds), places, false);
            let is_news = phones.has_unsaved();
            phones.save(&files).unwrap();
            is_news
        };
        let read = || Phones::read(&files, at(0, 9 * DAY).wall).unwrap().lines;
        let [one, other] = [line(1, "sip.example.com", 2), line(2, "sip.example.net", 1)];
        assert!(write(5, &[]));
        assert!(write(10, std::slice::from_ref(&one)));
        assert_eq!(read(), std::slice::from_ref(&one));
        assert!(!write(15, std::slice::from_ref(&one)));
        assert!(write(20, &[one.clone(), other.clone()]));
        assert_eq!(read(), [one.clone(), other]);
        // Another address leads now.
        let mut turned = one;
        turned.addresses.reverse();
        assert!(write(25, std::slice::from_ref(&turned)));
        assert_eq!(read(), [turned]);

        let many: Vec<LineAt> = (0..100).map(|n| line(n, "sip.example.com", 200)).collect();
        assert!(write(30, &many));
        let found = read();
        assert_eq!(found.len(), limits::TRUNKS);
        for line in found {
            assert_eq!(line.addresses.len(), limits::ADDRESSES_PER_LINE);
        }
    }

    #[test]
    fn a_file_need_not_say_where_the_lines_are() {
        let files = MadeUp::default();
        let content = serde_json::json!({
            "written_at": at(0, 1000).wall,
            "phones": [phone(1, 60)],
            "homes": [HomeInFile::from(&home(1, 0))],
        });
        files::replace_json(&files, FILE, &content).unwrap();
        let found = Phones::read(&files, at(0, 1000).wall).unwrap();
        assert_eq!((found.phones.len(), found.lines.len()), (1, 0));
    }

    /// Then no place counts, and nothing else is lost.
    #[test]
    fn a_file_need_not_say_what_the_phones_have_signed_in_with() {
        let mut phones = serde_json::to_value([phone(1, 60)]).unwrap();
        let removed = phones[0].as_object_mut().unwrap().remove("signed_with");
        assert!(removed.is_some());
        let files = MadeUp::default();
        let homes = [home(1, 7), home(2, 0)];
        let content = Content {
            written_at: at(0, 1000).wall,
            phones,
            homes: Some(homes.iter().map(HomeInFile::from).collect()),
            lines: Vec::new(),
        };
        files::replace_json(&files, FILE, &content).unwrap();
        let found = Phones::read(&files, at(0, 1000).wall).unwrap();
        assert_eq!(found.homes, homes);
        let [found] = &found.phones[..] else {
            panic!("{found:?}");
        };
        assert_eq!(
            (&found.device, found.signed_with),
            (&phone(1, 0).device, None)
        );
    }

    #[test]
    fn it_is_written_when_it_is_news() {
        let files = MadeUp::default();
        let mut phones = Phones::default();
        let mut write = |at: Now, places: Places, is_last| {
            phones.set(at, places, is_last);
            let is_news = phones.has_unsaved();
            let before = files.steps();
            phones.save(&files).unwrap();
            assert_eq!(files.steps() > before, is_news);
            assert!(!phones.has_unsaved());
            is_news
        };
        let mut is_written = |at, phones, is_last| write(at, only(phones), is_last);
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
        // At the same place with a new password.
        let signed_with = password(9);
        let other = Registration {
            signed_with,
            ..other
        };
        assert!(is_written(at(92, 92), vec![other.clone()], false));
        // Somebody has set the clock, one way or the other.
        assert!(is_written(at(95, 5000), vec![other.clone()], false));
        assert!(is_written(at(100, 50), vec![other.clone()], false));
        assert!(!is_written(at(105, 55), vec![other.clone()], false));
        assert!(is_written(at(110, 60), vec![other], true));
        assert_eq!(left(&files, 60), [60]);

        // A phone has a home now, and another one, and is at home.
        let mut has_home = |seconds, home| {
            let places = Places {
                homes: vec![home],
                ..Places::default()
            };
            write(at(seconds, seconds), places, false)
        };
        assert!(has_home(200, home(1, 0)));
        assert!(!has_home(205, home(1, 5)));
        assert!(has_home(210, home(2, 5)));
        let moved = Home {
            address: home(3, 0).address,
            ..home(2, 5)
        };
        assert!(has_home(215, moved.clone()));
        // Or at the same address by another way.
        let moved = Home {
            address: Where::Front(moved.address.ip()),
            ..moved
        };
        assert!(has_home(217, moved.clone()));
        let back = Home {
            missing: Duration::ZERO,
            ..moved
        };
        assert!(!has_home(220, back));
    }

    #[test]
    fn as_many_phones_as_there_can_be_have_room() {
        let files = MadeUp::default();
        let numbers = 0..types::limits::DEVICES;
        let mut all: Vec<_> = numbers.map(|_| phone(1, 60)).collect();
        // Each of these characters takes two in the file.
        all.iter_mut()
            .for_each(|phone| phone.contact = "\"".repeat(CONTACT_BYTES).into());
        // The network keeps the homes of the last site as well, for a while.
        let longest = Home {
            address: Where::Direct("fd00:1111:2222:3333:4444:5555:6666:7777".parse().unwrap()),
            ..home(1, u64::MAX)
        };
        let homes = vec![longest; types::limits::PHONES_SIGNED_IN];
        let lines = (0..limits::TRUNKS).map(|n| {
            let server = "x".repeat(253);
            line(u32::MAX - u32::try_from(n).unwrap(), &server, 8)
        });
        let mut phones = Phones::default();
        let mut places = Places {
            phones: all,
            homes,
            lines: lines.collect(),
        };
        phones.set(at(5, 5), places.clone(), false);
        phones.save(&files).unwrap();
        let found = Phones::read(&files, at(5, 5).wall).unwrap();
        assert_eq!(found, places);

        // A longer one is no use to anyone, and must not keep out the others.
        places.phones[0].contact = "x".repeat(CONTACT_BYTES + 1).into();
        phones.set(at(10, 10), places.clone(), false);
        phones.save(&files).unwrap();
        let found = Phones::read(&files, at(10, 10).wall).unwrap();
        places.phones.remove(0);
        assert_eq!(found, places);
    }
}
