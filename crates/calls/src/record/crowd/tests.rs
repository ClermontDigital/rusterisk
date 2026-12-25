use std::net::Ipv4Addr;

use link::Tried;
use proptest::{prelude::*, sample::Index};
use types::{Dialled, FullNumber, OfficeId, limits::TRUNKS};

use super::*;

const STRANGER: Caller = Caller::Stranger(WayIn::LocalNetwork);
const SECOND: Duration = Duration::from_secs(1);
/// Where every phone is at home, and another place.
const HOME: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1));
const AWAY: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9));

fn device(n: usize) -> DeviceId {
    DeviceId::parse(&format!("d{n:016}")).unwrap()
}

fn phone(n: usize) -> Caller {
    Caller::Device(device(n))
}

/// Somebody who comes in over TLS and gives the name of this phone.
fn over_tls(n: usize) -> Caller {
    Caller::Stranger(WayIn::Tls(GivenName::new(device(n))))
}

/// Each of them has an address of its own.
fn stranger(n: usize) -> IpAddr {
    let [_, a, b, c] = u32::try_from(n).unwrap().to_be_bytes();
    IpAddr::from([10, a, b, c])
}

/// The name of a call, counted from 1.
fn name(n: u32) -> RecordId {
    RecordId::parse(&format!("{n:032x}")).unwrap()
}

#[derive(Debug, Clone)]
struct Call {
    record: RecordId,
    by: Caller,
    address: Where,
    whose: Whose,
}

/// Those who count together.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Who {
    Here(DeviceId),
    Elsewhere(DeviceId),
    /// All on local networks who have not signed in.
    Local,
    /// All who come in over TLS.
    OverTls,
}

fn who(whose: &Whose) -> Who {
    match whose {
        Whose::Here(id) => Who::Here(id.clone()),
        Whose::Elsewhere(id) => Who::Elsewhere(id.clone()),
        Whose::Local(_) => Who::Local,
        Whose::OverTls(_) => Who::OverTls,
    }
}

/// For how long an entry can wait.
fn most(who: &Who) -> Duration {
    match who {
        Who::Here(_) | Who::Elsewhere(_) => RECORD_SELDOM,
        // First alone, and then together with all others.
        Who::Local | Who::OverTls => 2 * RECORD_SELDOM,
    }
}

/// Somebody who calls for help again and again, and what is written of that.
struct Diary {
    crowd: Crowd,
    now: Duration,
    /// When the program has started.
    started: Duration,
    home: Option<IpAddr>,
    calls: u32,
    calls_of: BTreeMap<Who, u32>,
    who: BTreeMap<RecordId, Who>,
    /// Those that have reached a line, and those that somebody has answered there.
    on_line: BTreeSet<RecordId>,
    answered: BTreeSet<RecordId>,
    /// When those who count together have tried each line last.
    tried: BTreeMap<(Who, Option<u32>), Duration>,
    /// When there was something new about each call.
    heard: BTreeMap<RecordId, Duration>,
    /// Since when something about a call is not written yet.
    waits: BTreeMap<RecordId, Duration>,
    written: Vec<(Duration, Entry)>,
}

fn time(at: Duration) -> Timestamp {
    let milliseconds = i64::try_from(at.as_millis()).unwrap();
    Timestamp::from_millisecond(milliseconds).unwrap()
}

/// What matters here about an entry: the call, whether it was answered, and the numbers of those
/// that were left out.
fn parts(entry: &Entry) -> (RecordId, bool, u32, u32, u32) {
    match entry {
        Entry::Emergency {
            record,
            connected,
            more,
            more_tried,
            more_connected,
            ..
        } => (*record, *connected, *more, *more_tried, *more_connected),
        other => panic!("{other:?}"),
    }
}

impl Diary {
    fn new() -> Self {
        Self {
            crowd: Crowd::default(),
            now: Duration::ZERO,
            started: Duration::ZERO,
            home: Some(HOME),
            calls: 0,
            calls_of: BTreeMap::new(),
            who: BTreeMap::new(),
            on_line: BTreeSet::new(),
            answered: BTreeSet::new(),
            tried: BTreeMap::new(),
            heard: BTreeMap::new(),
            waits: BTreeMap::new(),
            written: Vec::new(),
        }
    }

    /// Does something with the record, and gives the entries that come of it.
    fn entries_of(&mut self, work: impl FnOnce(&mut Crowd, &mut Written)) -> Vec<Entry> {
        let mut written = Written::default();
        work(&mut self.crowd, &mut written);
        let now = self.since_start();
        let attempts = written.attempts.into_iter();
        attempts.map(|attempt| attempt.entry(now)).collect()
    }

    fn since_start(&self) -> Duration {
        self.now - self.started
    }

    /// Each entry says how long ago it was that somebody called, and that is never too long.
    fn write(&mut self, entries: Vec<Entry>) {
        for entry in entries {
            let Entry::Emergency { record, waited, .. } = &entry else {
                panic!("{entry:?}");
            };
            let time = self.now - self.heard[record];
            assert_eq!(u64::from(*waited), time.as_secs(), "{entry:?}");
            let time = self.now - self.waits.remove(record).unwrap_or(self.now);
            assert!(time <= most(&self.who[record]), "{time:?} {entry:?}");
            self.written.push((self.now, entry));
        }
    }

    /// Lets time pass, and does what has to be done meanwhile.
    fn wait(&mut self, time: Duration) {
        let end = self.now + time;
        while let Some(due) = self.crowd.next_due().map(|due| self.started + due) {
            if due > end {
                break;
            }
            self.now = self.now.max(due);
            let now = self.since_start();
            let entries = self.entries_of(|crowd, out| crowd.due(now, out));
            self.write(entries);
            let next = self.crowd.next_due();
            assert!(
                next.is_none_or(|next| next > self.since_start()),
                "due again at once"
            );
        }
        self.now = end;
    }

    fn begin(&mut self, by: &Caller, address: IpAddr) -> Call {
        self.calls += 1;
        let is_at_home = matches!(by, Caller::Device(_)) && self.home == Some(address);
        let address = match by {
            Caller::Stranger(WayIn::Tls(_)) => Where::Front(address),
            _ => Where::Direct(address),
        };
        Call {
            record: name(self.calls),
            by: by.clone(),
            address,
            whose: self
                .crowd
                .whose(self.since_start(), by, address, is_at_home),
        }
    }

    /// Something about a call, which also stands for so many others. Says whether it was written
    /// at once.
    fn hear(&mut self, call: &Call, line: Option<u32>, connected: bool, more: u32) -> bool {
        let dialled = Dialled::parse("000").unwrap();
        let now = self.since_start();
        let (by, address) = (call.by.clone(), call.address);
        let mut attempt = Attempt::new(now, call.record, by, address, dialled);
        let who = who(&call.whose);
        let is_new = self.heard.insert(call.record, self.now).is_none();
        *self.calls_of.entry(who.clone()).or_default() += u32::from(is_new) + more;
        self.who.insert(call.record, who.clone());
        attempt.office = Some(OfficeId(1));
        attempt.tried = line.map(|line| Tried {
            trunk: TrunkId(line),
            shown: FullNumber::parse("+61733334444").unwrap(),
        });
        attempt.connected = connected;
        attempt.left_out.calls = more;
        self.on_line.extend(line.map(|_| call.record));
        self.answered.extend(connected.then_some(call.record));
        self.calls += more;
        let expected = attempt.clone();
        let entries = self.entries_of(|crowd, out| crowd.hear(now, &call.whose, attempt, out));
        assert!(entries.len() <= 1, "{entries:?}");
        if let Some(entry) = entries.first() {
            // Nothing of it has changed but the numbers.
            let (_, _, calls, tried, connected) = parts(entry);
            let expected = Attempt {
                left_out: LeftOut {
                    calls,
                    tried,
                    connected,
                },
                ..expected
            };
            assert_eq!(*entry, expected.entry(now));
        }
        let is_written = !entries.is_empty();
        if !is_written {
            self.waits.entry(call.record).or_insert(self.now);
        }
        self.write(entries);

        // Whatever else there was, the first attempt on a line in 24 hours does not wait. After a
        // restart, such an attempt counts from its entry, and that can have waited.
        let last = self.tried.insert((who, line), self.now);
        let is_first = last.is_none_or(|last| last + RECORD_DAY + 2 * RECORD_SELDOM <= self.now);
        assert!(is_written || !is_first, "{call:?} {line:?}");
        is_written
    }

    fn over(&mut self, call: &Call) {
        self.crowd.over(&call.whose, call.record);
    }

    /// A whole call that tries these lines, and somebody answers on the last one. Says whether all
    /// of it was written at once.
    fn call(&mut self, by: &Caller, address: IpAddr, lines: &[u32]) -> bool {
        let call = self.begin(by, address);
        let mut is_whole = true;
        for line in lines {
            is_whole &= self.hear(&call, Some(*line), false, 0);
        }
        let last = lines.last().copied();
        is_whole &= self.hear(&call, last, last.is_some(), 0);
        self.over(&call);
        is_whole
    }

    /// So many calls from the same place, with this between them.
    fn flood(&mut self, by: &Caller, address: IpAddr, lines: &[u32], count: u32, pause: Duration) {
        for _ in 0..count {
            self.call(by, address, lines);
            self.wait(pause);
        }
    }

    /// The site has only these.
    fn keep_only(&mut self, devices: &[&DeviceId], lines: &[TrunkId]) -> Vec<Entry> {
        let now = self.since_start();
        let devices = devices.iter().copied().collect();
        let lines = lines.iter().copied().collect();
        self.entries_of(|crowd, out| crowd.keep_only(now, &devices, &lines, out))
    }

    fn stop(&mut self) {
        let now = self.since_start();
        let entries = self.entries_of(|crowd, out| crowd.flush(now, out));
        self.write(entries);
        assert_eq!(self.crowd.next_due(), None);
    }

    /// The program ends. It starts again after so long, with what is on the disk.
    fn restart(&mut self, after: Duration, clock_is_right: bool) {
        let entries = self.start_again(after);
        let wall = if clock_is_right {
            time(self.now)
        } else {
            Timestamp::UNIX_EPOCH
        };
        self.crowd.remember(self.since_start(), wall, entries);
    }

    /// The same, but nobody knows yet what is on the disk. Gives that.
    fn start_again(&mut self, after: Duration) -> Vec<Earlier> {
        self.stop();
        self.waits.clear();
        self.now += after;
        self.started = self.now.saturating_sub(5 * SECOND);
        self.crowd = Crowd::default();
        let entries = self.written.iter().map(|(at, entry)| Earlier {
            at: time(*at),
            entry: entry.clone(),
            is_at_home: matches!(self.who[&parts(entry).0], Who::Here(_)),
        });
        entries.collect()
    }

    fn remember(&mut self, entries: Vec<Earlier>) {
        let wall = time(self.now);
        self.crowd.remember(self.since_start(), wall, entries);
    }

    /// Each call is in entries of its own, or in one `more` of those with whom it counts. And each
    /// answer is in an entry, or in one `more_connected`.
    #[track_caller]
    fn check(&self) {
        for (who, calls) in &self.calls_of {
            let entries = self.written.iter().map(|(_, entry)| parts(entry));
            let entries = entries.filter(|entry| self.who[&entry.0] == *who);
            let entries: Vec<_> = entries.collect();
            let written: BTreeSet<_> = entries.iter().map(|entry| entry.0).collect();
            let more: usize = entries.iter().map(|entry| entry.2 as usize).sum();
            assert_eq!(written.len() + more, *calls as usize, "{who:?}");
            let more_tried: usize = entries.iter().map(|entry| entry.3 as usize).sum();
            let left_out = self.on_line.difference(&written);
            let left_out = left_out.filter(|record| self.who[*record] == *who);
            assert_eq!(more_tried, left_out.count(), "{who:?}");
            let connected = entries.iter().filter(|entry| entry.1);
            let more_connected: usize = entries.iter().map(|entry| entry.4 as usize).sum();
            let answered = self.answered.iter();
            let answered = answered.filter(|record| self.who[*record] == *who);
            let said = connected.count() + more_connected;
            assert_eq!(said, answered.count(), "{who:?}");
        }
    }
}

#[test]
fn the_first_calls_are_written_at_once_and_then_one_in_a_minute() {
    /// Who makes call `n`, and from where.
    type Dials = fn(usize) -> (Caller, IpAddr);
    let device: (Dials, _) = (|_| (phone(1), HOME), RECORD_WHOLE_OF_DEVICE);
    let address: (Dials, _) = (|_| (STRANGER, HOME), RECORD_WHOLE_OF_ADDRESS);
    // Over TLS a name is one, wherever it comes from.
    let name: (Dials, _) = (|n| (over_tls(1), stranger(n)), RECORD_WHOLE_OF_ADDRESS);
    // Each of these calls once.
    let addresses: (Dials, _) = (|n| (STRANGER, stranger(n)), RECORD_WHOLE_OF_STRANGERS);
    let names: (Dials, _) = (|n| (over_tls(n), HOME), RECORD_WHOLE_OF_STRANGERS);
    let forms: [(_, &[u32]); 9] = [
        (device, &[]),
        (device, &[1]),
        (device, &[1, 2]),
        (address, &[]),
        (address, &[1]),
        (name, &[]),
        (name, &[1]),
        (addresses, &[]),
        (names, &[]),
    ];
    for ((dials, whole), lines) in forms {
        let mut diary = Diary::new();
        for n in 0..600 {
            let (by, from) = dials(n);
            assert_eq!(diary.call(&by, from, lines), n < whole, "{by:?} {n}");
            diary.wait(SECOND);
        }
        let later = diary.written.iter().skip(whole * (lines.len() + 1));
        let later = later.map(|(at, entry)| (at.as_secs() as usize, parts(entry).2));
        let later: Vec<_> = later.collect();
        if lines.len() < 2 {
            // Once a minute, about the newest call. The others are counted.
            let expected = (1..10).map(|n| (whole - 1 + 60 * n, if n == 1 { 58 } else { 59 }));
            assert_eq!(later, expected.collect::<Vec<_>>());
        } else {
            // There were too many entries for that. The next one comes when it begins anew.
            assert_eq!(later, [(600, 579)]);
        }
        let (by, from) = dials(0);
        assert!(diary.call(&by, from, lines), "it has begun anew");
        diary.check();
    }
}

/// The 10 minutes and the day begin with a call, and are over to the second.
#[test]
fn it_begins_anew_neither_too_early_nor_too_late() {
    let phone = &phone(1);
    for (count, pause, time) in [
        (RECORD_WHOLE_OF_DEVICE, Duration::ZERO, RECORD_WITHIN),
        (RECORD_A_DAY, RECORD_THEN_EVERY, RECORD_DAY),
    ] {
        for (time, is_over) in [(time - SECOND, false), (time, true)] {
            let mut diary = Diary::new();
            diary.wait(5 * SECOND);
            let end = diary.now + time;
            diary.flood(phone, HOME, &[], count as u32, pause);
            assert_eq!(diary.written.len(), count);
            diary.wait(end - diary.now);
            // The last entry is so long ago that there can be one again, but not two.
            assert!(diary.call(phone, HOME, &[]));
            assert_eq!(diary.call(phone, HOME, &[]), is_over, "{time:?}");
        }
    }
}

#[test]
fn a_day_of_dialling_is_a_short_record() {
    let later = RECORD_DAY.as_secs() / RECORD_SELDOM.as_secs();
    let most = RECORD_A_DAY + later as usize;
    for by in [phone(1), STRANGER, over_tls(1)] {
        for lines in [&[] as &[u32], &[1], &[1, 2, 3, 4]] {
            let mut diary = Diary::new();
            diary.flood(&by, HOME, lines, 43_200, 2 * SECOND);
            let count = diary.written.len();
            assert!((RECORD_A_DAY..=most).contains(&count), "{count}");
            for n in 0..later {
                let times = diary.written.iter().map(|(at, _)| at.as_secs());
                let times = times.filter(|at| at / RECORD_WITHIN.as_secs() == n);
                assert!(times.count() <= RECORD_MOST, "{by:?} {lines:?} {n}");
            }
            diary.stop();
            diary.check();
        }
    }
}

/// Somebody makes 20,000 calls, and somebody else calls once in the middle.
#[test]
fn nobody_hides_the_call_of_anybody_else() {
    let one = &phone(1);
    let nobody = &STRANGER;
    // Somebody who gives the name of phone 1.
    let named = &over_tls(1);
    for (floods, calls) in [
        ((one, HOME), (&phone(2), HOME)),
        // They have the same password.
        ((one, AWAY), (one, HOME)),
        ((one, HOME), (one, AWAY)),
        ((nobody, HOME), (one, HOME)),
        ((one, HOME), (nobody, HOME)),
        ((nobody, HOME), (nobody, AWAY)),
        ((named, AWAY), (one, HOME)),
        ((named, AWAY), (one, AWAY)),
        ((one, HOME), (named, HOME)),
        ((one, AWAY), (named, AWAY)),
        ((named, HOME), (nobody, HOME)),
        ((nobody, HOME), (named, HOME)),
        ((named, AWAY), (&over_tls(2), AWAY)),
    ] {
        for lines in [&[] as &[u32], &[1]] {
            let mut diary = Diary::new();
            // So the one in the middle is not the first of the day.
            assert!(diary.call(calls.0, calls.1, lines));
            diary.flood(floods.0, floods.1, lines, 10_000, SECOND / 10);
            assert!(diary.call(calls.0, calls.1, lines), "{floods:?} {calls:?}");
            diary.flood(floods.0, floods.1, lines, 10_000, SECOND / 10);
            assert!(diary.written.len() < 300, "{}", diary.written.len());
            diary.wait(2 * RECORD_SELDOM);
            assert_eq!(diary.crowd.next_due(), None);
            diary.check();
            assert_eq!(diary.calls, 20_002);
            // The very last one is there.
            let mut written = diary.written.iter();
            assert!(written.any(|(_, entry)| parts(entry).0 == name(20_002)));
        }
    }
}

/// One way in without a sign-in: who the stranger `n` is there, and how many have a place.
struct Way {
    stranger: fn(usize) -> (Caller, IpAddr),
    places: fn(&Crowd) -> usize,
    without_a_place: Whose,
}

fn ways() -> [Way; 2] {
    [
        Way {
            stranger: |n| (STRANGER, stranger(n)),
            places: |crowd| crowd.local.single.len(),
            without_a_place: Whose::Local(None),
        },
        Way {
            stranger: |n| (over_tls(n), AWAY),
            places: |crowd| crowd.over_tls.single.len(),
            without_a_place: Whose::OverTls(None),
        },
    ]
}

/// There are more strangers than places for them.
#[test]
fn a_full_table_takes_nothing_from_anybody_else() {
    let [local, over_tls] = ways();
    for (way, other) in [(&local, &over_tls), (&over_tls, &local)] {
        let mut diary = Diary::new();
        let whose = |diary: &mut Diary, n| {
            let (by, from) = (way.stranger)(n);
            diary.begin(&by, from).whose
        };
        let call = |diary: &mut Diary, n| {
            let (by, from) = (way.stranger)(n);
            diary.call(&by, from, &[])
        };
        assert!(call(&mut diary, 0));
        let first = whose(&mut diary, 0);
        for n in 0..20_000 {
            if n == 10_000 {
                assert!(diary.call(&phone(1), HOME, &[]));
                // So they are not the first ones, which are always written.
                let (by, from) = (other.stranger)(1);
                for _ in 0..RECORD_WHOLE_OF_ADDRESS {
                    assert!(diary.call(&by, from, &[]));
                }
            }
            call(&mut diary, n % 2000);
            diary.wait(SECOND / 10);
        }
        // They are counted together: in each 10 minutes the first 50, and then one a minute.
        assert!(diary.written.len() < 300, "{}", diary.written.len());
        assert_eq!((way.places)(&diary.crowd), STRANGERS_COUNTED);
        assert_eq!((other.places)(&diary.crowd), 1);
        // Whoever had a place has it still, and nobody has pushed it out.
        assert_ne!(first, way.without_a_place);
        assert_eq!(whose(&mut diary, 0), first);
        assert_eq!(whose(&mut diary, 1500), way.without_a_place);
        diary.wait(2 * RECORD_SELDOM);
        assert_eq!(diary.crowd.next_due(), None);
        diary.check();

        // A day after its last call, a place is free. One of them has called since.
        call(&mut diary, 7);
        diary.wait(RECORD_DAY - SECOND);
        call(&mut diary, 1500);
        assert_eq!((way.places)(&diary.crowd), 2, "all others are gone");
        whose(&mut diary, 7);
        assert_eq!((way.places)(&diary.crowd), 2, "this one is still there");
    }
}

/// As much as `limits.rs` says, also while something of each stranger waits.
#[test]
fn a_full_table_of_strangers_is_small() {
    let calls = RECORD_WHOLE_OF_ADDRESS as u32 + 1;
    let mut diary = Diary::new();
    for way in ways() {
        for n in 0..2 * STRANGERS_COUNTED {
            let (by, from) = (way.stranger)(n);
            diary.flood(&by, from, &[], calls, Duration::ZERO);
        }
    }
    let Crowd {
        local, over_tls, ..
    } = &diary.crowd;
    let name = device(0).as_str().len();
    let tables: [(Vec<_>, _); 2] = [
        (local.single.values().collect(), size_of::<IpAddr>()),
        (
            over_tls.single.values().collect(),
            size_of::<GivenName>() + name,
        ),
    ];
    for (counts, who) in tables {
        assert_eq!(counts.len(), STRANGERS_COUNTED);
        // The tree has room for 11 in each piece, and at least 5 are in it.
        let places = STRANGERS_COUNTED * (who + size_of::<Count>()) * 11 / 5;
        let calls = counts.iter().map(|count| {
            assert!(count.last_over.is_some());
            count.open.capacity() + 1
        });
        let calls: usize = calls.sum();
        let held = places + calls * (size_of::<Open>() + "000".len() + name);
        assert!(held < 700 * STRANGERS_COUNTED, "{held} bytes");
    }
}

/// It counts with those who have come the same way, so no place on a local network is used up from
/// the internet. That is so also for what the disk has of it.
#[test]
fn a_device_without_a_place_counts_by_its_way_in() {
    let mut crowd = Crowd::default();
    let now = Duration::ZERO;
    for n in 0..DEVICES {
        crowd.whose(now, &phone(n), Where::Direct(HOME), true);
        crowd.device(&device(n));
    }
    let one_more = phone(DEVICES);
    for address in [HOME, AWAY] {
        for is_at_home in [false, true] {
            let whose = crowd.whose(now, &one_more, Where::Front(address), is_at_home);
            assert_eq!(whose, Whose::OverTls(None));
            assert_eq!(crowd.local.single.len(), 0);
        }
    }
    let earlier = Attempt::new(
        now,
        name(1),
        one_more.clone(),
        Where::Front(HOME),
        Dialled::parse("000").unwrap(),
    );
    let earlier = Earlier {
        at: time(now),
        entry: earlier.entry(now),
        is_at_home: false,
    };
    crowd.remember(now, time(now), vec![earlier]);
    assert_eq!(crowd.local.single.len(), 0);
    assert_eq!(crowd.local.all.count.entries, 0);
    assert_eq!(crowd.over_tls.all.count.entries, 1);
    for address in [HOME, AWAY] {
        let whose = crowd.whose(now, &one_more, Where::Direct(address), false);
        assert_eq!(whose, Whose::Local(Some(address)));
    }
    // One that has a place keeps it by either way.
    let whose = crowd.whose(now, &phone(1), Where::Front(AWAY), false);
    assert_eq!(whose, Whose::Elsewhere(device(1)));
}

/// The same for phones that have all called from two places and on every line.
#[test]
fn a_full_table_of_devices_is_small() {
    let mut diary = Diary::new();
    let lines: Vec<_> = (1..=TRUNKS as u32).collect();
    // The first entry of each line and those about the answers, until there are too many.
    let calls = (RECORD_MOST / TRUNKS) as u32 + 1;
    for n in 0..DEVICES {
        for address in [HOME, AWAY] {
            diary.call(&phone(n), address, &[]);
            diary.flood(&phone(n), address, &lines, calls, Duration::ZERO);
        }
    }
    assert_eq!(diary.crowd.devices.len(), DEVICES);
    let name = device(0).as_str().len();
    let mut held = DEVICES * (size_of::<(DeviceId, Device)>() * 11 / 5 + name);
    for group in diary.crowd.groups().take(2 * DEVICES) {
        assert_eq!(group.lines.len(), TRUNKS + 1);
        held += group.lines.len() * size_of::<(Option<TrunkId>, Duration)>() * 11 / 5;
        assert!(group.count.last_over.is_some());
        let calls = group.count.open.capacity() + 1;
        held += calls * (size_of::<Open>() + "000".len() + name);
    }
    assert!(held < 4096 * DEVICES, "{held} bytes");
}

#[test]
fn the_first_attempt_on_each_line_in_a_day_is_written_at_once() {
    for (by, address) in [
        (phone(1), HOME),
        (phone(1), AWAY),
        (STRANGER, HOME),
        (over_tls(1), HOME),
    ] {
        let mut diary = Diary::new();
        for _ in 0..2 {
            diary.flood(&by, address, &[1], 1000, SECOND / 10);
            for line in [2, 3] {
                for is_first in [true, false] {
                    let call = diary.begin(&by, address);
                    let is_written = diary.hear(&call, Some(line), false, 0);
                    assert_eq!(is_written, is_first, "{by:?} {address} {line}");
                    diary.over(&call);
                }
            }
            // No line was free, for the first time.
            assert!(diary.call(&by, address, &[]));
            diary.wait(RECORD_DAY);
        }
        diary.check();
    }
}

/// Everybody has a first attempt of their own, however many others have tried that line.
#[test]
fn nobody_else_has_the_first_attempt_of_somebody() {
    let mut diary = Diary::new();
    let everybody = [
        (phone(1), HOME),
        (phone(1), AWAY),
        (STRANGER, HOME),
        (over_tls(1), HOME),
    ];
    for (by, address) in &everybody {
        diary.flood(by, *address, &[1], 100, Duration::ZERO);
    }
    for (by, address) in &everybody {
        for is_first in [true, false] {
            let call = diary.begin(by, *address);
            let is_written = diary.hear(&call, Some(2), false, 0);
            assert_eq!(is_written, is_first, "{by:?} {address}");
            diary.over(&call);
        }
    }
}

/// The last call of somebody who has dialled again and again waits, but not for long.
#[test]
fn the_last_call_is_always_written() {
    for (by, most) in [
        (phone(1), RECORD_SELDOM),
        (STRANGER, 2 * RECORD_SELDOM),
        (over_tls(1), 2 * RECORD_SELDOM),
    ] {
        for (count, pause) in [(100, SECOND / 10), (10_000, 5 * SECOND)] {
            let mut diary = Diary::new();
            diary.flood(&by, HOME, &[1], count, pause);
            diary.call(&by, HOME, &[1]);
            let called = diary.now;
            diary.wait(RECORD_DAY);
            let (at, entry) = diary.written.last().unwrap();
            assert_eq!(parts(entry).0, name(count + 1));
            assert!(*at <= called + most, "{at:?} {called:?}");
            diary.check();
        }
    }
}

/// Two calls go on, and they are none of the first ones. Whatever others do meanwhile, all that is
/// new about those two is in the journal in time.
#[test]
fn a_call_that_goes_on_is_written_in_time() {
    type Dials = fn(usize) -> (Caller, IpAddr);
    let home: Dials = |_| (phone(1), HOME);
    let away: Dials = |_| (phone(1), AWAY);
    let [local, over_tls] = ways().map(|way| way.stranger);
    for dials in [home, away, local, over_tls] {
        for (count, before) in [(100, SECOND / 10), (10_000, 5 * SECOND)] {
            // Many others, and so few that each of them is written at once.
            for pause in [SECOND, 50 * SECOND] {
                let mut diary = Diary::new();
                let others = |diary: &mut Diary, n: usize, pause| {
                    let (by, from) = dials(10 + n % 500);
                    diary.call(&by, from, &[1]);
                    diary.wait(pause);
                };
                for n in 0..count {
                    others(&mut diary, n, before);
                }
                let calls = [1, 2].map(|n| {
                    let (by, from) = dials(n);
                    diary.begin(&by, from)
                });
                for connected in [false, true] {
                    let heard = diary.now;
                    for call in &calls {
                        assert!(!diary.hear(call, Some(1), connected, 0));
                    }
                    let latest = heard + most(&who(&calls[0].whose));
                    let waits = |diary: &Diary| {
                        let mut calls = calls.iter();
                        calls.any(|call| diary.waits.contains_key(&call.record))
                    };
                    let mut n = 0;
                    while waits(&diary) && diary.now <= latest {
                        others(&mut diary, n, pause);
                        n += 1;
                    }
                    for call in &calls {
                        let is_this = |(at, entry): &&(Duration, Entry)| {
                            let (record, is_up, ..) = parts(entry);
                            *at <= latest && (record, is_up) == (call.record, connected)
                        };
                        let count = diary.written.iter().filter(is_this).count();
                        assert_eq!(count, 1, "{call:?} {connected} {before:?} {pause:?}");
                    }
                }
                for call in &calls {
                    diary.over(call);
                }
                diary.wait(2 * RECORD_SELDOM);
                assert_eq!(diary.crowd.next_due(), None);
                diary.check();
            }
        }
    }
}

/// What has waited longest is written first, and something new about a call that goes on does not
/// take the entry of a later one.
#[test]
fn an_earlier_call_that_goes_on_and_the_last_one_are_both_written() {
    let phone = &phone(1);
    for (line, expected) in [(1, [60, 120]), (2, [1, 61])] {
        let mut diary = Diary::new();
        diary.flood(phone, HOME, &[1], 100, Duration::ZERO);
        let first = diary.begin(phone, HOME);
        assert!(!diary.hear(&first, Some(1), false, 0));
        diary.wait(SECOND);
        assert!(!diary.call(phone, HOME, &[1]));
        let last = name(diary.calls);
        // The first attempt on a line does not wait.
        assert_eq!(diary.hear(&first, Some(line), true, 0), line == 2);
        diary.wait(2 * RECORD_SELDOM);
        diary.over(&first);
        let written = diary.written.iter().rev().take(2).rev();
        let written = written.map(|(at, entry)| (at.as_secs(), parts(entry).0));
        let expected = [(expected[0], first.record), (expected[1], last)];
        assert_eq!(written.collect::<Vec<_>>(), expected);
        diary.check();
    }
}

/// The call of a stranger is written for its first line. For the next one it waits, and that is not
/// written, because others have called since. Still it has an entry, so nobody counts it.
#[test]
fn a_call_that_has_an_entry_is_not_counted_as_well() {
    let nobody = &STRANGER;
    let mut diary = Diary::new();
    assert!(diary.call(nobody, HOME, &[1]));
    for n in 1..RECORD_WHOLE_OF_STRANGERS {
        let is_here = n < RECORD_WHOLE_OF_ADDRESS;
        let address = if is_here { HOME } else { stranger(n) };
        assert!(diary.call(nobody, address, &[]));
    }
    // From now on, only the first attempt on a line is written at once.
    let call = diary.begin(nobody, HOME);
    assert!(diary.hear(&call, Some(2), false, 0));
    assert!(!diary.hear(&call, Some(1), false, 0));
    diary.over(&call);
    diary.wait(30 * SECOND);
    let call = diary.begin(nobody, AWAY);
    assert!(diary.hear(&call, Some(3), false, 0));
    diary.over(&call);
    diary.wait(45 * SECOND);
    assert!(!diary.call(nobody, stranger(0), &[]));
    diary.wait(2 * RECORD_SELDOM);
    diary.check();
}

/// Two calls of a phone at once.
#[test]
fn a_call_counts_once_however_many_entries_it_has() {
    let mut diary = Diary::new();
    diary.flood(&phone(1), HOME, &[1], 20, Duration::ZERO);
    let [first, second] = [(); 2].map(|()| diary.begin(&phone(1), HOME));
    for line in [1, 2] {
        // Line 2 is new.
        assert_eq!(diary.hear(&first, Some(line), false, 0), line == 2);
        assert!(!diary.hear(&second, Some(1), false, 0));
    }
    assert!(!diary.hear(&first, Some(2), true, 0));
    diary.over(&first);
    diary.over(&second);
    diary.call(&phone(1), HOME, &[1]);
    diary.wait(60 * SECOND);
    // The first one has an entry already, so only its answer counts, and all of the second one.
    let (_, entry) = diary.written.last().unwrap();
    assert_eq!(parts(entry), (name(23), true, 1, 1, 1));
    diary.check();
}

/// From the 21st call on, an entry about an answer can be left out. Then a number says it, also if
/// the call has an entry for its line.
#[test]
fn nobody_can_say_that_an_answered_call_was_not() {
    let mut diary = Diary::new();
    diary.flood(&phone(1), HOME, &[1], 20, Duration::ZERO);
    for (line, is_answered) in [(2, true), (1, true), (1, false)] {
        let call = diary.begin(&phone(1), HOME);
        // Line 2 is new.
        assert_eq!(diary.hear(&call, Some(line), false, 0), line == 2);
        assert!(!is_answered || !diary.hear(&call, Some(line), true, 0));
        diary.over(&call);
    }
    diary.wait(60 * SECOND);
    let (_, entry) = diary.written.last().unwrap();
    assert_eq!(parts(entry), (name(23), false, 1, 1, 2));
    diary.check();
}

/// A line can break after somebody has answered on it, and then there is something new about the
/// call that does not say so.
#[test]
fn an_answer_counts_also_if_something_comes_after_it() {
    for (by, whole) in [
        (phone(1), RECORD_WHOLE_OF_DEVICE),
        (STRANGER, RECORD_WHOLE_OF_ADDRESS),
        (over_tls(1), RECORD_WHOLE_OF_ADDRESS),
    ] {
        for line in [1, 2] {
            let mut diary = Diary::new();
            diary.flood(&by, HOME, &[1], whole as u32, Duration::ZERO);
            let call = diary.begin(&by, HOME);
            assert!(!diary.hear(&call, Some(1), true, 0));
            // Line 2 is new.
            assert_eq!(diary.hear(&call, Some(line), false, 0), line == 2);
            diary.over(&call);
            diary.wait(60 * SECOND);
            let (_, entry) = diary.written.last().unwrap();
            assert_eq!(parts(entry), (call.record, false, 0, 0, 1), "{by:?} {line}");
            diary.check();
        }
    }
}

/// Signalling says in one message that it could not take several calls.
#[test]
fn an_entry_can_speak_for_several_calls() {
    let mut diary = Diary::new();
    let call = diary.begin(&phone(1), HOME);
    let more = RECORD_WHOLE_OF_DEVICE as u32;
    assert!(diary.hear(&call, None, false, more));
    diary.over(&call);
    // Those were all that are written whole.
    let call = diary.begin(&phone(1), HOME);
    assert!(!diary.hear(&call, None, false, 6));
    diary.over(&call);
    assert!(!diary.call(&phone(1), HOME, &[]));
    diary.wait(60 * SECOND);
    let written = diary.written.iter().map(|(_, entry)| parts(entry).2);
    assert_eq!(written.collect::<Vec<_>>(), [more, 7]);
    diary.check();
}

/// There can be several about one call. After a fault, only the one that says the same is enough.
#[test]
fn an_entry_says_what_is_new_only_if_nothing_is_missing() {
    let dialled = Dialled::parse("000").unwrap();
    let attempt = |n, line: Option<u32>, connected| Attempt {
        tried: line.map(|line| Tried {
            trunk: TrunkId(line),
            shown: FullNumber::parse("+61733334444").unwrap(),
        }),
        connected,
        ..Attempt::new(
            SECOND,
            name(n),
            phone(1),
            Where::Direct(HOME),
            dialled.clone(),
        )
    };
    let new = attempt(1, Some(1), true);
    let mut same = new.clone();
    same.left_out.calls = 3;
    assert!(new.is_in(&same.entry(3 * SECOND)));
    for other in [
        attempt(2, Some(1), true),
        attempt(1, Some(2), true),
        attempt(1, None, true),
        attempt(1, Some(1), false),
    ] {
        assert!(!new.is_in(&other.clone().entry(SECOND)), "{other:?}");
    }
}

#[test]
fn whoever_leaves_the_site_gives_the_place_back() {
    let (stays, leaves) = (phone(1), phone(2));
    let mut diary = Diary::new();
    for by in [&stays, &leaves] {
        for address in [HOME, AWAY] {
            diary.flood(by, address, &[1, 2], 30, Duration::ZERO);
        }
    }
    let written = diary.written.len();
    let id = device(1);
    let entries = diary.keep_only(&[&id], &[TrunkId(1)]);
    // What waited of the other phone, at both places.
    assert_eq!(entries.len(), 2);
    diary.write(entries);
    assert_eq!(diary.written.len(), written + 2);
    assert!(diary.crowd.devices.keys().eq([&id]));
    let is_one = |group: &mut Group| group.lines.keys().all(|line| *line == Some(TrunkId(1)));
    assert!(diary.crowd.groups().all(is_one));

    // Whoever calls just now stays until the end of that call.
    let call = diary.begin(&leaves, HOME);
    diary.hear(&call, Some(1), false, 0);
    let places = |diary: &mut Diary| {
        assert_eq!(diary.keep_only(&[&id], &[]), []);
        diary.crowd.devices.len()
    };
    assert_eq!(places(&mut diary), 2);
    diary.over(&call);
    assert_eq!(places(&mut diary), 1);
    diary.stop();
    diary.check();
}

/// So does a name that somebody has given. What waits of it goes on to all others over TLS, and is
/// written or counted there.
#[test]
fn a_name_that_leaves_the_site_gives_the_place_back() {
    for others in [0, RECORD_WHOLE_OF_STRANGERS] {
        let mut diary = Diary::new();
        for n in 1..=others {
            diary.call(&over_tls(10 + n), AWAY, &[]);
        }
        for n in [1, 2] {
            diary.flood(&over_tls(n), AWAY, &[], 10, Duration::ZERO);
        }
        diary.call(&STRANGER, HOME, &[]);
        let id = device(1);
        let places = |diary: &mut Diary| {
            let entries = diary.keep_only(&[&id], &[TrunkId(1)]);
            let count = entries.len();
            diary.write(entries);
            assert_eq!(diary.crowd.local.single.len(), 1);
            (diary.crowd.over_tls.single.len(), count)
        };
        // Whoever calls just now stays until the end of that call.
        let call = diary.begin(&over_tls(2), AWAY);
        diary.hear(&call, None, false, 0);
        assert_eq!(places(&mut diary), (2, 0));
        diary.over(&call);
        // Nobody else has used up what is there for all, or everybody together has.
        assert_eq!(places(&mut diary), (1, usize::from(others == 0)));
        diary.wait(2 * RECORD_SELDOM);
        assert_eq!(diary.crowd.next_due(), None);
        diary.check();
    }
}

/// Two calls hear that there is no line, and the phone leaves the site and comes back meanwhile. The
/// end of the first one takes nothing from the second.
#[test]
fn whoever_listens_keeps_the_place_until_the_end() {
    for by in [phone(1), over_tls(1)] {
        let mut diary = Diary::new();
        let [first, second] = [(); 2].map(|()| {
            let call = diary.begin(&by, AWAY);
            diary.hear(&call, None, false, 0);
            diary.over(&call);
            diary.crowd.listens(diary.now, &call.whose);
            let entries = diary.keep_only(&[], &[]);
            diary.write(entries);
            call.whose
        });
        let places = |diary: &Diary| diary.crowd.devices.len() + diary.crowd.over_tls.single.len();
        assert_eq!(places(&diary), 1, "{by:?}");
        diary.crowd.has_listened(diary.now, &first);
        assert!(diary.crowd.has_time(diary.now, &second), "{by:?}");
        diary.wait(SENTENCE_PROTECTED);
        assert!(!diary.crowd.has_time(diary.now, &second), "{by:?}");
        diary.crowd.has_listened(diary.now, &second);
        assert_eq!(diary.keep_only(&[], &[]), []);
        assert_eq!(places(&diary), 0, "{by:?}");
        diary.check();
    }
}

/// After a restart nobody begins with a clean sheet, and nobody has what others have used up.
#[test]
fn the_counts_go_on_after_a_restart() {
    for (by, address, has_home) in [
        (phone(1), HOME, true),
        (phone(1), HOME, false),
        (phone(1), AWAY, true),
        (STRANGER, HOME, true),
        (over_tls(1), HOME, true),
    ] {
        for clock_is_right in [true, false] {
            let mut diary = Diary::new();
            diary.home = diary.home.filter(|_| has_home);
            // So many that there is only one entry in 10 minutes.
            diary.flood(&by, address, &[1], 300, 60 * SECOND);
            diary.restart(10 * SECOND, clock_is_right);
            let written = diary.written.len();
            assert!(diary.call(&phone(2), HOME, &[1]));
            if by == phone(1) && has_home {
                let other = if address == HOME { AWAY } else { HOME };
                assert!(diary.call(&by, other, &[1]));
            }
            // Each way in goes on by itself, and none of it is for the phone whose name was given.
            for other in [STRANGER, over_tls(1), phone(1)] {
                if other != by {
                    assert!(diary.call(&other, HOME, &[1]), "{by:?} {other:?}");
                }
            }
            assert!(!diary.call(&by, address, &[1]));
            diary.flood(&by, address, &[1], 1000, SECOND);
            diary.stop();
            let count = diary.written.len() - written;
            assert!(count < 15, "{count}");
            diary.check();

            // The next day.
            diary.restart(RECORD_DAY, true);
            assert!(diary.call(&by, address, &[1]));
        }
    }
}

/// If the disk was slow, what it has from before the start comes after calls of this run. Then it
/// counts as if it had come in time.
#[test]
fn what_comes_late_counts_all_the_same() {
    for (by, address) in [
        (phone(1), HOME),
        (phone(1), AWAY),
        (STRANGER, HOME),
        (over_tls(1), HOME),
    ] {
        let mut diary = Diary::new();
        let is_first = |diary: &mut Diary, line| {
            let call = diary.begin(&by, address);
            let is_written = diary.hear(&call, Some(line), false, 0);
            diary.over(&call);
            is_written
        };
        // So many that there is only one entry in 10 minutes.
        diary.flood(&by, address, &[1], 300, 60 * SECOND);
        assert!(is_first(&mut diary, 2));
        let entries = diary.start_again(10 * SECOND);
        // Nobody knows of all that yet.
        assert!(diary.call(&by, address, &[1]));
        assert!(is_first(&mut diary, 3));

        diary.remember(entries);
        assert!(!diary.call(&by, address, &[1]));
        for (line, is_new) in [(2, false), (3, false), (4, true)] {
            assert_eq!(is_first(&mut diary, line), is_new, "{by:?} {line}");
        }
        // The day is the one that had begun before the start.
        diary.wait(RECORD_DAY - SECOND - diary.now);
        assert!(!diary.call(&by, address, &[1]));
        diary.wait(SECOND);
        assert!(diary.call(&by, address, &[1]));
        diary.wait(2 * RECORD_SELDOM);
        assert_eq!(diary.crowd.next_due(), None);
        diary.check();
    }
}

#[derive(Debug, Clone)]
enum Action {
    /// So many calls, one after the other.
    Flood {
        who: Index,
        lines: Vec<u32>,
        count: u32,
        seconds: u64,
    },
    /// One call from each of so many strangers.
    Crowd {
        way: Index,
        line: Option<u32>,
        count: usize,
    },
    /// A call that goes on for a while. Its first entry can speak for others too.
    Begin {
        who: Index,
        line: Option<u32>,
        more: u32,
    },
    GoesOn {
        call: Index,
        line: u32,
        connected: bool,
    },
    Over {
        call: Index,
    },
    Wait {
        seconds: u64,
    },
    /// Only one of the phones and one of the lines are left.
    Site,
    /// What is on the disk comes after so many other actions.
    Restart {
        seconds: u64,
        late: usize,
    },
}

fn action() -> impl Strategy<Value = Action> {
    let index = any::<Index>;
    let lines = || prop::collection::vec(1..4_u32, 0..4);
    prop_oneof![
        4 => (index(), lines(), 1..60_u32, 0..30_u64).prop_map(|(who, lines, count, seconds)| {
            Action::Flood { who, lines, count, seconds }
        }),
        2 => (index(), prop::option::of(1..4_u32), 1..100_usize)
            .prop_map(|(way, line, count)| Action::Crowd { way, line, count }),
        6 => (index(), prop::option::of(1..4_u32), 0..4_u32)
            .prop_map(|(who, line, more)| Action::Begin { who, line, more }),
        8 => (index(), 1..4_u32, any::<bool>())
            .prop_map(|(call, line, connected)| Action::GoesOn { call, line, connected }),
        6 => index().prop_map(|call| Action::Over { call }),
        4 => (0..100_u64).prop_map(|seconds| Action::Wait { seconds }),
        1 => (0..100_000_u64).prop_map(|seconds| Action::Wait { seconds }),
        1 => Just(Action::Site),
        1 => (0..100_000_u64, 0..4_usize)
            .prop_map(|(seconds, late)| Action::Restart { seconds, late }),
    ]
}

/// Two phones, one of them at two places, and strangers. Some of those give the names of the phones.
fn anybody(who: Index) -> (Caller, IpAddr) {
    let phones = [(phone(1), HOME), (phone(1), AWAY), (phone(2), HOME)];
    let strangers = [HOME, AWAY, stranger(1)].map(|address| (STRANGER, address));
    let named = [(1, HOME), (1, AWAY), (2, AWAY)].map(|(n, address)| (over_tls(n), address));
    who.get(&[phones, strangers, named].concat()).clone()
}

proptest! {
    /// Whatever happens in whatever order, each call is written down or counted, and nothing waits
    /// for longer than it may.
    #[test]
    fn no_call_for_help_is_lost(actions in prop::collection::vec(action(), 1..60)) {
        let mut diary = Diary::new();
        let mut open: Vec<Call> = Vec::new();
        let mut on_disk: Option<(usize, Vec<Earlier>)> = None;
        for action in actions {
            match action {
                Action::Flood { who, lines, count, seconds } => {
                    let (by, address) = anybody(who);
                    diary.flood(&by, address, &lines, count, Duration::from_secs(seconds));
                }
                Action::Crowd { way, line, count } => {
                    let stranger = way.get(&ways()).stranger;
                    for n in 0..count {
                        let (by, address) = stranger(n);
                        diary.call(&by, address, line.as_slice());
                    }
                }
                Action::Begin { who, line, more } => {
                    let (by, address) = anybody(who);
                    let call = diary.begin(&by, address);
                    diary.hear(&call, line, false, more);
                    open.push(call);
                }
                Action::GoesOn { call, line, connected } if !open.is_empty() => {
                    let call = call.get(&open);
                    // Somebody answers only once.
                    let is_answer = connected && !diary.answered.contains(&call.record);
                    diary.hear(call, Some(line), is_answer, 0);
                }
                Action::Over { call } if !open.is_empty() => {
                    let call = open.swap_remove(call.index(open.len()));
                    diary.over(&call);
                }
                Action::GoesOn { .. } | Action::Over { .. } => {}
                Action::Wait { seconds } => diary.wait(Duration::from_secs(seconds)),
                Action::Site => {
                    let entries = diary.keep_only(&[&device(1)], &[TrunkId(1)]);
                    diary.write(entries);
                }
                Action::Restart { seconds, late } => {
                    open.clear();
                    on_disk = Some((late, diary.start_again(Duration::from_secs(seconds))));
                }
            }
            on_disk = match on_disk.take() {
                Some((0, entries)) => {
                    diary.remember(entries);
                    None
                }
                other => other.map(|(late, entries)| (late - 1, entries)),
            };
            let next = diary.crowd.next_due();
            let latest = diary.since_start() + RECORD_SELDOM;
            prop_assert!(next.is_none_or(|next| next <= latest));
        }
        for call in open {
            diary.over(&call);
        }
        diary.wait(2 * RECORD_SELDOM);
        prop_assert_eq!(diary.crowd.next_due(), None);
        diary.check();
    }
}
