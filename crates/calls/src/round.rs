//! How two phones that talk agree on their sound again: to hold the call, to go on, or to use
//! another codec.
//!
//! What a phone offers concerns the other phone as well. So that one is told first, with an offer
//! of ours, and then the first one gets its answer. Nobody remembers here what was sent and what
//! has to follow. Each phone only knows which words of the other one it has been told, and as long
//! as those are not the newest ones, it is told again. Often they change nothing for it, as when
//! the other one holds the call. Sound says so, and then nobody asks the phone.
//!
//! A phone that hears a recording has no other one. Then it gets its answers at once, and no offer.

use std::{mem, time::Duration};

use types::{Clip, OfferId, Rejection, Sdp, Side, SignalOrder, SoundKind, SoundOrder};

use crate::leg::{End, Leg, Office};

/// The offer in the first message of a phone that calls us.
pub const THEIRS: OfferId = OfferId {
    by: Side::Them,
    n: 0,
};

/// A round that takes longer has failed. Signalling gives up earlier, except with a phone that
/// keeps it waiting.
pub const ROUND_TIME: Duration = Duration::from_secs(100);
/// How often we try to tell a phone the same, if it makes an offer itself at that moment each time.
const TRIES: u8 = 5;

/// One end of a call, and how far it has come with the other one.
#[derive(Debug)]
pub struct Party {
    pub leg: Leg,
    pub end: End,
    /// The round in which it has said what counts now. `None`: nothing counts yet.
    words: Option<OfferId>,
    /// The same before that. Counts again if the last round fails after all.
    before: Option<OfferId>,
    /// Which words of the other phone it was told, whether it liked them or not. Those that change
    /// nothing for it count as well.
    knows: Option<OfferId>,
    /// Which ones we have tried to tell it in vain.
    tried: Option<OfferId>,
    /// How often that has crossed an offer of its own.
    crossed: u8,
    not_before: Duration,
    /// Its own offer, until its turn comes. Without sound, it wants our offer.
    waiting: Option<(OfferId, Option<Sdp>)>,
    round: Option<Round>,
    /// The last offer of its own that we have answered.
    answered: Option<Answered>,
    /// The number of our next round.
    next: u32,
    /// Its phone has put the call on hold, so the other one has nobody to listen to.
    holds: bool,
    /// What it hears of ours while it is in a call. `None`: nothing.
    hears: Option<Clip>,
}

/// There is one at a time for each phone, because sound takes no other one.
#[derive(Debug)]
struct Round {
    id: OfferId,
    stage: Stage,
    /// The words of the other phone that this one hears in it.
    tells: Option<OfferId>,
    until: Duration,
}

/// Until the phone has our answer it can take its offer back, and then all is as it was before.
#[derive(Debug)]
struct Answered {
    id: OfferId,
    /// Which words of the other phone it knew before.
    knew: Option<OfferId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Sound makes our offer.
    Offering,
    /// The phone has it.
    Offered,
    /// We have an offer of the phone. The other one has to be told first.
    Asked,
    /// Sound makes our answer.
    Answering,
}

impl Party {
    /// `next` is the number of our next offer.
    pub fn new(leg: Leg, end: End, next: u32) -> Self {
        Self {
            leg,
            end,
            words: None,
            before: None,
            knows: None,
            tried: None,
            crossed: 0,
            not_before: Duration::ZERO,
            waiting: None,
            round: None,
            answered: None,
            next,
            holds: false,
            hears: None,
        }
    }

    /// Gives it a place in sound.
    pub fn open(&mut self, office: &mut Office) {
        self.leg.open(self.end.sound.clone(), false, office);
    }

    /// The same, but it hears nothing until it has our answer.
    pub fn open_and_wait(&mut self, office: &mut Office) {
        self.leg.open(self.end.sound.clone(), true, office);
    }

    // The first round, which is a part of calling and answering.

    /// It has said this in the first round, and was told what the other phone has said in `knows`.
    pub fn has_agreed(&mut self, id: OfferId, knows: Option<OfferId>) {
        self.words = Some(id);
        self.told(knows);
    }

    /// It called without an offer and has got ours, so its answer is still to come.
    pub fn has_offer(&mut self, id: OfferId, tells: Option<OfferId>, now: Duration) {
        self.round = Some(Round {
            id,
            stage: Stage::Offered,
            tells,
            until: now.saturating_add(ROUND_TIME),
        });
    }

    /// The other one has left the call. Nothing that it has said counts any more, and somebody else
    /// may say something else in a round that has the same number.
    pub fn is_left_alone(&mut self) {
        (self.knows, self.tried, self.crossed) = (None, None, 0);
        if let Some(round) = &mut self.round {
            round.tells = None;
        }
        if let Some(answered) = &mut self.answered {
            answered.knew = None;
        }
    }

    // Music.

    /// Its phone has said what it does with its sound from now on. A line that does not listen but
    /// speaks has its own music, and that is what the other one hears.
    pub fn turned(&mut self, sends: bool, hears: bool) {
        let is_line = matches!(self.end.sound, SoundKind::Trunk { .. });
        self.holds = !(hears || is_line && sends);
    }

    /// Whoever listens while the other one holds the call hears music, and nothing else.
    pub fn hears_music(&mut self, other: &Self, office: &mut Office) {
        self.hears((other.holds && !self.holds).then_some(Clip::Hold), office);
    }

    /// It hears this again and again, or nothing of ours any more.
    pub fn hears(&mut self, clip: Option<Clip>, office: &mut Office) {
        if mem::replace(&mut self.hears, clip) == clip {
            return;
        }
        let leg = self.leg.id;
        office.sound(match clip {
            Some(clip) => SoundOrder::Play {
                leg,
                clips: vec![clip],
                repeat: true,
            },
            None => SoundOrder::Silence { leg },
        });
    }

    /// Sound has ended what it heard, because it is joined to somebody now.
    pub fn has_heard_enough(&mut self) {
        self.hears = None;
    }

    // What the others need to know.

    /// Its offer that has no answer yet.
    pub fn asks(&self) -> Option<OfferId> {
        let round = self.round.as_ref();
        let round = round.filter(|it| it.id.by == Side::Them && it.stage != Stage::Offered);
        let waiting = self.waiting.as_ref().map(|(id, _)| *id);
        waiting.or(round.map(|round| round.id))
    }

    /// The round that is open in sound.
    pub fn opens(&self) -> Option<OfferId> {
        self.round.as_ref().map(|round| round.id)
    }

    /// It has said nothing that anyone could use, and will not do so any more.
    pub fn is_silent(&self) -> bool {
        self.words.is_none() && self.round.is_none()
    }

    /// `other` is the other phone, here and below, if there is one.
    pub fn next_due(&self, other: Option<&Self>) -> Option<Duration> {
        match &self.round {
            Some(round) => Some(round.until),
            // Its own offer comes first, and that waits for the other phone.
            None if self.waiting.is_some() => None,
            None => (self.knows != now(other)).then_some(self.not_before),
        }
    }

    // What happens.

    /// The phone wants to agree again.
    pub fn offered(&mut self, id: OfferId, sdp: Option<Sdp>, office: &mut Office) {
        if self.waiting.is_none() {
            self.waiting = Some((id, sdp));
        } else {
            let (leg, why) = (self.leg.id, Rejection::TooOften);
            office.signal(SignalOrder::Reject { leg, id, why });
        }
    }

    /// Sound has made our offer or our answer.
    pub fn ours(&mut self, other: Option<&Self>, id: OfferId, sdp: Sdp, office: &mut Office) {
        let leg = self.leg.id;
        let Some(round) = self.round.as_mut().filter(|round| round.id == id) else {
            return;
        };
        match (round.stage, id.by) {
            (Stage::Offering, Side::Us) if self.waiting.is_some() || round.tells != now(other) => {
                // The phone has made an offer itself in the meantime, or the other phone has said
                // something newer.
                self.tried = round.tells;
                self.round = None;
                office.sound(SoundOrder::Withdraw { leg, id });
            }
            (Stage::Offering, by) => {
                round.stage = Stage::Offered;
                office.signal(match by {
                    Side::Us => SignalOrder::Offer { leg, id, sdp },
                    Side::Them => SignalOrder::Accept { leg, id, sdp },
                });
            }
            (Stage::Answering, _) => {
                let tells = round.tells;
                self.round = None;
                office.signal(SignalOrder::Accept { leg, id, sdp });
                let knew = self.knows;
                self.answered = Some(Answered { id, knew });
                self.told(tells);
                self.say(id);
            }
            (Stage::Offered | Stage::Asked, _) => {}
        }
    }

    /// Sound makes no offer, because what the other phone has said changes nothing for this one.
    pub fn no_news(&mut self, id: OfferId) {
        let is_this = |round: &mut Round| round.id == id && round.stage == Stage::Offering;
        if let Some(round) = self.round.take_if(is_this) {
            self.told(round.tells);
        }
    }

    /// The phone has answered our offer.
    pub fn accepted(&mut self, id: OfferId, sdp: Sdp, office: &mut Office) {
        let is_this = |round: &mut Round| round.id == id && round.stage == Stage::Offered;
        let Some(round) = self.round.take_if(is_this) else {
            return;
        };
        self.told(round.tells);
        let leg = self.leg.id;
        office.sound(SoundOrder::TakeAnswer { leg, id, sdp });
        // The other phone hears of this in the answer to its offer. If it has that already, it gets
        // an offer. But an answer to an answer is no news, or this would never end.
        let has_begun = |id: OfferId| id.by == Side::Them;
        if has_begun(id) || round.tells.is_some_and(has_begun) {
            self.say(id);
        }
    }

    /// The phone has refused our offer, or taken back its own.
    pub fn rejected(&mut self, id: OfferId, why: Rejection, office: &mut Office) {
        let leg = self.leg.id;
        if self
            .waiting
            .take_if(|(waiting, _)| *waiting == id)
            .is_some()
        {
            return;
        }
        if let Some(round) = self.round.take_if(|round| round.id == id) {
            office.sound(SoundOrder::Withdraw { leg, id });
            match why {
                Rejection::Crossed { wait } if id.by == Side::Us && self.crossed + 1 < TRIES => {
                    self.crossed += 1;
                    self.tried = round.tells;
                    self.not_before = office.now.saturating_add(wait);
                }
                _ => self.failed(&round),
            }
        } else if let Some(answered) = self.answered.take_if(|answered| answered.id == id) {
            // It did that while our answer was on its way. So it goes by what was agreed before,
            // also if we have begun the next round. What was agreed when the call began is never
            // here, because a no cannot take that away.
            office.sound(SoundOrder::Withdraw { leg, id });
            self.knows = answered.knew;
            self.unsay(id);
            // Sound may have worked on our next offer before it hears of that, so it has to do that
            // again.
            let is_in_sound = |round: &&mut Round| round.stage == Stage::Offering;
            if let Some(round) = self.round.as_mut().filter(is_in_sound) {
                round.tells = answered.knew;
            }
        }
    }

    /// Sound could not do something with what the phone has said. The round is over there already.
    pub fn unusable(&mut self, id: OfferId, office: &mut Office) {
        if let Some(round) = self.round.take_if(|round| round.id == id) {
            self.reject(&round, Rejection::NotAcceptable, office);
            self.failed(&round);
        } else {
            self.unsay(id);
        }
    }

    pub fn due(&mut self, office: &mut Office) {
        if let Some(round) = self.round.take_if(|round| round.until <= office.now) {
            let (leg, id) = (self.leg.id, round.id);
            office.sound(SoundOrder::Withdraw { leg, id });
            self.reject(&round, Rejection::NoReply, office);
            self.failed(&round);
        }
    }

    /// Asks sound what this phone has to be told about the other one, as if that was its turn.
    pub fn asks_about(&mut self, other: &Self, office: &mut Office) {
        let id = self.next_of_ours();
        self.offer(id, Some(other), office);
    }

    fn next_of_ours(&mut self) -> OfferId {
        let (by, n) = (Side::Us, self.next);
        self.next = self.next.saturating_add(1);
        OfferId { by, n }
    }

    /// Does what can be done now. Says whether there was anything, because then more may be
    /// possible.
    pub fn go_on(&mut self, other: Option<&Self>, office: &mut Office) -> bool {
        let words = self.now();
        let is_known = other.is_none_or(|other| other.has_heard(words));
        let is_behind = self.knows != now(other);
        let leg = self.leg.id;
        if let Some(round) = &mut self.round {
            let is_next = round.stage == Stage::Asked && is_known;
            if is_next {
                round.stage = Stage::Answering;
                round.tells = now(other);
                office.sound(SoundOrder::MakeAnswer {
                    leg,
                    id: round.id,
                    like: other.map(|other| other.leg.id),
                });
            }
            return is_next;
        }
        if !other.is_some_and(Self::is_leading)
            && let Some((id, sdp)) = self.waiting.take()
        {
            self.take(id, sdp, other, office);
            return true;
        }
        // While an offer of its own waits, ours cannot reach the phone. But sound has to look at
        // what the other one has said before that can get an answer, so it is asked all the same.
        let can_begin = match self.waiting {
            Some(_) => self.tried != now(other),
            None => self.not_before <= office.now,
        };
        if is_behind && can_begin {
            let id = self.next_of_ours();
            self.offer(id, other, office);
            return true;
        }
        false
    }

    /// Its turn has come.
    fn take(&mut self, id: OfferId, sdp: Option<Sdp>, other: Option<&Self>, office: &mut Office) {
        let Some(sdp) = sdp else {
            return self.offer(id, other, office);
        };
        self.round = Some(Round {
            id,
            stage: Stage::Asked,
            tells: None,
            until: office.now.saturating_add(ROUND_TIME),
        });
        let leg = self.leg.id;
        office.sound(SoundOrder::TakeOffer { leg, id, sdp });
    }

    fn offer(&mut self, id: OfferId, other: Option<&Self>, office: &mut Office) {
        self.round = Some(Round {
            id,
            stage: Stage::Offering,
            tells: now(other),
            until: office.now.saturating_add(ROUND_TIME),
        });
        office.sound(SoundOrder::MakeOffer {
            leg: self.leg.id,
            id,
            like: other.map(|other| other.leg.id),
        });
    }

    /// What it says, also if that is not agreed yet.
    pub fn now(&self) -> Option<OfferId> {
        let has_offered = |round: &&Round| matches!(round.stage, Stage::Asked | Stage::Answering);
        let round = self.round.as_ref().filter(has_offered);
        round.map(|round| round.id).or(self.words)
    }

    /// It was told these words, or cannot be told now.
    fn has_heard(&self, words: Option<OfferId>) -> bool {
        self.knows == words || self.tried == words
    }

    /// It has begun a round, and that one is not over.
    fn is_leading(&self) -> bool {
        let round = self.round.as_ref();
        round.is_some_and(|round| round.id.by == Side::Them)
    }

    fn told(&mut self, words: Option<OfferId>) {
        self.knows = words;
        self.crossed = 0;
    }

    fn say(&mut self, id: OfferId) {
        self.before = self.words.replace(id);
    }

    /// What it has said in this round does not count.
    fn unsay(&mut self, id: OfferId) {
        if self.words == Some(id) {
            self.words = self.before.take();
        }
    }

    /// The phone waits for an answer to its offer, and does not get a good one.
    fn reject(&self, round: &Round, why: Rejection, office: &mut Office) {
        let (leg, id) = (self.leg.id, round.id);
        if id.by == Side::Them && round.stage != Stage::Offered {
            office.signal(SignalOrder::Reject { leg, id, why });
        }
    }

    /// What was agreed before still counts. It is not told the same again.
    fn failed(&mut self, round: &Round) {
        if round.id.by == Side::Us {
            self.told(round.tells);
        }
    }
}

/// What a phone says that may be there.
fn now(party: Option<&Party>) -> Option<OfferId> {
    party.and_then(Party::now)
}
