//! A made-up browser at the other end, as far as sound goes. Only for tests: a real one is tried
//! elsewhere.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use crate::{
    door::Words,
    handshake::{Failed, Handshake, Identity, Print},
    srtp::{Opener, Sealer},
    stun::{self, Id, Kind, Message},
};

/// What a packet was to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    Nothing,
    /// We are asked whether we are there.
    Question,
    /// A yes to one of ours, and where we are seen.
    Answer(SocketAddr),
    Ready,
    Sound(Vec<u8>),
    Report(Vec<u8>),
}

pub struct Browser {
    pub address: SocketAddr,
    pub words: Words,
    /// Whether it says yes when it is asked.
    pub answers: bool,
    /// Whether it wants its sound to come to this address.
    pub nominates: bool,
    identity: Arc<Identity>,
    theirs: Option<Words>,
    handshake: Option<Handshake>,
    seals: Option<(Sealer, Opener)>,
    asked: u32,
}

impl Browser {
    pub fn new(identity: &Arc<Identity>, address: SocketAddr, words: Words) -> Self {
        Self {
            address,
            words,
            answers: true,
            nominates: true,
            identity: Arc::clone(identity),
            theirs: None,
            handshake: None,
            seals: None,
            asked: 0,
        }
    }

    pub fn print(&self) -> Print {
        self.identity.print()
    }

    /// What the SDP of the other side says.
    pub fn knows(&mut self, theirs: Words, print: Print) {
        self.theirs = Some(theirs);
        let is_known = self.handshake.as_ref();
        if is_known.is_none_or(|handshake| handshake.expected() != print) {
            self.handshake = Some(Handshake::begun(&self.identity, print));
            self.seals = None;
        }
    }

    pub fn is_ready(&self) -> bool {
        self.seals.is_some()
    }

    /// A browser makes them up, so no two browsers ask with the same one.
    fn id(&self) -> Id {
        let mut id = [7; 12];
        let own = self.asked.to_be_bytes().into_iter();
        for (byte, value) in id.iter_mut().zip(own.chain(self.words.name.bytes())) {
            *byte = value;
        }
        id
    }

    /// Asks whether there is a way.
    pub fn ask(&mut self) -> Vec<u8> {
        self.asked += 1;
        let theirs = self.theirs.as_ref().expect("it knows whom to ask");
        let names = (theirs.name.as_str(), self.words.name.as_str());
        stun::question(self.id(), names, &theirs.password, self.nominates)
    }

    pub fn receive(
        &mut self,
        now: Duration,
        packet: &[u8],
        out: &mut Vec<Vec<u8>>,
    ) -> Result<Heard, Failed> {
        if let Some(message) = Message::read(packet) {
            return Ok(self.stun(&message, packet, out));
        }
        let mut packet = packet.to_vec();
        match (packet.first(), &mut self.seals) {
            (Some(20..=63), _) => {
                let handshake = self.handshake.as_mut().expect("it has begun");
                let done = handshake.receive(now, &packet, out)?;
                Ok(self.agree(done))
            }
            (Some(128..=191), Some((_, opener))) => {
                let is_report = packet.get(1).is_some_and(|kind| (192..=223).contains(kind));
                let length = match is_report {
                    true => opener.report(&mut packet),
                    false => opener.sound(&mut packet),
                };
                packet.truncate(length.unwrap_or_default());
                Ok(match (length, is_report) {
                    (None, _) => Heard::Nothing,
                    (_, true) => Heard::Report(packet),
                    (_, false) => Heard::Sound(packet),
                })
            }
            _ => Ok(Heard::Nothing),
        }
    }

    fn stun(&mut self, message: &Message<'_>, packet: &[u8], out: &mut Vec<Vec<u8>>) -> Heard {
        match message.kind {
            Kind::Question { names, .. } => {
                let theirs = self.theirs.as_ref().map(|theirs| theirs.name.as_str());
                let is_ours = names.0 == self.words.name && Some(names.1) == theirs;
                if !is_ours || !message.is_signed(&self.words.password) {
                    return Heard::Nothing;
                }
                if self.answers {
                    // It cannot know its own address outside, and says where we are.
                    let seen_at = SocketAddr::from(([198, 51, 100, 1], 3478));
                    out.push(stun::answer(message.id, seen_at, &self.words.password));
                }
                Heard::Question
            }
            Kind::Answer => {
                let password = self.theirs.as_ref().map(|theirs| theirs.password.as_str());
                let is_signed = password.is_some_and(|password| message.is_signed(password));
                let seen_at = stun::seen_at(packet);
                let is_good = is_signed && message.id == self.id();
                seen_at
                    .filter(|_| is_good)
                    .map_or(Heard::Nothing, Heard::Answer)
            }
        }
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.handshake.as_ref()?.next_due()
    }

    /// Begins the handshake, and repeats what has not been answered.
    pub fn due(&mut self, now: Duration, out: &mut Vec<Vec<u8>>) -> Result<Heard, Failed> {
        let Some(handshake) = &mut self.handshake else {
            return Ok(Heard::Nothing);
        };
        let done = handshake.due(now, out)?;
        Ok(self.agree(done))
    }

    fn agree(&mut self, pair: Option<crate::handshake::Pair>) -> Heard {
        let Some(pair) = pair else {
            return Heard::Nothing;
        };
        self.seals = Some((Sealer::new(&pair.ours), Opener::new(&pair.theirs)));
        Heard::Ready
    }

    pub fn seal(&mut self, packet: Vec<u8>) -> Option<Vec<u8>> {
        self.seals.as_mut()?.0.sound(packet)
    }

    pub fn seal_report(&mut self, packet: Vec<u8>) -> Option<Vec<u8>> {
        self.seals.as_mut()?.0.report(packet)
    }
}
