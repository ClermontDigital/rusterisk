//! One call, from the first message to the last.

use std::{collections::BTreeSet, iter, mem, time::Duration};

use link::{Extension, Site, Target};
use types::{
    CallId, Caller, Cause, Destination, DeviceId, Dialled, ExtensionId, Gone, GroupId, Lane, LegId,
    OfferId, RecordId, Refusal, Rejection, Sdp, Shown, Side, SignalOrder, SoundOrder, TrunkId,
    Where, limits,
};

use crate::{
    leg::{End, Leg, Office},
    plan::{OrdinaryPlan, Step},
    record::{Attempt, Record},
    round::{Party, ROUND_TIME, THEIRS},
};

/// What every step gives back. `Err`: the call is over, and why. Then the exchange ends all its
/// legs and writes it down.
pub type Outcome = Result<(), Cause>;

/// The offer in our first message to a phone or a line.
pub const OURS: OfferId = OfferId { by: Side::Us, n: 0 };

/// What came with a new call.
#[derive(Debug)]
pub struct Arrival {
    pub leg: LegId,
    pub record: RecordId,
    pub from: Caller,
    pub address: Where,
    pub is_at_home: bool,
    pub dialled: Dialled,
    pub shown: Option<Shown>,
    pub sdp: Option<Sdp>,
}

impl Arrival {
    /// What is written about it if it is a call for help. No line has been tried.
    pub fn attempt(&self, now: Duration) -> Attempt {
        let (by, dialled) = (self.from.clone(), self.dialled.clone());
        Attempt::new(now, self.record, by, self.address, dialled)
    }
}

#[derive(Debug)]
pub struct Call {
    pub record: Record,
    shown: Shown,
    caller: Party,
    /// If not, it wants our offer.
    has_offered: bool,
    /// Whoever calls is there for sure: a phone that has signed in, or somebody on a line who has our
    /// answer. Until then nothing that the call does has an effect outside of it.
    is_confirmed: bool,
    /// Where it goes if nobody answers.
    next: Option<Step>,
    /// How many more it can take. The rules allow no longer way, but a site from the disk is used
    /// even if it does not follow them, and nobody may ring in a circle.
    steps: usize,
    ringing: Vec<Called>,
    /// How long they ring once the first one of them says that it does. `None`: one has.
    ring_for: Option<Duration>,
    ring_until: Duration,
    /// Why no phone has answered that has stopped ringing. The reason that says most.
    unanswered: Cause,
    hears_ringing: bool,
    /// Has answered. The others go on ringing until the caller can be told, because the sound of
    /// this one may turn out to be of no use.
    first: Option<Called>,
    /// What the caller will be told, which sound makes for each `first`.
    reply: Reply,
    /// The caller has been told, and the two phones are joined.
    is_joined: bool,
    ends: Duration,
}

/// Rings, or is going to as soon as its offer is ready.
#[derive(Debug)]
struct Called {
    party: Party,
    to: Destination,
    call: CallId,
    /// What it said about its sound while it rang.
    early: Option<Sdp>,
    /// What it said when it answered.
    answer: Option<Sdp>,
}

#[derive(Debug)]
enum Reply {
    NotAsked,
    Asked,
    /// An offer for a caller who made none. The phone that it was made for has gone since, and
    /// sound makes only one in a round, so it is for the next one.
    Offer(Sdp),
}

impl Call {
    pub fn new(record: Record, caller: Party, plan: OrdinaryPlan) -> Self {
        let is_confirmed = match &caller.end.who {
            link::Party::Extension { .. } | link::Party::Stranger(_) => true,
            link::Party::Line { .. } => false,
        };
        Self {
            record,
            shown: plan.shown,
            caller,
            is_confirmed,
            has_offered: false,
            next: Some(plan.first),
            steps: limits::TARGET_STEPS,
            ringing: Vec::new(),
            ring_for: None,
            ring_until: Duration::ZERO,
            unanswered: Cause::Offline,
            hears_ringing: false,
            first: None,
            reply: Reply::NotAsked,
            is_joined: false,
            ends: Duration::ZERO,
        }
    }

    pub fn begin(&mut self, sdp: Option<Sdp>, office: &mut Office) -> Outcome {
        match self.is_confirmed {
            true => self.caller.open(office),
            false => self.caller.open_and_wait(office),
        }
        if let Some(sdp) = sdp {
            self.has_offered = true;
            office.sound(SoundOrder::TakeOffer {
                leg: self.caller.leg.id,
                id: THEIRS,
                sdp,
            });
        }
        self.go_on(office)
    }

    /// No ordinary call goes out on a line yet. So a test makes one of a call in the office.
    #[cfg(test)]
    pub fn put_on_line(&mut self, trunk: TrunkId) {
        for phone in self.ringing.iter_mut().chain(&mut self.first) {
            let number = None;
            phone.party.end.who = link::Party::Line { trunk, number };
        }
    }

    pub fn parties(&self) -> impl Iterator<Item = &Party> {
        let phones = self.ringing.iter().chain(&self.first);
        iter::once(&self.caller).chain(phones.map(|phone| &phone.party))
    }

    /// When `due` has to run.
    pub fn until(&self) -> Duration {
        match &self.first {
            Some(phone) if self.is_joined => {
                let caller = self.caller.next_due(Some(&phone.party));
                let phone = phone.party.next_due(Some(&self.caller));
                caller
                    .into_iter()
                    .chain(phone)
                    .fold(self.ends, Duration::min)
            }
            Some(_) => self.ends,
            None => self.ring_until,
        }
    }

    /// All its legs are in the same one.
    pub fn lane(&self) -> Lane {
        self.caller.leg.id.lane
    }

    /// Two phones talk, and there is no other one.
    pub fn is_joined(&self) -> bool {
        self.is_joined
    }

    pub fn is_confirmed(&self) -> bool {
        self.is_confirmed
    }

    /// This leg has our answer.
    pub fn confirmed(&mut self, leg: LegId, office: &mut Office) -> Outcome {
        if leg == self.caller.leg.id && !self.is_confirmed {
            self.is_confirmed = true;
            office.sound(SoundOrder::Start { leg });
        }
        Ok(())
    }

    /// Takes the next step. Without one the call is over, and this says why nobody has answered.
    fn go_on(&mut self, office: &mut Office) -> Outcome {
        while let Some(step) = self.next.take() {
            let Some(steps) = self.steps.checked_sub(1) else {
                break;
            };
            self.steps = steps;
            let rings = match step {
                Step::To(Target::Extension(id)) => self.ring_extension(id, office),
                Step::To(Target::Group(id)) => self.ring_group(id, office),
                Step::To(Target::Outside { then, .. }) => {
                    // No call can go out yet.
                    self.next = then.map(|then| Step::To(*then));
                    continue;
                }
                // It stays there, also if the hour strikes while it rings.
                Step::To(Target::ByHours {
                    schedule,
                    open,
                    closed,
                }) => {
                    let is_closed = office.closed.contains(&schedule);
                    let there = if is_closed { closed } else { open };
                    self.next = Some(Step::To(*there));
                    continue;
                }
                // Nothing can speak or take a message yet. To ring without an end or to stay silent
                // would be worse than to hang up.
                Step::To(Target::Messages(_) | Target::Say(_)) => break,
                #[cfg(any(test, feature = "faults"))]
                Step::Break => panic!("the fault that someone has dialled"),
                #[cfg(any(test, feature = "faults"))]
                Step::BreakSound => {
                    let (leg, clips) = (self.caller.leg.id, Vec::new());
                    let repeat = false;
                    office.sound(SoundOrder::Play { leg, clips, repeat });
                    self.ring_until = office.now.saturating_add(limits::RINGS_WITHIN);
                    Ok(())
                }
            };
            match rings {
                Ok(()) => return Ok(()),
                Err(why) => self.nobody_there(why),
            }
        }
        Err(self.unanswered)
    }

    /// Keeps the reason that says most.
    fn nobody_there(&mut self, why: Cause) {
        if says(why) > says(self.unanswered) {
            self.unanswered = why;
        }
    }

    fn ring_extension(&mut self, id: ExtensionId, office: &mut Office) -> Outcome {
        let extension = extension(office.site, id).ok_or(Cause::NotFound)?;
        self.next = extension.then.clone().map(Step::To);
        // Whoever dials their own number wants their other phones to ring. Whoever only comes to it
        // because nobody else has answered does not.
        let is_dialled = self.steps.saturating_add(1) == limits::TARGET_STEPS;
        if extension.away || (!is_dialled && self.is_own(extension)) {
            return Err(Cause::NoAnswer);
        }
        self.ring(&[extension], extension.seconds, office)
    }

    fn ring_group(&mut self, id: GroupId, office: &mut Office) -> Outcome {
        let site = office.site;
        let mut groups = site.groups.iter();
        let group = groups.find(|it| it.id == id).ok_or(Cause::NotFound)?;
        self.next = group.then.clone().map(Step::To);
        // A site from the disk may have a member twice.
        let mut seen = BTreeSet::new();
        let members = group.members.iter().filter(|id| seen.insert(**id));
        let members = members.filter_map(|id| extension(site, *id));
        // None of the caller's own phones rings, because nobody there can take the call.
        let others = members.filter(|member| !member.away && !self.is_own(member));
        let others: Vec<_> = others.collect();
        if others.is_empty() {
            return Err(Cause::NoAnswer);
        }
        self.ring(&others, group.seconds, office)
    }

    /// Whether this is the extension of whoever calls.
    fn is_own(&self, extension: &Extension) -> bool {
        let mut devices = extension.devices.iter();
        devices.any(|device| self.is_caller(&device.id))
    }

    pub fn is_caller(&self, device: &DeviceId) -> bool {
        self.caller.end.device() == Some(device)
    }

    /// Rings as many of their phones as can ring, all at once, and never the one that calls.
    fn ring(&mut self, extensions: &[&Extension], seconds: u8, office: &mut Office) -> Outcome {
        let mut phones = Vec::new();
        for extension in extensions {
            // This tells the phones of one person that it is the same call.
            let call = CallId::generate(office.random);
            let devices = extension.devices.iter();
            let others = devices.filter(|it| !self.is_caller(&it.id));
            let here = others.filter_map(|it| Some((it, *office.places.get(&it.id)?)));
            let mut here: Vec<_> = here.collect();
            here.sort_by_key(|(_, place)| place.seems_gone);
            for (n, (device, place)) in here.into_iter().enumerate() {
                phones.push((n, place, *extension, device, call));
            }
        }
        if phones.is_empty() {
            return Err(Cause::Offline);
        }
        // Phones that reply come before all others. Among those, each person has one that rings
        // before anybody has two.
        phones.sort_by_key(|(n, place, ..)| (place.seems_gone, *n));
        phones.truncate(most_phones(office.room));
        if phones.is_empty() {
            return Err(Cause::Full);
        }
        // Whoever has a phone here has their first one here.
        let first = phones.iter().filter(|(n, ..)| *n == 0);
        let who = first.map(|(_, _, extension, ..)| extension.id);
        office.journal(self.record.rings(who.collect()));
        for (_, place, extension, device, call) in phones {
            let who = link::Party::Extension {
                id: extension.id,
                number: extension.number.clone(),
                device: device.id.clone(),
            };
            let end = End::of_device(who, device.kind, place.address);
            let mut party = Party::new(Leg::of_called(self.lane(), office), end, 1);
            party.open(office);
            office.sound(SoundOrder::MakeOffer {
                leg: party.leg.id,
                id: OURS,
                like: Some(self.caller.leg.id),
            });
            self.ringing.push(Called {
                party,
                to: Destination::Contact {
                    device: device.id.clone(),
                    contact: place.contact,
                },
                call,
                early: None,
                answer: None,
            });
        }
        let site_says = Duration::from_secs(seconds.into());
        self.ring_for = Some(office.settings.ring.unwrap_or(site_says));
        // Until then the caller may hear nothing at all.
        self.ring_until = office.now.saturating_add(limits::RINGS_WITHIN);
        Ok(())
    }

    /// Sound has made something for a phone.
    pub fn ours(&mut self, leg: LegId, id: OfferId, sdp: Sdp, office: &mut Office) -> Outcome {
        if self.is_joined {
            return self.round(leg, office, |party, other, office| {
                party.ours(Some(other), id, sdp, office);
            });
        }
        if leg == self.caller.leg.id && id == THEIRS {
            self.can_reply(sdp, office)?;
        } else if let Some(phone) = self.phone(leg)
            && !phone.party.leg.in_signalling
            && id == OURS
        {
            phone.party.leg.in_signalling = true;
            let to = phone.to.clone();
            let call = Some(phone.call);
            let shown = self.shown.clone();
            let record = self.record.id;
            office.signal(SignalOrder::Call {
                leg,
                record,
                to,
                shown,
                call,
                may_be_help: false,
                sdp,
            });
        }
        Ok(())
    }

    /// Sound makes no offer for a phone in a call, because the phone can go on as it does.
    pub fn no_news(&mut self, leg: LegId, id: OfferId, office: &mut Office) -> Outcome {
        self.round(leg, office, |party, _, _| party.no_news(id))
    }

    pub fn rings(&mut self, leg: LegId, early: Option<Sdp>, office: &mut Office) -> Outcome {
        if let Some(phone) = self.phone(leg) {
            phone.early = early.or(phone.early.take());
            if let Some(time) = self.ring_for.take() {
                self.ring_until = office.now.saturating_add(time);
            }
            if !self.hears_ringing {
                self.hears_ringing = true;
                office.signal(SignalOrder::Progress {
                    leg: self.caller.leg.id,
                    early: None,
                });
            }
        }
        Ok(())
    }

    /// The first one wins, if its sound is of any use.
    pub fn answered(&mut self, leg: LegId, sdp: Option<Sdp>, office: &mut Office) -> Outcome {
        let Some(phone) = self.phone(leg) else {
            return Ok(());
        };
        if phone.answer.is_none() {
            phone.answer = sdp.or(phone.early.take());
        }
        if phone.answer.is_none() {
            // It has never said where its sound goes, so nobody can talk to it.
            return self.lost(leg, Cause::NoCodec, office);
        }
        self.try_next(office)
    }

    /// Lets sound look at what a phone has said that has answered, and make what the caller will be
    /// told. There is only one such phone at a time.
    fn try_next(&mut self, office: &mut Office) -> Outcome {
        let is_free = !matches!(self.reply, Reply::Asked);
        let mut ringing = self.ringing.iter();
        let place = ringing.position(|phone| phone.answer.is_some());
        let Some(place) = place.filter(|_| is_free) else {
            return Ok(());
        };
        let mut phone = self.ringing.remove(place);
        let like = phone.party.leg.id;
        if let Some(sdp) = phone.answer.take() {
            let (leg, id) = (like, OURS);
            office.sound(SoundOrder::TakeAnswer { leg, id, sdp });
        }
        self.first = Some(phone);
        self.ends = office.now.saturating_add(ROUND_TIME);
        if let Reply::Offer(sdp) = mem::replace(&mut self.reply, Reply::Asked) {
            return self.connect(sdp, None, office);
        }
        let (leg, id, like) = (self.caller.leg.id, THEIRS, Some(like));
        office.sound(if self.has_offered {
            SoundOrder::MakeAnswer { leg, id, like }
        } else {
            SoundOrder::MakeOffer { leg, id, like }
        });
        Ok(())
    }

    fn can_reply(&mut self, sdp: Sdp, office: &mut Office) -> Outcome {
        if !matches!(self.reply, Reply::Asked) {
            return Ok(());
        }
        self.reply = Reply::NotAsked;
        if self.first.is_some() {
            return self.connect(sdp, Some(OURS), office);
        }
        if !self.has_offered {
            self.reply = Reply::Offer(sdp);
        }
        self.try_next(office)
    }

    /// The caller hears that someone has answered. If it gets an offer, that `tells` what the other
    /// phone has said.
    fn connect(&mut self, sdp: Sdp, tells: Option<OfferId>, office: &mut Office) -> Outcome {
        let Some(phone) = &mut self.first else {
            return Ok(());
        };
        let leg = self.caller.leg.id;
        // In this order, or the first words of a caller who speaks at once could get lost.
        office.sound(SoundOrder::Join {
            a: leg,
            b: phone.party.leg.id,
        });
        office.signal(SignalOrder::Answer {
            leg,
            shown: None,
            sdp,
        });
        if self.has_offered {
            phone.party.has_agreed(OURS, Some(THEIRS));
            self.caller.has_agreed(THEIRS, Some(OURS));
        } else {
            phone.party.has_agreed(OURS, None);
            self.caller.has_offer(THEIRS, tells, office.now);
        }
        let by = phone.party.end.who.clone();
        office.journal(self.record.answered(office.now, by));
        self.is_joined = true;
        self.ends = office.now.saturating_add(office.settings.longest_call);
        self.stop_ringing(Cause::AnsweredElsewhere, office);
        self.agree(office)
    }

    pub fn refused(&mut self, leg: LegId, why: Refusal, office: &mut Office) -> Outcome {
        self.not_in_signalling(leg);
        let why = match why {
            Refusal::Busy | Refusal::Declined => Cause::Busy,
            Refusal::NoCodec => Cause::NoCodec,
            Refusal::NotFound
            | Refusal::NotAllowed
            | Refusal::Full
            | Refusal::Unavailable
            | Refusal::NoReply => Cause::Offline,
        };
        self.lost(leg, why, office)
    }

    pub fn gone(&mut self, leg: LegId, why: Gone, office: &mut Office) -> Outcome {
        self.not_in_signalling(leg);
        self.lost(leg, cause_of(why), office)
    }

    /// This leg cannot go on. As long as the caller has not been told of an answer, the other
    /// phones go on ringing.
    pub fn lost(&mut self, leg: LegId, why: Cause, office: &mut Office) -> Outcome {
        if self.is_joined || leg == self.caller.leg.id {
            return Err(why);
        }
        let mut ringing = self.ringing.iter();
        let place = ringing.position(|phone| phone.party.leg.id == leg);
        let phone = place.map(|place| self.ringing.remove(place));
        if let Some(phone) = phone.or_else(|| self.first.take()) {
            office.end(phone.party.leg, why);
        }
        self.nobody_there(why);
        if self.ringing.is_empty() && self.first.is_none() {
            return self.go_on(office);
        }
        // If someone else has answered, that one has its turn when sound has made its reply.
        Ok(())
    }

    /// These phones and lines can go on. Any other one can neither talk nor ring. What a line says
    /// that is not in the site any more is not heard, so its call would never end.
    pub fn keep_only(
        &mut self,
        devices: &BTreeSet<&DeviceId>,
        lines: &BTreeSet<TrunkId>,
        office: &mut Office,
    ) -> Outcome {
        let removed = |party: &Party| match &party.end.who {
            link::Party::Extension { device, .. } => {
                (!devices.contains(device)).then_some(Cause::DeviceRemoved)
            }
            link::Party::Line { trunk, .. } => (!lines.contains(trunk)).then_some(Cause::NoTrunk),
            link::Party::Stranger(_) => None,
        };
        if let Some(why) = removed(&self.caller) {
            return Err(why);
        }
        let phones = self.ringing.iter().chain(&self.first);
        let gone = phones.filter_map(|phone| Some((phone.party.leg.id, removed(&phone.party)?)));
        let gone: Vec<_> = gone.collect();
        for (leg, why) in gone {
            self.lost(leg, why, office)?;
        }
        Ok(())
    }

    pub fn due(&mut self, office: &mut Office) -> Outcome {
        if let Some(phone) = &mut self.first {
            if self.ends <= office.now {
                // Without a reply, sound has never said whether it can do this.
                return Err(match self.is_joined {
                    true => Cause::TooLong,
                    false => Cause::Broken,
                });
            }
            self.caller.due(office);
            phone.party.due(office);
            return self.agree(office);
        }
        // Only if a phone has said that it rings could somebody have answered for the whole time.
        // Otherwise what was before still counts.
        let has_rung = self.ring_for.is_none();
        self.stop_ringing(Cause::NoAnswer, office);
        if has_rung {
            self.unanswered = Cause::NoAnswer;
        } else {
            self.nobody_there(Cause::NoAnswer);
        }
        self.go_on(office)
    }

    // Rounds after the first one.

    pub fn offered(
        &mut self,
        leg: LegId,
        id: OfferId,
        sdp: Option<Sdp>,
        office: &mut Office,
    ) -> Outcome {
        // A phone can do that so soon after its answer that the caller has not been told yet.
        if let Some(party) = self.party(leg) {
            party.offered(id, sdp, office);
        }
        self.agree(office)
    }

    pub fn accepted(&mut self, leg: LegId, id: OfferId, sdp: Sdp, office: &mut Office) -> Outcome {
        self.round(leg, office, |party, _, office| {
            party.accepted(id, sdp, office);
        })
    }

    pub fn rejected(
        &mut self,
        leg: LegId,
        id: OfferId,
        why: Rejection,
        office: &mut Office,
    ) -> Outcome {
        // RFC 3261, 14.1: a phone that does not reply any more has lost the call. But nobody loses
        // a call for help only because of that.
        let is_lost = why == Rejection::NoReply && id.by == Side::Us;
        if is_lost && self.is_joined && self.lane() == Lane::Ordinary {
            return Err(Cause::Broken);
        }
        if let Some(party) = self.party(leg) {
            party.rejected(id, why, office);
        }
        self.agree(office)
    }

    /// Sound could not use what a phone has said. After the first round, what was agreed before
    /// still counts.
    pub fn unusable(&mut self, leg: LegId, id: OfferId, office: &mut Office) -> Outcome {
        if !self.is_joined {
            return self.lost(leg, Cause::NoCodec, office);
        }
        if let Some(party) = self.party(leg) {
            party.unusable(id, office);
        }
        self.agree(office)
    }

    fn round(
        &mut self,
        leg: LegId,
        office: &mut Office,
        event: impl FnOnce(&mut Party, &Party, &mut Office),
    ) -> Outcome {
        if let Some(Called { party, .. }) = &mut self.first {
            if leg == self.caller.leg.id {
                event(&mut self.caller, party, office);
            } else {
                event(party, &self.caller, office);
            }
        }
        self.agree(office)
    }

    /// Goes on with everything that two phones that talk have to agree on.
    fn agree(&mut self, office: &mut Office) -> Outcome {
        let first = self.first.as_mut().filter(|_| self.is_joined);
        let Some(Called { party, .. }) = first else {
            return Ok(());
        };
        if self.caller.is_silent() || party.is_silent() {
            return Err(Cause::NoCodec);
        }
        while self.caller.go_on(Some(party), office) | party.go_on(Some(&self.caller), office) {}
        Ok(())
    }

    /// One that rings, or whose answer has to wait.
    fn phone(&mut self, leg: LegId) -> Option<&mut Called> {
        let mut ringing = self.ringing.iter_mut();
        ringing.find(|phone| phone.party.leg.id == leg)
    }

    fn party(&mut self, leg: LegId) -> Option<&mut Party> {
        let phones = self.ringing.iter_mut().chain(&mut self.first);
        let mut all = iter::once(&mut self.caller).chain(phones.map(|phone| &mut phone.party));
        all.find(|party| party.leg.id == leg)
    }

    fn not_in_signalling(&mut self, leg: LegId) {
        if let Some(party) = self.party(leg) {
            party.leg.in_signalling = false;
        }
    }

    fn stop_ringing(&mut self, why: Cause, office: &mut Office) {
        for phone in self.ringing.drain(..) {
            office.end(phone.party.leg, why);
        }
    }
}

fn extension(site: &Site, id: ExtensionId) -> Option<&Extension> {
    site.extensions.iter().find(|it| it.id == id)
}

/// How many phones a call can ring when so many legs are free. A large group leaves room for other
/// calls, but a few of its phones ring as long as there is any.
fn most_phones(free: usize) -> usize {
    let spare = free.saturating_sub(limits::LEGS_KEPT);
    let most = spare.max(limits::GROUP_RINGS).min(free);
    most.min(limits::PHONES_PER_CALL)
}

pub fn cause_of(gone: Gone) -> Cause {
    match gone {
        Gone::HungUp | Gone::Cancelled => Cause::HungUp,
        Gone::Lost | Gone::Broken => Cause::Broken,
    }
}

/// How much a reason tells the caller when several phones had different ones.
fn says(why: Cause) -> u8 {
    match why {
        Cause::Busy => 4,
        Cause::NoCodec => 3,
        Cause::Broken | Cause::HungUp => 2,
        Cause::NoAnswer | Cause::Full => 1,
        Cause::NotFound
        | Cause::Offline
        | Cause::DeviceFull
        | Cause::NotAllowed
        | Cause::AnsweredElsewhere
        | Cause::TooLong
        | Cause::NoTrunk
        | Cause::DeviceRemoved
        | Cause::LimitReached
        | Cause::MadeRoom => 0,
    }
}
