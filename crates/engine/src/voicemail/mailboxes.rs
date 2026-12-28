//! The messages on the disk, and those that somebody is leaving now.
//!
//! ```text
//! <extension>/<message>.part    grows as long as somebody speaks
//! <extension>/<message>.wav     the same once it is whole
//! <extension>/<message>.json    comes last, and only then there is a message
//! ```
//!
//! The server reads all of it. Only this writes it.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    time::Duration,
};

use messages::{Asks, Boxes, HEADER, No, Recording, Sheet, Space, header};
use tracing::{error, warn};
use types::{
    DeviceId, ExtensionId, Lane, LegId, MessageId, Now, Random, RecordId, Timestamp,
    limits::SHORTEST_MESSAGE,
};

use crate::files::{Files, save_name};

/// A sheet has about 200 bytes.
const LARGEST_SHEET: usize = 4 * 1024;
/// So many bytes of a recording are one second.
const BYTES_PER_SECOND: u64 = 16_000;

const PART: &str = "part";
const WAV: &str = "wav";
const JSON: &str = "json";
const NEW: &str = "json.new";

/// Somebody who would leave a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speaker {
    pub leg: LegId,
    pub record: RecordId,
    pub extension: ExtensionId,
    pub number: Option<Box<str>>,
    pub device: Option<DeviceId>,
}

/// What the server asks for. Each of them can come again, and then it does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Heard(ExtensionId, MessageId),
    Delete(ExtensionId, MessageId),
    /// Everything that there is for this extension, also what somebody says at this moment.
    Erase(ExtensionId),
}

/// A message that can be listened to now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    pub record: RecordId,
    pub extension: ExtensionId,
    pub message: MessageId,
    pub seconds: u32,
}

/// Why nobody can leave a message now.
#[derive(Debug)]
pub enum Why {
    Rule(No),
    Disk(io::Error),
}

impl From<io::Error> for Why {
    fn from(error: io::Error) -> Self {
        Self::Disk(error)
    }
}

/// A message that somebody is leaving.
struct Open {
    record: RecordId,
    message: MessageId,
    number: Option<Box<str>>,
    device: Option<DeviceId>,
    began: Timestamp,
    recording: Recording,
    /// The disk took no more. What it has by then is kept.
    is_stuck: bool,
}

pub struct Mailboxes<F> {
    files: F,
    /// So many bytes may all of them take together.
    most: u64,
    random: Box<dyn Random + Send>,
    boxes: Boxes,
    open: BTreeMap<LegId, Open>,
}

fn path(extension: ExtensionId, message: MessageId, kind: &str) -> String {
    format!("{extension}/{message}.{kind}")
}

impl<F: Files> Mailboxes<F> {
    /// Looks at everything that is there, and takes away what was never finished.
    pub fn open(files: F, most: u64, random: Box<dyn Random + Send>, now: Now) -> io::Result<Self> {
        let names = files.names("")?;
        let mut mailboxes = Self {
            files,
            most,
            random,
            boxes: Boxes::default(),
            open: BTreeMap::new(),
        };
        // Whatever else there is, such as `lost+found`, is not ours.
        for extension in names
            .iter()
            .filter_map(|name| ExtensionId::parse(name).ok())
        {
            if let Err(error) = mailboxes.look(extension, now) {
                // What cannot be read of it does not count, and the server says what is wrong
                // with it.
                warn!(%extension, %error, "a mailbox cannot be read, or not all of it");
            }
        }
        Ok(mailboxes)
    }

    /// Counts the messages of a mailbox. One that cannot be read does not keep the others from
    /// being counted, or the mailbox would take more than it may: what comes back is the first
    /// thing that went wrong, after all of them were looked at.
    fn look(&mut self, extension: ExtensionId, now: Now) -> io::Result<()> {
        let names = self.files.names(&extension.to_string())?;
        let names: BTreeSet<String> = names.into_iter().collect();
        let has = |message: MessageId, kind: &str| {
            let name = format!("{message}.{kind}");
            names.contains(&name)
        };
        let mut first = Ok(());
        for name in &names {
            let Some((id, kind)) = name.split_once('.') else {
                continue;
            };
            let Ok(message) = MessageId::parse(id) else {
                continue;
            };
            // After a power cut in the middle of a deletion, either of the two can still be there.
            let is_rest = match kind {
                PART | NEW => true,
                WAV => !has(message, JSON),
                JSON => !has(message, WAV),
                _ => false,
            };
            let looked = if is_rest {
                self.files.remove(&path(extension, message, kind))
            } else if kind == JSON {
                self.found(extension, message, now)
            } else {
                Ok(())
            };
            if first.is_ok() {
                first = looked;
            }
        }
        first
    }

    fn found(&mut self, extension: ExtensionId, message: MessageId, now: Now) -> io::Result<()> {
        // One that makes no sense stays, because somebody may still find out what it was.
        if let Some(sheet) = self.sheet(extension, message)? {
            let bytes = self.bytes(extension, message)?;
            let now = (now.since_start, now.wall);
            self.boxes.found(now, extension, message, &sheet, bytes);
        }
        Ok(())
    }

    /// `None`: there is no such message, or nobody can read what is written about it.
    fn sheet(&self, extension: ExtensionId, message: MessageId) -> io::Result<Option<Sheet>> {
        let path = path(extension, message, JSON);
        let text = self.files.read(&path, LARGEST_SHEET)?;
        Ok(text.and_then(|text| Sheet::read(&text)))
    }

    /// What its two files take.
    fn bytes(&self, extension: ExtensionId, message: MessageId) -> io::Result<u64> {
        let size = |kind| self.files.size(&path(extension, message, kind));
        Ok(size(WAV)?.unwrap_or_default() + size(JSON)?.unwrap_or_default())
    }

    pub fn is_idle(&self) -> bool {
        self.open.is_empty()
    }

    /// All who are leaving one now.
    pub fn speakers(&self) -> Vec<LegId> {
        self.open.keys().copied().collect()
    }

    /// If it goes well, there is room for the longest message.
    pub fn begin(&mut self, now: Now, speaker: Speaker) -> Result<(), Why> {
        let Speaker {
            leg,
            record,
            extension,
            number,
            device,
        } = speaker;
        // The exchange never asks for one on a call for help. This is the second one that says no.
        if leg.lane == Lane::Emergency || self.open.contains_key(&leg) {
            return Err(Why::Rule(No::Busy));
        }
        let number = number.and_then(|number| Sheet::number(&number));
        let asks = Asks {
            extension,
            from: number.clone(),
        };
        let space = Space {
            most: self.most,
            free: self.files.free()?,
        };
        self.boxes
            .begin(now.since_start, leg, asks, space)
            .map_err(Why::Rule)?;
        let message = MessageId::generate(&mut *self.random);
        if let Err(error) = self.create(extension, message) {
            self.boxes.end(leg);
            self.throw_away(extension, message);
            return Err(error.into());
        }
        let open = Open {
            record,
            message,
            number,
            device,
            began: now.wall,
            recording: Recording::default(),
            is_stuck: false,
        };
        self.open.insert(leg, open);
        Ok(())
    }

    fn create(&self, extension: ExtensionId, message: MessageId) -> io::Result<()> {
        let part = path(extension, message, PART);
        self.files.make_folder(&extension.to_string())?;
        self.files.create(&part)?;
        // Nobody knows yet how long it will be.
        self.files.append(&part, &[0; HEADER])
    }

    /// What somebody has said, in A-law. `at` is its place in the message.
    pub fn says(&mut self, leg: LegId, at: u32, sound: &[u8]) {
        if let Some(open) = self.open.get_mut(&leg).filter(|open| !open.is_stuck) {
            open.recording.add(at, sound);
        }
    }

    /// Writes down what has come. Gives those who can say no more, each of them once.
    pub fn write(&mut self) -> Vec<LegId> {
        let mut stuck = Vec::new();
        for (leg, open) in self.open.iter_mut().filter(|(_, open)| !open.is_stuck) {
            let Some(extension) = self.boxes.speaks_to(*leg) else {
                continue;
            };
            let ready = open.recording.ready();
            let part = path(extension, open.message, PART);
            if !ready.is_empty()
                && let Err(error) = self.files.append(&part, &ready)
            {
                error!(%extension, %error, "the disk takes no more of a message");
                open.is_stuck = true;
                stuck.push(*leg);
            }
        }
        stuck
    }

    /// Nobody speaks there any more. `None`: there is no message, because hardly anything was said or
    /// the disk did not take it.
    pub fn end(&mut self, now: Now, leg: LegId) -> Option<Left> {
        let open = self.open.remove(&leg)?;
        let asks = self.boxes.end(leg)?;
        let (extension, message, record) = (asks.extension, open.message, open.record);
        match self.keep(extension, open) {
            Ok(Some((seconds, bytes))) => {
                self.boxes.left(now.since_start, asks, message, bytes);
                Some(Left {
                    record,
                    extension,
                    message,
                    seconds,
                })
            }
            Ok(None) => {
                self.throw_away(extension, message);
                None
            }
            Err(error) => {
                error!(%extension, %error, "a message is lost");
                self.throw_away(extension, message);
                None
            }
        }
    }

    /// Gives how many seconds it has, and how many bytes.
    fn keep(&self, extension: ExtensionId, mut open: Open) -> io::Result<Option<(u32, u64)>> {
        let path = |kind| path(extension, open.message, kind);
        let (part, wav) = (path(PART), path(WAV));
        if !open.is_stuck
            && let Err(error) = self.files.append(&part, &open.recording.rest())
        {
            warn!(%extension, %error, "the end of a message is missing");
        }
        // What the disk says counts, because it can have taken a part of what it has refused.
        let size = self.files.size(&part)?.unwrap_or_default();
        let sound = size.saturating_sub(HEADER as u64) & !1;
        let length = Duration::from_millis(sound * 1000 / BYTES_PER_SECOND);
        if length < SHORTEST_MESSAGE {
            return Ok(None);
        }
        let sound = u32::try_from(sound).map_err(io::Error::other)?;
        self.files.write_over(&part, &header(sound))?;
        self.files.save(&part)?;
        self.files.rename(&part, &wav)?;
        // Before the sheet, or a power cut could leave one that is about nothing.
        save_name(&self.files, &wav)?;
        let seconds = length.as_secs_f64().round() as u32;
        let sheet = Sheet {
            left_at: open.began,
            seconds,
            number: open.number,
            device: open.device,
            heard: false,
        };
        self.write_sheet(extension, open.message, &sheet)?;
        Ok(Some((seconds, self.bytes(extension, open.message)?)))
    }

    /// Puts it in the place of the old one, or fails and leaves that one there.
    fn write_sheet(
        &self,
        extension: ExtensionId,
        message: MessageId,
        sheet: &Sheet,
    ) -> io::Result<()> {
        let path = |kind| path(extension, message, kind);
        let (json, new) = (path(JSON), path(NEW));
        self.files.remove(&new)?;
        self.files.create(&new)?;
        self.files.append(&new, &sheet.write())?;
        self.files.save(&new)?;
        self.files.rename(&new, &json)?;
        save_name(&self.files, &json)
    }

    /// Whatever there is of a message that did not become one. If this fails as well, the next start
    /// does it.
    fn throw_away(&self, extension: ExtensionId, message: MessageId) {
        for kind in [NEW, JSON, WAV, PART] {
            let _ = self.files.remove(&path(extension, message, kind));
        }
    }

    /// Goes well only when it is on the disk. Gives those who can say no more, because what they say
    /// is for nobody.
    pub fn change(&mut self, change: Change) -> (io::Result<()>, Vec<LegId>) {
        match change {
            Change::Heard(extension, message) => (self.heard(extension, message), Vec::new()),
            Change::Delete(extension, message) => (self.delete(extension, message), Vec::new()),
            Change::Erase(extension) => {
                let speakers = self.boxes.erased(extension);
                for leg in &speakers {
                    self.boxes.end(*leg);
                    self.open.remove(leg);
                }
                (self.erase(extension), speakers)
            }
        }
    }

    fn heard(&mut self, extension: ExtensionId, message: MessageId) -> io::Result<()> {
        let json = path(extension, message, JSON);
        let Some(text) = self.files.read(&json, LARGEST_SHEET)? else {
            // It was deleted meanwhile.
            return Ok(());
        };
        let sheet = Sheet::read(&text);
        let sheet = sheet.ok_or_else(|| io::Error::other("nobody can read the message"))?;
        if !sheet.heard {
            let sheet = Sheet {
                heard: true,
                ..sheet
            };
            self.write_sheet(extension, message, &sheet)?;
        }
        self.boxes.heard(extension, message);
        Ok(())
    }

    fn delete(&mut self, extension: ExtensionId, message: MessageId) -> io::Result<()> {
        // First what makes it a message.
        let removed = [JSON, NEW, WAV].iter().try_for_each(|kind| {
            let path = path(extension, message, kind);
            self.files.remove(&path)
        });
        let saved = removed.and_then(|()| self.files.save(&extension.to_string()));
        if_there(saved)?;
        self.boxes.deleted(extension, message);
        Ok(())
    }

    fn erase(&self, extension: ExtensionId) -> io::Result<()> {
        let folder = extension.to_string();
        for name in self.files.names(&folder)? {
            self.files.remove(&format!("{folder}/{name}"))?;
        }
        self.files.remove_folder(&folder)?;
        self.files.save("")
    }
}

/// Goes well if there is no such folder.
fn if_there(done: io::Result<()>) -> io::Result<()> {
    match done {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

#[cfg(test)]
mod tests;
