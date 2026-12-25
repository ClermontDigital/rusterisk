//! Whoever keeps the messages in `crates/engine`, as it promises to be. It writes nothing down, and
//! notices whether a message is what the caller has said.

use std::collections::{BTreeMap, BTreeSet};

use ::sound::Recorded;
use types::{
    ExtensionId, LegId, MessageEvent, MessageId, MessageOrder, RecordId, Repeatable,
    limits::SHORTEST_MESSAGE,
};

use crate::talk::{BLOCK, said_in};

/// What it says when somebody would leave a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Keeps {
    #[default]
    Everything,
    /// The mailbox is full.
    Nothing,
    /// The disk hangs.
    Silent,
}

/// A message that somebody has left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    pub extension: ExtensionId,
    /// The number of the caller, as it would stand in the list.
    pub number: Option<Box<str>>,
    /// Which phone has said it. `None`: nothing was said.
    pub who: Option<u16>,
    /// How many blocks of 20 ms have arrived, and how many there are from the first to the last.
    pub blocks: u32,
    pub length: u32,
}

struct Open {
    record: RecordId,
    left: Left,
    may_begin: bool,
    /// How many samples the phone had said before the message began, which can be in the middle of a
    /// block.
    before: Option<i64>,
    /// Those that have arrived, by their places.
    blocks: BTreeSet<u32>,
}

pub struct Mailbox {
    keeps: Keeps,
    open: BTreeMap<LegId, Open>,
    ids: Repeatable,
    pub left: Vec<Left>,
    pub complaints: Vec<String>,
}

impl Mailbox {
    pub fn new(keeps: Keeps, seed: u64) -> Self {
        Self {
            keeps,
            open: BTreeMap::new(),
            ids: Repeatable::new(seed),
            left: Vec::new(),
            complaints: Vec::new(),
        }
    }

    pub fn order(&mut self, order: MessageOrder) -> Option<MessageEvent> {
        match order {
            MessageOrder::Begin {
                leg,
                record,
                extension,
                number,
                ..
            } => {
                let new = Open {
                    record,
                    left: Left {
                        extension,
                        number,
                        who: None,
                        blocks: 0,
                        length: 0,
                    },
                    may_begin: self.keeps == Keeps::Everything,
                    before: None,
                    blocks: BTreeSet::new(),
                };
                if self.keeps != Keeps::Nothing && self.open.insert(leg, new).is_some() {
                    self.complain(format_args!("two messages of {leg:?}"));
                }
                match self.keeps {
                    Keeps::Everything => Some(MessageEvent::Go { leg }),
                    Keeps::Nothing => Some(MessageEvent::No { leg }),
                    Keeps::Silent => None,
                }
            }
            MessageOrder::End { leg } => {
                let Some(open) = self.open.remove(&leg) else {
                    self.complain(format_args!("the end of no message: {leg:?}"));
                    return None;
                };
                let seconds = open.left.length * BLOCK / 1000;
                if u64::from(seconds) < SHORTEST_MESSAGE.as_secs() {
                    return None;
                }
                let extension = open.left.extension;
                self.left.push(open.left);
                Some(MessageEvent::Left {
                    record: open.record,
                    extension,
                    message: MessageId::generate(&mut self.ids),
                    seconds,
                })
            }
        }
    }

    /// Sound is told to record this leg.
    pub fn begins(&mut self, leg: LegId) {
        if self.open.get(&leg).is_none_or(|open| !open.may_begin) {
            self.complain(format_args!("{leg:?} is recorded, and nobody said yes"));
        }
    }

    /// The end of a message and its last sound can cross.
    pub fn hears(&mut self, recorded: &Recorded) {
        let Some(open) = self.open.get_mut(&recorded.leg) else {
            return;
        };
        let Some((who, passed, blocks)) = said_in(&recorded.sound) else {
            return self.complain(format_args!("nobody has said {recorded:?}"));
        };
        let samples = 8 * BLOCK;
        let at = recorded.at / samples;
        // What is said at a time has to stand at that time, whatever gets lost on the way.
        let before = i64::from(passed) * i64::from(samples) - i64::from(recorded.at);
        let is_theirs = *open.left.who.get_or_insert(who) == who;
        let is_in_time = *open.before.get_or_insert(before) == before;
        open.blocks.extend(at..at + blocks);
        open.left.blocks = open.blocks.iter().map(|_| 1).sum();
        open.left.length = open.blocks.last().map_or(0, |last| last + 1);
        if !(is_theirs && is_in_time) {
            let at = recorded.at;
            self.complain(format_args!("block {passed} of {who} stands at {at}"));
        }
    }

    /// How many blocks have come of all who speak now.
    pub fn spoken(&self) -> u32 {
        self.open.values().map(|open| open.left.blocks).sum()
    }

    /// Those that nobody has ended.
    pub fn unended(&self) -> usize {
        self.open.len()
    }

    /// The engine starts again, and has nothing of them in memory.
    pub fn begins_anew(&mut self) {
        self.open.clear();
    }

    fn complain(&mut self, what: std::fmt::Arguments<'_>) {
        self.complaints.push(format!("messages: {what}"));
    }
}
