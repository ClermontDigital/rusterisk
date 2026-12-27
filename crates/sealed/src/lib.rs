//! Sound that nobody on the way can hear, for apps and browsers, which call this WebRTC.
//!
//! The password of a call comes with its SDP. Whoever knows it shows that with a question (ICE),
//! and an address counts once somebody there has answered a question of ours. From there comes a
//! handshake (DTLS), which gives the keys for the sound (SRTP). The SDP says which certificate
//! has to be used in it, so nobody in between can take part.
//!
//! No sockets are in here, and nothing waits. The ciphers and the handshake are the work of others.

#[cfg(any(test, feature = "testing"))]
pub mod browser;
mod door;
mod handshake;
pub mod srtp;
pub mod stun;

pub use door::{Asked, Door, Got, Words, is_answer, named};
pub use handshake::{Failed, Identity, NoIdentity, Print};
