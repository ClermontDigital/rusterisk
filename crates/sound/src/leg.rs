//! One phone in one call: what we have agreed on with it, what comes from it and what it hears.

use std::{
    net::{IpAddr, SocketAddr},
    ops::Range,
    time::Duration,
};

use types::{LegId, OfferId, Random, Sdp, Side, Unusable, limits::SOUND_PACKET_BYTES};

use crate::{
    rtp::{Header, Incoming, Outgoing, Place},
    sdp::{self, Codec, Formats, Origin, Ours, Theirs},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// The phone said something that does not work for us.
    Unusable(Unusable),
    /// The exchange wants something that does not follow from what was before.
    OutOfOrder,
}

/// A packet of sound that somebody else may hear.
#[derive(Debug)]
pub struct Frame {
    leg: LegId,
    place: Place,
    header: Header,
    codec: Codec,
    ticks: u32,
    /// Where it is in the packet.
    sound: Range<usize>,
}

#[derive(Debug)]
pub struct Leg {
    pub id: LegId,
    pub joined: Option<LegId>,
    /// Ours. The one after it is for reports.
    port: u16,
    office: IpAddr,
    signed_in_from: IpAddr,
    session: u32,
    version: u32,
    round: Option<OfferId>,
    ours: Option<Ours>,
    theirs: Option<Theirs>,
    /// The port where its sound really comes from. A router can change what the phone said.
    sound_from: Option<u16>,
    incoming: Incoming,
    outgoing: Outgoing,
}

impl Leg {
    pub fn new(
        now: Duration,
        id: LegId,
        (office, port): (IpAddr, u16),
        signed_in_from: IpAddr,
        random: &mut dyn Random,
    ) -> Self {
        let mut number = || {
            let mut bytes = [0; 4];
            random.fill(&mut bytes);
            u32::from_be_bytes(bytes)
        };
        let [_, _, high, low] = number().to_be_bytes();
        Self {
            id,
            joined: None,
            port,
            office,
            signed_in_from: signed_in_from.to_canonical(),
            session: number(),
            version: 1,
            round: None,
            ours: None,
            theirs: None,
            sound_from: None,
            incoming: Incoming::default(),
            outgoing: Outgoing::new(now, number(), u16::from_be_bytes([high, low]), number()),
        }
    }

    pub fn join(&mut self, other: LegId) {
        self.joined = Some(other);
        self.outgoing.change_speaker();
    }

    pub fn make_offer(&mut self, id: OfferId, like: Option<&Self>) -> Result<Sdp, Problem> {
        self.begin(id, Side::Us)?;
        let formats = Formats::to_offer(like.and_then(Self::can));
        self.say(formats, like, None)
    }

    pub fn take_offer(&mut self, id: OfferId, sdp: &Sdp) -> Result<(), Problem> {
        self.begin(id, Side::Them)?;
        let theirs = sdp::read(sdp.as_str()).map_err(Problem::Unusable)?;
        self.agree(theirs);
        Ok(())
    }

    /// Can come twice for one offer: for sound before the call is answered, and for the call. The
    /// answer stays the same if the phone at the other end allows it.
    pub fn make_answer(&mut self, id: OfferId, like: Option<&Self>) -> Result<Sdp, Problem> {
        self.go_on(id, Side::Them)?;
        let theirs = self.theirs.clone().ok_or(Problem::OutOfOrder)?;
        let before = self.ours.as_ref().map(|ours| &ours.formats);
        let formats = Formats::to_answer(&theirs.formats, like.and_then(Self::can), before)
            .ok_or(Problem::Unusable(Unusable::NoCommonCodec))?;
        self.say(formats, like, Some(&theirs))
    }

    /// Can come twice for one offer as well, and the last one counts.
    pub fn take_answer(&mut self, id: OfferId, sdp: &Sdp) -> Result<(), Problem> {
        self.go_on(id, Side::Us)?;
        let ours = self.ours.as_ref().ok_or(Problem::OutOfOrder)?;
        let mut theirs = sdp::read(sdp.as_str()).map_err(Problem::Unusable)?;
        theirs.formats.limit_to(&ours.formats);
        if !theirs.formats.has_sound() {
            return Err(Problem::Unusable(Unusable::NoCommonCodec));
        }
        self.agree(theirs);
        Ok(())
    }

    fn begin(&mut self, id: OfferId, by: Side) -> Result<(), Problem> {
        // Another round cannot follow yet.
        if id.by != by || self.round.is_some_and(|round| round != id) {
            return Err(Problem::OutOfOrder);
        }
        self.round = Some(id);
        Ok(())
    }

    fn go_on(&self, id: OfferId, by: Side) -> Result<(), Problem> {
        let is_open = id.by == by && self.round == Some(id);
        is_open.then_some(()).ok_or(Problem::OutOfOrder)
    }

    /// What this phone can hear, if it has said so.
    fn can(&self) -> Option<&Formats> {
        self.theirs.as_ref().map(|theirs| &theirs.formats)
    }

    fn agree(&mut self, theirs: Theirs) {
        if self
            .theirs
            .as_ref()
            .is_some_and(|old| old.port != theirs.port)
        {
            self.sound_from = None;
        }
        self.theirs = Some(theirs);
    }

    fn say(
        &mut self,
        formats: Formats,
        like: Option<&Self>,
        offer: Option<&Theirs>,
    ) -> Result<Sdp, Problem> {
        // Nothing is cut or put together here, so packets have to come as the other phone wants.
        let length = like.and_then(|like| like.theirs.as_ref());
        let length = length.map_or(sdp::USUAL_LENGTH, |theirs| theirs.length);
        let ours = Ours { formats, length };
        if self.ours.as_ref().is_some_and(|before| *before != ours) {
            self.version = self.version.wrapping_add(1);
        }
        let origin = Origin {
            address: self.office,
            port: self.port,
            session: self.session,
            version: self.version,
        };
        let text = sdp::write(&origin, &ours, offer);
        self.ours = Some(ours);
        // An offer that is full of other streams can give an answer that is too long.
        Sdp::new(text).ok_or(Problem::Unusable(Unusable::Malformed))
    }

    /// Takes a packet from the network.
    pub fn take(&mut self, now: Duration, from: SocketAddr, packet: &[u8]) -> Option<Frame> {
        if packet.len() > SOUND_PACKET_BYTES || from.ip().to_canonical() != self.signed_in_from {
            return None;
        }
        let (header, sound) = Header::read(packet)?;
        self.sound_from = Some(from.port());
        let codec = self.codec_of(header.number)?;
        let is_silent = self.theirs.as_ref().is_some_and(|it| !it.direction.sends);
        if is_silent || sound.is_empty() {
            return None;
        }
        let ticks = codec.ticks(sound.len());
        let place = self.incoming.take(now, &header, ticks)?;
        Some(Frame {
            leg: self.id,
            place,
            header,
            codec,
            ticks,
            sound,
        })
    }

    /// A phone should use the numbers that we gave. Some use their own.
    fn codec_of(&self, number: u8) -> Option<Codec> {
        let ours = self.ours.as_ref().map(|ours| &ours.formats);
        let mut formats = ours.into_iter().chain(self.can());
        formats.find_map(|formats| formats.codec_of(number))
    }

    /// Lets this phone hear a frame that lies in `packet`.
    pub fn send(
        &mut self,
        now: Duration,
        frame: &Frame,
        packet: &mut [u8],
    ) -> Option<(u16, SocketAddr, Vec<u8>)> {
        let theirs = self.theirs.as_ref().filter(|it| it.direction.hears)?;
        let number = theirs.formats.number_of(frame.codec)?;
        let port = self.sound_from.unwrap_or(theirs.port);
        let speaker = (frame.leg, frame.place);
        let header = self
            .outgoing
            .pass(now, speaker, &frame.header, number, frame.ticks)?;
        let packet = header.write(packet, &frame.sound)?;
        Some((
            self.port,
            SocketAddr::new(self.signed_in_from, port),
            packet,
        ))
    }
}
