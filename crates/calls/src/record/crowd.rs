//! Which calls for help are written down one by one, and which are only counted.
//!
//! Whoever dials again and again must neither fill the disk nor hide the call of anybody else. So
//! the first calls of a phone are written at once, and after them there is one entry in a minute,
//! or later one in 10 minutes. It says how many calls came before it that have none. So each call
//! is in an entry of its own, or in one of these numbers.
//!
//! What has to wait is only here, and the last call of a phone always is written. If the engine
//! breaks down before that, the journal lacks what waits: of each phone the last entry of each call
//! that goes on and of the last one that is over, and the number of calls before it that have none.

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
        RECORD_WHOLE_OF_ADDRESS, RECORD_WHOLE_OF_DEVICE, RECORD_WHOLE_OF_STRANGERS, RECORD_WITHIN,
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

/// Who counts together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Device,
    Address,
    Strangers,
}

/// What counts together. All times are those of `clock`.
#[derive(Debug, Default)]
struct Count {
    /// The 10 minutes: when they began, and what there was since.
    began: Duration,
    calls: usize,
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
        let at = clock(now);
        let result = match whose {
            Whose::Here(id) => self.device(id).here.hear(at, Kind::Device, attempt),
            Whose::Elsewhere(id) => self.device(id).elsewhere.hear(at, Kind::Device, attempt),
            Whose::Address(address) => self.strangers.hear(at, *address, attempt),
            Whose::Nobody => self.strangers.all.hear(at, Kind::Strangers, attempt),
        };
        match result {
            Ok(attempt) => Some(attempt.entry(now)),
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
        if self.next_due().is_none_or(|due| due > now) {
            return Vec::new();
        }
        self.let_go(now, false)
    }

    /// The program is about to end, so nothing can wait any more.
    pub fn flush(&mut self, now: Duration) -> Vec<Entry> {
        self.let_go(now, true)
    }

    fn let_go(&mut self, now: Duration, all_of_it: bool) -> Vec<Entry> {
        let at = clock(now);
        let mut out = Vec::new();
        // What an address lets through can still have to wait with the others.
        let Strangers { addresses, all } = &mut self.strangers;
        for count in addresses.values_mut() {
            while let Some((attempt, is_over)) = count.due(at, all_of_it) {
                let record = attempt.record;
                let result = all.count.hear(at, Kind::Strangers, false, attempt);
                out.extend(result.ok().map(|attempt| attempt.entry(now)));
                if is_over {
                    all.count.over(record);
                }
            }
        }
        for group in self.groups() {
            while let Some((attempt, _)) = group.count.due(at, all_of_it) {
                out.push(attempt.entry(now));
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
        let at = clock(now);
        let mut out = Vec::new();
        self.past.retain(|id, _| devices.contains(id));
        self.devices.retain(|id, device| {
            let groups = [&mut device.here, &mut device.elsewhere];
            let is_calling = groups.iter().any(|group| !group.count.open.is_empty());
            if is_calling || devices.contains(id) {
                return true;
            }
            for group in groups {
                while let Some((attempt, _)) = group.count.due(at, true) {
                    out.push(attempt.entry(now));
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
                Caller::Stranger(_) | Caller::Trunk(_) => self.strangers.remember(now, &past),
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
                group.remember(&past);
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
        let attempt = count.hear(now, Kind::Address, at_once, attempt)?;
        let all = &mut self.all.count;
        all.hear(now, Kind::Strangers, is_first, attempt)
    }

    fn remember(&mut self, now: Duration, past: &Past) {
        if let Some(count) = self.place(now, past.address) {
            count.remember(past);
        }
        self.all.remember(past);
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

    fn remember(&mut self, past: &Past) {
        self.lines.entry(past.line).or_insert(past.at);
        self.count.remember(past);
    }
}

impl Kind {
    /// How many calls in 10 minutes are written whole.
    fn whole(self) -> usize {
        match self {
            Self::Device => RECORD_WHOLE_OF_DEVICE,
            Self::Address => RECORD_WHOLE_OF_ADDRESS,
            Self::Strangers => RECORD_WHOLE_OF_STRANGERS,
        }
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
        let mut call = match self.take(attempt.record) {
            Some(call) => call,
            None => self.begin(kind, &attempt),
        };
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

    /// A call that this has not heard of before.
    fn begin(&mut self, kind: Kind, attempt: &Attempt) -> Open {
        let is_whole = self.calls < kind.whole();
        // What an address has left out are no calls of the others.
        let more = match kind {
            Kind::Device | Kind::Address => attempt.more,
            Kind::Strangers => 0,
        };
        self.calls = self.calls.saturating_add(1).saturating_add(more as usize);
        Open {
            record: attempt.record,
            is_whole,
            is_written: false,
            waits: None,
        }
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
            self.entries = 0;
        }
        if now >= self.day_began.saturating_add(RECORD_DAY) {
            self.day_began = now;
            self.entries_of_day = 0;
        }
    }

    /// Goes through what was before the start as if it happened now. If somebody has called since
    /// the start, that has begun other 10 minutes, and this is not part of them.
    fn remember(&mut self, past: &Past) {
        self.begin_anew(past.at);
        self.last_heard = self.last_heard.max(past.at);
        let entries = self.entries;
        self.wrote(past.at);
        if past.at < self.began {
            self.entries = entries;
        } else if past.is_call {
            self.calls = self.calls.saturating_add(1);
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

/// Counted from two days before the start. So what was written the day before has a time as well,
/// and whatever is still at zero is over.
fn clock(since_start: Duration) -> Duration {
    let days = RECORD_DAY.saturating_add(RECORD_DAY);
    since_start.saturating_add(days)
}

#[cfg(test)]
mod tests;
