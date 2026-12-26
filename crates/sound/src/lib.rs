//! The sound of calls: what phones agree on, and the packets between them.
//!
//! `Sound` takes packets and orders, and gives packets and events. It has no sockets, no clock and
//! no threads. `crates/engine` gives it those.

mod clip;
mod complaints;
mod g711;
mod leg;
mod music;
mod relay;
mod rtcp;
mod rtp;
mod sdp;
mod taking;
mod way;

pub use clip::HAS_SENTENCE;
pub use leg::Recorded;
pub use relay::{Out, Settings, Sound};
pub use sealed::{Identity, NoIdentity};
