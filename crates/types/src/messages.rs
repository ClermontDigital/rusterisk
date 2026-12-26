//! What the exchange and whoever keeps the voicemail say to each other.

use crate::{DeviceId, ExtensionId, LegId, MessageId, RecordId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageOrder {
    /// Whoever is on this leg would leave a message for this extension. The answer is `Go` or `No`.
    Begin {
        leg: LegId,
        record: RecordId,
        extension: ExtensionId,
        /// Who that is, as it was shown. `None`: it is hidden, or there is no number.
        number: Option<Box<str>>,
        /// One of our own phones.
        device: Option<DeviceId>,
    },
    /// Nobody speaks there any more. What was said is kept.
    End { leg: LegId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageEvent {
    /// There is room for the longest message.
    Go { leg: LegId },
    /// There is none, or the extension has gone meanwhile.
    No { leg: LegId },
    /// It can be listened to now.
    Left {
        record: RecordId,
        extension: ExtensionId,
        message: MessageId,
        seconds: u32,
    },
}
