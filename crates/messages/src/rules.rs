//! Whether somebody may leave a message now, and where there is room for it.

use std::{collections::BTreeMap, time::Duration};

use types::{
    ExtensionId, LegId, MessageId, Timestamp,
    limits::{
        DISK_FREE_BYTES, HEARD_MESSAGES, MAILBOX_SHARE_OF_CALLER, MESSAGES_PER_CALLER,
        MESSAGES_PER_CALLER_WITHIN, NEW_MESSAGES, RECORDINGS, RECORDINGS_PER_CALLER,
        RECORDINGS_PER_MAILBOX, SMALL_MAILBOX_BYTES, VOICEMAIL_BYTES,
    },
};

use crate::{Recording, Sheet};

/// The number that somebody calls from. All who have none count as one caller of each mailbox, and
/// not as one for the whole office: hiding a number costs nothing, so whoever does it to fill the
/// count must not keep everybody else who shows none from every other mailbox.
type From = Option<Box<str>>;

/// Whether this is the caller who asks. One without a number is the same one only where they ask.
fn is_caller(asks: &Asks, from: &From, extension: ExtensionId) -> bool {
    *from == asks.from && (from.is_some() || extension == asks.extension)
}

/// A message that is on the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub from: From,
    pub is_heard: bool,
    /// What its files take.
    pub bytes: u64,
}

impl Known {
    pub fn new(sheet: &Sheet, bytes: u64) -> Self {
        Self {
            from: sheet.number.clone(),
            is_heard: sheet.heard,
            bytes,
        }
    }
}

/// Who wants to leave a message, and for whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asks {
    pub extension: ExtensionId,
    pub from: From,
}

/// What there is on the disk for messages.
#[derive(Debug, Clone, Copy)]
pub struct Space {
    /// So much may all of them take together.
    pub most: u64,
    /// So much is free now, whatever it is for.
    pub free: u64,
}

impl Space {
    pub fn free(free: u64) -> Self {
        Self {
            most: VOICEMAIL_BYTES,
            free,
        }
    }
}

/// Why nobody can leave a message now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum No {
    /// Too many are leaving one at this moment.
    Busy,
    /// This caller has left enough for now.
    TooOften,
    /// The mailbox has as many as it can have.
    MailboxFull,
    DiskFull,
}

impl No {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Busy => "too many messages are being left at once",
            Self::TooOften => "this caller has left too many messages",
            Self::MailboxFull => "the mailbox is full",
            Self::DiskFull => "there is no room for more messages",
        }
    }
}

/// All messages that there are, and those that somebody is leaving now.
#[derive(Debug, Default)]
pub struct Boxes {
    boxes: BTreeMap<ExtensionId, BTreeMap<MessageId, Known>>,
    open: BTreeMap<LegId, Asks>,
    /// Who has left one lately and for whom, and until when that counts. The oldest first.
    lately: Vec<(Duration, From, ExtensionId)>,
}

impl Boxes {
    /// One that was there when the engine began. `now` is the time since the start, and `wall` the
    /// same moment on the clock.
    pub fn found(
        &mut self,
        (now, wall): (Duration, Timestamp),
        extension: ExtensionId,
        id: MessageId,
        sheet: &Sheet,
        bytes: u64,
    ) {
        let age = wall.duration_since(sheet.left_at);
        // One from the future was left before the clock was set.
        let age = Duration::try_from(age).unwrap_or_default();
        if let Some(rest) = MESSAGES_PER_CALLER_WITHIN.checked_sub(age) {
            self.counts(now.saturating_add(rest), sheet.number.clone(), extension);
        }
        self.add(extension, id, Known::new(sheet, bytes));
    }

    fn counts(&mut self, until: Duration, from: From, extension: ExtensionId) {
        let place = self.lately.partition_point(|(at, ..)| *at <= until);
        self.lately.insert(place, (until, from, extension));
    }

    fn add(&mut self, extension: ExtensionId, id: MessageId, known: Known) {
        self.boxes.entry(extension).or_default().insert(id, known);
    }

    /// Whether this caller may leave a message now. If so, there is room for the longest one until
    /// `end`.
    pub fn begin(&mut self, now: Duration, leg: LegId, asks: Asks, space: Space) -> Result<(), No> {
        self.may_begin(now, &asks, space)?;
        self.open.insert(leg, asks);
        Ok(())
    }

    fn may_begin(&mut self, now: Duration, asks: &Asks, space: Space) -> Result<(), No> {
        let open =
            |counts: &dyn Fn(&Asks) -> bool| self.open.values().filter(|it| counts(it)).count();
        let in_box = open(&|it| it.extension == asks.extension);
        let from_caller = open(&|it| is_caller(asks, &it.from, it.extension));
        let both = open(&|it| it == asks);
        if self.open.len() >= RECORDINGS
            || in_box >= RECORDINGS_PER_MAILBOX
            || from_caller >= RECORDINGS_PER_CALLER
        {
            return Err(No::Busy);
        }
        self.lately.retain(|(until, ..)| *until > now);
        let lately = self.lately.iter();
        let lately = lately.filter(|(_, from, extension)| is_caller(asks, from, *extension));
        if lately.count() + from_caller >= MESSAGES_PER_CALLER {
            return Err(No::TooOften);
        }
        let known = || {
            self.boxes
                .get(&asks.extension)
                .into_iter()
                .flat_map(BTreeMap::values)
        };
        let new = known().filter(|it| !it.is_heard).count() + in_box;
        if new >= NEW_MESSAGES || known().count() + in_box >= NEW_MESSAGES + HEARD_MESSAGES {
            return Err(No::MailboxFull);
        }
        let of_caller = known().filter(|it| !it.is_heard && it.from == asks.from);
        if of_caller.count() + both >= NEW_MESSAGES / MAILBOX_SHARE_OF_CALLER {
            return Err(No::TooOften);
        }
        // Those that are open count with all that they can become, and so does this one.
        let of_open = |open: usize| (open as u64 + 1) * Recording::most_bytes();
        let kept = DISK_FREE_BYTES.saturating_add(of_open(self.open.len()));
        let in_mailbox = known().map(|it| it.bytes).sum::<u64>() + of_open(in_box);
        let in_all = self.bytes() + of_open(self.open.len());
        let has_room = in_all <= space.most || in_mailbox <= SMALL_MAILBOX_BYTES;
        if space.free < kept || !has_room {
            return Err(No::DiskFull);
        }
        Ok(())
    }

    /// Nobody leaves this one any more. Gives who has, for whom.
    pub fn end(&mut self, leg: LegId) -> Option<Asks> {
        self.open.remove(&leg)
    }

    /// For whom the message is that somebody is leaving there.
    pub fn speaks_to(&self, leg: LegId) -> Option<ExtensionId> {
        self.open.get(&leg).map(|asks| asks.extension)
    }

    /// It is on the disk.
    pub fn left(&mut self, now: Duration, asks: Asks, id: MessageId, bytes: u64) {
        let until = now.saturating_add(MESSAGES_PER_CALLER_WITHIN);
        self.counts(until, asks.from.clone(), asks.extension);
        let known = Known {
            from: asks.from,
            is_heard: false,
            bytes,
        };
        self.add(asks.extension, id, known);
    }

    pub fn heard(&mut self, extension: ExtensionId, id: MessageId) {
        let messages = self.boxes.get_mut(&extension);
        if let Some(known) = messages.and_then(|messages| messages.get_mut(&id)) {
            known.is_heard = true;
        }
    }

    pub fn deleted(&mut self, extension: ExtensionId, id: MessageId) {
        if let Some(messages) = self.boxes.get_mut(&extension) {
            messages.remove(&id);
        }
    }

    /// Everything of this extension is gone. Gives the legs on which somebody is leaving one for it.
    pub fn erased(&mut self, extension: ExtensionId) -> Vec<LegId> {
        self.boxes.remove(&extension);
        let open = self.open.iter();
        let open = open.filter(|(_, asks)| asks.extension == extension);
        open.map(|(leg, _)| *leg).collect()
    }

    /// What all messages take.
    pub fn bytes(&self) -> u64 {
        let all = self.boxes.values().flat_map(BTreeMap::values);
        all.map(|it| it.bytes).sum()
    }
}

#[cfg(test)]
mod tests;
