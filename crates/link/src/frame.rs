//! Messages as bytes: a length of 4 bytes, big endian, and then JSON.

use std::marker::PhantomData;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;
use types::{
    Timestamp,
    limits::{APPLY_BYTES, MESSAGE_BYTES},
};

use crate::{Event, Order, Store};

const LENGTH: usize = 4;

#[derive(Debug, Error)]
pub enum FrameError {
    /// What comes after this makes no sense any more, so the connection has to be closed.
    #[error("a message of {0} bytes, which nobody may send")]
    Length(usize),
    #[error("a message could not be written: {0}")]
    Write(serde_json::Error),
}

/// A message that came whole and cannot be read. The next one is not affected.
#[derive(Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// An entry of a newer engine. The server keeps it as it is and confirms it, or it would come
    /// again for ever.
    Entry {
        store: Store,
        seq: u64,
        at: Timestamp,
        json: Box<str>,
    },
    /// A site that the engine has to refuse.
    Site {
        revision: u64,
        why: Box<str>,
    },
    Other {
        why: Box<str>,
    },
}

/// `Order` or `Event`.
pub trait Message: Serialize + DeserializeOwned {
    /// The longest that any of them can be.
    const LONGEST: usize;

    /// The longest that this one can be.
    fn longest(&self) -> usize;

    /// What can be said about a message that could not be read.
    fn unreadable(json: &[u8], why: Box<str>) -> Unreadable;
}

impl Message for Order {
    const LONGEST: usize = APPLY_BYTES;

    fn longest(&self) -> usize {
        match self {
            Self::Apply { .. } => APPLY_BYTES,
            _ => MESSAGE_BYTES,
        }
    }

    fn unreadable(json: &[u8], why: Box<str>) -> Unreadable {
        #[derive(Deserialize)]
        enum Part {
            Apply { site: Revision },
        }
        #[derive(Deserialize)]
        struct Revision {
            revision: u64,
        }
        match serde_json::from_slice(json) {
            Ok(Part::Apply { site }) => Unreadable::Site {
                revision: site.revision,
                why,
            },
            Err(_) => Unreadable::Other { why },
        }
    }
}

impl Message for Event {
    const LONGEST: usize = MESSAGE_BYTES;

    fn longest(&self) -> usize {
        MESSAGE_BYTES
    }

    fn unreadable(json: &[u8], why: Box<str>) -> Unreadable {
        #[derive(Deserialize)]
        enum Part {
            Journal {
                store: Store,
                seq: u64,
                at: Timestamp,
                entry: serde_json::Value,
            },
        }
        match serde_json::from_slice(json) {
            Ok(Part::Journal {
                store,
                seq,
                at,
                entry,
            }) => Unreadable::Entry {
                store,
                seq,
                at,
                json: entry.to_string().into(),
            },
            Err(_) => Unreadable::Other { why },
        }
    }
}

/// The bytes to send. Fails if the message is longer than the other side accepts.
pub fn write(message: &impl Message) -> Result<Vec<u8>, FrameError> {
    let mut bytes = vec![0; LENGTH];
    serde_json::to_writer(&mut bytes, message).map_err(FrameError::Write)?;
    let length = bytes.len() - LENGTH;
    let head = u32::try_from(length).map_err(|_| FrameError::Length(length))?;
    if length > message.longest() {
        return Err(FrameError::Length(length));
    }
    for (place, byte) in bytes.iter_mut().zip(head.to_be_bytes()) {
        *place = byte;
    }
    Ok(bytes)
}

/// Takes bytes as they come and gives whole messages.
///
/// It holds at most one message and what was read with it. The length is checked before anything of
/// the message is kept, and memory grows only with what has really come.
#[derive(Debug)]
pub struct Reader<M> {
    bytes: Vec<u8>,
    /// Up to here, they were given out already.
    done: usize,
    message: PhantomData<fn() -> M>,
}

impl<M> Default for Reader<M> {
    fn default() -> Self {
        Self {
            bytes: Vec::new(),
            done: 0,
            message: PhantomData,
        }
    }
}

impl<M: Message> Reader<M> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Call `next` until it gives nothing, before more bytes are added.
    pub fn add(&mut self, bytes: &[u8]) {
        self.bytes.drain(..self.done);
        self.done = 0;
        self.bytes.extend_from_slice(bytes);
    }

    /// The next message, if all of it is here. After an error, close the connection.
    #[expect(
        clippy::should_implement_trait,
        reason = "it goes on after there was nothing"
    )]
    pub fn next(&mut self) -> Result<Option<Result<M, Unreadable>>, FrameError> {
        let rest = self.bytes.get(self.done..).unwrap_or_default();
        let Some((head, rest)) = rest.split_first_chunk::<LENGTH>() else {
            return Ok(None);
        };
        let length = usize::try_from(u32::from_be_bytes(*head)).unwrap_or(usize::MAX);
        if length == 0 || length > M::LONGEST {
            return Err(FrameError::Length(length));
        }
        let Some(json) = rest.get(..length) else {
            return Ok(None);
        };
        let message = match serde_json::from_slice::<M>(json) {
            Ok(message) if length > message.longest() => return Err(FrameError::Length(length)),
            Ok(message) => Ok(message),
            Err(error) => Err(M::unreadable(json, explain(&error).into())),
        };
        self.done += LENGTH + length;
        Ok(Some(message))
    }
}

/// Why something could not be read, without quoting any of its values: one can be a password. Names
/// of fields are quoted.
pub fn explain(error: &serde_json::Error) -> String {
    let text = error.to_string();
    let names_a_field = ["missing field", "unknown field", "duplicate field"];
    if error.is_syntax() || error.is_eof() || names_a_field.iter().any(|n| text.starts_with(n)) {
        return text;
    }
    let (line, column) = (error.line(), error.column());
    format!("a value is not what it has to be, just before line {line}, column {column}")
}

#[cfg(test)]
mod tests;
