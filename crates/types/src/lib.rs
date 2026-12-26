//! What the parts of Rusterisk have in common.
//!
//! Each value can only be made from input that follows its rule, so code that holds one does not
//! need to check it again. Reading one from JSON runs the same check.

mod certificates;
mod ids;
mod lanes;
pub mod limits;
mod messages;
mod number;
mod numbering;
mod signal;
mod sound;
mod text;
mod world;

/// Whether any part has the numbers that break the engine on purpose.
pub const HAS_FAULTS: bool = cfg!(feature = "faults");

// Set by whoever builds a release.
#[cfg(feature = "faults")]
const _: () = assert!(
    option_env!("RUSTERISK_RELEASE").is_none(),
    "a release must not have the numbers that break the engine on purpose"
);

pub use jiff::Timestamp;

pub use self::{
    certificates::*, ids::*, messages::*, number::*, signal::*, sound::*, text::*, world::*,
};
