//! The door to one app or browser in one call: what has to be shown before anything of it counts,
//! and where ours has to go.
//!
//! Its SDP names addresses, but anyone can write anything there, so nobody reads them. An address
//! counts when a question has come from it that is signed with the password of this call. Then we
//! ask it the same, because the sender of a packet can be forged and a question can be sent again
//! by whoever has seen it. An address that has not replied gets our answer and our question, and
//! nothing else: no sound, and nothing of a handshake counts from there. Our question goes again a
//! few times, because it can get lost like anything else.

use std::{collections::VecDeque, net::SocketAddr, sync::Arc, time::Duration};

use types::{
    Random,
    limits::{
        APP_ADDRESS_GOOD_FOR, APP_ADDRESSES_PER_LEG, CHECKS_AGAIN, UNPROVEN_CHECKS_PER_SECOND,
    },
};

use crate::{
    handshake::{Failed, Handshake, Identity, Print},
    srtp::{Opener, Sealer},
    stun::{self, Id, Kind, Message},
};

/// After an answer, the same address is not asked again for so long.
const ASK_AGAIN: Duration = Duration::from_secs(4);
/// Our question can get lost, and so can its answer. It goes again after this time, and then
/// less and less often.
const REPEAT_AFTER: Duration = Duration::from_millis(250);
/// Of what somebody else has made up. The RFC allows as much.
const LONGEST: usize = 256;

/// The name and the password of one side of one call.
#[derive(Clone, PartialEq, Eq)]
pub struct Words {
    pub name: String,
    pub password: String,
}

impl std::fmt::Debug for Words {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Words").field("name", &self.name).finish()
    }
}

impl Words {
    /// Ours. The name has 48 random bits, and the password 144.
    pub fn new(random: &mut dyn Random) -> Self {
        const SIGNS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut make = |length: usize| -> String {
            let mut bytes = vec![0; length];
            random.fill(&mut bytes);
            let signs = bytes.iter().filter_map(|byte| {
                let sign = SIGNS.get(usize::from(byte % 64))?;
                Some(char::from(*sign))
            });
            signs.collect()
        };
        Self {
            name: make(8),
            password: make(24),
        }
    }

    /// Those of the other side, if they are as RFC 8839 (5.4) wants them.
    pub fn read(name: &str, password: &str) -> Option<Self> {
        let is_good = |text: &str, least: usize| {
            (least..=LONGEST).contains(&text.len())
                && text
                    .bytes()
                    .all(|sign| sign.is_ascii_alphanumeric() || matches!(sign, b'+' | b'/'))
        };
        (is_good(name, 4) && is_good(password, 22)).then(|| Self {
            name: name.to_owned(),
            password: password.to_owned(),
        })
    }
}

/// Which of our names a question is for. Nothing says yet that it is a good one.
pub fn named(packet: &[u8]) -> Option<&str> {
    match Message::read(packet)?.kind {
        Kind::Question {
            names: (ours, _), ..
        } => Some(ours),
        Kind::Answer => None,
    }
}

/// Whether it is an answer to one of our questions.
pub fn is_answer(packet: &[u8]) -> bool {
    Message::read(packet).is_some_and(|message| message.kind == Kind::Answer)
}

/// What a question has led to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    /// Does not count any more, because there are too many.
    pub gone: Option<SocketAddr>,
}

/// What a packet was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Got {
    Nothing,
    /// It is open now, and has this length.
    Sound(usize),
    Report(usize),
    /// Sound can go both ways from here on.
    Ready,
}

/// An address from which somebody who knows the call has asked.
#[derive(Debug)]
struct Place {
    address: SocketAddr,
    /// When a question came from there.
    heard: Duration,
    /// When it answered one of ours.
    proven: Option<Duration>,
    /// Our question, as long as it waits for its answer.
    asked: Option<Id>,
    /// How often it has gone in this series, and when it goes again.
    asks: u8,
    again_at: Option<Duration>,
    /// When it was said that ours should go there. The last one counts.
    nominated: Option<Duration>,
}

impl Place {
    /// Somebody there has answered our question, and not too long ago.
    fn is_proven(&self, now: Duration) -> bool {
        let is_new = |at: Duration| now.saturating_sub(at) < APP_ADDRESS_GOOD_FOR;
        self.proven.is_some_and(is_new)
    }

    /// Our question has gone to it once more.
    fn is_asked(&mut self, now: Duration) {
        // Twice after each time, and then after twice the time.
        let wait = REPEAT_AFTER * (1 << (self.asks / 2).min(2));
        self.asks = self.asks.saturating_add(1);
        self.again_at = (self.asks <= CHECKS_AGAIN).then_some(now + wait);
    }
}

/// Of so many questions that came last, a door knows where each came from first. A browser asks
/// once a second or less often while a call is up, so this is a quarter of an hour and more. It
/// is 45 kB at the most, and only for a door that has been asked that often.
const QUESTIONS_KNOWN: usize = 1024;

/// Our questions to addresses that have not answered, in the second that began then. They are
/// counted for the whole door, however many addresses ask.
#[derive(Debug, Default)]
struct Checks {
    since: Duration,
    gone: u8,
}

impl Checks {
    /// Counts one more. `false` if it has to wait for its next turn.
    fn may_go(&mut self, now: Duration) -> bool {
        if now.saturating_sub(self.since) >= Duration::from_secs(1) {
            (self.since, self.gone) = (now, 0);
        }
        self.gone = self.gone.saturating_add(1);
        self.gone <= UNPROVEN_CHECKS_PER_SECOND
    }
}

/// What both sides are called and how they sign, from one offer and its answer.
#[derive(Debug)]
struct Round {
    ours: Words,
    theirs: Option<Words>,
}

pub struct Door {
    identity: Arc<Identity>,
    /// The one before counts until a question comes for the newest.
    before: Option<Round>,
    newest: Round,
    places: Vec<Place>,
    checks: Checks,
    /// The questions that came last, each with where it came from first.
    known: VecDeque<(Id, SocketAddr)>,
    handshake: Option<Handshake>,
    seals: Option<(Sealer, Opener)>,
}

impl std::fmt::Debug for Door {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut door = f.debug_struct("Door");
        door.field("places", &self.places);
        door.field("is_ready", &self.is_ready());
        door.finish_non_exhaustive()
    }
}

impl Door {
    pub fn new(identity: &Arc<Identity>, ours: Words) -> Self {
        Self {
            identity: Arc::clone(identity),
            before: None,
            newest: Round { ours, theirs: None },
            places: Vec::new(),
            checks: Checks::default(),
            known: VecDeque::new(),
            handshake: None,
            seals: None,
        }
    }

    /// Our newest words, for an SDP.
    pub fn ours(&self) -> &Words {
        &self.newest.ours
    }

    /// Of our own certificate.
    pub fn print(&self) -> Print {
        self.identity.print()
    }

    fn rounds(&self) -> impl Iterator<Item = &Round> {
        self.before.iter().chain([&self.newest])
    }

    /// All names under which somebody can ask for this call.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.rounds().map(|round| round.ours.name.as_str())
    }

    pub fn addresses(&self) -> impl Iterator<Item = SocketAddr> {
        self.places.iter().map(|place| place.address)
    }

    /// The way is looked for anew, such as after a change of network. What is there goes on until a
    /// question comes with the new words.
    pub fn restart(&mut self, ours: Words) {
        let new = Round { ours, theirs: None };
        let old = std::mem::replace(&mut self.newest, new);
        // One that nobody has used yet is not worth keeping.
        self.before.get_or_insert(old);
    }

    /// Whether these words of the other side are new, so that we need new ones too.
    pub fn is_restart(&self, theirs: &Words) -> bool {
        let known = self.rounds().filter_map(|round| round.theirs.as_ref());
        known.last().is_some_and(|known| known != theirs)
    }

    /// What the SDP of the other side says. Another certificate means another handshake.
    pub fn knows(&mut self, theirs: Words, print: Print) {
        self.newest.theirs = Some(theirs);
        // Whoever has asked before we knew these words has not been asked yet. `due` does it.
        let waiting = self.places.iter_mut();
        for place in waiting.filter(|place| place.asked.is_some() && place.asks == 0) {
            place.again_at = Some(Duration::ZERO);
        }
        let is_known = self.handshake.as_ref();
        if is_known.is_none_or(|handshake| handshake.expected() != print) {
            self.handshake = Some(Handshake::new(&self.identity, print));
        }
    }

    pub fn is_ready(&self) -> bool {
        self.seals.is_some()
    }

    /// Whether what we seal now can reach somebody: there are keys, and an address has shown that
    /// they are there.
    pub fn is_heard(&self, now: Duration) -> bool {
        self.is_ready() && self.places.iter().any(|place| place.is_proven(now))
    }

    /// `None` if the question is not signed as it should be. Then nothing has changed, and there is
    /// no reply. `fresh` is a random number for a question of ours.
    pub fn asked(
        &mut self,
        now: Duration,
        from: SocketAddr,
        packet: &[u8],
        fresh: Id,
        out: &mut Vec<(SocketAddr, Vec<u8>)>,
    ) -> Option<Asked> {
        let message = Message::read(packet)?;
        let Kind::Question {
            names: (ours, theirs),
            nominates,
        } = message.kind
        else {
            return None;
        };
        let is_for = |round: &Round| {
            let is_theirs = round
                .theirs
                .as_ref()
                .is_none_or(|words| words.name == theirs);
            round.ours.name == ours && is_theirs && message.is_signed(&round.ours.password)
        };
        // Behind this it is somebody who knows the call.
        let is_newest = is_for(&self.newest);
        if !is_newest {
            self.before.as_ref().filter(|round| is_for(round))?;
        } else if self.before.take().is_some() {
            // No question with the words of before is taken from now on, so none of them has to
            // be known any longer.
            self.known.clear();
        }
        // Or somebody who has overheard one of its questions and sends it again. A browser never
        // sends one question from two addresses, so from elsewhere it gets no place, none of our
        // questions for new addresses, and no answer.
        let first = self.known.iter().find(|(id, _)| *id == message.id);
        match first.map(|(_, first)| *first) {
            Some(first) if first != from => return None,
            Some(_) => {}
            None => {
                if self.known.len() >= QUESTIONS_KNOWN {
                    self.known.pop_front();
                }
                self.known.push_back((message.id, from));
            }
        }
        let round = self.before.as_ref().unwrap_or(&self.newest);

        let gone = Self::put(&mut self.places, now, from);
        let place = self.places.iter_mut().find(|place| place.address == from)?;
        place.heard = now;
        if nominates {
            place.nominated = Some(now);
        }
        let is_fresh = place
            .proven
            .is_some_and(|at| now.saturating_sub(at) < ASK_AGAIN);
        // While ours waits for its next turn, a question that comes changes nothing of it.
        let waits = place.again_at.is_some_and(|at| at > now);
        if !is_fresh && !waits {
            // The same one until it is answered.
            let id = *place.asked.get_or_insert(fresh);
            if place.again_at.take().is_none() {
                // None is under way, so this begins one.
                place.asks = 0;
            }
            // Ours goes first, so that its answer is here before anything else comes from there.
            if let Some(words) = &round.theirs {
                if place.is_proven(now) || self.checks.may_go(now) {
                    let names = (words.name.as_str(), round.ours.name.as_str());
                    out.push((from, stun::ask(id, names, &words.password)));
                }
                // One that could not go counts like one that got lost.
                place.is_asked(now);
            }
        }
        out.push((from, stun::answer(message.id, from, &round.ours.password)));
        Some(Asked { gone })
    }

    /// Whether this is the answer that shows that they are there.
    pub fn answered(&mut self, now: Duration, from: SocketAddr, packet: &[u8]) -> bool {
        let Some(message) = Message::read(packet) else {
            return false;
        };
        let place = self.places.iter_mut().find(|place| {
            message.kind == Kind::Answer && place.address == from && place.asked == Some(message.id)
        });
        let rounds = self.before.iter().chain([&self.newest]);
        let mut words = rounds.filter_map(|round| round.theirs.as_ref());
        let is_signed = words.any(|words| message.is_signed(&words.password));
        let Some(place) = place.filter(|_| is_signed) else {
            return false;
        };
        place.proven = Some(now);
        (place.asked, place.asks, place.again_at) = (None, 0, None);
        true
    }

    /// Whether this address has shown that somebody is there who knows this call.
    pub fn has_proven(&self, now: Duration, address: SocketAddr) -> bool {
        let place = self.places.iter().find(|place| place.address == address);
        place.is_some_and(|place| place.is_proven(now))
    }

    /// The new one is there when this returns. Gives the one that had to go for it.
    fn put(places: &mut Vec<Place>, now: Duration, address: SocketAddr) -> Option<SocketAddr> {
        if places.iter().any(|place| place.address == address) {
            return None;
        }
        let gone = (places.len() >= APP_ADDRESSES_PER_LEG).then(|| {
            // The one that is in use goes last.
            let used = Self::used(places, now);
            let all = places.iter().enumerate();
            let others = all.filter(|(_, place)| Some(place.address) != used);
            let oldest = others.min_by_key(|(_, place)| (place.proven, place.heard));
            oldest.map(|(at, _)| at)
        });
        let gone = gone.flatten().map(|at| places.remove(at).address);
        places.push(Place {
            address,
            heard: now,
            proven: None,
            asked: None,
            asks: 0,
            again_at: None,
            nominated: None,
        });
        gone
    }

    /// Only one that has answered: that it was said that ours should go somewhere shows nothing.
    fn used(places: &[Place], now: Duration) -> Option<SocketAddr> {
        let proven = places.iter().filter(|place| place.is_proven(now));
        proven
            .max_by_key(|place| (place.nominated, place.proven, place.heard))
            .map(|place| place.address)
    }

    /// Where our sound goes now. `None` if nobody has been heard for too long.
    pub fn to(&self, now: Duration) -> Option<SocketAddr> {
        Self::used(&self.places, now)
    }

    /// Everything but questions and answers. The packet is opened where it is.
    pub fn received(
        &mut self,
        now: Duration,
        from: SocketAddr,
        packet: &mut [u8],
        out: &mut Vec<(SocketAddr, Vec<u8>)>,
    ) -> Result<Got, Failed> {
        let is_known = self.places.iter().any(|place| place.address == from);
        let (Some(first), true) = (packet.first(), is_known) else {
            return Ok(Got::Nothing);
        };
        match first {
            // RFC 7983 and RFC 5761 say what begins how.
            20..=63 => {
                // Only from where somebody has answered us. What is repeated meanwhile counts
                // once they have.
                let is_proven = self.has_proven(now, from);
                let Some(handshake) = self.handshake.as_mut().filter(|_| is_proven) else {
                    return Ok(Got::Nothing);
                };
                let mut replies = Vec::new();
                let done = handshake.receive(now, packet, &mut replies);
                out.extend(replies.into_iter().map(|reply| (from, reply)));
                self.agree(done)
            }
            128..=191 => {
                let Some((_, opener)) = &mut self.seals else {
                    return Ok(Got::Nothing);
                };
                let is_report = packet.get(1).is_some_and(|kind| (192..=223).contains(kind));
                Ok(match is_report {
                    true => opener.report(packet).map_or(Got::Nothing, Got::Report),
                    false => opener.sound(packet).map_or(Got::Nothing, Got::Sound),
                })
            }
            _ => Ok(Got::Nothing),
        }
    }

    fn agree(
        &mut self,
        done: Result<Option<crate::handshake::Pair>, Failed>,
    ) -> Result<Got, Failed> {
        let Some(pair) = done? else {
            return Ok(Got::Nothing);
        };
        self.seals = Some((Sealer::new(&pair.ours), Opener::new(&pair.theirs)));
        Ok(Got::Ready)
    }

    pub fn next_due(&self) -> Option<Duration> {
        let handshake = self.handshake.as_ref().and_then(Handshake::next_due);
        let questions = self.places.iter().filter_map(|place| place.again_at);
        questions.chain(handshake).min()
    }

    /// Our question goes again to every address that has not answered it in time.
    fn asks_again(&mut self, now: Duration, out: &mut Vec<(SocketAddr, Vec<u8>)>) {
        let round = self.before.as_ref().unwrap_or(&self.newest);
        for place in &mut self.places {
            if place.again_at.take_if(|at| *at <= now).is_none() {
                continue;
            }
            let (Some(id), Some(words)) = (place.asked, &round.theirs) else {
                continue;
            };
            // Not to one that has said nothing for too long.
            if now.saturating_sub(place.heard) < APP_ADDRESS_GOOD_FOR {
                if place.is_proven(now) || self.checks.may_go(now) {
                    let names = (words.name.as_str(), round.ours.name.as_str());
                    out.push((place.address, stun::ask(id, names, &words.password)));
                }
                place.is_asked(now);
            }
        }
    }

    /// Repeats what the other side has not confirmed or answered.
    pub fn due(
        &mut self,
        now: Duration,
        out: &mut Vec<(SocketAddr, Vec<u8>)>,
    ) -> Result<Got, Failed> {
        self.asks_again(now, out);
        let handshake = self.handshake.as_mut();
        let is_due = |it: &&mut Handshake| it.next_due().is_some_and(|at| at <= now);
        let Some(handshake) = handshake.filter(is_due) else {
            return Ok(Got::Nothing);
        };
        let mut replies = Vec::new();
        let done = handshake.due(now, &mut replies);
        if let Some(to) = self.to(now) {
            out.extend(replies.into_iter().map(|reply| (to, reply)));
        }
        self.agree(done)
    }

    /// Seals a packet of ours, and says where it goes. `None` if there is nowhere to go, or no key
    /// yet.
    pub fn seal(&mut self, now: Duration, packet: Vec<u8>) -> Option<(SocketAddr, Vec<u8>)> {
        let to = self.to(now)?;
        let (sealer, _) = self.seals.as_mut()?;
        Some((to, sealer.sound(packet)?))
    }

    pub fn seal_report(&mut self, now: Duration, packet: Vec<u8>) -> Option<(SocketAddr, Vec<u8>)> {
        let to = self.to(now)?;
        let (sealer, _) = self.seals.as_mut()?;
        Some((to, sealer.report(packet)?))
    }
}

#[cfg(test)]
mod tests;
