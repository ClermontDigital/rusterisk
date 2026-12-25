//! Watches what the parts say to each other, and names the one that breaks an agreement.
//!
//! The agreements are in `crates/types` and in "A call, step by step" in `docs/ARCHITECTURE.md`.
//! Messages between two parts can cross. So a part has done nothing wrong as long as it cannot know
//! yet what the other one has said.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use link::Entry;
use types::{
    Caller, Destination, Lane, LegId, Maker, OfferId, RecordId, Side, SignalEvent, SignalOrder,
    SoundEvent, SoundOrder,
};

use crate::message::{Message, Start, tag};
use help::Help;

mod help;

/// So long sip may take in a round. It repeats an `INVITE` for 32 seconds. If that had to wait for
/// another one until then, it still has 4 more.
const SIP_WITHIN: Duration = Duration::from_secs(37);
/// The same for calls. An exchange that gets no answer stops waiting after 100 seconds.
const CALLS_WITHIN: Duration = Duration::from_secs(105);
/// So long the engine waits for the `ACK` after its first 200 (RFC 3261, 13.3.1.4).
const ACK_WITHIN: Duration = Duration::from_secs(32);
/// The round in the first `INVITE` of a phone.
const FIRST: OfferId = OfferId {
    by: Side::Them,
    n: 0,
};

#[derive(Default)]
struct Leg {
    /// What `crates/sip` and `crates/calls` know: that this leg is over.
    sip_knows: bool,
    calls_know: bool,
    was_heard: bool,
    was_answered: bool,
    was_confirmed: bool,
    came_in: bool,
    /// Whoever is there is not at a phone of ours.
    is_line: bool,
    transfer: Transfer,
}

/// Whether somebody has asked to transfer the call of this leg. Each time there is one answer.
#[derive(Default)]
struct Transfer {
    sip_waits: bool,
    calls_owe: bool,
}

#[derive(Default)]
struct SoundLeg {
    calls_closed: bool,
    sound_knows: bool,
    /// Offers and answers that `crates/sound` was asked for and has not made yet.
    asked: BTreeSet<OfferId>,
    /// Whom it talks to.
    with: Option<LegId>,
}

/// Who has to say something next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Sip,
    Calls,
    /// The round is over.
    Nobody,
}

/// One round of offer and answer with a phone. Exactly one message ends it.
struct Round {
    /// The phone wants our offer. Then its answer to that ends the round, and not our offer.
    is_late: bool,
    /// What sip and calls know. Each hears of the other one a moment later.
    sip: Turn,
    calls: Turn,
    since: Duration,
}

#[derive(Default)]
pub struct Referee {
    pub now: Duration,
    legs: BTreeMap<LegId, Leg>,
    sound: BTreeMap<LegId, SoundLeg>,
    rounds: BTreeMap<(LegId, OfferId), Round>,
    /// When the engine has answered a phone that called, by `Call-ID`. `None`: nobody has to wait
    /// for the `ACK` any more.
    answered: BTreeMap<String, Option<Duration>>,
    began: BTreeSet<RecordId>,
    ended: BTreeSet<RecordId>,
    /// Those that somebody has answered.
    talked: BTreeSet<RecordId>,
    /// Calls have to answer in the same step.
    has_asked: Option<LegId>,
    help: Help,
    pub fouls: Vec<String>,
}

impl Referee {
    /// The engine has started again. Whatever it had before is over, and its legs can have the names
    /// of older ones.
    pub fn begin_anew(&mut self) {
        self.help.begin_anew();
        *self = Self {
            now: self.now,
            help: std::mem::take(&mut self.help),
            fouls: std::mem::take(&mut self.fouls),
            ..Self::default()
        };
    }

    fn need(&mut self, is_kept: bool, who: &str, what: &str, message: &str) {
        if !is_kept {
            self.fouls.push(format!("{who}: {what}: {message}"));
        }
    }

    /// RFC 3261, 15: whoever has answered a call may only end it when the `ACK` is there, or when it
    /// has waited for that long enough. The phone cannot see that, because its `ACK` may be on its
    /// way.
    pub fn engine_sends(&mut self, message: &Message) {
        self.help.engine_sends(message);
        let (now, call) = (self.now, message.need("Call-ID"));
        let is_invite = message.cseq().is_some_and(|(_, method)| method == "INVITE");
        match &message.start {
            Start::Reply { code: 200, .. } if is_invite => {
                self.answered.entry(call.into()).or_insert(Some(now));
            }
            // Here the phone was called, or the call is up.
            Start::Request { .. } if is_invite => {
                self.answered.entry(call.into()).or_insert(None);
            }
            Start::Request { method, .. } if method == "BYE" => {
                let since = self.answered.get(call).copied().flatten();
                let can_end = since.is_none_or(|since| now >= since + ACK_WITHIN);
                self.need(can_end, "sip", "a BYE before the ACK", call);
            }
            _ => {}
        }
    }

    /// Whoever wants something in the call has the 200 as well, also if its `ACK` got lost.
    pub fn engine_gets(&mut self, message: &Message) {
        self.help.engine_gets(self.now, message);
        let wants_something = matches!(message.method(), "INVITE" | "REFER");
        let is_in_call = wants_something && tag(message.need("To")).is_some();
        if (is_in_call || message.method() == "ACK")
            && let Some(since) = self.answered.get_mut(message.need("Call-ID"))
        {
            *since = None;
        }
    }

    pub fn sip_says(&mut self, event: &SignalEvent) {
        let text = format!("{event:?}");
        match event {
            SignalEvent::Called { leg, sdp: None, .. } => {
                self.begins("sip", (*leg, FIRST), true, &text);
            }
            SignalEvent::Offered { leg, id, sdp } => {
                self.begins("sip", (*leg, *id), sdp.is_none(), &text);
            }
            SignalEvent::Accepted { leg, id, .. } => {
                self.sip_ends((*leg, *id), &[Turn::Sip], &text);
            }
            // The phone can also take back what it has offered.
            SignalEvent::Rejected { leg, id, .. } if id.by == Side::Them => {
                self.sip_ends((*leg, *id), &[Turn::Sip, Turn::Calls], &text);
            }
            SignalEvent::Rejected { leg, id, .. } => {
                self.sip_ends((*leg, *id), &[Turn::Sip], &text);
            }
            SignalEvent::Gone { leg, .. } => self.leg_ends(*leg, &text),
            _ => {}
        }
        let mut need = |is_kept, what| self.fouls.extend(foul(is_kept, "sip", what, &text));
        match event {
            SignalEvent::Called {
                leg, from, dialled, ..
            } => {
                need(leg.maker == Maker::Signalling, "a leg with the wrong maker");
                need(!self.legs.contains_key(leg), "a leg used twice");
                // On a line, a number for help is one like every other.
                let is_emergency =
                    dialled.emergency().is_some() && !matches!(from, Caller::Trunk(_));
                need(
                    is_emergency == (leg.lane == Lane::Emergency),
                    "a leg in the wrong lane",
                );
                need(
                    is_emergency || !matches!(from, Caller::Stranger(_)),
                    "a stranger may only call emergency services",
                );
                let leg_in = Leg {
                    came_in: true,
                    is_line: matches!(from, Caller::Trunk(_)),
                    ..Leg::default()
                };
                self.legs.insert(*leg, leg_in);
            }
            SignalEvent::Trying { leg }
            | SignalEvent::Rings { leg, .. }
            | SignalEvent::Answered { leg, .. }
            | SignalEvent::Refused { leg, .. }
            | SignalEvent::Confirmed { leg }
            | SignalEvent::Gone { leg, .. }
            | SignalEvent::Asked { leg, .. }
            | SignalEvent::Offered { leg, .. }
            | SignalEvent::Accepted { leg, .. }
            | SignalEvent::Rejected { leg, .. }
            | SignalEvent::Transfer { leg, .. } => {
                let Some(it) = self.legs.get_mut(leg) else {
                    return need(false, "a leg that does not exist");
                };
                need(!it.sip_knows, "a leg that is over");
                let has_replied = match event {
                    SignalEvent::Rings { .. } | SignalEvent::Answered { .. } => true,
                    SignalEvent::Refused { code, .. } => *code > 0,
                    _ => false,
                };
                need(!has_replied || it.was_heard, "a reply before the first one");
                match event {
                    SignalEvent::Trying { .. } => {
                        need(!it.came_in && !it.was_heard, "this leg was heard before");
                        it.was_heard = true;
                    }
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
                    SignalEvent::Transfer { .. } => {
                        let is_up = it.was_answered && (!it.came_in || it.was_confirmed);
                        need(is_up, "this leg is not connected yet");
                        need(!it.is_line, "nobody outside may transfer a call");
                        need(leg.lane == Lane::Ordinary, "a transfer in the wrong lane");
                        let is_first = !it.transfer.sip_waits && !it.transfer.calls_owe;
                        need(is_first, "it waits for an answer already");
                        (it.transfer.sip_waits, it.transfer.calls_owe) = (true, true);
                    }
                    _ => {}
                }
            }
            SignalEvent::Registered { .. }
            | SignalEvent::Unregistered { .. }
            | SignalEvent::Contact { .. }
            | SignalEvent::Trunk { .. }
            | SignalEvent::InVain { .. } => {}
        }
    }

    /// After each step.
    pub fn look(&mut self) {
        self.fouls.append(&mut self.help.look(self.now));
        if let Some(leg) = self.has_asked.take() {
            let it = self.legs.get(&leg);
            let has_answer = it.is_none_or(|it| it.calls_know || !it.transfer.calls_owe);
            let text = format!("{leg:?}");
            self.need(has_answer, "calls", "a transfer without an answer", &text);
        }
    }

    pub fn calls_stop(&mut self) {
        self.help.stops();
    }

    pub fn calls_hear_sound(&mut self, event: &SoundEvent) {
        self.help.calls_hear_sound(self.now, event);
    }

    pub fn calls_hear(&mut self, event: &SignalEvent) {
        self.help.calls_hear(self.now, event);
        if let SignalEvent::Gone { leg, .. } | SignalEvent::Refused { leg, .. } = event
            && let Some(it) = self.legs.get_mut(leg)
        {
            it.calls_know = true;
        }
        if let SignalEvent::Transfer { leg, .. } = event {
            self.has_asked = Some(*leg);
        }
        if let SignalEvent::Accepted { leg, id, .. } | SignalEvent::Rejected { leg, id, .. } = event
            && let Some(round) = self.rounds.get_mut(&(*leg, *id))
        {
            round.calls = Turn::Nobody;
        }
    }

    pub fn calls_order(&mut self, order: &SignalOrder) {
        self.help.calls_order(self.now, order);
        let text = format!("{order:?}");
        match order {
            SignalOrder::Offer { leg, id, .. } => {
                self.begins("calls", (*leg, *id), false, &text);
            }
            SignalOrder::Answer { leg, .. } if self.rounds.contains_key(&(*leg, FIRST)) => {
                self.calls_reply((*leg, FIRST), true, &text);
            }
            SignalOrder::Accept { leg, id, .. } => self.calls_reply((*leg, *id), true, &text),
            SignalOrder::Reject { leg, id, .. } => self.calls_reply((*leg, *id), false, &text),
            SignalOrder::End { leg, .. } => self.leg_ends(*leg, &text),
            _ => {}
        }
        let mut need = |is_kept, what| self.fouls.extend(foul(is_kept, "calls", what, &text));
        let leg = match order {
            SignalOrder::Call { leg, to, .. } => {
                need(leg.maker == Maker::Exchange, "a leg with the wrong maker");
                need(!self.legs.contains_key(leg), "a leg used twice");
                let leg_out = Leg {
                    is_line: matches!(to, Destination::Trunk { .. }),
                    ..Leg::default()
                };
                self.legs.insert(*leg, leg_out);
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
            | SignalOrder::Ask { leg }
            | SignalOrder::TransferResult { leg, .. } => leg,
            SignalOrder::LetThrough { .. } => return,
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
            SignalOrder::TransferResult { .. } => {
                need(it.transfer.calls_owe, "nobody has asked for a transfer");
                it.transfer.calls_owe = false;
            }
            _ => {}
        }
    }

    pub fn sip_hears(&mut self, order: &SignalOrder) {
        let (leg, id, is_yes) = match order {
            SignalOrder::End { leg, .. } => {
                if let Some(it) = self.legs.get_mut(leg) {
                    it.sip_knows = true;
                }
                return;
            }
            SignalOrder::TransferResult { leg, .. } => {
                if let Some(it) = self.legs.get_mut(leg) {
                    it.transfer.sip_waits = false;
                }
                return;
            }
            SignalOrder::Offer { leg, id, .. } => {
                if let Some(round) = self.rounds.get_mut(&(*leg, *id)) {
                    (round.sip, round.since) = (Turn::Sip, self.now);
                }
                return;
            }
            SignalOrder::Answer { leg, .. } => (leg, FIRST, true),
            SignalOrder::Accept { leg, id, .. } => (leg, *id, true),
            SignalOrder::Reject { leg, id, .. } => (leg, *id, false),
            _ => return,
        };
        // Otherwise the phone has taken its offer back in the meantime.
        if let Some(round) = self.rounds.get_mut(&(*leg, id))
            && round.sip == Turn::Calls
        {
            round.sip = round.after_reply(is_yes);
            round.since = self.now;
        }
    }

    fn begins(&mut self, who: &str, round: (LegId, OfferId), is_late: bool, text: &str) {
        let is_ours = round.1.by == Side::Us;
        let new = Round {
            is_late,
            // An offer of ours is not there yet.
            sip: Turn::Calls,
            calls: if is_ours { Turn::Sip } else { Turn::Calls },
            since: self.now,
        };
        let is_right = is_ours == (who == "calls") && self.rounds.insert(round, new).is_none();
        self.need(is_right, who, "a round that is not new", text);
    }

    fn sip_ends(&mut self, round: (LegId, OfferId), turns: &[Turn], text: &str) {
        self.in_time(round, text);
        let it = self.rounds.get_mut(&round);
        let turn = it.map(|it| std::mem::replace(&mut it.sip, Turn::Nobody));
        let is_right = turn.is_some_and(|turn| turns.contains(&turn));
        self.need(is_right, "sip", "a round that has no use for this", text);
    }

    fn calls_reply(&mut self, round: (LegId, OfferId), is_yes: bool, text: &str) {
        self.in_time(round, text);
        let turn = self.rounds.get_mut(&round).map(|it| {
            let after = it.after_reply(is_yes);
            std::mem::replace(&mut it.calls, after)
        });
        let is_right = turn == Some(Turn::Calls);
        self.need(is_right, "calls", "a round that has no use for this", text);
    }

    fn leg_ends(&mut self, leg: LegId, text: &str) {
        let rounds = self.rounds.keys().filter(|(of, _)| *of == leg);
        for round in rounds.copied().collect::<Vec<_>>() {
            self.in_time(round, text);
        }
    }

    /// Whoever's turn it is has to come to an end. The first round takes as long as a phone rings.
    fn in_time(&mut self, round: (LegId, OfferId), text: &str) {
        let Some(it) = self.rounds.get(&round) else {
            return;
        };
        let (who, limit) = match (it.sip, it.calls) {
            (Turn::Sip, _) => ("sip", SIP_WITHIN),
            (_, Turn::Calls) if round.1 != FIRST => ("calls", CALLS_WITHIN),
            _ => return,
        };
        let is_kept = self.now.saturating_sub(it.since) <= limit;
        self.need(is_kept, who, "a round without an end", text);
    }

    pub fn calls_order_sound(&mut self, order: &SoundOrder) {
        self.help.calls_order_sound(self.now, order);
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
            | SoundOrder::TakeMessage { leg }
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
            // Nobody ever talks to two others.
            SoundOrder::Join { a, b } => {
                for (leg, other) in [(a, b), (b, a)] {
                    if let Some(it) = self.sound.get_mut(leg) {
                        let was = it.with.replace(*other);
                        let is_free = was.is_none_or(|was| was == *other);
                        need(is_free, "a leg that is joined with somebody else");
                    }
                }
            }
            SoundOrder::Close { leg } | SoundOrder::Apart { leg } => {
                let it = self.sound.get_mut(leg);
                let other = it.and_then(|it| {
                    it.calls_closed |= matches!(order, SoundOrder::Close { .. });
                    it.with.take()
                });
                if let Some(other) = other.and_then(|other| self.sound.get_mut(&other)) {
                    other.with = None;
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
            SoundEvent::Ours { leg, id, .. } | SoundEvent::NoNews { leg, id } => (leg, Some(id)),
            SoundEvent::Unusable { leg, .. }
            | SoundEvent::Agreed { leg, .. }
            | SoundEvent::Unlisted { leg, .. }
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
        self.help.written(entry);
        let text = format!("{entry:?}");
        match entry {
            Entry::Began { record, .. } => {
                let is_new = self.began.insert(*record);
                self.need(is_new, "calls", "two calls with the same name", &text);
            }
            Entry::Joined { record, into } => {
                let is_open = |it: &RecordId| self.began.contains(it) && !self.ended.contains(it);
                let is_right = record != into && is_open(record) && is_open(into);
                self.need(is_right, "calls", "one of the two calls is not open", &text);
                self.ended.insert(*record);
            }
            // Whoever reads this has to see who came after whom.
            Entry::Answered {
                record, instead_of, ..
            } => {
                let was_open = self.began.contains(record) && !self.ended.contains(record);
                let is_first = self.talked.insert(*record);
                let is_right = was_open && is_first == instead_of.is_none();
                self.need(is_right, "calls", "nobody was there before", &text);
            }
            Entry::Ended { record, .. } => {
                let is_right = self.began.contains(record) && self.ended.insert(*record);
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
        let is_over = |it: &Round| (it.sip, it.calls) == (Turn::Nobody, Turn::Nobody);
        let rounds = self.rounds.iter().filter(|(_, it)| !is_over(it));
        [
            self.legs.keys().filter(|leg| is_open(leg)).count(),
            sound.count(),
            rounds.filter(|((leg, _), _)| is_open(leg)).count(),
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
        let help = self.help.left();
        legs.chain(sound)
            .chain(asked)
            .chain(calls)
            .chain(help)
            .collect()
    }
}

impl Round {
    /// Whose turn it is after calls have said yes or no.
    fn after_reply(&self, is_yes: bool) -> Turn {
        match is_yes && self.is_late {
            true => Turn::Sip,
            false => Turn::Nobody,
        }
    }
}

fn foul(is_kept: bool, who: &str, what: &str, message: &str) -> Option<String> {
    (!is_kept).then(|| format!("{who}: {what}: {message}"))
}

#[cfg(test)]
mod tests {
    use types::{Cause, Dialled, Gone, WayIn, Where};

    use super::*;

    fn leg(maker: Maker, n: u64) -> LegId {
        let lane = Lane::Ordinary;
        LegId { maker, lane, n }
    }

    fn called(leg: LegId, number: &str) -> SignalEvent {
        SignalEvent::Called {
            leg,
            record: RecordId::generate(&mut types::Repeatable::new(leg.n)),
            from: Caller::Stranger(WayIn::LocalNetwork),
            address: Where::Direct([192, 168, 1, 7].into()),
            is_at_home: false,
            dialled: Dialled::parse(number).unwrap(),
            unknown: None,
            shown: None,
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
        referee.sip_says(&SignalEvent::Trying { leg });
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

    fn sdp() -> types::Sdp {
        types::Sdp::new("v=0").unwrap()
    }

    /// 101 is in a call, and everyone knows it.
    fn in_a_call() -> (Referee, LegId) {
        let leg = leg(Maker::Signalling, 1);
        let mut referee = Referee::default();
        referee.legs.insert(leg, Leg::default());
        (referee, leg)
    }

    #[test]
    fn a_round_ends_once() {
        for sdp_of_phone in [Some(sdp()), None] {
            let (mut referee, leg) = in_a_call();
            let id = OfferId {
                by: Side::Them,
                n: 1,
            };
            let is_late = sdp_of_phone.is_none();
            let offered = SignalEvent::Offered {
                leg,
                id,
                sdp: sdp_of_phone,
            };
            let accept = SignalOrder::Accept {
                leg,
                id,
                sdp: sdp(),
            };
            let accepted = SignalEvent::Accepted {
                leg,
                id,
                sdp: sdp(),
            };
            referee.sip_says(&offered);
            referee.calls_hear(&offered);
            referee.calls_order(&accept);
            referee.sip_hears(&accept);
            if is_late {
                assert_eq!(referee.open()[2], 1);
                referee.sip_says(&accepted);
                referee.calls_hear(&accepted);
            }
            assert_eq!(referee.fouls, [""; 0]);
            assert_eq!(referee.open()[2], 0);
            referee.calls_order(&accept);
            assert!(referee.fouls[0].starts_with("calls: a round that has no use"));
            referee.sip_says(&accepted);
            assert!(referee.fouls[1].starts_with("sip: a round that has no use"));
            referee.sip_says(&offered);
            assert!(referee.fouls[2].starts_with("sip: a round that is not new"));
        }
    }

    #[test]
    fn a_phone_takes_its_offer_back() {
        let (mut referee, leg) = in_a_call();
        let id = OfferId {
            by: Side::Them,
            n: 1,
        };
        let sdp = sdp();
        let offered = SignalEvent::Offered {
            leg,
            id,
            sdp: Some(sdp.clone()),
        };
        let why = types::Rejection::NotAcceptable;
        let rejected = SignalEvent::Rejected { leg, id, why };
        let accept = SignalOrder::Accept { leg, id, sdp };
        referee.sip_says(&offered);
        referee.calls_hear(&offered);
        referee.sip_says(&rejected);
        // These two cross, so nobody is to blame.
        referee.calls_order(&accept);
        referee.sip_hears(&accept);
        referee.calls_hear(&rejected);
        assert_eq!(referee.fouls, [""; 0]);
        assert_eq!(referee.open()[2], 0);
        referee.calls_order(&accept);
        assert_eq!(referee.fouls.len(), 1);
    }

    #[test]
    fn a_round_without_an_end() {
        for by in [Side::Us, Side::Them] {
            let (mut referee, leg) = in_a_call();
            let id = OfferId { by, n: 1 };
            let sdp = sdp();
            let (who, limit) = if by == Side::Us {
                let offer = SignalOrder::Offer { leg, id, sdp };
                referee.calls_order(&offer);
                referee.sip_hears(&offer);
                ("sip", SIP_WITHIN)
            } else {
                let sdp = Some(sdp);
                referee.sip_says(&SignalEvent::Offered { leg, id, sdp });
                ("calls", CALLS_WITHIN)
            };
            referee.now = limit;
            referee.leg_ends(leg, "");
            assert_eq!(referee.fouls, [""; 0]);
            referee.now += Duration::from_secs(1);
            referee.leg_ends(leg, "");
            let foul = format!("{who}: a round without an end");
            assert!(referee.fouls[0].starts_with(&foul), "{:?}", referee.fouls);
        }
    }

    #[test]
    fn a_transfer_has_one_answer() {
        let (mut referee, leg) = in_a_call();
        let to = Dialled::parse("103").unwrap();
        let joining = None;
        let asks = SignalEvent::Transfer { leg, to, joining };
        let result = Ok(());
        let answer = SignalOrder::TransferResult { leg, result };
        referee.sip_says(&asks);
        assert!(referee.fouls[0].starts_with("sip: this leg is not connected yet"));
        referee.fouls.clear();
        let it = referee.legs.get_mut(&leg).unwrap();
        (it.was_answered, it.transfer) = (true, Transfer::default());

        referee.sip_says(&asks);
        referee.calls_hear(&asks);
        referee.calls_order(&answer);
        referee.look();
        assert_eq!(referee.fouls, [""; 0]);
        // Sip has not heard of it yet.
        referee.sip_says(&asks);
        assert!(referee.fouls[0].starts_with("sip: it waits for an answer already"));
        referee.sip_hears(&answer);
        referee.calls_hear(&asks);
        referee.look();
        assert!(referee.fouls[1].starts_with("calls: a transfer without an answer"));
        referee.calls_order(&answer);
        referee.calls_order(&answer);
        assert!(referee.fouls[2].starts_with("calls: nobody has asked for a transfer"));
        assert_eq!(referee.fouls.len(), 3);
    }

    #[test]
    fn nobody_talks_to_two_others() {
        let [a, b, c] = [1, 2, 3].map(|n| leg(Maker::Exchange, n));
        let mut referee = Referee::default();
        for leg in [a, b, c] {
            referee.sound.insert(leg, SoundLeg::default());
        }
        for order in [
            SoundOrder::Join { a, b },
            SoundOrder::Join { a: b, b: a },
            SoundOrder::Apart { leg: a },
            SoundOrder::Join { a: c, b },
            SoundOrder::Close { leg: c },
            SoundOrder::Join { a, b },
        ] {
            referee.calls_order_sound(&order);
        }
        assert_eq!(referee.fouls, [""; 0]);
        referee.sound.insert(c, SoundLeg::default());
        referee.calls_order_sound(&SoundOrder::Join { a: c, b });
        assert_eq!(referee.fouls.len(), 1);
    }

    #[test]
    fn two_calls_become_one() {
        let mut random = types::Repeatable::new(1);
        let [record, into] = [0; 2].map(|_| RecordId::generate(&mut random));
        let mut referee = Referee::default();
        let joined = Entry::Joined { record, into };
        referee.began.insert(into);
        referee.written(&joined);
        assert_eq!(referee.fouls.len(), 1);
        let mut referee = Referee::default();
        referee.began.extend([record, into]);
        referee.written(&joined);
        assert_eq!(referee.fouls, [""; 0]);
        assert_eq!(referee.left().len(), 1);
        referee.written(&joined);
        assert_eq!(referee.fouls.len(), 1);
    }

    fn message(start: &str, cseq: &str) -> Message {
        let head = "Via: SIP/2.0/UDP 192.168.1.2;branch=z9hG4bK1\r\nMax-Forwards: 70\r\n\
                    From: <sip:101@192.168.1.2>;tag=a\r\nTo: <sip:102@192.168.1.2>;tag=b\r\n\
                    Contact: <sip:192.168.1.2>\r\nCall-ID: 1\r\nContent-Length: 0\r\n";
        Message::read(format!("{start}\r\n{head}CSeq: {cseq}\r\n\r\n").as_bytes()).unwrap()
    }

    #[test]
    fn a_bye_before_the_ack() {
        let yes = message("SIP/2.0 200 OK", "2 INVITE");
        let ack = message("ACK sip:192.168.1.2 SIP/2.0", "2 ACK");
        let bye = message("BYE sip:101@192.168.1.101 SIP/2.0", "1 BYE");
        let ours = message("INVITE sip:101@192.168.1.101 SIP/2.0", "1 INVITE");
        let again = message("INVITE sip:192.168.1.2 SIP/2.0", "3 INVITE");
        let mut repeated = message("INVITE sip:102@192.168.1.2 SIP/2.0", "2 INVITE");
        repeated.headers.retain(|(name, _)| name != "To");
        let repeated = repeated.with("To", "<sip:102@192.168.1.2>");
        for (came, wait, is_right) in [
            (None, 0, false),
            (None, 31, false),
            (None, 32, true),
            (Some(&ack), 0, true),
            (Some(&again), 0, true),
            (Some(&repeated), 0, false),
        ] {
            let mut referee = Referee::default();
            // One for a refusal before that.
            referee.engine_gets(&ack);
            referee.engine_sends(&yes);
            // This one can cross the ACK, and says nothing about it.
            referee.engine_sends(&ours);
            if let Some(message) = came {
                referee.engine_gets(message);
            }
            referee.now += Duration::from_secs(wait);
            // It is the first 200 that counts.
            referee.engine_sends(&yes);
            referee.engine_sends(&bye);
            assert_eq!(referee.fouls.is_empty(), is_right, "{:?}", referee.fouls);
        }
        // The other phone was called. It may hold the call, and gets a 200 for that.
        let mut referee = Referee::default();
        for message in [&ours, &yes, &bye] {
            referee.engine_sends(message);
        }
        assert_eq!(referee.fouls, [""; 0]);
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
            kind: types::SoundKind::App { browser_at: None },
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
