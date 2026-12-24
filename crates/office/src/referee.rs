//! Watches what the parts say to each other, and names the one that breaks an agreement.
//!
//! The agreements are in `crates/types` and in "A call, step by step" in `docs/ARCHITECTURE.md`.
//! Messages between two parts can cross. So a part has done nothing wrong as long as it cannot know
//! yet what the other one has said.

use std::collections::{BTreeMap, BTreeSet};

use link::Entry;
use types::{
    Caller, Lane, LegId, Maker, OfferId, SignalEvent, SignalOrder, SoundEvent, SoundOrder,
};

#[derive(Default)]
struct Leg {
    /// What `crates/sip` and `crates/calls` know: that this leg is over.
    sip_knows: bool,
    calls_know: bool,
    was_answered: bool,
    was_confirmed: bool,
    came_in: bool,
}

#[derive(Default)]
struct SoundLeg {
    calls_closed: bool,
    sound_knows: bool,
    /// Offers and answers that `crates/sound` was asked for and has not made yet.
    asked: BTreeSet<OfferId>,
}

#[derive(Default)]
pub struct Referee {
    legs: BTreeMap<LegId, Leg>,
    sound: BTreeMap<LegId, SoundLeg>,
    /// Rounds during a call that have no result yet. `true`: the phone asked for our offer, so the
    /// result is its answer to that.
    rounds: BTreeMap<(LegId, OfferId), bool>,
    began: BTreeSet<u64>,
    ended: BTreeSet<u64>,
    pub fouls: Vec<String>,
}

impl Referee {
    fn need(&mut self, is_kept: bool, who: &str, what: &str, message: &str) {
        if !is_kept {
            self.fouls.push(format!("{who}: {what}: {message}"));
        }
    }

    pub fn sip_says(&mut self, event: &SignalEvent) {
        let text = format!("{event:?}");
        match event {
            SignalEvent::Offered { leg, id, sdp } => {
                self.rounds.insert((*leg, *id), sdp.is_none());
            }
            SignalEvent::Accepted { leg, id, .. } | SignalEvent::Rejected { leg, id, .. } => {
                self.rounds.remove(&(*leg, *id));
            }
            _ => {}
        }
        let mut need = |is_kept, what| self.fouls.extend(foul(is_kept, "sip", what, &text));
        match event {
            SignalEvent::Called {
                leg, from, dialled, ..
            } => {
                need(leg.maker == Maker::Signalling, "a leg with the wrong maker");
                need(!self.legs.contains_key(leg), "a leg used twice");
                let is_emergency = dialled.emergency().is_some();
                need(
                    is_emergency == (leg.lane == Lane::Emergency),
                    "a leg in the wrong lane",
                );
                need(
                    is_emergency || *from != Caller::Stranger,
                    "a stranger may only call emergency services",
                );
                let leg_in = Leg {
                    came_in: true,
                    ..Leg::default()
                };
                self.legs.insert(*leg, leg_in);
            }
            SignalEvent::Rings { leg, .. }
            | SignalEvent::Answered { leg, .. }
            | SignalEvent::Refused { leg, .. }
            | SignalEvent::Confirmed { leg }
            | SignalEvent::Gone { leg, .. }
            | SignalEvent::Offered { leg, .. }
            | SignalEvent::Accepted { leg, .. }
            | SignalEvent::Rejected { leg, .. }
            | SignalEvent::Transfer { leg, .. } => {
                let Some(it) = self.legs.get_mut(leg) else {
                    return need(false, "a leg that does not exist");
                };
                need(!it.sip_knows, "a leg that is over");
                match event {
                    SignalEvent::Rings { .. } => {
                        need(!it.came_in && !it.was_answered, "this leg cannot ring");
                    }
                    SignalEvent::Answered { .. } => {
                        need(!it.came_in && !it.was_answered, "this leg cannot answer");
                        it.was_answered = true;
                    }
                    SignalEvent::Confirmed { .. } => {
                        let is_right = it.came_in && it.was_answered && !it.was_confirmed;
                        need(is_right, "this leg has nothing to confirm");
                        it.was_confirmed = true;
                    }
                    SignalEvent::Refused { .. } => {
                        need(!it.came_in && !it.was_answered, "this leg cannot refuse");
                        it.sip_knows = true;
                    }
                    SignalEvent::Gone { .. } => it.sip_knows = true,
                    _ => {}
                }
            }
            SignalEvent::Registered { .. }
            | SignalEvent::Unregistered { .. }
            | SignalEvent::Contact { .. }
            | SignalEvent::Trunk { .. } => {}
        }
    }

    pub fn calls_hear(&mut self, event: &SignalEvent) {
        if let SignalEvent::Gone { leg, .. } | SignalEvent::Refused { leg, .. } = event
            && let Some(it) = self.legs.get_mut(leg)
        {
            it.calls_know = true;
        }
    }

    pub fn calls_order(&mut self, order: &SignalOrder) {
        let text = format!("{order:?}");
        match order {
            SignalOrder::Offer { leg, id, .. } => {
                self.rounds.insert((*leg, *id), false);
            }
            SignalOrder::Accept { leg, id, .. } if self.rounds.get(&(*leg, *id)) == Some(&true) => {
            }
            SignalOrder::Accept { leg, id, .. } | SignalOrder::Reject { leg, id, .. } => {
                self.rounds.remove(&(*leg, *id));
            }
            _ => {}
        }
        let mut need = |is_kept, what| self.fouls.extend(foul(is_kept, "calls", what, &text));
        let leg = match order {
            SignalOrder::Call { leg, .. } => {
                need(leg.maker == Maker::Exchange, "a leg with the wrong maker");
                need(!self.legs.contains_key(leg), "a leg used twice");
                self.legs.insert(*leg, Leg::default());
                return;
            }
            SignalOrder::Check { lane, legs } => {
                need(
                    legs.iter().all(|leg| leg.lane == *lane),
                    "a leg in the wrong lane",
                );
                return;
            }
            SignalOrder::Progress { leg, .. }
            | SignalOrder::Answer { leg, .. }
            | SignalOrder::End { leg, .. }
            | SignalOrder::Offer { leg, .. }
            | SignalOrder::Accept { leg, .. }
            | SignalOrder::Reject { leg, .. }
            | SignalOrder::TransferResult { leg, .. } => leg,
        };
        let Some(it) = self.legs.get_mut(leg) else {
            return need(false, "a leg that does not exist");
        };
        need(!it.calls_know, "a leg that is over");
        match order {
            SignalOrder::Progress { .. } => {
                need(it.came_in && !it.was_answered, "this leg does not wait");
            }
            SignalOrder::Answer { .. } => {
                need(
                    it.came_in && !it.was_answered,
                    "this leg cannot be answered",
                );
                it.was_answered = true;
            }
            SignalOrder::End { .. } => it.calls_know = true,
            _ => {}
        }
    }

    pub fn sip_hears(&mut self, order: &SignalOrder) {
        if let SignalOrder::End { leg, .. } = order
            && let Some(it) = self.legs.get_mut(leg)
        {
            it.sip_knows = true;
        }
    }

    pub fn calls_order_sound(&mut self, order: &SoundOrder) {
        let text = format!("{order:?}");
        let mut need = |is_kept, what| self.fouls.extend(foul(is_kept, "calls", what, &text));
        let legs = match order {
            SoundOrder::Open { leg, .. } => {
                need(
                    self.legs.contains_key(leg) || leg.maker == Maker::Exchange,
                    "no such leg",
                );
                need(!self.sound.contains_key(leg), "a leg opened twice");
                self.sound.insert(*leg, SoundLeg::default());
                return;
            }
            SoundOrder::Check { .. } => return,
            SoundOrder::Join { a, b } => {
                need(a != b, "a leg joined with itself");
                vec![*a, *b]
            }
            SoundOrder::MakeOffer { leg, like, .. } | SoundOrder::MakeAnswer { leg, like, .. } => {
                [Some(*leg), *like].into_iter().flatten().collect()
            }
            SoundOrder::TakeOffer { leg, .. }
            | SoundOrder::TakeAnswer { leg, .. }
            | SoundOrder::Close { leg }
            | SoundOrder::Withdraw { leg, .. }
            | SoundOrder::Play { leg, .. }
            | SoundOrder::Silence { leg }
            | SoundOrder::Apart { leg }
            | SoundOrder::Start { leg } => vec![*leg],
        };
        for leg in legs {
            let is_open = self.sound.get(&leg).is_some_and(|it| !it.calls_closed);
            need(is_open, "a leg whose sound is not open");
        }
        match order {
            SoundOrder::MakeOffer { leg, id, .. } | SoundOrder::MakeAnswer { leg, id, .. } => {
                if let Some(it) = self.sound.get_mut(leg) {
                    need(it.asked.insert(*id), "asked twice for the same round");
                }
            }
            SoundOrder::Close { leg } => {
                if let Some(it) = self.sound.get_mut(leg) {
                    it.calls_closed = true;
                }
            }
            _ => {}
        }
    }

    pub fn sound_hears(&mut self, order: &SoundOrder) {
        if let SoundOrder::Close { leg } = order
            && let Some(it) = self.sound.get_mut(leg)
        {
            it.sound_knows = true;
        }
    }

    pub fn sound_says(&mut self, event: &SoundEvent) {
        let text = format!("{event:?}");
        let mut need = |is_kept, what| self.fouls.extend(foul(is_kept, "sound", what, &text));
        let (leg, round) = match event {
            SoundEvent::Ours { leg, id, .. } => (leg, Some(id)),
            SoundEvent::Unusable { leg, .. }
            | SoundEvent::Failed { leg }
            | SoundEvent::Direction { leg, .. }
            | SoundEvent::FirstSound { leg }
            | SoundEvent::Quiet { leg, .. }
            | SoundEvent::Ready { leg }
            | SoundEvent::Played { leg }
            | SoundEvent::Digit { leg, .. } => (leg, None),
        };
        let Some(it) = self.sound.get_mut(leg) else {
            return need(false, "a leg that does not exist");
        };
        need(!it.sound_knows, "a leg that is closed");
        if let Some(id) = round {
            need(it.asked.remove(id), "nobody asked for this");
        }
        if let SoundEvent::Unusable { id, .. } = event {
            it.asked.remove(id);
        }
    }

    pub fn written(&mut self, entry: &Entry) {
        let text = format!("{entry:?}");
        match entry {
            Entry::Began { n, .. } => {
                let is_new = self.began.insert(*n);
                self.need(is_new, "calls", "two calls with the same number", &text);
            }
            Entry::Call { n, .. } => {
                let is_right = self.began.contains(n) && self.ended.insert(*n);
                self.need(
                    is_right,
                    "calls",
                    "the end of a call that is not open",
                    &text,
                );
            }
            _ => {}
        }
    }

    /// Legs, legs with sound, and rounds without a result, as far as anyone still has them.
    pub fn open(&self) -> [usize; 3] {
        let is_open = |leg: &LegId| {
            let leg = self.legs.get(leg);
            leg.is_some_and(|it| !(it.sip_knows && it.calls_know))
        };
        let sound = self.sound.values().filter(|it| !it.sound_knows);
        [
            self.legs.keys().filter(|leg| is_open(leg)).count(),
            sound.count(),
            self.rounds.keys().filter(|(leg, _)| is_open(leg)).count(),
        ]
    }

    /// What should be over by now, and is not.
    pub fn left(&self) -> Vec<String> {
        let legs = self.legs.iter().filter_map(|(leg, it)| {
            let who = match (it.sip_knows, it.calls_know) {
                (true, true) => return None,
                (false, true) => "sip still has",
                (true, false) => "calls still have",
                (false, false) => "sip and calls still have",
            };
            Some(format!("{who} {leg:?}"))
        });
        let sound = self.sound.iter().filter(|(_, it)| !it.sound_knows);
        let sound = sound.map(|(leg, _)| format!("the sound is still open of {leg:?}"));
        let asked = self
            .sound
            .iter()
            .filter(|(_, it)| !it.asked.is_empty() && !it.calls_closed);
        let asked = asked.map(|(leg, it)| format!("sound never made {:?} of {leg:?}", it.asked));
        let calls = self.began.difference(&self.ended);
        let calls = calls.map(|n| format!("the journal has no end for call {n}"));
        legs.chain(sound).chain(asked).chain(calls).collect()
    }
}

fn foul(is_kept: bool, who: &str, what: &str, message: &str) -> Option<String> {
    (!is_kept).then(|| format!("{who}: {what}: {message}"))
}

#[cfg(test)]
mod tests {
    use types::{Cause, Dialled, Gone};

    use super::*;

    fn leg(maker: Maker, n: u64) -> LegId {
        let lane = Lane::Ordinary;
        LegId { maker, lane, n }
    }

    fn called(leg: LegId, number: &str) -> SignalEvent {
        SignalEvent::Called {
            leg,
            from: Caller::Stranger,
            address: [192, 168, 1, 7].into(),
            dialled: Dialled::parse(number).unwrap(),
            sdp: None,
        }
    }

    #[test]
    fn names_the_one_who_goes_on_after_the_end() {
        let mut referee = Referee::default();
        let leg = leg(Maker::Exchange, 1);
        referee.legs.insert(leg, Leg::default());
        let why = Cause::HungUp;
        // These two cross, so nobody is to blame.
        referee.calls_order(&SignalOrder::End { leg, why });
        let gone = SignalEvent::Gone {
            leg,
            why: Gone::HungUp,
        };
        referee.sip_says(&SignalEvent::Rings { leg, early: None });
        assert_eq!(referee.fouls, [""; 0]);
        assert_eq!(referee.left().len(), 1);
        referee.sip_hears(&SignalOrder::End { leg, why });
        assert_eq!(referee.left(), [""; 0]);
        referee.sip_says(&gone);
        assert!(referee.fouls[0].starts_with("sip: a leg that is over"));
        referee.calls_order(&SignalOrder::End { leg, why });
        assert!(referee.fouls[1].starts_with("calls: a leg that is over"));
    }

    #[test]
    fn a_stranger_and_a_wrong_lane() {
        let mut referee = Referee::default();
        referee.sip_says(&called(leg(Maker::Signalling, 1), "101"));
        assert_eq!(referee.fouls.len(), 1, "{:?}", referee.fouls);
        referee.sip_says(&called(leg(Maker::Exchange, 2), "000"));
        assert_eq!(referee.fouls.len(), 3, "{:?}", referee.fouls);
    }

    #[test]
    fn sound_that_stays_open() {
        let mut referee = Referee::default();
        let leg = leg(Maker::Exchange, 1);
        referee.calls_order_sound(&SoundOrder::Close { leg });
        assert_eq!(referee.fouls.len(), 1);
        referee.calls_order_sound(&SoundOrder::Open {
            leg,
            kind: types::SoundKind::App,
            wait: false,
        });
        assert_eq!(referee.left().len(), 1);
        referee.calls_order_sound(&SoundOrder::Close { leg });
        referee.sound_hears(&SoundOrder::Close { leg });
        assert_eq!(referee.left(), [""; 0]);
        referee.sound_says(&SoundEvent::Failed { leg });
        assert_eq!(referee.fouls.len(), 2);
    }
}
