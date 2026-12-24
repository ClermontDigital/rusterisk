//! One phone in one call: what we have agreed on with it, what comes from it and what it hears.

use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use types::{LegId, Now, OfferId, Random, Sdp, Side, Unusable, limits::SOUND_PACKET_BYTES};

use crate::{
    rtcp,
    rtp::{Frame, Header, Incoming, Outgoing},
    sdp::{self, Codec, Formats, Origin, Ours, Theirs},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// The phone said something that does not work for us.
    Unusable(Unusable),
    /// The exchange wants something that does not follow from what was before.
    OutOfOrder,
}

/// One round of offer and answer: what each side has said in it.
#[derive(Debug)]
struct Round {
    id: OfferId,
    ours: Option<Ours>,
    theirs: Option<Theirs>,
}

impl Round {
    fn is_agreed(&self) -> bool {
        self.ours.is_some() && self.theirs.is_some()
    }

    fn formats(&self) -> (Option<&Formats>, Option<&Formats>) {
        let ours = self.ours.as_ref().map(|ours| &ours.formats);
        let theirs = self.theirs.as_ref().map(|theirs| &theirs.formats);
        (ours, theirs)
    }

    /// What the answer says, which is what both can do.
    fn answer(&self) -> Option<&Formats> {
        let (ours, theirs) = self.formats();
        match self.id.by {
            Side::Us => theirs,
            Side::Them => ours,
        }
    }

    /// A phone should use the numbers that we gave. Some use their own.
    fn codec_of(&self, number: u8) -> Option<Codec> {
        let (ours, theirs) = self.formats();
        let mut formats = ours.into_iter().chain(theirs);
        formats.find_map(|formats| formats.codec_of(number))
    }
}

/// The port to send from, where to, and what.
pub type Packet = (u16, SocketAddr, Vec<u8>);

#[derive(Debug)]
pub struct Leg {
    pub id: LegId,
    pub joined: Option<LegId>,
    /// When the next report to this phone is due.
    pub report_at: Duration,
    /// Ours. The one after it is for reports.
    port: u16,
    office: IpAddr,
    signed_in_from: IpAddr,
    session: u32,
    version: u32,
    /// The last thing that we said.
    said: Option<Sdp>,
    /// The newest one.
    round: Option<Round>,
    /// The one that was agreed before it. It counts until the newest one is agreed too, and again
    /// if that one fails.
    before: Option<Round>,
    /// The round that sound follows, and the port that the phone named in it.
    followed: Option<(OfferId, u16)>,
    /// The port where the first sound of this round really came from. A router can change what the
    /// phone said. It counts until the next round, so that nobody else at its address can take the
    /// sound away.
    sound_from: Option<u16>,
    /// The same for its reports.
    reports_from: Option<u16>,
    incoming: Incoming,
    outgoing: Outgoing,
    /// What we are called in our reports.
    name: u64,
    has_reported: bool,
}

impl Leg {
    pub fn new(
        now: Duration,
        id: LegId,
        (office, port): (IpAddr, u16),
        signed_in_from: IpAddr,
        random: &mut dyn Random,
    ) -> Self {
        Self {
            id,
            joined: None,
            report_at: now + rtcp::wait(u16::from_be_bytes(some(random))),
            port,
            office,
            signed_in_from: signed_in_from.to_canonical(),
            session: u32::from_be_bytes(some(random)),
            version: 1,
            said: None,
            round: None,
            before: None,
            followed: None,
            sound_from: None,
            reports_from: None,
            incoming: Incoming::default(),
            outgoing: Outgoing::new(
                now,
                u32::from_be_bytes(some(random)),
                u16::from_be_bytes(some(random)),
                u32::from_be_bytes(some(random)),
            ),
            name: u64::from_be_bytes(some(random)),
            has_reported: false,
        }
    }

    pub fn join(&mut self, other: LegId) {
        self.joined = Some(other);
        self.outgoing.change_speaker();
    }

    pub fn make_offer(&mut self, id: OfferId, like: Option<&Self>) -> Result<Sdp, Problem> {
        self.begin(id, Side::Us)?;
        self.say(Formats::to_offer(like.and_then(Self::can)), like)
    }

    pub fn take_offer(&mut self, id: OfferId, sdp: &Sdp) -> Result<(), Problem> {
        let round = self.begin(id, Side::Them)?;
        round.theirs = Some(sdp::read(sdp.as_str()).map_err(Problem::Unusable)?);
        Ok(())
    }

    /// Can come twice for one offer: for sound before the call is answered, and for the call. The
    /// answer stays the same if the phone at the other end allows it, and so does the codec in
    /// later rounds.
    pub fn make_answer(&mut self, id: OfferId, like: Option<&Self>) -> Result<Sdp, Problem> {
        let round = go_on(&mut self.round, id, Side::Them)?;
        let (_, offered) = round.formats();
        let offered = offered.ok_or(Problem::OutOfOrder)?;
        let before = self.before.as_ref().and_then(Round::answer);
        let before = round.answer().or(before);
        let formats = Formats::to_answer(offered, like.and_then(Self::can), before)
            .ok_or(Problem::Unusable(Unusable::NoCommonCodec))?;
        self.say(formats, like)
    }

    /// Can come twice for one offer as well, and the last one counts.
    pub fn take_answer(&mut self, id: OfferId, sdp: &Sdp) -> Result<(), Problem> {
        let round = go_on(&mut self.round, id, Side::Us)?;
        let ours = round.ours.as_ref().ok_or(Problem::OutOfOrder)?;
        let mut theirs = sdp::read(sdp.as_str()).map_err(Problem::Unusable)?;
        theirs.formats.limit_to(&ours.formats);
        if !theirs.formats.has_sound() {
            return Err(Problem::Unusable(Unusable::NoCommonCodec));
        }
        round.theirs = Some(theirs);
        Ok(())
    }

    /// This round has failed. What was agreed before it counts again.
    pub fn withdraw(&mut self, id: OfferId) {
        if self.round.as_ref().is_some_and(|round| round.id == id) {
            self.round = self.before.take();
        }
    }

    /// Belongs behind everything that changes a round. The next packet shows again where the phone
    /// is, also when it names the same port as before, because a router may have changed it.
    pub fn follow(&mut self) {
        let agreed = self.current().filter(|round| round.is_agreed());
        let agreed = agreed.and_then(|round| Some((round.id, round.theirs.as_ref()?.port)));
        if agreed != self.followed {
            self.followed = agreed;
            self.sound_from = None;
            self.reports_from = None;
        }
    }

    fn begin(&mut self, id: OfferId, by: Side) -> Result<&mut Round, Problem> {
        let last = self.round.as_ref();
        if id.by != by || last.is_some_and(|last| !last.is_agreed() || last.id == id) {
            return Err(Problem::OutOfOrder);
        }
        self.before = self.round.take();
        Ok(self.round.insert(Round {
            id,
            ours: None,
            theirs: None,
        }))
    }

    /// The round that sound goes by. In the first one that is what has been said so far.
    fn current(&self) -> Option<&Round> {
        let mut rounds = self.round.iter().chain(&self.before);
        let agreed = rounds.find(|round| round.is_agreed());
        agreed.or(self.round.as_ref())
    }

    /// What this phone said, as far as it counts for sound.
    fn theirs(&self) -> Option<&Theirs> {
        self.current()?.theirs.as_ref()
    }

    /// The last thing that this phone said about itself, also in a round that is not agreed yet.
    fn wants(&self) -> Option<&Theirs> {
        let mut rounds = self.round.iter().chain(&self.before);
        rounds.find_map(|round| round.theirs.as_ref())
    }

    /// What this phone can hear, if it has said so.
    fn can(&self) -> Option<&Formats> {
        self.wants().map(|theirs| &theirs.formats)
    }

    fn say(&mut self, formats: Formats, like: Option<&Self>) -> Result<Sdp, Problem> {
        // Nothing is cut or put together here, so packets have to come as the other phone wants.
        let length = like.and_then(Self::wants);
        let length = length.map_or(sdp::USUAL_LENGTH, |theirs| theirs.length);
        let ours = Ours { formats, length };
        let round = self.round.as_mut().ok_or(Problem::OutOfOrder)?;
        let offer = round.theirs.as_ref().filter(|_| round.id.by == Side::Them);
        let mut origin = Origin {
            address: self.office,
            port: self.port,
            session: self.session,
            version: self.version,
        };
        let mut text = sdp::write(&origin, &ours, offer);
        if self.said.as_ref().is_some_and(|said| said.as_str() != text) {
            self.version = self.version.wrapping_add(1);
            origin.version = self.version;
            text = sdp::write(&origin, &ours, offer);
        }
        round.ours = Some(ours);
        // An offer that is full of other streams can give an answer that is too long.
        let sdp = Sdp::new(text).ok_or(Problem::Unusable(Unusable::Malformed))?;
        self.said = Some(sdp.clone());
        Ok(sdp)
    }

    /// Sound goes to the address that a phone signed in from and comes from there, whatever its SDP
    /// says.
    fn is_from_phone(&self, from: SocketAddr, packet: &[u8]) -> bool {
        from.ip().to_canonical() == self.signed_in_from
            && from.port() != 0
            && packet.len() <= SOUND_PACKET_BYTES
    }

    /// Takes a packet from the network. `None` if nobody should hear it.
    pub fn take(&mut self, now: Duration, from: SocketAddr, packet: &[u8]) -> Option<Frame> {
        if !self.is_from_phone(from, packet) {
            return None;
        }
        let (header, sound) = Header::read(packet)?;
        if *self.sound_from.get_or_insert(from.port()) != from.port() {
            return None;
        }
        let codec = self.codec_of(header.number)?;
        let is_silent = self.theirs().is_some_and(|it| !it.direction.sends);
        if is_silent || sound.is_empty() {
            return None;
        }
        let place = self.incoming.take(now, &header, codec.ticks(sound.len()))?;
        Some(Frame {
            place,
            header,
            codec,
            sound,
        })
    }

    /// The numbers of the other round count as well, because sound can be faster than an answer.
    fn codec_of(&self, number: u8) -> Option<Codec> {
        let rounds = [self.current(), self.round.as_ref(), self.before.as_ref()];
        let mut rounds = rounds.into_iter().flatten();
        rounds.find_map(|round| round.codec_of(number))
    }

    /// Lets this phone hear a frame that lies in `packet`.
    pub fn send(&mut self, now: Duration, frame: &Frame, packet: &mut [u8]) -> Option<Packet> {
        let theirs = self.theirs().filter(|it| it.direction.hears)?;
        let number = theirs.formats.number_of(frame.codec)?;
        let port = self.sound_from.unwrap_or(theirs.port);
        let header = self.outgoing.pass(now, frame, number)?;
        let packet = header.write(packet, &frame.sound)?;
        Some((self.port, self.address(port), packet))
    }

    /// Takes a report from the network. It came to the port after ours.
    pub fn take_report(&mut self, now: Duration, from: SocketAddr, packet: &[u8]) {
        if self.is_from_phone(from, packet)
            && let Some(clock) = rtcp::read(packet)
            && *self.reports_from.get_or_insert(from.port()) == from.port()
            && let Some(clock) = clock
        {
            self.incoming.take_clock(now, clock);
        }
    }

    /// Tells the phone how much of its sound came and how much we sent. The last one also says
    /// goodbye. `None` as long as there was no sound.
    pub fn report(&mut self, now: Now, is_last: bool) -> Option<Packet> {
        let theirs = self.theirs()?;
        let port = self.reports_from.or(theirs.reports_port)?;
        let sent = self.outgoing.report(now.since_start);
        let heard = self.incoming.report(now.since_start);
        let is_useful = match is_last {
            // Whoever has said nothing says no goodbye either.
            true => sent.is_some() || self.has_reported,
            false => sent.is_some() || heard.is_some(),
        };
        if !is_useful {
            return None;
        }
        self.has_reported = true;
        let us = (self.outgoing.source(), self.name);
        let packet = rtcp::write(now, us, sent, heard, is_last);
        Some((self.port + 1, self.address(port), packet))
    }

    fn address(&self, port: u16) -> SocketAddr {
        SocketAddr::new(self.signed_in_from, port)
    }
}

/// The newest round, if it is this one.
fn go_on(round: &mut Option<Round>, id: OfferId, by: Side) -> Result<&mut Round, Problem> {
    let round = round.as_mut().filter(|round| round.id == id);
    round.filter(|_| id.by == by).ok_or(Problem::OutOfOrder)
}

fn some<const N: usize>(random: &mut dyn Random) -> [u8; N] {
    let mut bytes = [0; N];
    random.fill(&mut bytes);
    bytes
}
