//! What `crates/sound` and `crates/calls` say to each other.

use std::{net::IpAddr, time::Duration};

use crate::{Lane, LegId, Net, OfferId, Sdp};

/// Whose sound it is decides where it may go and where it may come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundKind {
    Desk {
        signed_in_from: IpAddr,
    },
    /// `browser_at` is where the connection of a browser is from. It is told one address of ours,
    /// and an app all of them.
    App {
        browser_at: Option<IpAddr>,
    },
    /// `emergency` also when emergency services may be calling back. `inside`: the way to the
    /// provider is one of our own, such as a VPN, so it is told our address there and not the public
    /// one.
    Trunk {
        networks: Vec<Net>,
        emergency: bool,
        inside: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundOrder {
    /// With `wait`, nothing is sent before `Start`.
    Open {
        leg: LegId,
        kind: SoundKind,
        wait: bool,
    },
    /// This and `MakeAnswer` give `Ours`, or `NoNews` for an offer that nobody needs. `like` limits
    /// it to what that leg can do, so that nothing has to be converted except one kind of G.711
    /// into the other.
    MakeOffer {
        leg: LegId,
        id: OfferId,
        like: Option<LegId>,
    },
    /// A `MakeAnswer` for the round that has just been `Unusable` means nothing, unless both had
    /// agreed in it before.
    MakeAnswer {
        leg: LegId,
        id: OfferId,
        like: Option<LegId>,
    },
    TakeOffer {
        leg: LegId,
        id: OfferId,
        sdp: Sdp,
    },
    TakeAnswer {
        leg: LegId,
        id: OfferId,
        sdp: Sdp,
    },
    Join {
        a: LegId,
        b: LegId,
    },
    Close {
        leg: LegId,
    },
    /// The round failed. What was agreed before stays.
    Withdraw {
        leg: LegId,
        id: OfferId,
    },
    /// All the legs of this lane that the exchange knows.
    Check {
        lane: Lane,
        legs: Vec<LegId>,
    },
    Play {
        leg: LegId,
        clips: Vec<Clip>,
        repeat: bool,
    },
    Silence {
        leg: LegId,
    },
    /// Somebody leaves a message. They hear the greeting and the tone, and then `Played` comes.
    /// Everything that they say after that is given to whoever writes it down, and each key that
    /// they press is a `Digit`. The leg has no other one, and is not one of a call for help.
    TakeMessage {
        leg: LegId,
    },
    Apart {
        leg: LegId,
    },
    Start {
        leg: LegId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundEvent {
    Ours {
        leg: LegId,
        id: OfferId,
        sdp: Sdp,
    },
    /// The phone can go on as it does, whatever the other one has said. So there is no offer, and
    /// the round is over.
    NoNews {
        leg: LegId,
        id: OfferId,
    },
    Unusable {
        leg: LegId,
        id: OfferId,
        why: Unusable,
    },
    /// What a line has answered can be used. Each `TakeAnswer` for the leg of a line gives this or
    /// `Unusable`, in the order in which they were sent, unless the leg fails. No other leg gives
    /// it.
    Agreed {
        leg: LegId,
        id: OfferId,
    },
    /// A line wants its sound at an address that is not in its `networks`, and the address counts
    /// all the same, because this is a call to emergency services. Nothing of the call hangs on
    /// this. It is there so that somebody hears that the list is not complete. See
    /// `Unusable::Unlisted` for every other call.
    Unlisted {
        leg: LegId,
        address: IpAddr,
    },
    Failed {
        leg: LegId,
    },
    /// What the phone does after a round. On hold it does not hear.
    Direction {
        leg: LegId,
        sends: bool,
        hears: bool,
    },
    FirstSound {
        leg: LegId,
    },
    Quiet {
        leg: LegId,
        since: Duration,
    },
    /// A clip can start at once.
    Ready {
        leg: LegId,
    },
    Played {
        leg: LegId,
    },
    /// The character on the key, such as `b'5'` or `b'#'`. Only from whoever leaves a message.
    Digit {
        leg: LegId,
        digit: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unusable {
    NoCommonCodec,
    NotEncrypted,
    Malformed,
    /// A line wants its sound at this address, which is not in its `networks`, and nothing else is
    /// wrong. 0.0.0.0 is no address, so that is `Malformed`.
    Unlisted(IpAddr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Clip {
    /// This phone cannot reach emergency services.
    NoEmergency,
    Ringing,
    Hold,
    /// All the minutes that may be used up in a day.
    LimitReached,
    /// The office is closed, or the number is one that nobody may call.
    Closed,
    NotInUse,
    /// The soft tone of `*99`, with which a phone finds out whether sound gets through.
    Check,
    /// Nobody can take the call, and a message can be left after the tone.
    LeaveMessage,
    /// After it, a message begins.
    Tone,
}
