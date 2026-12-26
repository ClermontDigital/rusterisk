//! What is written about a message, beside its sound.

use serde::{Deserialize, Serialize};
use types::{DeviceId, Timestamp};

/// The digits of a number that are kept, and a `+` in front of them. Whoever calls has a say in
/// what is in it.
const LONGEST_NUMBER: usize = 20;

/// The file beside each recording. The server reads it too, so its form is part of the contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sheet {
    pub left_at: Timestamp,
    pub seconds: u32,
    /// `None`: it was hidden, or there was none.
    pub number: Option<Box<str>>,
    /// Which of our own phones it was.
    pub device: Option<DeviceId>,
    pub heard: bool,
}

impl Sheet {
    /// Of a number only what one can dial, so that nobody can have a text kept here.
    pub fn number(text: &str) -> Option<Box<str>> {
        let (plus, digits) = match text.strip_prefix('+') {
            Some(digits) => ("+", digits),
            None => ("", text),
        };
        let is_number = (1..=LONGEST_NUMBER).contains(&digits.len())
            && digits.bytes().all(|byte| byte.is_ascii_digit());
        is_number.then(|| format!("{plus}{digits}").into())
    }

    pub fn write(&self) -> Vec<u8> {
        // Nothing in it can fail to be written.
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// `None`: it makes no sense.
    pub fn read(text: &[u8]) -> Option<Self> {
        serde_json::from_slice(text).ok()
    }
}

#[cfg(test)]
mod tests;
