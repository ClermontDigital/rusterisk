//! What holds for each call to emergency services.
//!
//! While a line is tried, whoever calls waits for that, and then the sentence has to come. If no
//! line rings, it comes after `SENTENCE_AFTER` at the latest. A line that has no room can be tried
//! again after a moment, and that counts as the same try. Nobody hears it while a line rings or
//! somebody talks there.
//!
//! As long as no line takes the call, whoever calls hears the sentence or gets a 503, in time. That
//! ends only if somebody hangs up or dials again, if a new call takes the place, after two minutes,
//! or with the engine. A page or an app for which no line is tried gets the 503 at once. Once somebody talks on a line, the call ends only if one of the two hangs up,
//! or with the engine.
//!
//! Each call is in the journal, in an entry of its own or as a number in one, once more for each
//! other line that is called for it, and once more for the line where somebody answers. One that
//! signalling has refused leads to that and to nothing else.
//!
//! In `crates/calls`, a test holds the exact rules for who gives way and for which entries wait.

use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    time::Duration,
};

use link::Entry;
use types::{
    Caller, Cause, Clip, Destination, Dialled, Gone, LegId, RecordId, SignalEvent, SignalOrder,
    SoundEvent, SoundOrder, TrunkId, WayIn, Where,
    limits::{
        CALLS_PER_STRANGER, EMERGENCY_CALLS, EMERGENCY_CALLS_PER_DEVICE, NOT_ABOUT_ROOM,
        REDIRECTION, ROOM_TRIES_APART, SENTENCE_AFTER, SENTENCE_HEARD_AFTER, SENTENCE_PROTECTED,
        SENTENCE_PROTECTED_WITHIN, SENTENCE_READY_WITHIN, SENTENCE_TIME, STRANGER_CALLS,
    },
};

use super::{FIRST, foul};
use crate::message::{Message, Start, tag};

/// So long an `INVITE` can wait for its answer. The two messages that carry the call to the exchange
/// and the answer back take up to 3 ms each.
const ANSWER_WITHIN: Duration = SENTENCE_READY_WITHIN.saturating_add(Duration::from_millis(6));
/// A line that has no room is tried again by then, or something else happens.
const TRIED_AGAIN_WITHIN: Duration = ROOM_TRIES_APART.saturating_add(Duration::from_millis(6));

/// A device at its home, the same device anywhere else, or somebody at this address who has not
/// signed in. These share places.
type Who = (Caller, bool, Option<IpAddr>);

/// What an entry says about whoever has called.
type Whence = (Caller, Where, Dialled);

/// A request of a phone: `Call-ID`, and the number in `CSeq`.
type Asked = (String, u64);

/// A request that has no answer yet.
#[derive(Debug)]
struct Unanswered {
    /// Since when it could have one.
    since: Duration,
    /// The call that it has become.
    leg: Option<LegId>,
}

/// Somebody who has called for help, until that call is over.
#[derive(Debug)]
struct Plea {
    record: RecordId,
    who: Who,
    address: Where,
    /// When the exchange has heard of it.
    since: Duration,
    /// The legs on lines that are tried for it, or that have it.
    tries: BTreeSet<LegId>,
    /// Those on which there was no room, as it seems.
    full: BTreeSet<LegId>,
    /// One of these can be tried again until then.
    tries_again_by: Option<Duration>,
    /// Those that ring or have answered, and those that have answered.
    ringing: BTreeSet<LegId>,
    answered: BTreeSet<LegId>,
    /// Since when none rings any more.
    quiet_since: Duration,
    /// The line that had the call has gone.
    is_left: bool,
    /// Since when no line is tried any more.
    alone_since: Duration,
    /// A voice is of no use to whoever has dialled 106.
    is_text: bool,
    /// The phone says only after our offer where it listens.
    wants_offer: bool,
    has_place: bool,
    /// Whether the same caller has heard the sentence a short time before. Then this one may have
    /// to give way sooner.
    is_again: bool,
    plays: bool,
    is_answered: bool,
    is_confirmed: bool,
    /// When the sentence could begin.
    ready: Option<Duration>,
    /// Something has to happen by then. `None`: the sentence is heard, or it is the phone's turn.
    goes_on_by: Option<Duration>,
    /// Sound cannot use what the phone says, or the phone does not want what sound says.
    has_failed: bool,
}

impl Plea {
    fn is_of_device(&self) -> bool {
        is_device(&self.who.0)
    }

    /// Somebody talks to whoever has called.
    fn is_connected(&self) -> bool {
        self.is_answered && !self.answered.is_empty()
    }

    /// Whether somebody else can have the place.
    fn can_give_way(&self, now: Duration) -> bool {
        if self.is_connected() {
            return false;
        }
        let is_heard = match self.ready {
            Some(since) => since + SENTENCE_HEARD_AFTER <= now,
            None => self.since + SENTENCE_PROTECTED <= now,
        };
        is_heard || self.is_again
    }

    /// A line is tried, or will be in a moment.
    fn is_tried(&self, now: Duration) -> bool {
        !self.tries.is_empty() || self.tries_again_by.is_some_and(|by| now <= by)
    }

    /// It waits for a line until now, and nothing else could happen before.
    fn waits_for_line(&mut self, now: Duration) {
        self.alone_since = now;
        if let Some(by) = &mut self.goes_on_by {
            *by = now + SENTENCE_READY_WITHIN;
        }
    }
}

#[derive(Default)]
pub struct Help {
    pleas: BTreeMap<LegId, Plea>,
    /// Who has just called.
    newest: Option<(LegId, Who)>,
    /// Which calls can end for that one.
    can_go: BTreeSet<LegId>,
    /// Which calls without a place have to end for it, because the same caller has dialled again.
    given_up: BTreeSet<LegId>,
    /// When somebody has called for the last time.
    last: BTreeMap<Who, Duration>,
    has_stopped: bool,

    /// What the engine has got from phones and not answered yet.
    waits: BTreeMap<Asked, Unanswered>,
    answered: BTreeSet<Asked>,
    /// Each call that got a 200 or a 503.
    told: BTreeSet<String>,

    /// Calls that have no entry yet.
    unwritten: BTreeMap<RecordId, Whence>,
    /// Those that have one, and the lines that are named in all of its entries.
    entries: BTreeMap<RecordId, (Whence, BTreeSet<TrunkId>)>,
    /// The lines that were called for each of them.
    called: BTreeSet<(RecordId, TrunkId)>,
    in_vain: BTreeSet<RecordId>,
    /// Those that somebody has answered on a line.
    reached: BTreeSet<RecordId>,
    /// Devices that have an entry, at home or elsewhere.
    known: BTreeSet<(Caller, bool)>,
    /// The first call of a device has to be written at once.
    first: BTreeSet<RecordId>,
    heard: u32,
    written: u32,

    fouls: Vec<String>,
}

impl Help {
    /// The engine has started again, and still knows who has called before.
    pub fn begin_anew(&mut self) {
        *self = Self {
            known: std::mem::take(&mut self.known),
            fouls: std::mem::take(&mut self.fouls),
            ..Self::default()
        };
    }

    fn need(&mut self, is_kept: bool, who: &str, what: &str, message: &str) {
        self.fouls.extend(foul(is_kept, who, what, message));
    }

    // --- What a phone sees ---

    pub fn engine_gets(&mut self, now: Duration, message: &Message) {
        let Start::Request { method, uri } = &message.start else {
            return;
        };
        let is_new_call = method == "INVITE" && tag(message.need("To")).is_none();
        if let Some(asked) = asked(message)
            && is_new_call
            && is_for_help(uri)
            && !self.answered.contains(&asked)
        {
            let new = Unanswered {
                since: now,
                leg: None,
            };
            self.waits.entry(asked).or_insert(new);
        }
    }

    pub fn engine_sends(&mut self, message: &Message) {
        let Start::Reply { code, .. } = message.start else {
            return;
        };
        let Some(asked) = asked(message).filter(|_| code >= 200) else {
            return;
        };
        if self.waits.remove(&asked).is_none() {
            return;
        }
        // 401: it has to sign in first. 487: it has hung up.
        let is_right = [200, 401, 487, 503].contains(&code);
        let text = message.summary();
        self.need(is_right, "sip", "no answer for a call for help", &text);
        if [200, 503].contains(&code) {
            self.told.insert(asked.0.clone());
        }
        self.answered.insert(asked);
    }

    // --- What the exchange hears ---

    pub fn stops(&mut self) {
        self.has_stopped = true;
    }

    pub fn calls_hear(&mut self, now: Duration, event: &SignalEvent) {
        match event {
            SignalEvent::Called {
                leg,
                record,
                from,
                address,
                is_at_home,
                dialled,
                sdp,
                ..
            } => {
                let Some(number) = dialled.emergency() else {
                    return;
                };
                if matches!(from, Caller::Trunk(_)) {
                    return;
                }
                self.asks((record, from, address, dialled), *is_at_home, 1);
                let plea = Plea {
                    record: *record,
                    who: who(from, *address, *is_at_home),
                    address: *address,
                    since: now,
                    tries: BTreeSet::new(),
                    full: BTreeSet::new(),
                    tries_again_by: None,
                    ringing: BTreeSet::new(),
                    answered: BTreeSet::new(),
                    quiet_since: now,
                    is_left: false,
                    alone_since: now,
                    is_text: number.to_send() == "106",
                    wants_offer: sdp.is_none(),
                    has_place: true,
                    is_again: false,
                    plays: false,
                    is_answered: false,
                    is_confirmed: false,
                    ready: None,
                    goes_on_by: Some(now + SENTENCE_READY_WITHIN),
                    has_failed: false,
                };
                self.comes(now, *leg, plea);
            }
            SignalEvent::InVain {
                record,
                from,
                address,
                is_at_home,
                dialled,
                count,
            } => {
                self.asks((record, from, address, dialled), *is_at_home, *count);
                self.in_vain.insert(*record);
            }
            SignalEvent::Accepted { leg, id: FIRST, .. } => {
                if let Some(plea) = self.pleas.get_mut(leg)
                    && plea.ready.is_none()
                {
                    plea.goes_on_by = Some(now + SENTENCE_READY_WITHIN);
                }
            }
            SignalEvent::Rejected { leg, id: FIRST, .. } => {
                if let Some(plea) = self.pleas.get_mut(leg) {
                    plea.has_failed = true;
                }
            }
            SignalEvent::Confirmed { leg } => {
                if let Some(plea) = self.pleas.get_mut(leg) {
                    plea.is_confirmed = true;
                }
            }
            SignalEvent::Rings { leg, .. } | SignalEvent::Answered { leg, .. } => {
                let mut pleas = self.pleas.values_mut();
                let Some(plea) = pleas.find(|plea| plea.tries.contains(leg)) else {
                    return;
                };
                plea.ringing.insert(*leg);
                if matches!(event, SignalEvent::Answered { .. }) {
                    plea.answered.insert(*leg);
                    self.reached.insert(plea.record);
                }
            }
            SignalEvent::Refused { leg, code, .. } => {
                let mut pleas = self.pleas.values_mut();
                let is_about_room =
                    *code != 0 && !NOT_ABOUT_ROOM.contains(code) && !REDIRECTION.contains(code);
                if let Some(plea) = pleas.find(|plea| plea.tries.contains(leg))
                    && !plea.ringing.contains(leg)
                    && is_about_room
                {
                    plea.full.insert(*leg);
                }
            }
            SignalEvent::Gone { leg, why } => {
                let Some(plea) = self.pleas.remove(leg) else {
                    let mut pleas = self.pleas.values_mut();
                    if let Some(plea) = pleas.find(|plea| plea.answered.contains(leg)) {
                        plea.is_left = true;
                    }
                    return;
                };
                let is_right = match why {
                    Gone::HungUp | Gone::Cancelled => true,
                    // It has never said that it got our answer.
                    Gone::Lost => !plea.is_confirmed,
                    Gone::Broken => false,
                };
                let text = format!("{event:?}");
                self.need(is_right, "sip", "nobody has hung up", &text);
            }
            _ => {}
        }
    }

    /// So many calls for help. All that is known of them is about the first one.
    fn asks(
        &mut self,
        (record, from, address, dialled): (&RecordId, &Caller, &Where, &Dialled),
        is_at_home: bool,
        count: u32,
    ) {
        self.heard += count;
        let call = (from.clone(), *address, dialled.clone());
        let is_new = self.unwritten.insert(*record, call).is_none();
        let text = format!("{record:?}");
        self.need(is_new, "sip", "two calls for help with one name", &text);
        // Those who have not signed in are all counted together.
        if is_device(from) && self.known.insert((from.clone(), is_at_home)) {
            self.first.insert(*record);
        }
    }

    fn comes(&mut self, now: Duration, leg: LegId, mut plea: Plea) {
        // The exchange hears of them in the order in which they came.
        let nameless = self.waits.values_mut().filter(|it| it.leg.is_none());
        if let Some(first) = nameless.min_by_key(|it| it.since) {
            first.leg = Some(leg);
        }
        let with_place = || self.pleas.iter().filter(|(_, it)| it.has_place);
        let own: Vec<_> = with_place()
            .filter(|(_, it)| it.who == plea.who)
            .map(|(leg, it)| (it.since, *leg, it.address))
            .collect();
        let of_strangers = with_place().filter(|(_, it)| !it.is_of_device());
        let is_full = with_place().count() >= EMERGENCY_CALLS
            || !plea.is_of_device() && of_strangers.count() >= STRANGER_CALLS;
        self.can_go = if own.len() >= most(&plea.who) {
            // Whoever dials again has given up the call before. Elsewhere there can be several
            // phones, and each of them has one call before one has two.
            let from_here = own.iter().filter(|(.., at)| *at == plea.address);
            let is_second = |(_, leg, at): &&(Duration, LegId, Where)| {
                own.iter().any(|(_, other, its)| other != leg && its == at)
            };
            let oldest = from_here
                .min()
                .or_else(|| own.iter().filter(is_second).min());
            plea.has_place = oldest.is_some();
            oldest.map(|(_, leg, _)| *leg).into_iter().collect()
        } else if is_full {
            with_place()
                .filter(|(_, it)| plea.is_of_device() || !it.is_of_device())
                .filter(|(_, it)| it.can_give_way(now))
                .map(|(leg, _)| *leg)
                .collect()
        } else {
            BTreeSet::new()
        };
        let from_here = self
            .pleas
            .iter()
            .filter(|(_, it)| it.who == plea.who && it.address == plea.address);
        let given_up = from_here.filter(|(_, it)| !it.has_place);
        self.given_up = given_up.map(|(leg, _)| *leg).collect();
        let before = self.last.insert(plea.who.clone(), now);
        plea.is_again = before.is_some_and(|at| at + SENTENCE_PROTECTED_WITHIN > now);
        self.newest = Some((leg, plea.who.clone()));
        self.pleas.insert(leg, plea);
    }

    pub fn calls_hear_sound(&mut self, now: Duration, event: &SoundEvent) {
        match event {
            SoundEvent::Ready { leg } => {
                if let Some(plea) = self.pleas.get_mut(leg) {
                    plea.ready.get_or_insert(now);
                    if plea.is_answered {
                        plea.goes_on_by = None;
                    }
                }
            }
            SoundEvent::Failed { leg } | SoundEvent::Unusable { leg, .. } => {
                if let Some(plea) = self.pleas.get_mut(leg) {
                    plea.has_failed |= plea.ready.is_none();
                }
            }
            _ => {}
        }
    }

    // --- What the exchange says ---

    pub fn calls_order(&mut self, now: Duration, order: &SignalOrder) {
        match order {
            SignalOrder::Call { record, to, .. } => {
                if let Destination::Trunk { trunk, .. } = to {
                    self.called.insert((*record, *trunk));
                }
                let is_right = !self.in_vain.contains(record);
                let text = format!("{order:?}");
                self.need(is_right, "calls", "nobody waits for this call", &text);
            }
            SignalOrder::Answer { leg, .. } => {
                let Some(plea) = self.pleas.get_mut(leg) else {
                    return;
                };
                plea.is_answered = true;
                plea.goes_on_by = None;
                let hears_somebody = plea.ready.is_some() || !plea.ringing.is_empty();
                let is_right = plea.wants_offer || hears_somebody;
                let text = format!("{leg:?}");
                self.need(is_right, "calls", "an answer without the sentence", &text);
            }
            SignalOrder::End { leg, why } => {
                let Some(plea) = self.pleas.remove(leg) else {
                    return;
                };
                let is_right = self.can_end(now, *leg, &plea, *why);
                let text = format!("{order:?}");
                self.need(is_right, "calls", "no reason to end this call", &text);
            }
            _ => {}
        }
    }

    fn can_end(&mut self, now: Duration, leg: LegId, plea: &Plea, why: Cause) -> bool {
        if plea.is_left || plea.is_connected() {
            return self.has_stopped || plea.is_left;
        }
        if !plea.ringing.is_empty() && !self.has_stopped && !plea.has_failed {
            return false;
        }
        match why {
            Cause::NoTrunk => {
                let is_over = now >= plea.alone_since + SENTENCE_TIME;
                let is_of_no_use = plea.is_text && !plea.plays;
                // A page says before that it cannot do this, and an app hands the call to the
                // phone that it runs on. Neither waits for a sentence.
                let is_far = matches!(plea.address, Where::Front(_));
                let is_elsewhere = is_far && plea.tries.is_empty() && !plea.plays;
                self.has_stopped || is_over || is_of_no_use || is_elsewhere || plea.has_failed
            }
            Cause::Full => {
                let others = self.pleas.values().filter(|it| it.has_place);
                let others = others.filter(|it| plea.is_of_device() || !it.is_of_device());
                let all = match plea.is_of_device() {
                    true => EMERGENCY_CALLS,
                    false => STRANGER_CALLS,
                };
                !plea.plays && others.count() >= all
            }
            Cause::MadeRoom if self.given_up.remove(&leg) => true,
            // One with a place at most ends for each new call.
            Cause::MadeRoom => {
                let is_right = self.can_go.contains(&leg);
                self.can_go.clear();
                is_right
            }
            _ => false,
        }
    }

    pub fn calls_order_sound(&mut self, now: Duration, order: &SoundOrder) {
        match order {
            SoundOrder::Play { leg, clips, repeat } => {
                let Some(plea) = self.pleas.get_mut(leg) else {
                    return;
                };
                if *repeat && *clips == [Clip::Ringing] && !plea.ringing.is_empty() {
                    plea.plays = false;
                    return;
                }
                if !plea.plays && plea.is_tried(now) {
                    plea.waits_for_line(now);
                    self.can_be_answered(*leg, now);
                }
                let Some(plea) = self.pleas.get_mut(leg) else {
                    return;
                };
                plea.plays = true;
                let is_right = *repeat && *clips == [Clip::NoEmergency];
                let text = format!("{order:?}");
                self.need(is_right, "calls", "this is not the sentence", &text);
            }
            SoundOrder::MakeOffer {
                leg,
                like: Some(caller),
                ..
            } => {
                if let Some(plea) = self.pleas.get_mut(caller) {
                    plea.tries.insert(*leg);
                }
            }
            SoundOrder::Silence { leg } | SoundOrder::Close { leg } => {
                if let Some(plea) = self.pleas.get_mut(leg) {
                    plea.plays = false;
                }
                if matches!(order, SoundOrder::Close { .. }) {
                    self.ends_try(now, *leg);
                }
            }
            _ => {}
        }
    }

    fn ends_try(&mut self, now: Duration, line: LegId) {
        let mut plea = self.pleas.iter_mut();
        let Some((leg, plea)) = plea.find(|(_, plea)| plea.tries.contains(&line)) else {
            return;
        };
        let leg = *leg;
        plea.tries.remove(&line);
        if plea.full.remove(&line) {
            plea.tries_again_by = Some(now + TRIED_AGAIN_WITHIN);
        }
        if plea.ringing.remove(&line) {
            plea.quiet_since = now;
        }
        if plea.answered.remove(&line) && plea.is_left {
            // Whoever has talked there has hung up, and nothing else can come of this call.
            return;
        }
        if plea.plays {
            plea.alone_since = now;
        } else {
            plea.waits_for_line(now);
            self.can_be_answered(leg, now);
        }
    }

    /// Until now, the phone had to wait for a line.
    fn can_be_answered(&mut self, leg: LegId, now: Duration) {
        for asked in self.waits.values_mut().filter(|it| it.leg == Some(leg)) {
            asked.since = now;
        }
    }

    pub fn written(&mut self, entry: &Entry) {
        let Entry::Emergency {
            record,
            by,
            address,
            dialled,
            tried,
            connected,
            more,
            ..
        } = entry
        else {
            return;
        };
        self.written += more;
        self.first.remove(record);
        let from = (by.clone(), *address, dialled.clone());
        let line = tried.as_ref().map(|tried| tried.trunk);
        let is_reached = self.reached.contains(record);
        let is_right = if let Some(its) = self.unwritten.remove(record) {
            self.written += 1;
            let is_right = its == from;
            self.entries
                .insert(*record, (its, line.into_iter().collect()));
            is_right
        } else {
            // One more about the same call names another line, or says that somebody has answered.
            let entry = self.entries.get_mut(record);
            entry.is_some_and(|(its, lines)| {
                let is_new = line.is_some_and(|line| lines.insert(line));
                *its == from && (is_new || *connected)
            })
        };
        let text = format!("{entry:?}");
        self.need(
            is_right,
            "calls",
            "nobody has called for help like this",
            &text,
        );
        let was_called = line.is_none_or(|line| self.called.contains(&(*record, line)));
        self.need(was_called, "calls", "this line was not called", &text);
        let is_true = !connected || is_reached;
        self.need(is_true, "calls", "nobody has answered", &text);
    }

    // --- After each step ---

    pub fn look(&mut self, now: Duration) -> Vec<String> {
        let mut wrong = Vec::new();
        for (leg, plea) in &self.pleas {
            let is_tried = plea.is_tried(now);
            if !plea.ringing.is_empty() || plea.is_left {
                if plea.plays {
                    wrong.push((
                        *leg,
                        "the sentence, and a line rings or somebody talks there",
                    ));
                }
            } else if !plea.plays && is_tried {
                if plea.since.max(plea.quiet_since) + SENTENCE_AFTER < now {
                    wrong.push((*leg, "the sentence waits too long for a line"));
                }
            } else if !plea.plays {
                wrong.push((*leg, "neither the sentence nor a 503"));
            } else if plea.goes_on_by.is_some_and(|by| by < now) {
                wrong.push((*leg, "the sentence has not begun in time"));
            } else if !is_tried && plea.alone_since + SENTENCE_TIME < now {
                wrong.push((*leg, "the sentence goes on for more than two minutes"));
            }
        }
        for (leg, what) in wrong {
            self.need(false, "calls", what, &format!("{leg:?}"));
            // Once is enough.
            self.pleas.remove(&leg);
        }

        self.can_go.clear();
        let given_up = std::mem::take(&mut self.given_up);
        if let Some((new, who)) = self.newest.take() {
            // If the new one got a 503, nobody has given up anything.
            let both_go_on = given_up.iter().find(|leg| self.pleas.contains_key(*leg));
            let both_go_on = both_go_on.filter(|_| self.pleas.contains_key(&new));
            let text = format!("{both_go_on:?}");
            let is_over = both_go_on.is_none();
            self.need(is_over, "calls", "a call that was given up goes on", &text);
            let with_place = || self.pleas.values().filter(|it| it.has_place);
            let own = with_place().filter(|it| it.who == who).count();
            let is_right = own <= most(&who) && with_place().count() <= EMERGENCY_CALLS;
            let text = format!("{who:?}");
            self.need(is_right, "calls", "nobody has given way", &text);
        }

        let waits_for_line = |leg: &LegId| {
            let plea = self.pleas.get(leg);
            plea.is_some_and(|plea| !plea.plays && plea.is_tried(now))
        };
        let is_late = |it: &Unanswered| {
            it.since + ANSWER_WITHIN < now && !it.leg.as_ref().is_some_and(waits_for_line)
        };
        let late = self.waits.iter().find(|(_, it)| is_late(it));
        if let Some(asked) = late.map(|(asked, _)| asked.clone()) {
            self.waits.remove(&asked);
            let text = format!("{asked:?}");
            self.need(false, "sip", "a call for help without an answer", &text);
            self.answered.insert(asked);
        }

        // One that waits for a line gets its entry with the first one that is called, or without any.
        let waits = self.pleas.values().filter(|plea| plea.is_tried(now));
        let waits: BTreeSet<_> = waits.map(|plea| plea.record).collect();
        let late: Vec<_> = self.first.difference(&waits).copied().collect();
        for record in late {
            self.first.remove(&record);
            let text = format!("{record:?}");
            self.need(false, "calls", "the first call has no entry", &text);
        }
        std::mem::take(&mut self.fouls)
    }

    /// When everything is over.
    pub fn left(&self) -> impl Iterator<Item = String> {
        let (heard, written, told) = (self.heard, self.written, self.told.len());
        let uncounted = (heard != written)
            .then(|| format!("{heard} calls for help, and {written} of them are in the journal"));
        let is_known = usize::try_from(heard).is_ok_and(|heard| told <= heard);
        let unknown = (!is_known)
            .then(|| format!("{told} calls for help were answered, and calls know of {heard}"));
        uncounted.into_iter().chain(unknown)
    }
}

fn is_device(caller: &Caller) -> bool {
    matches!(caller, Caller::Device(_))
}

fn who(from: &Caller, address: Where, is_at_home: bool) -> Who {
    let is_alone = matches!(from, Caller::Stranger(WayIn::LocalNetwork));
    (from.clone(), is_at_home, is_alone.then_some(address.ip()))
}

fn most(who: &Who) -> usize {
    match is_device(&who.0) {
        true => EMERGENCY_CALLS_PER_DEVICE,
        false => CALLS_PER_STRANGER,
    }
}

/// `None` if it is about anything but an `INVITE`.
fn asked(message: &Message) -> Option<Asked> {
    let (number, method) = message.cseq()?;
    (method == "INVITE").then(|| (message.need("Call-ID").into(), number))
}

fn is_for_help(uri: &str) -> bool {
    let user = uri.strip_prefix("sip:").and_then(|it| it.split('@').next());
    let dialled = user.and_then(Dialled::parse);
    uri == "urn:service:sos" || dialled.is_some_and(|it| it.emergency().is_some())
}

#[cfg(test)]
mod tests;
