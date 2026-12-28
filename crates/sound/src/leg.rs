//! One phone in one call: what we have agreed on with it, what comes from it and what it hears.

use std::{
    mem,
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use sealed::{Door, Failed, Got, Words};
use types::{
    Lane, LegId, Now, OfferId, Random, Sdp, Side, Unusable,
    limits::{
        APP_SOUND_PORT, CUT_OFF_FOR, EMERGENCY_QUIET_BEFORE_ASKING, QUIET_BEFORE_ASKING,
        SOUND_PACKET_BYTES, SOUND_PACKETS_PER_SECOND,
    },
};

use crate::{
    clip::{self, Playing},
    g711::Converter,
    rtcp,
    rtp::{Frame, HEADER, Header, Incoming, Outgoing},
    sdp::{self, By, Codec, Direction, Formats, Origin, Ours, Seal, Theirs},
    taking::Taking,
    way::{Peer, Way},
};

/// When packets of a clip are later than this, the clip goes on from there. Otherwise they all come
/// at once.
const CATCH_UP: Duration = Duration::from_millis(100);

/// After this long without a packet for it, a line hears silence. On Wi-Fi, packets of a phone can
/// come some hundred milliseconds late and then all at once. Behind silence they would be heard
/// later than they are, and each time later still.
const GAP: Duration = Duration::from_secs(1);

/// What a leg does by the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Task {
    /// The next packet of a handshake, because nobody has confirmed the last one.
    Repeat,
    Report,
    /// The next packet of a clip.
    Play,
    /// The next packet of silence, or to look whether one is needed.
    Fill,
    /// To look whether it is quiet.
    Listen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// The phone said something that does not work for us.
    Unusable(Unusable),
    /// Our offer would tell the phone nothing that it has to know.
    NoNews,
    /// The exchange wants something that does not follow from what was before.
    OutOfOrder,
}

/// One round of offer and answer: what each side has said in it.
#[derive(Debug)]
struct Round {
    id: OfferId,
    /// The other side answers. A phone can also begin a round without an offer, and then it is up
    /// to us, so this is not always the side that began.
    offer_by: Side,
    ours: Option<Ours>,
    theirs: Option<Theirs>,
    /// The phone has answered again or a later offer, and nobody can use what it said. It goes by
    /// that all the same, and no longer by this round.
    is_left: bool,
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
        match self.offer_by {
            Side::Us => theirs,
            Side::Them => ours,
        }
    }

    /// Whether the phone has said itself that it takes no keys: it could have, and has not.
    fn leaves_keys_out(&self) -> bool {
        let has_keys = |formats: Option<&Formats>| formats.is_some_and(|it| it.has(Codec::Digits));
        let (ours, theirs) = self.formats();
        !has_keys(theirs) && (self.offer_by == Side::Them || has_keys(ours))
    }

    /// A phone should use the numbers that we gave. Some use their own.
    fn codec_of(&self, number: u8) -> Option<Codec> {
        let (ours, theirs) = self.formats();
        let mut formats = ours.into_iter().chain(theirs);
        formats.find_map(|formats| formats.codec_of(number))
    }
}

/// Where a phone wants its packets, and in which round it said so. `None` where that does not
/// count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Named {
    round: OfferId,
    /// Before that the phone may not know our port, so what comes there may not be its sound.
    is_agreed: bool,
    sound: Option<SocketAddr>,
    reports: Option<SocketAddr>,
}

/// An address where a line wants its sound, although it does not count as one of its networks.
#[derive(Debug, Clone, Copy)]
pub struct Stray {
    pub address: IpAddr,
    /// It counts all the same.
    pub is_used: bool,
}

impl Stray {
    fn unused(address: IpAddr) -> Self {
        let is_used = false;
        Self { address, is_used }
    }
}

/// A part of a message that somebody leaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub leg: LegId,
    /// Where it begins, in samples from the beginning of the message. They can come in any order,
    /// and some may be missing.
    pub at: u32,
    /// In A-law, 8,000 samples a second.
    pub sound: Vec<u8>,
}

/// What came of a packet from somebody who leaves a message.
#[derive(Debug)]
pub enum Taken {
    Sound(Recorded),
    /// The character on the key that was pressed.
    Key(u8),
}

/// The port to send from, where to, and what.
pub type Packet = (u16, SocketAddr, Vec<u8>);

/// The same for what a door has to say, which always goes out from one port.
pub fn from_the_door((to, packet): (SocketAddr, Vec<u8>)) -> Packet {
    (APP_SOUND_PORT, to, packet)
}

#[derive(Debug)]
pub struct Leg {
    pub id: LegId,
    pub joined: Option<LegId>,
    /// Nothing at all is sent to it yet.
    waits: bool,
    /// When the next report to this phone is due.
    pub report_at: Duration,
    /// When the next packet of the clip is due. `None` as long as it hears the other phone.
    play_at: Option<Duration>,
    playing: Option<Playing>,
    /// Somebody leaves a message here.
    taking: Option<Taking>,
    /// The exchange knows that this clip has begun.
    is_ready: bool,
    /// So many bytes of silence are still to come before the first clip.
    silence: usize,
    /// When a line hears silence next, unless something else has come for it. `None` for a phone,
    /// and until both have agreed.
    fill_at: Option<Duration>,
    /// When the last packet of the other phone was passed on to it.
    passed_at: Option<Duration>,
    /// Nothing has come yet, or not since the exchange was told that it is quiet.
    pub is_quiet: bool,
    /// When the last packet of sound or the last report came, or when both had agreed if that was
    /// later.
    heard_at: Duration,
    /// When to look whether it is quiet. `None` until both have agreed.
    listen_at: Option<Duration>,
    /// A test sets it, and then no report can be made.
    #[cfg(test)]
    pub is_faulty: bool,
    /// Ours. The one after it is for reports.
    port: u16,
    /// Our address, as this phone or line is told.
    ours: IpAddr,
    pub peer: Peer,
    session: u32,
    version: u32,
    /// The last thing that we said.
    said: Option<Sdp>,
    /// The lowest numbers that the next round of ours and the next one of theirs can have.
    next: (u32, u32),
    /// The log has it that an offer came too early. Once is enough to look for the reason.
    is_told: bool,
    /// The newest one.
    round: Option<Round>,
    /// The one that was agreed before it. It counts until the newest one is agreed too, and again
    /// if that one fails.
    before: Option<Round>,
    /// The one before that. A phone may take back an offer after the exchange has already begun the
    /// next round, and then this one counts again and not the one between them.
    earlier: Option<Round>,
    /// The phone has begun this round, nobody can use what it offers, and no other has begun since.
    useless: Option<OfferId>,
    named: Option<Named>,
    /// The last one, until the log has it.
    pub stray: Option<Stray>,
    /// What the phone does, as far as the exchange knows.
    direction: Direction,
    sound: Way,
    reports: Way,
    /// The second that has begun, and how many packets of sound have come in it.
    came: (u64, usize),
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
        (ours, port): (IpAddr, u16),
        peer: Peer,
        random: &mut dyn Random,
    ) -> Self {
        Self {
            id,
            joined: None,
            waits: false,
            report_at: now + rtcp::wait(u16::from_be_bytes(some(random))),
            play_at: None,
            playing: None,
            taking: None,
            is_ready: false,
            silence: clip::first_silence(),
            fill_at: None,
            passed_at: None,
            is_quiet: true,
            heard_at: now,
            listen_at: None,
            #[cfg(test)]
            is_faulty: false,
            port,
            ours,
            peer,
            session: u32::from_be_bytes(some(random)),
            version: 1,
            said: None,
            next: (0, 0),
            is_told: false,
            round: None,
            before: None,
            earlier: None,
            useless: None,
            named: None,
            stray: None,
            direction: Direction::BOTH,
            sound: Way::default(),
            reports: Way::default(),
            came: (0, 0),
            incoming: Incoming::default(),
            outgoing: Outgoing::new(
                now,
                u32::from_be_bytes(some(random)),
                // The first packet has the number after this one, and that is in the lower half
                // (RFC 3711, 3.3.1). Whoever misses our first packets can then still tell that the
                // number has not gone round yet.
                (u16::from_be_bytes(some(random)) >> 1).wrapping_sub(1),
                u32::from_be_bytes(some(random)),
            ),
            name: u64::from_be_bytes(some(random)),
            has_reported: false,
        }
    }

    /// Until `starts`, nothing goes out to it. Whoever calls on a line has proved nothing before it
    /// knows of our answer, and could have named an address that is not its own.
    pub fn waits(&mut self) {
        self.waits = true;
    }

    pub fn starts(&mut self) {
        self.waits = false;
    }

    pub fn join(&mut self, other: LegId) {
        self.joined = Some(other);
        // What is said from here on is for the other one.
        self.taking = None;
        self.outgoing.change_speaker();
    }

    /// What is due next, and when.
    pub fn next_task(&self) -> (Duration, Task) {
        let due = |at: Option<Duration>, task| (at.unwrap_or(Duration::MAX), task);
        let repeat_at = self.door().and_then(Door::next_due);
        (self.report_at, Task::Report)
            .min(due(repeat_at, Task::Repeat))
            .min(due(self.play_at, Task::Play))
            .min(due(self.fill_at, Task::Fill))
            .min(due(self.listen_at, Task::Listen))
    }

    /// From the moment when both have agreed, sound should come.
    pub fn begins_to_listen(&mut self, now: Duration) {
        if self.listen_at.is_none() && self.has_agreed() {
            self.heard_at = now;
            self.listen_at = Some(now + self.patience());
        }
    }

    fn patience(&self) -> Duration {
        match self.id.lane {
            Lane::Emergency => EMERGENCY_QUIET_BEFORE_ASKING,
            // It can have lost its network, and sends something even if nobody speaks.
            Lane::Ordinary if self.door().is_some() => CUT_OFF_FOR,
            Lane::Ordinary => QUIET_BEFORE_ASKING,
        }
    }

    /// Since when it is quiet, if that is long enough. As long as it stays so, this comes again
    /// after the same time.
    pub fn listen(&mut self, now: Duration) -> Option<Duration> {
        let is_quiet = self.heard_at + self.patience() <= now;
        let from = if is_quiet { now } else { self.heard_at };
        self.listen_at = Some(from + self.patience());
        self.is_quiet |= is_quiet;
        is_quiet.then_some(self.heard_at)
    }

    /// In place of the clip that it hears now, if there is one, and of the other phone.
    pub fn play(&mut self, playing: Playing) {
        self.playing = Some(playing);
        self.is_ready = false;
    }

    /// Whoever is here hears what comes before a message, and then leaves one.
    pub fn takes_message(&mut self) {
        self.play(Playing::before_message());
        self.taking = Some(Taking::default());
    }

    /// From here on it hears the other phone again.
    pub fn stop_playing(&mut self) {
        (self.playing, self.play_at) = (None, None);
    }

    /// Begins with the clip as soon as the phone can hear it, and says so. If what both had agreed
    /// on is gone, the clip waits where it is, and no part of it is lost. An app or a page can hear
    /// it when it has the keys and has shown where it is.
    pub fn begins_to_play(&mut self, now: Duration) -> bool {
        let is_closed = self.door().is_some_and(|door| !door.is_heard(now));
        if self.waits || is_closed || self.clip_format().is_none() {
            (self.play_at, self.is_ready) = (None, false);
            return false;
        }
        if self.is_ready || self.playing.is_none() {
            return false;
        }
        self.is_ready = true;
        // After another clip, the packets go on as if it was the same one.
        self.play_at.get_or_insert(now);
        true
    }

    /// The next packet of the clip, and whether that is over. While the phone is on hold, the clip
    /// goes on without it.
    pub fn play_on(&mut self, now: Duration) -> (Option<Packet>, bool) {
        let length = self.packet_length();
        let (Some(due), Some(playing)) = (self.play_at, &mut self.playing) else {
            return (None, false);
        };
        let due = caught_up(due, now);
        self.play_at = Some(due + length);
        match playing.sound(clip::bytes(length), &mut self.silence) {
            Some(sound) => (self.packet(due, sound), false),
            None => {
                self.stop_playing();
                if let Some(taking) = &mut self.taking {
                    taking.begins(now);
                }
                (None, true)
            }
        }
    }

    /// How much sound it wants in a packet.
    fn packet_length(&self) -> Duration {
        let length = self.theirs().map_or(sdp::USUAL_LENGTH, |it| it.length);
        Duration::from_millis(length.into())
    }

    /// A line hears silence whenever there is nothing else for it, also while the phone is muted or
    /// holds the call. A firewall in front of us lets its sound in only from where we have sent
    /// some, some providers end a call without sound after a while, and whoever has answered at 000
    /// must not think that nobody is there any more.
    ///
    /// From the moment when both have agreed, which can be before somebody is there.
    pub fn begins_to_fill(&mut self, now: Duration) {
        if self.fill_at.is_none() && self.is_line() && self.has_agreed() && !self.waits {
            self.fill_at = Some(now);
        }
    }

    /// The next packet of silence. `None` if something else came for it a moment ago, if it hears a
    /// clip, or if it is on hold.
    pub fn fill(&mut self, now: Duration) -> Option<Packet> {
        let due = caught_up(self.fill_at?, now);
        let passed = self.passed_at.map(|at| at + GAP);
        let passed = passed.filter(|until| *until > due);
        self.fill_at = Some(passed.unwrap_or(due + GAP));
        if passed.is_some() || self.play_at.is_some() {
            return None;
        }
        let length = self.packet_length();
        let packet = self.packet(due, clip::silence(length))?;
        self.fill_at = Some(due + length);
        Some(packet)
    }

    /// Lets this phone hear sound in A-law.
    fn packet(&mut self, due: Duration, mut sound: Vec<u8>) -> Option<Packet> {
        let (to, (number, converter)) = (self.hears_at(due)?, self.clip_format()?);
        converter.convert(&mut sound);
        let mut packet = vec![0; HEADER];
        packet.append(&mut sound);
        let sound = HEADER..packet.len();
        let header = self.outgoing.play(due, number, sound.len());
        let packet = header.write(&mut packet, &sound)?;
        self.goes(due, to, packet)
    }

    /// How a packet of sound leaves us: as it is, or sealed.
    fn goes(&mut self, now: Duration, to: SocketAddr, packet: Vec<u8>) -> Option<Packet> {
        match &mut self.peer {
            Peer::App { door, .. } => door.seal(now, packet).map(from_the_door),
            _ => Some((self.port, to, packet)),
        }
    }

    /// The number and the converter of the first codec that both have agreed on and that clips can
    /// be heard in.
    fn clip_format(&self) -> Option<(u8, Converter)> {
        let agreed = self.current().filter(|round| round.is_agreed())?;
        let mut sounds = agreed.answer()?.sounds();
        sounds.find_map(|(number, codec)| Some((number, Converter::new(Codec::Pcma, codec)?)))
    }

    /// The number and the converter for what the other phone says in this codec. As it is, if this
    /// one takes that.
    fn format(&self, codec: Codec) -> Option<(u8, Converter)> {
        let takes = self.takes()?;
        let same = takes.number_of(codec).map(|number| (number, codec));
        let (number, heard) = same.or_else(|| takes.sounds().next())?;
        Some((number, Converter::new(codec, heard)?))
    }

    pub fn make_offer(&mut self, id: OfferId, like: Option<&Self>) -> Result<Sdp, Problem> {
        self.begin(id, Side::Us)?;
        // A phone that wants our offer gets one in any case.
        if id.by == Side::Us && like.is_some_and(|like| self.suits(like)) {
            return Err(Problem::NoNews);
        }
        // Some phones leave keys out only as long as they hold the call, and this one keeps its own
        // for that time. And one that asks for our offer cannot say that it wants them back.
        let agreed = self.agreed_formats();
        let has_them = agreed.is_some_and(|formats| formats.has(Codec::Digits));
        let keeps_them = has_them && like.is_some_and(Self::holds);
        let may_want_them = id.by == Side::Them && like.is_some_and(|it| !it.leaves_keys_out());
        let formats = Formats::to_offer(like.and_then(Self::can), keeps_them || may_want_them);
        self.say(formats, like)
    }

    /// Whether this phone can go on as it does, whatever the other one has said since: it sends no
    /// sound that the other one does not hear, no keys that get to nobody, and packets as long as
    /// that one wants.
    ///
    /// Keys are gone for good when a phone goes on without them. Then the other one has to give up
    /// its own, because after that it sends the tones as sound. But some phones leave them out only
    /// while they hold the call. If the other one had to give them up for that, nobody could press
    /// one until it was asked again. When they are back it is asked for them, unless it has left
    /// them out itself, because then it says so when it wants them again.
    ///
    /// A phone that holds the call is never asked because of keys. It could end that by its answer,
    /// though nobody has pressed anything. And a line never has to give up its own: it can also say
    /// no, or hang up, only so that nobody hears a tone that hardly any line sends.
    fn suits(&self, other: &Self) -> bool {
        let agreed = self.current();
        let agreed = agreed.filter(|round| round.is_agreed() && !round.is_left);
        let Some(round) = agreed else {
            return false;
        };
        let (Some(ours), Some(answer)) = (round.ours.as_ref(), round.answer()) else {
            return false;
        };
        let Some(theirs) = other.wants() else {
            return false;
        };
        let is_waiting = other.round.as_ref().is_some_and(|it| it.ours.is_none());
        let others = match is_waiting {
            // Our answer will name no more than this phone has agreed to, or the other kind of
            // G.711 in its place.
            true => Some(&theirs.formats),
            false => other.takes(),
        };
        let Some(others) = others else {
            return false;
        };
        let has_sound = answer.are_heard_by(others) && (is_waiting || others.are_heard_by(answer));
        let has_keys = |formats: &Formats| formats.has(Codec::Digits);
        let keeps_keys = match (has_keys(answer), has_keys(others)) {
            (true, false) => self.is_line() || other.holds(),
            (false, true) => round.leaves_keys_out(),
            _ => true,
        };
        has_sound && (keeps_keys || self.holds()) && ours.length == theirs.length
    }

    /// By its last words it does not talk or not hear, as during a hold.
    fn holds(&self) -> bool {
        let wants = self.wants();
        wants.is_some_and(|theirs| theirs.direction != Direction::BOTH)
    }

    /// If a line moves to where we may not send its sound, it hears a no, and both go on as before.
    /// Otherwise it would go on from there, and neither side would hear the other. But whoever is
    /// connected with 000 must not risk that the line hangs up, so there we say yes and send our
    /// sound to where the line was.
    ///
    /// `fresh` are new words of ours, in case that an app looks for the way anew.
    pub fn take_offer(
        &mut self,
        id: OfferId,
        sdp: &Sdp,
        fresh: Option<Words>,
    ) -> Result<(), Problem> {
        self.begin(id, Side::Them)?;
        let theirs = sdp::read(sdp.as_str(), self.by()).map_err(Problem::Unusable)?;
        let is_up = self.before.as_ref().is_some_and(Round::is_agreed);
        let is_found = is_up || self.sound.found().is_some();
        if let Err(why) = self.peer.may_say(theirs.address, is_up, is_found) {
            self.stray = theirs.address.map(Stray::unused);
            return Err(Problem::Unusable(why));
        }
        self.peer.is_told(&theirs, fresh);
        if let Some(round) = &mut self.round {
            round.theirs = Some(theirs);
        }
        Ok(())
    }

    fn by(&self) -> By {
        match self.peer {
            Peer::App { .. } => By::App,
            Peer::Desk { .. } | Peer::Line { .. } => By::Phone,
        }
    }

    /// Can come twice for one offer: for sound before the call is answered, and for the call. The
    /// answer stays the same if the phone at the other end allows it, and so does the codec in
    /// later rounds.
    ///
    /// `None` if the round is over because nobody can use the offer. The exchange can have asked
    /// before it heard so.
    pub fn make_answer(
        &mut self,
        id: OfferId,
        like: Option<&Self>,
    ) -> Result<Option<Sdp>, Problem> {
        if self.useless == Some(id) {
            return Ok(None);
        }
        let round = go_on(&mut self.round, id, Side::Them)?;
        let (_, offered) = round.formats();
        let offered = offered.ok_or(Problem::OutOfOrder)?;
        let before = self.before.as_ref().and_then(Round::answer);
        let mut before = round.answer().or(before).cloned();
        if !like.is_some_and(Self::holds) {
            before = before.map(Formats::without_keys);
        }
        let like_that = like.and_then(Self::takes);
        let formats = Formats::to_answer(offered, like_that, before.as_ref())
            .ok_or(Problem::Unusable(Unusable::NoCommonCodec))?;
        self.say(formats, like).map(Some)
    }

    /// Can come twice for one offer as well, and the last one counts.
    ///
    /// Whoever calls a line is connected with it by this. So we have to know where it wants its
    /// sound, and that has to be a place where we may send it.
    pub fn take_answer(&mut self, id: OfferId, sdp: &Sdp) -> Result<(), Problem> {
        let is_up = self.before.as_ref().is_some_and(Round::is_agreed);
        let is_found = self.sound.found().is_some();
        let by = self.by();
        let round = go_on(&mut self.round, id, Side::Us)?;
        let ours = round.ours.as_ref().ok_or(Problem::OutOfOrder)?;
        let theirs = sdp::read(sdp.as_str(), by).and_then(|mut theirs| {
            theirs.formats.limit_to(&ours.formats);
            if !theirs.formats.has_sound() {
                return Err(Unusable::NoCommonCodec);
            }
            if let Err(why) = self.peer.may_say(theirs.address, is_up, is_found) {
                self.stray = theirs.address.map(Stray::unused);
                return Err(why);
            }
            Ok(theirs)
        });
        match theirs {
            Ok(theirs) => {
                self.peer.is_told(&theirs, None);
                (round.theirs, round.is_left) = (Some(theirs), false);
                Ok(())
            }
            Err(why) => {
                // This round stays if something has been agreed in it already.
                let agreed = match round.is_agreed() {
                    true => Some(round),
                    false => self.before.as_mut(),
                };
                if let Some(agreed) = agreed {
                    agreed.is_left = true;
                }
                Err(Problem::Unusable(why))
            }
        }
    }

    /// Whether there is sound that goes on if nothing else is agreed.
    pub fn has_agreed(&self) -> bool {
        self.agreed().next().is_some()
    }

    pub fn has_agreed_in(&self, id: OfferId) -> bool {
        self.agreed().any(|round| round.id == id)
    }

    fn agreed(&self) -> impl Iterator<Item = &Round> {
        let rounds = [&self.round, &self.before, &self.earlier];
        rounds.into_iter().flatten().filter(|it| it.is_agreed())
    }

    /// This round has failed, or the phone did not get our answer. What was agreed before it counts
    /// again. If nothing was, a phone in an emergency call keeps this one.
    pub fn withdraw(&mut self, id: OfferId) {
        let is_this = |round: &&Round| round.id == id;
        let newest = self.round.as_ref().filter(is_this);
        let is_newest = newest.is_some();
        let Some(round) = newest.or(self.before.as_ref().filter(is_this)) else {
            return;
        };
        let is_only_one = round.is_agreed() && self.agreed().count() == 1;
        if is_only_one && self.id.lane == Lane::Emergency {
            return;
        }
        if is_newest {
            self.round = self.before.take();
        }
        self.before = self.earlier.take();
    }

    /// The same if a step in it has failed. But our first offer to a line stays open: what the line
    /// says before somebody is there can be of no use, and its answer after that a good one.
    pub fn give_up(&mut self, id: OfferId) {
        let round = self.round.as_ref().filter(|round| round.id == id);
        let has_our_offer = id.by == Side::Us && round.is_some_and(|round| round.ours.is_some());
        if has_our_offer && self.is_line() && !self.has_agreed() {
            return;
        }
        let is_their_offer = round.is_some_and(|round| round.offer_by == Side::Them);
        self.useless = is_their_offer.then_some(id);
        self.withdraw(id);
    }

    /// Belongs behind everything that changes a round.
    pub fn follow(&mut self) {
        let named = self.current().and_then(|round| {
            let theirs = round.theirs.as_ref()?;
            let address = self.peer.named(theirs.address);
            let at = |port| Some(SocketAddr::new(address?, port));
            Some(Named {
                round: round.id,
                is_agreed: round.is_agreed(),
                sound: at(theirs.port),
                reports: theirs.reports_port.and_then(at),
            })
        });
        if named != self.named {
            self.named = named;
            let theirs = self.theirs().filter(|it| it.direction.hears);
            let address = theirs.and_then(|theirs| theirs.address);
            if let Some(address) = address.filter(|it| !self.peer.is_listed(*it)) {
                let is_used = named.is_some_and(|named| named.sound.is_some());
                self.stray = Some(Stray { address, is_used });
            }
            let (sound, reports) = named.map_or((None, None), |it| (it.sound, it.reports));
            let is_lost = self.is_line() && sound.is_none();
            self.sound.begin(sound, is_lost);
            self.reports.begin(reports, is_lost);
        }
    }

    /// What the phone does after a round, if that is something else than before.
    pub fn turned(&mut self) -> Option<Direction> {
        let agreed = self.current().filter(|round| round.is_agreed())?;
        let direction = agreed.theirs.as_ref()?.direction;
        let has_turned = direction != self.direction;
        self.direction = direction;
        has_turned.then_some(direction)
    }

    /// While one is open, no other can begin. But in a connected emergency call, the last thing
    /// that the phone says counts, and what was agreed goes on until this is.
    fn begin(&mut self, id: OfferId, offer_by: Side) -> Result<&mut Round, Problem> {
        let open = self.round.as_ref().filter(|last| !last.is_agreed());
        let open = open.map(|round| round.id);
        let is_kept = self.id.lane == Lane::Emergency && self.has_agreed();
        let can_begin = open.is_none() || is_kept && id.by == Side::Them;
        let next = match id.by {
            Side::Us => &mut self.next.0,
            Side::Them => &mut self.next.1,
        };
        // We never begin a round without an offer.
        let is_odd = id.by == Side::Us && offer_by == Side::Them;
        if !can_begin || is_odd || id.n < *next {
            return Err(Problem::OutOfOrder);
        }
        *next = id.n.saturating_add(1);
        self.useless = None;
        if let Some(open) = open {
            self.withdraw(open);
            // Signalling refuses such an offer, so it is a mistake of ours that this one is here.
            if !mem::replace(&mut self.is_told, true) {
                tracing::error!(leg = ?self.id, "an offer took the place of an open round");
            }
        }
        self.earlier = self.before.take();
        self.before = self.round.take();
        Ok(self.round.insert(Round {
            id,
            offer_by,
            ours: None,
            theirs: None,
            is_left: false,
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

    /// The newest round in which this phone has said something, also if it is not agreed yet.
    fn last_heard(&self) -> Option<&Round> {
        let mut rounds = self.round.iter().chain(&self.before);
        rounds.find(|round| round.theirs.is_some())
    }

    /// The last thing that this phone said about itself.
    fn wants(&self) -> Option<&Theirs> {
        self.last_heard()?.theirs.as_ref()
    }

    /// Whether it has no keys because it wants none, and not because it was offered none.
    fn leaves_keys_out(&self) -> bool {
        self.last_heard().is_some_and(Round::leaves_keys_out)
    }

    /// What this phone can hear, if it has said so.
    fn can(&self) -> Option<&Formats> {
        self.wants().map(|theirs| &theirs.formats)
    }

    /// What this phone and we have agreed on.
    fn agreed_formats(&self) -> Option<&Formats> {
        let agreed = self.current().filter(|round| round.is_agreed());
        agreed.and_then(Round::answer)
    }

    /// What this phone can be sent now. It may have offered more once, but after the answer only
    /// what is in it counts (RFC 3264, 6.1). Before that it is all that it can hear.
    fn takes(&self) -> Option<&Formats> {
        self.agreed_formats().or_else(|| self.can())
    }

    fn say(&mut self, formats: Formats, like: Option<&Self>) -> Result<Sdp, Problem> {
        // Nothing is cut or put together here, so packets have to come as the other phone wants.
        let length = like.and_then(Self::wants);
        let length = length.map_or(sdp::USUAL_LENGTH, |theirs| theirs.length);
        let ours = Ours { formats, length };
        let round = self.round.as_ref().ok_or(Problem::OutOfOrder)?;
        let is_answer = round.offer_by == Side::Them;
        let offer = round.theirs.as_ref().filter(|_| is_answer);
        // What the phone said last, when the offer is ours.
        let before = self.before.as_ref().and_then(|round| round.theirs.as_ref());
        let last = round.theirs.as_ref().or(before).filter(|_| !is_answer);
        let mut origin = Origin {
            address: self.ours,
            port: self.port,
            session: self.session,
            version: self.version,
        };
        let seal = match &self.peer {
            Peer::App { door, also } => Some(Seal {
                words: door.ours(),
                print: door.print(),
                also: *also,
            }),
            _ => None,
        };
        let write = |origin: &Origin| match last {
            Some(last) => sdp::write_again(origin, &ours, last, seal),
            None => sdp::write(origin, &ours, offer, seal),
        };
        let mut text = write(&origin);
        if self.said.as_ref().is_some_and(|said| said.as_str() != text) {
            self.version = self.version.wrapping_add(1);
            origin.version = self.version;
            text = write(&origin);
        }
        // An offer that is full of other streams can give an answer that is too long.
        let sdp = Sdp::new(text).ok_or(Problem::Unusable(Unusable::Malformed))?;
        if let Some(round) = &mut self.round {
            round.ours = Some(ours);
        }
        self.said = Some(sdp.clone());
        Ok(sdp)
    }

    /// Whether it is a line, and not a phone.
    pub fn is_line(&self) -> bool {
        matches!(self.peer, Peer::Line { .. })
    }

    pub fn door(&self) -> Option<&Door> {
        match &self.peer {
            Peer::App { door, .. } => Some(door),
            _ => None,
        }
    }

    /// Only an app has one.
    pub fn door_mut(&mut self) -> Option<&mut Door> {
        match &mut self.peer {
            Peer::App { door, .. } => Some(door),
            _ => None,
        }
    }

    /// Opens a packet of an app where it is. Everything else that comes from one ends here.
    pub fn opens(
        &mut self,
        now: Duration,
        from: SocketAddr,
        packet: &mut [u8],
        out: &mut Vec<Packet>,
    ) -> Result<Got, Failed> {
        let mut replies = Vec::new();
        let door = self.door_mut();
        let got = door.map(|door| door.received(now, from, packet, &mut replies));
        out.extend(replies.into_iter().map(from_the_door));
        got.unwrap_or(Ok(Got::Nothing))
    }

    /// The next packet of a handshake.
    pub fn repeats(&mut self, now: Duration, out: &mut Vec<Packet>) -> Result<Got, Failed> {
        let mut replies = Vec::new();
        let door = self.door_mut();
        let got = door.map(|door| door.due(now, &mut replies));
        out.extend(replies.into_iter().map(from_the_door));
        got.unwrap_or(Ok(Got::Nothing))
    }

    /// The address that it has named, if that counts.
    fn named_address(&self) -> Option<IpAddr> {
        self.named?.sound.map(|sound| sound.ip())
    }

    /// Gives the usual form of the sender. `None` if the packet is not from this phone or line.
    fn sender(&self, from: SocketAddr, packet: &[u8]) -> Option<SocketAddr> {
        let address = from.ip().to_canonical();
        // Ours still goes to where a line was, so that is also from where it is heard.
        let before = || self.sound.before().map(|before| before.ip());
        let named = self.named_address().or_else(before);
        let is_known = self.peer.may_be_at(address, named);
        let is_good = is_known && from.port() != 0 && packet.len() <= SOUND_PACKET_BYTES;
        is_good.then(|| SocketAddr::new(address, from.port()))
    }

    /// Takes a packet from the network. `None` if nobody should hear it.
    pub fn take(&mut self, now: Duration, from: SocketAddr, packet: &[u8]) -> Option<Frame> {
        let from = self.sender(from, packet)?;
        let (header, sound) = Header::read(packet)?;
        // What others send does not use up what this phone may send.
        let is_its_own = self.door().is_some() || self.sound.takes(now, from, self.is_line());
        if !is_its_own || self.is_too_much(now) {
            return None;
        }
        // Whatever is in it, the phone is there.
        (self.is_quiet, self.heard_at) = (false, now);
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

    /// What of a frame that lies in `packet` belongs in the message that is left here.
    pub fn records(&mut self, now: Duration, frame: &Frame, packet: &[u8]) -> Option<Taken> {
        let taking = self.taking.as_mut()?;
        let sound = packet.get(frame.sound.clone())?;
        if frame.codec == Codec::Digits {
            return taking.key(frame, *sound.first()?).map(Taken::Key);
        }
        let converter = Converter::new(frame.codec, Codec::Pcma)?;
        let at = taking.place(now, frame)?;
        let mut sound = sound.to_vec();
        converter.convert(&mut sound);
        let leg = self.id;
        Some(Taken::Sound(Recorded { leg, at, sound }))
    }

    fn is_too_much(&mut self, now: Duration) -> bool {
        let (second, packets) = self.came;
        let before = if second == now.as_secs() { packets } else { 0 };
        self.came = (now.as_secs(), before.saturating_add(1));
        before >= SOUND_PACKETS_PER_SECOND
    }

    /// The numbers of the other round count as well, because sound can be faster than an answer.
    fn codec_of(&self, number: u8) -> Option<Codec> {
        let rounds = [self.current(), self.round.as_ref(), self.before.as_ref()];
        let mut rounds = rounds.into_iter().flatten();
        rounds.find_map(|round| round.codec_of(number))
    }

    /// Where its sound goes. `None` if it is on hold, or if nobody knows yet where a line is.
    fn hears_at(&self, now: Duration) -> Option<SocketAddr> {
        let theirs = self.theirs().filter(|it| it.direction.hears)?;
        if let Some(door) = self.door() {
            return door.to(now);
        }
        // It must not miss the beginning, so this does not wait for its first packet.
        let at_first = || Some(SocketAddr::new(self.address_at_first()?, theirs.port));
        self.sound.found().or_else(at_first)
    }

    fn address_at_first(&self) -> Option<IpAddr> {
        self.peer.at_first(self.named_address())
    }

    /// Lets this phone hear a frame that lies in `packet`, unless it hears a clip.
    pub fn send(&mut self, now: Duration, frame: &Frame, packet: &mut [u8]) -> Option<Packet> {
        if self.waits || self.play_at.is_some() {
            return None;
        }
        let to = self.hears_at(now)?;
        let (number, converter) = self.format(frame.codec)?;
        let header = self.outgoing.pass(now, frame, number)?;
        let mut packet = header.write(packet, &frame.sound)?;
        converter.convert(packet.get_mut(HEADER..)?);
        self.silence = 0;
        self.passed_at = Some(now);
        self.goes(now, to, packet)
    }

    /// Takes a report from the network. It came to the port after ours. On hold or with the
    /// microphone off, some phones send nothing else, and so this shows as well that one is there.
    pub fn take_report(&mut self, now: Duration, from: SocketAddr, packet: &[u8]) {
        if let Some(from) = self.sender(from, packet)
            && let Some(clock) = rtcp::read(packet)
            && (self.door().is_some() || self.reports.takes(now, from, self.is_line()))
        {
            self.heard_at = now;
            if let Some(clock) = clock {
                self.incoming.take_clock(now, clock);
            }
        }
    }

    /// Tells the phone how much of its sound came and how much we sent. The last one also says
    /// goodbye. `None` as long as there was no sound.
    pub fn report(&mut self, now: Now, is_last: bool) -> Option<Packet> {
        #[cfg(test)]
        assert!(!self.is_faulty, "on purpose");
        if self.waits {
            return None;
        }
        let theirs = self.theirs()?;
        let sound = self.sound.found().map(|sound| sound.ip());
        let address = sound.or_else(|| self.address_at_first());
        let at_first = |port| Some(SocketAddr::new(address?, port));
        let to = match self.door() {
            Some(door) => door.to(now.since_start),
            None => {
                let named = theirs.reports_port.and_then(at_first);
                self.reports.found().or(named)
            }
        }?;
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
        match &mut self.peer {
            Peer::App { door, .. } => door.seal_report(now.since_start, packet).map(from_the_door),
            _ => Some((self.port + 1, to, packet)),
        }
    }
}

/// When something that was due then counts as due now.
fn caught_up(due: Duration, now: Duration) -> Duration {
    if due + CATCH_UP < now { now } else { due }
}

/// The newest round, if it is this one and the offer in it came from this side.
fn go_on(round: &mut Option<Round>, id: OfferId, offer_by: Side) -> Result<&mut Round, Problem> {
    let round = round.as_mut();
    let round = round.filter(|round| (round.id, round.offer_by) == (id, offer_by));
    round.ok_or(Problem::OutOfOrder)
}

fn some<const N: usize>(random: &mut dyn Random) -> [u8; N] {
    let mut bytes = [0; N];
    random.fill(&mut bytes);
    bytes
}
