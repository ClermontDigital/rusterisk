//! Which calls for help are written down one by one, and which are only counted.
//!
//! Whoever dials again and again must neither fill the disk nor hide the call of anybody else. So
//! the first calls of a phone are written at once, and after them there is one entry in a minute,
//! or later one in 10 minutes. It says how many calls came before it that have none. So each call
//! is in an entry of its own, or in one of these numbers.
//!
//! What has to wait is only here, and the last call of a phone always is written. Nothing waits for
//! longer than 10 minutes, or 20 if it is from a stranger, however many others call meanwhile. If
//! the engine breaks down before that, the journal lacks what waits: of each phone the last entry of
//! each call that goes on and of the last one that is over, and the number of calls before it that
//! have none.

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
    net::IpAddr,
    time::Duration,
};

use link::Entry;
use types::{
    Caller, DeviceId, GivenName, RecordId, Timestamp, TrunkId, WayIn, Where,
    limits::{
        DEVICES, RECORD_A_DAY, RECORD_DAY, RECORD_MOST, RECORD_SELDOM, RECORD_THEN_EVERY,
        RECORD_WHOLE_OF_ADDRESS, RECORD_WHOLE_OF_DEVICE, RECORD_WHOLE_OF_STRANGERS, RECORD_WITHIN,
        SENTENCE_PROTECTED, SENTENCE_PROTECTED_WITHIN, STRANGERS_COUNTED,
    },
};

use super::{Attempt, Earlier, LeftOut, seconds};

/// With whom a call counts. That stays so to its end, wherever its phone signs in meanwhile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Whose {
    /// A device at its home.
    Here(DeviceId),
    /// The same device at all its other addresses.
    Elsewhere(DeviceId),
    /// Somebody on a local network who has not signed in, by the address. `None`: there is no place
    /// for one more address, so this one counts only together with all others.
    Local(Option<IpAddr>),
    /// The same over TLS, by the name that was given. Nobody has proved it, so nothing here counts
    /// for the phone of that name.
    OverTls(Option<GivenName>),
}

/// All that is known about who has called for help, and what waits to be written.
#[derive(Debug, Default)]
pub struct Crowd {
    devices: BTreeMap<DeviceId, Device>,
    /// Those who have not signed in, once for each way in. So however many calls come over the
    /// internet, those from a local network have all that is there for them.
    local: Strangers<IpAddr>,
    over_tls: Strangers<GivenName>,
    /// Nothing that waits can be written before this.
    next: Option<Duration>,
}

/// What is written down now. Whoever asks has this list, and each thing is in it as soon as it is
/// taken out. So nothing of it is lost if something breaks before the end.
#[derive(Debug, Default)]
pub struct Written {
    pub attempts: Vec<Attempt>,
    /// After how many more of them something breaks.
    #[cfg(test)]
    pub fuse: Option<u32>,
}

impl Written {
    fn add(&mut self, attempt: Attempt) {
        self.attempts.push(attempt);
        #[cfg(test)]
        crate::leg::burn(&mut self.fuse);
    }
}

/// Apart, so that somebody who has the password uses up nothing of the phone itself.
#[derive(Debug, Default)]
struct Device {
    here: Group,
    elsewhere: Group,
}

/// Those who have come in by one way, and what tells them apart there.
#[derive(Debug)]
struct Strangers<K> {
    /// Whoever has a place keeps it until 24 hours after the last call.
    single: BTreeMap<K, Count>,
    /// What the single ones let through, and all from those that have no place.
    all: Group,
}

impl<K> Default for Strangers<K> {
    fn default() -> Self {
        Self {
            single: BTreeMap::new(),
            all: Group::default(),
        }
    }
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
    Stranger,
    AllStrangers,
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
    /// Calls that are over, since the last entry that was written.
    left_out: LeftOut,
    sentence: Sentence,
}

/// How long somebody has heard that no line can take their call. It is time and not a number of
/// calls, so somebody who hangs up after a moment and dials again loses nothing by it.
#[derive(Debug, Default)]
struct Sentence {
    /// The 10 minutes.
    began: Duration,
    /// How much there was in them until `counted`.
    used: Duration,
    counted: Duration,
    /// How many of their calls hear it since then.
    calls: u32,
}

#[derive(Debug)]
struct Open {
    record: RecordId,
    /// It is one of the first, so none of its entries has to wait for a minute.
    is_whole: bool,
    /// It has an entry already.
    is_written: bool,
    /// Since when something of it waits here, in seconds of `clock`. More would need more room.
    since: u32,
    waits: Option<Attempt>,
}

/// An entry from before the start.
#[derive(Debug)]
struct Past {
    at: Duration,
    line: Option<TrunkId>,
    /// It is the first one of its call.
    is_call: bool,
}

impl Crowd {
    /// `is_at_home` says this of a device that calls from this address.
    pub fn whose(&mut self, now: Duration, by: &Caller, address: Where, is_at_home: bool) -> Whose {
        let now = clock(now);
        match by {
            Caller::Device(id) if self.has_place(id) => {
                if is_at_home {
                    Whose::Here(id.clone())
                } else {
                    Whose::Elsewhere(id.clone())
                }
            }
            Caller::Stranger(WayIn::Tls(given)) => Whose::OverTls(self.over_tls.place(now, given)),
            // Only names that nobody has proved have a place there, and nothing over the internet
            // takes one from an address on a local network.
            Caller::Device(_) if address.is_encrypted() => Whose::OverTls(None),
            Caller::Device(_) | Caller::Stranger(WayIn::LocalNetwork) | Caller::Trunk(_) => {
                Whose::Local(self.local.place(now, &address.ip()))
            }
        }
    }

    fn has_place(&self, id: &DeviceId) -> bool {
        self.devices.contains_key(id) || self.devices.len() < DEVICES
    }

    /// Something about a call. If it is not written now, it waits.
    pub fn hear(&mut self, now: Duration, whose: &Whose, attempt: Attempt, out: &mut Written) {
        let at = clock(now);
        let result = match whose {
            Whose::Here(id) => self.device(id).here.hear(at, Kind::Device, attempt),
            Whose::Elsewhere(id) => self.device(id).elsewhere.hear(at, Kind::Device, attempt),
            Whose::Local(address) => self.local.hear(at, address.as_ref(), attempt),
            Whose::OverTls(given) => self.over_tls.hear(at, given.as_ref(), attempt),
        };
        match result {
            Ok(attempt) => out.add(attempt),
            Err(until) => self.next = Some(self.next.map_or(until, |next| next.min(until))),
        }
    }

    /// Nothing more comes about this call.
    pub fn over(&mut self, whose: &Whose, record: RecordId) {
        match whose {
            Whose::Here(id) => self.device(id).here.count.over(record),
            Whose::Elsewhere(id) => self.device(id).elsewhere.count.over(record),
            Whose::Local(address) => self.local.over(address.as_ref(), record),
            Whose::OverTls(given) => self.over_tls.over(given.as_ref(), record),
        }
    }

    /// Whether whoever this is has some of the time left in which nobody takes a place from them.
    /// Somebody that nothing is known about has all of it.
    pub fn has_time(&mut self, now: Duration, whose: &Whose) -> bool {
        let sentence = self.sentence(whose);
        sentence.is_none_or(|sentence| sentence.has_time(clock(now)))
    }

    /// One more of their calls hears the sentence.
    pub fn listens(&mut self, now: Duration, whose: &Whose) {
        if let Some(sentence) = self.sentence(whose) {
            sentence.begins(clock(now));
        }
    }

    /// And one does not hear it any more.
    pub fn has_listened(&mut self, now: Duration, whose: &Whose) {
        if let Some(sentence) = self.sentence(whose) {
            sentence.ends(clock(now));
        }
    }

    /// It makes no place in a table for anybody.
    fn sentence(&mut self, whose: &Whose) -> Option<&mut Sentence> {
        let count = match whose {
            Whose::Here(id) => &mut self.devices.get_mut(id)?.here.count,
            Whose::Elsewhere(id) => &mut self.devices.get_mut(id)?.elsewhere.count,
            Whose::Local(address) => self.local.single.get_mut(address.as_ref()?)?,
            Whose::OverTls(given) => self.over_tls.single.get_mut(given.as_ref()?)?,
        };
        Some(&mut count.sentence)
    }

    /// When to call `due`.
    pub fn next_due(&self) -> Option<Duration> {
        let start = clock(Duration::ZERO);
        self.next.map(|next| next.saturating_sub(start))
    }

    /// What has waited long enough.
    pub fn due(&mut self, now: Duration, out: &mut Written) {
        if self.next_due().is_some_and(|due| due <= now) {
            self.let_go(now, false, out);
        }
    }

    /// The program is about to end, so nothing can wait any more.
    pub fn flush(&mut self, now: Duration, out: &mut Written) {
        self.let_go(now, true, out);
    }

    fn let_go(&mut self, now: Duration, all_of_it: bool, out: &mut Written) {
        let now = clock(now);
        self.local.let_go(now, all_of_it, out);
        self.over_tls.let_go(now, all_of_it, out);
        for group in self.groups() {
            while let Some((attempt, _)) = group.count.due(now, all_of_it) {
                out.add(attempt);
            }
        }
        self.look_ahead();
    }

    fn look_ahead(&mut self) {
        let groups = self.groups().filter_map(|group| group.count.next_due());
        let groups = groups.min();
        let single = [self.local.next_due(), self.over_tls.next_due()];
        self.next = single.into_iter().flatten().chain(groups).min();
    }

    /// Only these devices and lines are in the site, and all others give their places back, also the
    /// names that somebody has given. What waits of such a device is written now, and what waits of
    /// such a name goes on to all others over TLS. Whoever calls just now stays until the site
    /// changes again.
    pub fn keep_only(
        &mut self,
        now: Duration,
        devices: &BTreeSet<&DeviceId>,
        lines: &BTreeSet<TrunkId>,
        out: &mut Written,
    ) {
        let now = clock(now);
        self.devices.retain(|id, device| {
            let groups = [&mut device.here, &mut device.elsewhere];
            let is_calling = groups.iter().any(|group| group.count.is_calling());
            if is_calling || devices.contains(id) {
                return true;
            }
            for group in groups {
                while let Some((attempt, _)) = group.count.due(now, true) {
                    out.add(attempt);
                }
            }
            false
        });
        for group in self.groups() {
            let is_there = |line: TrunkId| lines.contains(&line);
            group.lines.retain(|line, _| line.is_none_or(is_there));
        }
        let names: BTreeSet<_> = devices.iter().map(|id| id.as_str()).collect();
        let is_there = |given: &GivenName| names.contains(given.as_str());
        self.over_tls.keep_only(now, is_there, out);
        self.look_ahead();
    }

    /// What the disk has from before the start, the oldest first. Without it, everybody would begin
    /// anew with each start.
    pub fn remember(&mut self, now: Duration, wall: Timestamp, entries: Vec<Earlier>) {
        let mut calls = BTreeSet::new();
        for earlier in entries {
            let Entry::Emergency {
                record,
                by,
                address,
                tried,
                ..
            } = earlier.entry
            else {
                continue;
            };
            // Somebody may have set the clock back since.
            let age = wall.duration_since(earlier.at);
            let age = Duration::try_from(age).unwrap_or_default();
            if age >= RECORD_DAY {
                continue;
            }
            let past = Past {
                at: clock(now).saturating_sub(age),
                line: tried.map(|tried| tried.trunk),
                is_call: calls.insert(record),
            };
            match self.whose(now, &by, address, earlier.is_at_home) {
                Whose::Here(id) => self.device(&id).here.remember(&past),
                Whose::Elsewhere(id) => self.device(&id).elsewhere.remember(&past),
                Whose::Local(address) => self.local.remember(address, &past),
                Whose::OverTls(given) => self.over_tls.remember(given, &past),
            }
        }
    }

    fn device(&mut self, id: &DeviceId) -> &mut Device {
        self.devices.entry(id.clone()).or_default()
    }

    /// All but the single ones of those who have not signed in.
    fn groups(&mut self) -> impl Iterator<Item = &mut Group> {
        let devices = self.devices.values_mut();
        let devices = devices.flat_map(|device| [&mut device.here, &mut device.elsewhere]);
        devices.chain([&mut self.local.all, &mut self.over_tls.all])
    }
}

impl<K: Ord + Clone> Strangers<K> {
    /// Gives back who that is if there is a place.
    fn place(&mut self, now: Duration, who: &K) -> Option<K> {
        let is_there = self.single.contains_key(who);
        if !is_there && self.single.len() >= STRANGERS_COUNTED {
            self.single.retain(|_, count| !count.is_free(now));
        }
        if !is_there && self.single.len() >= STRANGERS_COUNTED {
            return None;
        }
        self.single.entry(who.clone()).or_default();
        Some(who.clone())
    }

    fn hear(
        &mut self,
        now: Duration,
        who: Option<&K>,
        attempt: Attempt,
    ) -> Result<Attempt, Duration> {
        let Some(who) = who else {
            return self.all.hear(now, Kind::AllStrangers, attempt);
        };
        let is_first = self.all.is_first(now, attempt.line());
        let count = self.single.entry(who.clone()).or_default();
        // What the others have heard of once, they hear to its end. So a call without an entry is
        // counted either here or there, and never twice.
        let at_once = is_first || count.has_written(attempt.record);
        let attempt = count.hear(now, Kind::Stranger, at_once, attempt)?;
        let all = &mut self.all.count;
        all.hear(now, Kind::AllStrangers, is_first, attempt)
    }

    fn over(&mut self, who: Option<&K>, record: RecordId) {
        if let Some(count) = who.and_then(|who| self.single.get_mut(who)) {
            count.over(record);
        }
        self.all.count.over(record);
    }

    fn let_go(&mut self, now: Duration, all_of_it: bool, out: &mut Written) {
        for count in self.single.values_mut() {
            count.pass_on(now, all_of_it, &mut self.all.count, out);
        }
    }

    /// Of the single ones.
    fn next_due(&self) -> Option<Duration> {
        self.single.values().filter_map(Count::next_due).min()
    }

    fn keep_only(&mut self, now: Duration, is_there: impl Fn(&K) -> bool, out: &mut Written) {
        let Self { single, all } = self;
        single.retain(|who, count| {
            if count.is_calling() || is_there(who) {
                return true;
            }
            count.pass_on(now, true, &mut all.count, out);
            false
        });
    }

    /// `None`: there is no place for whoever that was.
    fn remember(&mut self, who: Option<K>, past: &Past) {
        if let Some(who) = who {
            self.single.entry(who).or_default().remember(past);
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
            Self::Stranger => RECORD_WHOLE_OF_ADDRESS,
            Self::AllStrangers => RECORD_WHOLE_OF_STRANGERS,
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
        let known = self.take(attempt.record);
        let is_new = known.is_none();
        let mut call = known.unwrap_or_else(|| self.begin(kind, &attempt));
        // Of one call, only the newest waits. If somebody had answered, a number says that now.
        if let Some(older) = call.waits.take() {
            let is_answer = older.connected && !attempt.connected;
            attempt.left_out.add(older.left_out);
            attempt.left_out.add(LeftOut {
                connected: u32::from(is_answer),
                ..LeftOut::default()
            });
        } else {
            call.since = seconds(Duration::ZERO, now);
        }
        let until = self.until(&call);
        let result = if at_once || until <= now {
            call.is_written = true;
            // So the one that is over is not the last one any more. A call that has gone on all the
            // time says nothing about that.
            if is_new && let Some(older) = self.last_over.take() {
                self.leave_out(*older);
            }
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
        // What a single one has left out are no calls of the others.
        let more = match kind {
            Kind::Device | Kind::Stranger => attempt.left_out.calls,
            Kind::AllStrangers => 0,
        };
        self.calls = self.calls.saturating_add(1).saturating_add(more as usize);
        Open {
            record: attempt.record,
            is_whole,
            is_written: false,
            since: 0,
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
        let (until, _, place) = self.first()?;
        if until > now && !any {
            return None;
        }
        self.begin_anew(now);
        let Some(place) = place else {
            let call = self.last_over.take()?;
            return Some((self.write(now, call.waits?), true));
        };
        let call = self.open.get_mut(place)?;
        call.is_written = true;
        let attempt = call.waits.take()?;
        Some((self.write(now, attempt), false))
    }

    /// Gives `all` what one of them lets through now, or `any`. Some of it can still have to wait
    /// there, and the rest is to be written.
    fn pass_on(&mut self, now: Duration, any: bool, all: &mut Self, out: &mut Written) {
        while let Some((attempt, is_over)) = self.due(now, any) {
            let record = attempt.record;
            if let Ok(attempt) = all.hear(now, Kind::AllStrangers, false, attempt) {
                out.add(attempt);
            }
            if is_over {
                all.over(record);
            }
        }
    }

    fn next_due(&self) -> Option<Duration> {
        self.first().map(|(until, ..)| until)
    }

    /// Of all that waits here, what is written first: when that is, since when it waits, and the
    /// place of its call in `open`. `None` in there: the call is over. If several can be written at
    /// the same time, the one that has waited longest comes first.
    fn first(&self) -> Option<(Duration, u32, Option<usize>)> {
        let open = self.open.iter().enumerate();
        let open = open.map(|(place, call)| (Some(place), call));
        let over = self.last_over.as_deref().map(|call| (None, call));
        let calls = open.chain(over).filter(|(_, call)| call.waits.is_some());
        let calls = calls.map(|(place, call)| (self.until(call), call.since, place));
        calls.min()
    }

    /// When the next entry about this call can be written.
    fn until(&self, call: &Open) -> Duration {
        let pause = if self.entries_of_day >= RECORD_A_DAY {
            RECORD_SELDOM
        } else if call.is_whole {
            Duration::ZERO
        } else {
            RECORD_THEN_EVERY
        };
        let mut until = self.last_written.saturating_add(pause);
        if self.entries >= RECORD_MOST {
            until = until.max(self.began.saturating_add(RECORD_WITHIN));
        }
        // Each entry about others makes the pause begin anew, but never for longer than this.
        let since = Duration::from_secs(call.since.into());
        until.min(since.saturating_add(RECORD_SELDOM))
    }

    /// With this go the numbers of those that were left out.
    fn write(&mut self, now: Duration, mut attempt: Attempt) -> Attempt {
        attempt.left_out.add(mem::take(&mut self.left_out));
        self.wrote(now);
        attempt
    }

    fn wrote(&mut self, at: Duration) {
        self.entries = self.entries.saturating_add(1);
        self.entries_of_day = self.entries_of_day.saturating_add(1);
        self.last_written = self.last_written.max(at);
    }

    /// What waits of this call is not written any more. If it has no other entry, it counts, and an
    /// answer counts in any case.
    fn leave_out(&mut self, call: Open) {
        let Some(attempt) = call.waits else {
            return;
        };
        self.left_out.add(attempt.left_out);
        self.left_out.add(LeftOut {
            calls: u32::from(!call.is_written),
            tried: u32::from(!call.is_written && attempt.line().is_some()),
            connected: u32::from(attempt.connected),
        });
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
    /// the start, that has begun other 10 minutes, and this is not part of them. The day is the one
    /// that had begun before.
    fn remember(&mut self, past: &Past) {
        self.begin_anew(past.at);
        self.day_began = self.day_began.min(past.at);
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

    /// Whether one of these calls goes on, or somebody hears in it that there is no line.
    fn is_calling(&self) -> bool {
        !self.open.is_empty() || self.sentence.calls > 0
    }

    /// Nobody has called from here for so long that somebody else can have the place.
    fn is_free(&self, now: Duration) -> bool {
        let is_in_use = self.is_calling() || self.last_over.is_some();
        !is_in_use && now >= self.last_heard.saturating_add(RECORD_DAY)
    }
}

impl Sentence {
    fn is_over(&self, now: Duration) -> bool {
        now >= self.began.saturating_add(SENTENCE_PROTECTED_WITHIN)
    }

    fn used(&self, now: Duration) -> Duration {
        let since = now.saturating_sub(self.counted);
        self.used.saturating_add(since.saturating_mul(self.calls))
    }

    fn has_time(&self, now: Duration) -> bool {
        self.is_over(now) || self.used(now) < SENTENCE_PROTECTED
    }

    /// The 10 minutes begin with a call, and not when the last ones were over.
    fn begins(&mut self, now: Duration) {
        self.count(now);
        if self.is_over(now) {
            (self.began, self.used) = (now, Duration::ZERO);
        }
        self.calls = self.calls.saturating_add(1);
    }

    fn ends(&mut self, now: Duration) {
        self.count(now);
        self.calls = self.calls.saturating_sub(1);
    }

    fn count(&mut self, now: Duration) {
        (self.used, self.counted) = (self.used(now), now);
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
