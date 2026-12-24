//! Which calls for help are written down one by one, and which are only counted.
//!
//! Whoever dials again and again must neither fill the disk nor hide the call of anybody else. So
//! the first calls of a phone are written at once, and after them there is one entry in a minute,
//! or later one in 10 minutes. It says how many calls came before it that have none. So each call
//! is in an entry of its own, or in one of these numbers.
//!
//! What has to wait is only here, and the last call of a phone always is written. If the engine
//! breaks down before that, the journal lacks what waits: of each phone the last entry of one call,
//! and the number of those before it since the one that was written.

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
    net::IpAddr,
    time::Duration,
};

use link::Entry;
use types::{
    Caller, DeviceId, RecordId, Timestamp, TrunkId,
    limits::{
        DEVICES, RECORD_A_DAY, RECORD_DAY, RECORD_MOST, RECORD_SELDOM, RECORD_THEN_EVERY,
        RECORD_WHOLE, RECORD_WHOLE_OF_STRANGERS, RECORD_WHOLE_ON_LINE, RECORD_WITHIN,
        STRANGERS_COUNTED,
    },
};

use super::Attempt;

/// With whom a call counts. That stays so to its end, wherever its phone signs in meanwhile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whose {
    /// A device where it is signed in.
    Here(DeviceId),
    /// The same device at all its other addresses.
    Elsewhere(DeviceId),
    /// An address from which somebody calls who has not signed in.
    Address(IpAddr),
    /// The same, when there is no place for one more address.
    Nobody,
}

/// All that is known about who has called for help, and what waits to be written.
#[derive(Debug, Default)]
pub struct Crowd {
    devices: BTreeMap<DeviceId, Device>,
    strangers: Strangers,
    /// What devices had before the start, until they call again.
    past: BTreeMap<DeviceId, Vec<Past>>,
    /// Nothing that waits can be written before this.
    next: Option<Duration>,
}

/// Apart, so that somebody who has the password uses up nothing of the phone itself.
#[derive(Debug, Default)]
struct Device {
    here: Group,
    elsewhere: Group,
}

/// Those who have not signed in, on local networks.
#[derive(Debug, Default)]
struct Strangers {
    /// Whoever has a place keeps it until 24 hours after the last call.
    addresses: BTreeMap<IpAddr, Count>,
    /// What the addresses let through, and all from those that have no place.
    all: Group,
}

#[derive(Debug, Default)]
struct Group {
    count: Count,
    /// Since when each line is known to have been tried. `None`: there was no line.
    lines: BTreeMap<Option<TrunkId>, Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    One,
    Strangers,
}

/// What counts together. All times are those of `clock`.
#[derive(Debug, Default)]
struct Count {
    /// The 10 minutes: when they began, and what there was since.
    began: Duration,
    calls: usize,
    calls_on_line: usize,
    entries: usize,
    /// The day.
    day_began: Duration,
    entries_of_day: usize,
    last_heard: Duration,
    last_written: Duration,
    /// Calls that go on. There are as many as somebody can have at once.
    open: Vec<Open>,
    /// Of the calls that are over, the last one, if something of it waits. In a box, because there
    /// can be a count for each phone, and hardly any of them has one of these.
    last_over: Option<Box<Open>>,
    /// Calls that are over and have no entry, since the last one that was written.
    more: u32,
    more_tried: u32,
}

#[derive(Debug)]
struct Open {
    record: RecordId,
    /// Whether it was on a line when it was counted.
    counted: Option<bool>,
    /// It is one of the first, so none of its entries has to wait for a minute.
    is_whole: bool,
    /// It has an entry already.
    is_written: bool,
    waits: Option<Attempt>,
}

/// An entry from before the start.
#[derive(Debug)]
struct Past {
    at: Duration,
    address: IpAddr,
    line: Option<TrunkId>,
    /// It is the first one of its call.
    is_call: bool,
}

impl Crowd {
    /// `home` is where this device has signed in, if it has.
    pub fn whose(
        &mut self,
        now: Duration,
        by: &Caller,
        address: IpAddr,
        home: Option<IpAddr>,
    ) -> Whose {
        let now = clock(now);
        if let Caller::Device(id) = by
            && (self.devices.contains_key(id) || self.devices.len() < DEVICES)
        {
            self.recall(now, id, address, home);
            if home == Some(address) {
                Whose::Here(id.clone())
            } else {
                Whose::Elsewhere(id.clone())
            }
        } else if self.strangers.place(now, address).is_some() {
            Whose::Address(address)
        } else {
            Whose::Nobody
        }
    }

    /// Something about a call. Gives it back if it is written now. If not, it waits.
    pub fn hear(&mut self, now: Duration, whose: &Whose, attempt: Attempt) -> Option<Entry> {
        let now = clock(now);
        let result = match whose {
            Whose::Here(id) => self.device(id).here.hear(now, Kind::One, attempt),
            Whose::Elsewhere(id) => self.device(id).elsewhere.hear(now, Kind::One, attempt),
            Whose::Address(address) => self.strangers.hear(now, *address, attempt),
            Whose::Nobody => self.strangers.all.hear(now, Kind::Strangers, attempt),
        };
        match result {
            Ok(attempt) => Some(attempt.entry()),
            Err(until) => {
                self.next = Some(self.next.map_or(until, |next| next.min(until)));
                None
            }
        }
    }

    /// Nothing more comes about this call.
    pub fn over(&mut self, whose: &Whose, record: RecordId) {
        match whose {
            Whose::Here(id) => self.device(id).here.count.over(record),
            Whose::Elsewhere(id) => self.device(id).elsewhere.count.over(record),
            Whose::Address(address) => {
                if let Some(count) = self.strangers.addresses.get_mut(address) {
                    count.over(record);
                }
                self.strangers.all.count.over(record);
            }
            Whose::Nobody => self.strangers.all.count.over(record),
        }
    }

    /// When to call `due`.
    pub fn next_due(&self) -> Option<Duration> {
        let start = clock(Duration::ZERO);
        self.next.map(|next| next.saturating_sub(start))
    }

    /// What has waited long enough.
    pub fn due(&mut self, now: Duration) -> Vec<Entry> {
        let now = clock(now);
        if self.next.is_none_or(|next| next > now) {
            return Vec::new();
        }
        self.let_go(now, false)
    }

    /// The program is about to end, so nothing can wait any more.
    pub fn flush(&mut self, now: Duration) -> Vec<Entry> {
        self.let_go(clock(now), true)
    }

    fn let_go(&mut self, now: Duration, all_of_it: bool) -> Vec<Entry> {
        let mut out = Vec::new();
        // What an address lets through can still have to wait with the others.
        let Strangers { addresses, all } = &mut self.strangers;
        for count in addresses.values_mut() {
            while let Some((attempt, is_over)) = count.due(now, all_of_it) {
                let record = attempt.record;
                let result = all.count.hear(now, Kind::Strangers, false, attempt);
                out.extend(result.ok().map(Attempt::entry));
                if is_over {
                    all.count.over(record);
                }
            }
        }
        for group in self.groups() {
            while let Some((attempt, _)) = group.count.due(now, all_of_it) {
                out.push(attempt.entry());
            }
        }
        let groups = self.groups().filter_map(|group| group.count.next_due());
        let groups = groups.min();
        let addresses = self.strangers.addresses.values();
        let addresses = addresses.filter_map(Count::next_due).min();
        self.next = groups.into_iter().chain(addresses).min();
        out
    }

    /// Only these devices and lines are in the site, and all others give their places back. What
    /// waits of such a device is written now. One that calls just now stays until the site changes
    /// again.
    pub fn keep_only(
        &mut self,
        now: Duration,
        devices: &BTreeSet<&DeviceId>,
        lines: &BTreeSet<TrunkId>,
    ) -> Vec<Entry> {
        let now = clock(now);
        let mut out = Vec::new();
        self.past.retain(|id, _| devices.contains(id));
        self.devices.retain(|id, device| {
            let groups = [&mut device.here, &mut device.elsewhere];
            let is_calling = groups.iter().any(|group| !group.count.open.is_empty());
            if is_calling || devices.contains(id) {
                return true;
            }
            for group in groups {
                while let Some((attempt, _)) = group.count.due(now, true) {
                    out.push(attempt.entry());
                }
            }
            false
        });
        for group in self.groups() {
            let is_there = |line: TrunkId| lines.contains(&line);
            group.lines.retain(|line, _| line.is_none_or(is_there));
        }
        out
    }

    /// What the disk has from before the start, the oldest first. Without it, everybody would begin
    /// anew with each start.
    pub fn remember(&mut self, now: Duration, wall: Timestamp, entries: Vec<(Timestamp, Entry)>) {
        let now = clock(now);
        let mut calls = BTreeSet::new();
        for (at, entry) in entries {
            let Entry::Emergency {
                record,
                by,
                address,
                tried,
                ..
            } = entry
            else {
                continue;
            };
            // Somebody may have set the clock back since.
            let age = Duration::try_from(wall.duration_since(at)).unwrap_or_default();
            if age >= RECORD_DAY {
                continue;
            }
            let past = Past {
                at: now.saturating_sub(age),
                address,
                line: tried.map(|tried| tried.trunk),
                is_call: calls.insert(record),
            };
            match by {
                // Nobody knows yet where it signs in.
                Caller::Device(id) => self.past.entry(id).or_default().push(past),
                Caller::Stranger | Caller::Trunk(_) => self.strangers.remember(now, &past),
            }
        }
    }

    /// Now it is known which of the entries from before the start count together with a call from
    /// this address.
    fn recall(&mut self, now: Duration, id: &DeviceId, address: IpAddr, home: Option<IpAddr>) {
        let Some(past) = self.past.remove(id) else {
            return;
        };
        let is_here = home == Some(address);
        let (these, others): (Vec<_>, Vec<_>) = past.into_iter().partition(|past| match home {
            Some(home) => (past.address == home) == is_here,
            None => past.address == address,
        });
        if !others.is_empty() {
            self.past.insert(id.clone(), others);
        }
        let Device { here, elsewhere } = self.device(id);
        let group = if is_here { here } else { elsewhere };
        for past in these {
            if past.at.saturating_add(RECORD_DAY) > now {
                group.remember(Kind::One, &past);
            }
        }
    }

    fn device(&mut self, id: &DeviceId) -> &mut Device {
        self.devices.entry(id.clone()).or_default()
    }

    /// All but the single addresses.
    fn groups(&mut self) -> impl Iterator<Item = &mut Group> {
        let devices = self.devices.values_mut();
        let devices = devices.flat_map(|device| [&mut device.here, &mut device.elsewhere]);
        devices.chain([&mut self.strangers.all])
    }
}

impl Strangers {
    /// `None`: all places are taken. Then this address counts only together with all others.
    fn place(&mut self, now: Duration, address: IpAddr) -> Option<&mut Count> {
        let is_there = self.addresses.contains_key(&address);
        if !is_there && self.addresses.len() >= STRANGERS_COUNTED {
            self.addresses.retain(|_, count| !count.is_free(now));
        }
        if is_there || self.addresses.len() < STRANGERS_COUNTED {
            Some(self.addresses.entry(address).or_default())
        } else {
            None
        }
    }

    fn hear(
        &mut self,
        now: Duration,
        address: IpAddr,
        attempt: Attempt,
    ) -> Result<Attempt, Duration> {
        let is_first = self.all.is_first(now, attempt.line());
        let count = self.addresses.entry(address).or_default();
        // What the others have heard of once, they hear to its end. So a call without an entry is
        // counted either here or there, and never twice.
        let at_once = is_first || count.has_written(attempt.record);
        let attempt = count.hear(now, Kind::One, at_once, attempt)?;
        let all = &mut self.all.count;
        all.hear(now, Kind::Strangers, is_first, attempt)
    }

    fn remember(&mut self, now: Duration, past: &Past) {
        if let Some(count) = self.place(now, past.address) {
            count.remember(Kind::One, past);
        }
        self.all.remember(Kind::Strangers, past);
    }
}

impl Group {
    fn hear(&mut self, now: Duration, kind: Kind, attempt: Attempt) -> Result<Attempt, Duration> {
        let is_first = self.is_first(now, attempt.line());
        self.count.hear(now, kind, is_first, attempt)
    }

    /// Whether this is the first attempt on this line within 24 hours.
    fn is_first(&mut self, now: Duration, line: Option<TrunkId>) -> bool {
        let since = self.lines.get(&line);
        let is_known = since.is_some_and(|since| now < since.saturating_add(RECORD_DAY));
        if !is_known {
            self.lines.insert(line, now);
        }
        !is_known
    }

    fn remember(&mut self, kind: Kind, past: &Past) {
        self.lines.entry(past.line).or_insert(past.at);
        self.count.remember(kind, past);
    }
}

impl Count {
    /// The error is until when this has to wait.
    fn hear(
        &mut self,
        now: Duration,
        kind: Kind,
        at_once: bool,
        mut attempt: Attempt,
    ) -> Result<Attempt, Duration> {
        self.begin_anew(now);
        self.last_heard = now;
        let call = self.take(attempt.record);
        let mut call = call.unwrap_or_else(|| Open::new(attempt.record));
        let has_line = attempt.line().is_some();
        if call.counted.replace(has_line) != Some(has_line) {
            let (calls, whole) = self.calls(kind, has_line);
            call.is_whole |= *calls < whole;
            // What an address has left out are no calls of the others.
            let more = if kind == Kind::One { attempt.more } else { 0 };
            *calls = calls.saturating_add(1).saturating_add(more as usize);
        }
        // Of one call, only the newest waits.
        if let Some(older) = call.waits.take() {
            attempt.more = attempt.more.saturating_add(older.more);
            attempt.more_tried = attempt.more_tried.saturating_add(older.more_tried);
        }
        let until = self.until(call.is_whole);
        let result = if at_once || until <= now {
            call.is_written = true;
            Ok(self.write(now, attempt))
        } else {
            call.waits = Some(attempt);
            Err(until)
        };
        self.open.push(call);
        result
    }

    fn has_written(&self, record: RecordId) -> bool {
        let mut calls = self.open.iter();
        calls.any(|call| call.record == record && call.is_written)
    }

    fn over(&mut self, record: RecordId) {
        let Some(call) = self.take(record) else {
            return;
        };
        // There are many of these, and hardly any has a call.
        self.open.shrink_to_fit();
        // Of the calls that are over, only the last one waits.
        if call.waits.is_some()
            && let Some(older) = self.last_over.replace(Box::new(call))
        {
            self.leave_out(*older);
        }
    }

    /// Something that has waited long enough, or `any`, and whether its call is over.
    fn due(&mut self, now: Duration, any: bool) -> Option<(Attempt, bool)> {
        if self.next_due()? > now && !any {
            return None;
        }
        self.begin_anew(now);
        if let Some(call) = self.last_over.take() {
            return Some((self.write(now, call.waits?), true));
        }
        let call = self.open.iter_mut().find(|call| call.waits.is_some())?;
        call.is_written = true;
        let attempt = call.waits.take()?;
        Some((self.write(now, attempt), false))
    }

    fn next_due(&self) -> Option<Duration> {
        let calls = self.open.iter().chain(self.last_over.as_deref());
        let calls = calls.filter(|call| call.waits.is_some());
        calls.map(|call| self.until(call.is_whole)).min()
    }

    /// When the next entry about such a call can be written.
    fn until(&self, is_whole: bool) -> Duration {
        let pause = if self.entries_of_day >= RECORD_A_DAY {
            RECORD_SELDOM
        } else if is_whole {
            Duration::ZERO
        } else {
            RECORD_THEN_EVERY
        };
        let until = self.last_written.saturating_add(pause);
        if self.entries < RECORD_MOST {
            until
        } else {
            until.max(self.began.saturating_add(RECORD_WITHIN))
        }
    }

    /// With this goes the number of calls that have no entry.
    fn write(&mut self, now: Duration, mut attempt: Attempt) -> Attempt {
        if let Some(older) = self.last_over.take() {
            self.leave_out(*older);
        }
        attempt.more = attempt.more.saturating_add(mem::take(&mut self.more));
        let tried = mem::take(&mut self.more_tried);
        attempt.more_tried = attempt.more_tried.saturating_add(tried);
        self.wrote(now);
        attempt
    }

    fn wrote(&mut self, at: Duration) {
        self.entries = self.entries.saturating_add(1);
        self.entries_of_day = self.entries_of_day.saturating_add(1);
        self.last_written = self.last_written.max(at);
    }

    /// What waits of this call is not written any more. If it has no other entry, it counts.
    fn leave_out(&mut self, call: Open) {
        let Some(attempt) = call.waits else {
            return;
        };
        let calls = u32::from(!call.is_written);
        let tried = u32::from(!call.is_written && attempt.line().is_some());
        let more = attempt.more.saturating_add(calls);
        self.more = self.more.saturating_add(more);
        let more_tried = attempt.more_tried.saturating_add(tried);
        self.more_tried = self.more_tried.saturating_add(more_tried);
    }

    fn begin_anew(&mut self, now: Duration) {
        if now >= self.began.saturating_add(RECORD_WITHIN) {
            self.began = now;
            self.calls = 0;
            self.calls_on_line = 0;
            self.entries = 0;
        }
        if now >= self.day_began.saturating_add(RECORD_DAY) {
            self.day_began = now;
            self.entries_of_day = 0;
        }
    }

    /// The calls that are like this one, and how many of them are written whole.
    fn calls(&mut self, kind: Kind, has_line: bool) -> (&mut usize, usize) {
        match kind {
            Kind::One if has_line => (&mut self.calls_on_line, RECORD_WHOLE_ON_LINE),
            Kind::One => (&mut self.calls, RECORD_WHOLE),
            Kind::Strangers => (&mut self.calls, RECORD_WHOLE_OF_STRANGERS),
        }
    }

    /// Goes through what was before the start as if it happened now. If somebody has called since
    /// the start, that has begun other 10 minutes, and this is not part of them.
    fn remember(&mut self, kind: Kind, past: &Past) {
        self.begin_anew(past.at);
        self.last_heard = self.last_heard.max(past.at);
        let entries = self.entries;
        self.wrote(past.at);
        if past.at < self.began {
            self.entries = entries;
        } else if past.is_call {
            let (calls, _) = self.calls(kind, past.line.is_some());
            *calls = calls.saturating_add(1);
        }
    }

    fn take(&mut self, record: RecordId) -> Option<Open> {
        let n = self.open.iter().position(|call| call.record == record)?;
        Some(self.open.swap_remove(n))
    }

    /// Nobody has called from here for so long that somebody else can have the place.
    fn is_free(&self, now: Duration) -> bool {
        let waits = !self.open.is_empty() || self.last_over.is_some();
        !waits && now >= self.last_heard.saturating_add(RECORD_DAY)
    }
}

impl Open {
    fn new(record: RecordId) -> Self {
        Self {
            record,
            counted: None,
            is_whole: false,
            is_written: false,
            waits: None,
        }
    }
}

/// Counted from two days before the start. So what was written the day before has a time as well,
/// and whatever is still at zero is over.
fn clock(since_start: Duration) -> Duration {
    let days = RECORD_DAY.saturating_add(RECORD_DAY);
    since_start.saturating_add(days)
}

#[cfg(test)]
mod tests;
