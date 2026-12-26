//! Voicemail: who may leave a message, and what it becomes.
//!
//! Nothing in here touches a disk, and nothing has a clock. The engine does both.

mod recording;
mod rules;
mod sheet;

pub use recording::{HEADER, Recording, header};
pub use rules::{Asks, Boxes, Known, No, Space};
pub use sheet::Sheet;
