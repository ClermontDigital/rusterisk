//! How two phones that talk agree on their sound again: to hold the call, to go on, or to use
//! another codec.
//!
//! What a phone offers concerns the other phone as well. So that one is told first, with an offer
//! of ours, and then the first one gets its answer. Nobody remembers here what was sent and what
//! has to follow. Each phone only knows which words of the other one it has been told, and as long
//! as those are not the newest ones, it is told again.

use std::time::Duration;

use types::{OfferId, Rejection, Sdp, Side, SignalOrder, SoundOrder};

use crate::leg::{Leg, Office};

/// A round that takes longer has failed. Signalling gives up earlier, except with a phone that
/// keeps it waiting.
pub const ROUND_TIME: Duration = Duration::from_secs(100);
/// How often we try to tell a phone the same, if it makes an offer itself at that moment each time.
const TRIES: u8 = 5;

/// A phone in a call, and how far it has come with the other one.
#[derive(Debug)]
pub struct Party {
    pub leg: Leg,
    /// The round in which it has said what counts now. `None`: nothing counts yet.
    words: Option<OfferId>,
    /// The same before that. Counts again if the last round fails after all.
    before: Option<OfferId>,
    /// The last thing that it has said.
    text: Option<Sdp>,
    /// Sound has worked with that. Then it can have an answer at once if it says the same again.
    /// Says nothing while a round is open.
    is_good: bool,
    /// Which words of the other phone it was told, whether it liked them or not.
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
}

/// There is one at a time for each phone, because sound takes no other one.
#[derive(Debug)]
struct Round {
    id: OfferId,
    stage: Stage,
    /// The words of the other phone that this one hears in it.
    tells: Option<OfferId>,
    /// The phone has offered something that it has not said before.
    is_new: bool,
    until: Duration,
}

/// Until the phone has our answer it can take its offer back, and then all is as it was before.
#[derive(Debug)]
struct Answered {
    id: OfferId,
    is_new: bool,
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
    pub fn new(leg: Leg, next: u32) -> Self {
        Self {
            leg,
            words: None,
            before: None,
            text: None,
            is_good: false,
            knows: None,
            tried: None,
            crossed: 0,
            not_before: Duration::ZERO,
            waiting: None,
            round: None,
            answered: None,
            next,
        }
    }

    // The first round, which is a part of calling and answering.

    /// It has said this in the first round, and was told what the other phone has said in `knows`.
    pub fn has_agreed(&mut self, id: OfferId, text: Sdp, knows: Option<OfferId>) {
        self.words = Some(id);
        self.text = Some(text);
        self.is_good = true;
        self.told(knows);
    }

    /// It called without an offer and has got ours, so its answer is still to come.
    pub fn has_offer(&mut self, id: OfferId, tells: Option<OfferId>, now: Duration) {
        self.round = Some(Round {
            id,
            stage: Stage::Offered,
            tells,
            is_new: false,
            until: now.saturating_add(ROUND_TIME),
        });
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

    pub fn next_due(&self, other: &Self) -> Option<Duration> {
        match &self.round {
            Some(round) => Some(round.until),
            // Its own offer comes first, and that waits for the other phone.
            None if self.waiting.is_some() => None,
            None => (self.knows != other.now()).then_some(self.not_before),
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
    pub fn ours(&mut self, other: &Self, id: OfferId, sdp: Sdp, office: &mut Office) {
        let leg = self.leg.id;
        let Some(round) = self.round.as_mut().filter(|round| round.id == id) else {
            return;
        };
        match (round.stage, id.by) {
            (Stage::Offering, Side::Us) if self.waiting.is_some() || round.tells != other.now() => {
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
                let (tells, is_new) = (round.tells, round.is_new);
                self.round = None;
                office.signal(SignalOrder::Accept { leg, id, sdp });
                let knew = self.knows;
                self.answered = Some(Answered { id, is_new, knew });
                self.told(tells);
                self.is_good = true;
                if is_new {
                    self.say(id);
                }
            }
            (Stage::Offered | Stage::Asked, _) => {}
        }
    }

    /// The phone has answered our offer.
    pub fn accepted(&mut self, other: &Self, id: OfferId, sdp: Sdp, office: &mut Office) {
        let is_this = |round: &mut Round| round.id == id && round.stage == Stage::Offered;
        let Some(round) = self.round.take_if(is_this) else {
            return;
        };
        let is_new = self.text.as_ref() != Some(&sdp);
        self.text = Some(sdp.clone());
        self.is_good = false;
        self.told(round.tells);
        let leg = self.leg.id;
        office.sound(SoundOrder::TakeAnswer { leg, id, sdp });
        // Usually the other phone began, and hears of this in the answer to its offer. If it has
        // that already, it is told. But an answer to an answer is no news, or this would never end.
        let is_news = match id.by {
            Side::Them => true,
            Side::Us => !other.is_asking() && round.tells.is_some_and(|it| it.by == Side::Them),
        };
        if is_new && is_news {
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
        } else if self.round.is_none()
            // What was agreed when the call began is not here, and a no cannot take that away.
            && let Some(answered) = self.answered.take_if(|answered| answered.id == id)
        {
            // It did that while our answer was on its way. So it goes by what was agreed before,
            // also if it had only said the same again.
            office.sound(SoundOrder::Withdraw { leg, id });
            self.knows = answered.knew;
            if answered.is_new {
                self.unsay();
            }
        }
    }

    /// Sound could not do something with what the phone has said. The round is over there already.
    pub fn unusable(&mut self, id: OfferId, office: &mut Office) {
        if let Some(round) = self.round.take_if(|round| round.id == id) {
            self.reject(&round, Rejection::NotAcceptable, office);
            self.failed(&round);
        } else if self.words == Some(id) {
            self.unsay();
        } else {
            self.text = None;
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

    /// Does what can be done now. Says whether there was anything, because then more may be
    /// possible.
    pub fn go_on(&mut self, other: &Self, office: &mut Office) -> bool {
        let words = self.now();
        let is_known = other.has_heard(words);
        let is_behind = self.knows != other.now();
        let leg = self.leg.id;
        if let Some(round) = &mut self.round {
            let is_next = round.stage == Stage::Asked && is_known;
            if is_next {
                round.stage = Stage::Answering;
                round.tells = other.now();
                office.sound(SoundOrder::MakeAnswer {
                    leg,
                    id: round.id,
                    like: Some(other.leg.id),
                });
            }
            return is_next;
        }
        if !other.is_leading()
            && let Some((id, sdp)) = self.waiting.take()
        {
            self.take(id, sdp, other, office);
            return true;
        }
        // While an offer of its own waits, ours cannot reach the phone. But sound has to look at
        // what the other one has said before that can get an answer, so it is asked all the same.
        let can_begin = match self.waiting {
            Some(_) => self.tried != other.now(),
            None => self.not_before <= office.now,
        };
        if is_behind && can_begin {
            let (by, n) = (Side::Us, self.next);
            self.next = self.next.saturating_add(1);
            self.offer(OfferId { by, n }, other, office);
            return true;
        }
        false
    }

    /// Its turn has come.
    fn take(&mut self, id: OfferId, sdp: Option<Sdp>, other: &Self, office: &mut Office) {
        let Some(sdp) = sdp else {
            return self.offer(id, other, office);
        };
        let is_new = !self.is_good || self.text.as_ref() != Some(&sdp);
        self.text = Some(sdp.clone());
        self.round = Some(Round {
            id,
            stage: Stage::Asked,
            tells: None,
            is_new,
            until: office.now.saturating_add(ROUND_TIME),
        });
        let leg = self.leg.id;
        office.sound(SoundOrder::TakeOffer { leg, id, sdp });
    }

    fn offer(&mut self, id: OfferId, other: &Self, office: &mut Office) {
        self.round = Some(Round {
            id,
            stage: Stage::Offering,
            tells: other.now(),
            is_new: false,
            until: office.now.saturating_add(ROUND_TIME),
        });
        office.sound(SoundOrder::MakeOffer {
            leg: self.leg.id,
            id,
            like: Some(other.leg.id),
        });
    }

    /// What it says, also if that is not agreed yet.
    fn now(&self) -> Option<OfferId> {
        let offer = self.round.as_ref().filter(|round| round.is_new);
        offer.map(|round| round.id).or(self.words)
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

    /// It will get an answer that says what the other phone can do.
    fn is_asking(&self) -> bool {
        let round = self.round.as_ref();
        round.is_some_and(|round| round.stage == Stage::Asked)
    }

    fn told(&mut self, words: Option<OfferId>) {
        self.knows = words;
        self.crossed = 0;
    }

    fn say(&mut self, id: OfferId) {
        self.before = self.words.replace(id);
    }

    fn unsay(&mut self) {
        self.words = self.before.take();
        self.text = None;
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
        match round.id.by {
            Side::Us => self.told(round.tells),
            Side::Them => self.text = None,
        }
    }
}
