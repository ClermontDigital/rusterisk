//! One call, from the first message to the last.

use std::{
    collections::{BTreeMap, BTreeSet},
    iter, mem,
    time::Duration,
};

use link::{Budget, Device, Entry, Extension, Prompt, Target};
use types::{
    CallId, Caller, Cause, Clip, Destination, DeviceId, Dialled, ExtensionId, FullNumber, Gone,
    GroupId, Lane, LegId, Maker, OfferId, RecordId, Refusal, Rejection, Sdp, Shown, Side,
    SignalOrder, SoundKind, SoundOrder, ToSend, TrunkId, Where, is_about_the_line, limits,
};

use crate::{
    back::Back,
    leg::{End, Leg, Office, Place},
    plan::{
        For, OnTheWay, OrdinaryPlan, OurNumber, Outside, Step, Way, extension, for_a_call_back,
        on_the_way, passed_on,
    },
    record::{Attempt, Record},
    round::{Party, ROUND_TIME, THEIRS},
};

mod machine;
mod transfer;
mod wake;

use machine::Machine;
use transfer::Left;
use wake::Waking;

pub use transfer::Stage;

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
    /// Our answer has arrived there. The network can lose it, and whoever does not have it yet
    /// hears nothing of what the engine plays.
    hears_us: bool,
    /// Whoever calls has our answer. After that it is never told again that it rings or that
    /// somebody has answered.
    has_answer: bool,
    /// Emergency services may be calling back. So all who can take that ring first, and no limit
    /// ends it.
    may_be_help: bool,
    /// Until then it gives way to a call for help only after all others.
    kept_until: Option<Duration>,
    /// Who rings first then.
    back: Option<Back>,
    /// Where it goes if nobody answers.
    next: Option<Step>,
    /// The number of ours that was called. It has `if_unreachable` only as long as nobody was called
    /// there and no phone has sent any reply. For whoever may be from emergency services, a reply is
    /// not enough, and somebody has to answer.
    ours: Option<OurNumber>,
    /// Whose `then` stands in `next`.
    then_of: Option<For>,
    has_rung_phones: bool,
    /// When no phone has replied for so long that it is time for `if_unreachable`.
    unreachable_at: Option<Duration>,
    /// How many more it can take. The rules allow no longer way, but a site from the disk is used
    /// even if it does not follow them, and nobody may ring in a circle.
    steps: usize,
    ringing: Vec<Called>,
    /// The people whose apps a push is to wake while this rings. See `wake`.
    waking: Vec<Waking>,
    /// From then on such an app rings where it has signed in before that, asleep or not.
    rings_asleep_at: Option<Duration>,
    /// Another line can still take this call to the outside. `None` as soon as one of them has rung
    /// or answered, or has said something that is the same on all of them.
    dialling: Option<Dialling>,
    /// It is a call to the outside, or was one until nobody there took it.
    goes_out: bool,
    /// How long they ring once the first one of them says that it does. `None`: one has.
    ring_for: Option<Duration>,
    ring_until: Duration,
    /// Why no phone has answered that has stopped ringing. The reason that says most.
    unanswered: Cause,
    /// The last thing that the caller was told is that it rings.
    hears_ringing: bool,
    /// The last line that the caller has heard before anybody answered there.
    heard: Option<LegId>,
    /// Has answered. The others go on ringing until the caller can be told, because the sound of
    /// this one may turn out to be of no use.
    first: Option<Called>,
    /// What the caller will be told, which sound makes for each `first`.
    reply: Reply,
    /// How often sound was asked for that and has not said anything yet. Only the last one counts,
    /// because it knows of everything that was said before.
    asked: u32,
    /// The caller has been told, and the two phones are joined.
    is_joined: bool,
    ends: Duration,
    /// When the whole call ends, however often somebody transfers it. `None`: nobody has answered
    /// yet, or no limit ends it.
    longest: Option<Duration>,
    /// Nobody has answered, and the engine takes a message. Then there are no phones.
    machine: Option<Machine>,
    /// The last one who has transferred it.
    left: Option<Left>,
    /// The next step hands it over, and may need a line for that.
    is_handed_over: bool,
}

#[derive(Debug)]
struct Dialling {
    /// `ways` are those that were not tried yet.
    outside: Outside,
    /// The site has passed the call on. `None`: whoever calls has dialled the number.
    whose: Option<For>,
    /// How long it rings there. `None`: as long as a line may.
    seconds: Option<Duration>,
    /// How many more lines it can try.
    tries: usize,
    /// The one that it is tried on now has sent a reply of any kind.
    has_reply: bool,
}

/// Rings, or is going to as soon as its offer is ready.
#[derive(Debug)]
struct Called {
    party: Party,
    /// `None`: it is in a call already, and need not be called.
    to: Option<Destination>,
    /// See `Dialling`.
    whose: Option<For>,
    /// Who is calling, as it shows there.
    shown: Shown,
    /// See `SignalOrder::Call`. A line has none.
    call: Option<CallId>,
    /// What it said about its sound while it rang.
    early: Option<Sdp>,
    /// How often sound still has to say whether that can be used. Only for a line, because no phone
    /// has anything to say before somebody answers.
    looks: u32,
    /// What it said when it answered.
    answer: Option<Sdp>,
}

#[derive(Debug)]
enum Reply {
    NotAsked,
    Asked,
    /// So that the caller hears what this line plays before anybody answers.
    Early(LegId),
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
            hears_us: false,
            has_offered: false,
            has_answer: false,
            may_be_help: plan.back.is_some(),
            kept_until: plan.back.as_ref().map(|back| back.first_until),
            back: plan.back,
            next: Some(plan.first),
            ours: plan.called,
            then_of: None,
            has_rung_phones: false,
            unreachable_at: None,
            steps: limits::TARGET_STEPS,
            ringing: Vec::new(),
            waking: Vec::new(),
            rings_asleep_at: None,
            dialling: None,
            goes_out: false,
            ring_for: None,
            ring_until: Duration::ZERO,
            unanswered: Cause::Offline,
            hears_ringing: false,
            heard: None,
            first: None,
            reply: Reply::NotAsked,
            asked: 0,
            is_joined: false,
            ends: Duration::ZERO,
            longest: None,
            machine: None,
            left: None,
            is_handed_over: false,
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
        if let Some(back) = self.back.take()
            && self.rings_for_help(&back, office)
        {
            return Ok(());
        }
        self.go_on(office)
    }

    /// So a test about lines can begin with a call in the office.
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
        if let Some(phone) = self.first.as_ref().filter(|_| self.is_joined) {
            let caller = self.caller.next_due(Some(&phone.party));
            let phone = phone.party.next_due(Some(&self.caller));
            return caller
                .into_iter()
                .chain(phone)
                .fold(self.ends, Duration::min);
        }
        let caller = self.caller.next_due(None);
        let next = match &self.machine {
            Some(machine) => machine.until,
            None => self.rings_until(),
        };
        let next = self.rings_asleep_at.map_or(next, |at| at.min(next));
        caller.map_or(next, |at| at.min(next))
    }

    /// When something has to happen because nobody has answered, or because sound says nothing about
    /// whoever has.
    fn rings_until(&self) -> Duration {
        match &self.first {
            Some(_) => self.ends,
            None => self
                .unreachable_at
                .map_or(self.ring_until, |at| at.min(self.ring_until)),
        }
    }

    /// Whether this leg can begin rounds, because it is in a call and not only rings.
    fn is_up(&self, leg: LegId) -> bool {
        self.has_answer && (self.is_joined || leg == self.caller.leg.id)
    }

    /// Whoever calls has our answer, and nobody to talk to. They hear the engine, or wait until
    /// somebody takes the call that was transferred.
    fn is_alone(&self) -> bool {
        self.has_answer && !self.is_joined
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

    pub fn goes_out(&self) -> bool {
        self.goes_out
    }

    /// Whether other ordinary calls end before this one if a call for help needs the line.
    pub fn is_kept(&self, now: Duration) -> bool {
        self.kept_until.is_some_and(|until| until > now)
    }

    /// Whether its next step may be to call on a line.
    pub fn may_need_a_line(&self) -> bool {
        let has_more = self.dialling.is_some() || self.next.is_some() || self.can_leave();
        self.is_handed_over || has_more && !self.is_joined
    }

    /// For whom the site has passed this call on to a number outside, as long as that goes on.
    pub fn passed_on(&self) -> impl Iterator<Item = For> {
        let called = self.ringing.iter().chain(&self.first);
        called.filter_map(|it| it.whose.clone())
    }

    /// This leg has our answer: it says so, or its sound comes to where the answer says. From a
    /// line, sound proves nothing. `true`: something waits for this, so `confirmed` comes next.
    pub fn hears_us(&mut self, leg: LegId, by_sound: bool) -> bool {
        // A phone can send sound before our answer, if it knows already where.
        let is_proof = !by_sound || self.has_answer && self.is_confirmed;
        if leg != self.caller.leg.id || self.hears_us || !is_proof {
            return false;
        }
        self.hears_us = true;
        !self.is_confirmed || self.machine.as_ref().is_some_and(Machine::waits_for_caller)
    }

    pub fn confirmed(&mut self, leg: LegId, office: &mut Office) -> Outcome {
        if !self.is_confirmed {
            self.is_confirmed = true;
            office.sound(SoundOrder::Start { leg });
        }
        self.greets(office);
        Ok(())
    }

    /// Takes the next step. Without one the call goes back to whoever has transferred it. Otherwise
    /// it is over, and this says why nobody has answered.
    fn go_on(&mut self, office: &mut Office) -> Outcome {
        match self.next_step(office) {
            Err(_) if self.comes_back(office) => Ok(()),
            outcome => outcome,
        }
    }

    fn next_step(&mut self, office: &mut Office) -> Outcome {
        // Nothing rings now, so nobody is woken for it any more.
        self.wakes_nobody();
        let is_unreachable = |others| match others {
            OnTheWay::Nobody => true,
            OnTheWay::NoPhones => self.has_rung_phones,
            OnTheWay::Somebody => false,
        };
        if self.can_leave()
            && (self.may_be_help || is_unreachable(self.on_the_way(|_| true, office)))
            && self.leaves_the_office(office)
        {
            return Ok(());
        }
        while let Some(step) = self.next.take() {
            let Some(steps) = self.steps.checked_sub(1) else {
                break;
            };
            self.steps = steps;
            let rings = match step {
                Step::To(Target::Extension(id)) => self.ring_extension(id, office),
                Step::To(Target::Group(id)) => self.ring_group(id, office),
                Step::To(Target::Outside {
                    number,
                    seconds,
                    then,
                }) => {
                    self.next = then.map(|then| Step::To(*then));
                    let seconds = Some(Duration::from_secs(seconds.into()));
                    let ours = self.ours.as_ref();
                    let ours = ours.map(|ours| For::Number(ours.number.clone()));
                    if let Some(whose) = ours.or(self.then_of.clone())
                        && self.passes_on(&number, whose, seconds, office)
                    {
                        return Ok(());
                    }
                    continue;
                }
                Step::Outside(outside) => {
                    self.goes_out = self.left.is_none();
                    self.no_line(Cause::NoTrunk, None);
                    if self.goes_outside(outside, None, None, office) {
                        return Ok(());
                    }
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
                Step::To(Target::Messages(extension)) => {
                    if self.asks_for_message(extension, office) {
                        return Ok(());
                    }
                    break;
                }
                // Nothing can speak yet. To ring without an end or to stay silent would be worse than
                // to hang up. If nobody was to be rung before, whoever calls hears what their own
                // provider says about such a number.
                Step::To(Target::Say(Prompt::NotInUse)) => {
                    if self.unanswered == Cause::Offline {
                        self.unanswered = Cause::NotFound;
                    }
                    break;
                }
                Step::To(Target::Say(Prompt::Closed)) => break,
                Step::Check => self.checks_sound(office),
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

    /// The same for a line. Of two reasons that say equally much, the later one counts, because
    /// this line was the better one until then. Whoever has not dialled that number themselves
    /// hears first why nobody in the office has answered.
    fn no_line(&mut self, why: Cause, whose: Option<&For>) {
        if whose.is_some() {
            self.nobody_there(why);
        } else if says(why) >= says(self.unanswered) {
            self.unanswered = why;
        }
    }

    /// The phones that can still ring if nobody answers now. `counts` says whether one that has
    /// signed in is there.
    fn on_the_way(&self, counts: impl Fn(&Place) -> bool, office: &Office) -> OnTheWay {
        let Some(Step::To(next)) = &self.next else {
            return OnTheWay::NoPhones;
        };
        on_the_way(office.site, office.closed, next, |device| {
            let is_here = office.places.get(&device.id).is_some_and(&counts);
            !self.is_caller(&device.id) && (is_here || wake::can_wake(device, office))
        })
    }

    /// Whether `if_unreachable` still counts.
    fn can_leave(&self) -> bool {
        let ours = self.ours.as_ref();
        ours.is_some_and(|ours| ours.if_unreachable.is_some())
    }

    /// Nobody in the office can be reached. `false`: the site has no number for that, or nobody can
    /// be called there now.
    fn leaves_the_office(&mut self, office: &mut Office) -> bool {
        self.unreachable_at = None;
        let Some(ours) = &mut self.ours else {
            return false;
        };
        let whose = match self.may_be_help {
            true => For::Help(ours.number.clone()),
            false => For::Number(ours.number.clone()),
        };
        let Some(number) = ours.if_unreachable.take() else {
            return false;
        };
        self.passes_on(&number, whose, None, office)
    }

    /// A phone in the office has replied, so the call goes its normal way.
    fn is_reached(&mut self) {
        self.unreachable_at = None;
        if let Some(ours) = &mut self.ours
            && !self.may_be_help
        {
            ours.if_unreachable = None;
        }
    }

    /// The site has this number outside for whoever cannot be reached. `false`: it cannot be called
    /// now.
    fn passes_on(
        &mut self,
        number: &FullNumber,
        whose: For,
        seconds: Option<Duration>,
        office: &mut Office,
    ) -> bool {
        if office.passed_on.contains(&whose) {
            return false;
        }
        let outside = passed_on(office.site, number, &whose, self.who_dialled());
        outside.is_some_and(|outside| self.goes_outside(outside, Some(whose), seconds, office))
    }

    /// Calls a number of the public network. `false`: there is no line for it, or there are no
    /// minutes left.
    fn goes_outside(
        &mut self,
        outside: Outside,
        whose: Option<For>,
        seconds: Option<Duration>,
        office: &mut Office,
    ) -> bool {
        let mut budgets = outside.budgets.iter().filter(|_| !outside.has_no_limit);
        let used_up = budgets.find(|it| !office.minutes.has_some(office.site, office.settings, it));
        if let Some(budget) = used_up {
            self.no_line(Cause::LimitReached, whose.as_ref());
            office.journal(Entry::LimitReached {
                limit: name_of(budget).into(),
                device: self.who_dialled().cloned(),
            });
            return false;
        }
        self.dialling = Some(Dialling {
            outside,
            whose,
            seconds,
            tries: limits::LINES_PER_CALL,
            has_reply: false,
        });
        self.next_line(office)
    }

    /// Begins on the next line that can take a call to the outside. `false`: none is left.
    fn next_line(&mut self, office: &mut Office) -> bool {
        let Some(mut dialling) = self.dialling.take() else {
            return false;
        };
        let (site, lines) = (office.site, office.lines);
        let has_no_limit = dialling.outside.has_no_limit;
        let ways = &mut dialling.outside.ways;
        ways.retain(|way| {
            let mut trunks = site.trunks.iter();
            let line = trunks.find(|line| line.id == way.trunk);
            let has_room = lines.get(&way.trunk).is_some_and(|line| line.has_room);
            line.is_some_and(|line| !line.lacks_password()) && has_room
        });
        let before = ways.len();
        ways.retain(|way| {
            let budget = Budget::Line(way.trunk);
            has_no_limit || office.minutes.has_some(site, office.settings, &budget)
        });
        if ways.len() < before {
            self.no_line(Cause::LimitReached, dialling.whose.as_ref());
        }
        let is_up = |way: &Way| lines.get(&way.trunk).is_none_or(|line| !line.is_down);
        let best = ways.iter().position(is_up).unwrap_or(0);
        let (Some(way), Some(tries)) = (ways.remove(best), dialling.tries.checked_sub(1)) else {
            return false;
        };
        let mut trunks = site.trunks.iter();
        let Some(line) = trunks.find(|line| line.id == way.trunk) else {
            return false;
        };
        if office.room == 0 {
            self.no_line(Cause::Full, dialling.whose.as_ref());
            return false;
        }
        let number = dialling.outside.number.clone();
        let mut pays = dialling.outside.budgets.clone();
        pays.push(Budget::Line(way.trunk));
        let end = End {
            who: link::Party::Line {
                trunk: way.trunk,
                number: Dialled::parse(number.as_str()),
            },
            sound: SoundKind::Trunk {
                networks: line.networks.clone(),
                emergency: false,
                inside: line.inside,
            },
            pays,
            ours: Some(way.shown.clone()),
        };
        let mut party = Party::new(Leg::of_called(self.lane(), office), end, 1);
        party.open(office);
        office.sound(SoundOrder::MakeOffer {
            leg: party.leg.id,
            id: OURS,
            like: Some(self.caller.leg.id),
        });
        self.ringing.push(Called {
            party,
            to: Some(Destination::Trunk {
                trunk: way.trunk,
                number: ToSend::Number(number),
            }),
            whose: dialling.whose.clone(),
            // What we call our people is nobody's business outside.
            shown: Shown {
                number: Some(way.shown.as_str().into()),
                name: None,
            },
            call: None,
            early: None,
            looks: 0,
            answer: None,
        });
        self.ring_for = dialling.seconds;
        self.dialling = Some(Dialling {
            tries,
            has_reply: false,
            ..dialling
        });
        self.ring_until = office.now.saturating_add(limits::GIVE_UP_LINE);
        true
    }

    /// The first reply to our call. A line that has sent one is not given up any more only because
    /// it does not ring.
    pub fn trying(&mut self, leg: LegId, office: &mut Office) -> Outcome {
        if !self.is_on_a_line(leg) {
            self.is_reached();
        } else if let Some(dialling) = self.dialling.as_mut().filter(|it| !it.has_reply) {
            dialling.has_reply = true;
            let time = self
                .ring_for
                .map(|time| limits::RINGS_WITHIN.saturating_add(time));
            let time = time.unwrap_or(limits::OUTSIDE_RINGS);
            self.ring_until = office.now.saturating_add(time);
        }
        Ok(())
    }

    fn ring_extension(&mut self, id: ExtensionId, office: &mut Office) -> Outcome {
        let extension = extension(office.site, id).ok_or(Cause::NotFound)?;
        self.next = extension.then.clone().map(Step::To);
        self.then_of = Some(For::Extension(id));
        // Whoever dials their own number wants their other phones to ring. Whoever only comes to it
        // because nobody else has answered does not.
        if extension.away || (!self.is_first_step() && self.is_own(extension)) {
            return Err(Cause::NoAnswer);
        }
        self.ring(&[extension], extension.seconds, office)
    }

    fn ring_group(&mut self, id: GroupId, office: &mut Office) -> Outcome {
        let site = office.site;
        let mut groups = site.groups.iter();
        let group = groups.find(|it| it.id == id).ok_or(Cause::NotFound)?;
        self.next = group.then.clone().map(Step::To);
        self.then_of = Some(For::Group(id));
        // A site from the disk may have a member twice.
        let mut seen = BTreeSet::new();
        let members = group.members.iter().filter(|id| seen.insert(**id));
        let members = members.filter_map(|id| extension(site, *id));
        // None of the caller's own phones rings, because nobody there can take the call. Whoever has
        // just transferred it to this group does not want it.
        let others = members.filter(|member| {
            let mut devices = member.devices.iter();
            let has_left = devices.any(|device| self.has_just_left(&device.id));
            !member.away && !self.is_own(member) && !has_left
        });
        let others: Vec<_> = others.collect();
        if others.is_empty() {
            return Err(Cause::NoAnswer);
        }
        self.ring(&others, group.seconds, office)
    }

    /// Where somebody has dialled that it goes, and not where it goes after that.
    fn is_first_step(&self) -> bool {
        self.steps.saturating_add(1) == limits::TARGET_STEPS
    }

    /// Whether this is the extension of whoever calls.
    fn is_own(&self, extension: &Extension) -> bool {
        let mut devices = extension.devices.iter();
        devices.any(|device| self.is_caller(&device.id))
    }

    pub fn is_caller(&self, device: &DeviceId) -> bool {
        self.caller.end.device() == Some(device)
    }

    /// The same, but not for a phone that we have called and that is the caller only because
    /// somebody has transferred the call.
    pub fn is_started_by(&self, device: &DeviceId) -> bool {
        self.caller.leg.id.maker == Maker::Signalling && self.is_caller(device)
    }

    /// Rings as many of their phones as can ring, all at once, and never the one that calls. An app
    /// that a push can wake rings when it has signed in after that. See `wake`.
    fn ring(&mut self, extensions: &[&Extension], seconds: u8, office: &mut Office) -> Outcome {
        let (mut phones, mut waking) = (Vec::new(), Vec::new());
        for extension in extensions {
            // This tells the phones of one person that it is the same call.
            let call = CallId::generate(office.random);
            let devices = extension.devices.iter();
            let others =
                devices.filter(|it| !self.is_caller(&it.id) && !self.has_just_left(&it.id));
            let (asleep, awake): (Vec<_>, Vec<_>) =
                others.partition(|it| wake::can_wake(it, office));
            let here = awake.into_iter();
            let here = here.filter_map(|it| Some((it, *office.places.get(&it.id)?)));
            let mut here: Vec<_> = here.collect();
            here.sort_by_key(|(_, place)| place.seems_gone);
            for (n, (device, place)) in here.into_iter().enumerate() {
                phones.push((n, place, *extension, device, call));
            }
            waking.extend(Waking::new(extension.id, call, &asleep));
        }
        if phones.is_empty() && waking.is_empty() {
            return Err(Cause::Offline);
        }
        let has_phones = !phones.is_empty();
        // Phones that reply come before all others. Among those, each person has one that rings
        // before anybody has two.
        phones.sort_by_key(|(n, place, ..)| (place.seems_gone, *n));
        phones.truncate(most_phones(office.room));
        if has_phones && phones.is_empty() {
            return Err(Cause::Full);
        }
        // Whoever has a phone here has their first one here.
        let first = phones.iter().filter(|(n, ..)| *n == 0);
        let mut who: Vec<_> = first.map(|(_, _, extension, ..)| extension.id).collect();
        let woken = waking.iter().map(|it| it.extension);
        let woken: Vec<_> = woken.filter(|id| !who.contains(id)).collect();
        who.extend(woken);
        office.journal(self.record.rings(who));
        for (_, place, extension, device, call) in phones {
            self.ring_phone((extension, device), place, call, office);
        }
        let site_says = Duration::from_secs(seconds.into());
        self.ring_for = Some(office.settings.ring.unwrap_or(site_says));
        // Until then the caller may hear nothing at all.
        self.ring_until = office.now.saturating_add(limits::RINGS_WITHIN);
        self.wake(waking, office);
        self.ring_begins(office);
        Ok(())
    }

    /// The same for all who can take a call from emergency services who call back, if there are any.
    /// One that `seems_gone` stays where it is, because signalling rings it all the same.
    fn rings_for_help(&mut self, back: &Back, office: &mut Office) -> bool {
        let Some(Step::To(first)) = &self.next else {
            return false;
        };
        let phones = for_a_call_back(office.site, office.closed, back, first);
        // An app that sleeps is woken, and rings at once as well where it has signed in last.
        let asleep = phones.iter().filter(|(_, it)| wake::can_wake(it, office));
        let asleep: Vec<_> = asleep.copied().collect();
        let here = phones.into_iter();
        let here = here.filter_map(|it| Some((it, *office.places.get(&it.1.id)?)));
        let here: Vec<_> = here.take(most_phones(office.room)).collect();
        if here.is_empty() && asleep.is_empty() {
            return false;
        }
        let (mut calls, mut who) = (BTreeMap::new(), Vec::new());
        for (extension, _) in here.iter().map(|(phone, _)| phone).chain(&asleep) {
            calls.entry(extension.id).or_insert_with(|| {
                who.push(extension.id);
                CallId::generate(office.random)
            });
        }
        office.journal(self.record.rings(who));
        let mut waking: Vec<Waking> = Vec::new();
        for (extension, app) in asleep {
            let Some(call) = calls.get(&extension.id) else {
                continue;
            };
            match waking.iter_mut().find(|it| it.extension == extension.id) {
                Some(waking) => waking.add(app),
                None => waking.extend(Waking::new(extension.id, *call, &[app])),
            }
        }
        for (phone, place) in here {
            if let Some(call) = calls.get(&phone.0.id) {
                self.ring_phone(phone, place, *call, office);
            }
        }
        self.ring_for = None;
        self.ring_until = office.now.saturating_add(limits::CALL_BACK_RINGS);
        self.wake(waking, office);
        self.ring_begins(office);
        true
    }

    fn ring_phone(
        &mut self,
        (extension, device): (&Extension, &Device),
        place: Place,
        call: CallId,
        office: &mut Office,
    ) {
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
            to: Some(Destination::Contact {
                device: device.id.clone(),
                contact: place.contact,
            }),
            whose: None,
            shown: self.shown.clone(),
            call: Some(call),
            early: None,
            looks: 0,
            answer: None,
        });
    }

    fn ring_begins(&mut self, office: &Office) {
        self.has_rung_phones = true;
        let can_leave = self.can_leave();
        // A push needs a while to wake an app.
        let replies_within = match self.waking.is_empty() {
            true => limits::NO_PHONE_REPLIES,
            false => limits::RINGS_WITHIN,
        };
        let unreachable_at = office.now.saturating_add(replies_within);
        self.unreachable_at = can_leave.then_some(unreachable_at);
    }

    /// Sound has made something for a phone.
    pub fn ours(&mut self, leg: LegId, id: OfferId, sdp: Sdp, office: &mut Office) -> Outcome {
        if self.is_up(leg) || self.is_looked_at(leg, id) {
            return self.round(leg, office, |party, other, office| {
                party.ours(other, id, sdp, office);
            });
        }
        let may_be_help = self.may_be_help;
        if leg == self.caller.leg.id && id == THEIRS {
            self.can_reply(sdp, office)?;
        } else if let Some(phone) = self.phone(leg)
            && let Some(to) = phone.to.clone()
            && !phone.party.leg.in_signalling
            && id == OURS
        {
            phone.party.leg.in_signalling = true;
            let shown = phone.shown.clone();
            let call = phone.call;
            let may_be_help = may_be_help && !phone.is_line();
            let record = self.record.id;
            office.signal(SignalOrder::Call {
                leg,
                record,
                to,
                shown,
                call,
                may_be_help,
                sdp,
            });
        }
        Ok(())
    }

    /// Sound makes no offer for a phone in a call, because the phone can go on as it does.
    pub fn no_news(&mut self, leg: LegId, id: OfferId, office: &mut Office) -> Outcome {
        self.round(leg, office, |party, _, _| party.no_news(id))
    }

    /// A line often plays its ringing tone itself, and it says in words why nobody can be reached.
    /// So the caller hears a line before anybody has answered, if both can use the sound.
    pub fn rings(&mut self, leg: LegId, early: Option<Sdp>, office: &mut Office) -> Outcome {
        let is_line = self.is_on_a_line(leg);
        self.trying(leg, office)?;
        if is_line {
            self.dialling = None;
        }
        // A caller who has made no offer gets ours with the answer. And on a line it is not sure
        // that somebody is there who wants to hear anything. Whoever has our answer hears our tone,
        // because that needs no new agreement with a phone that is in a call.
        let can_hear = is_line && self.has_offered && self.is_confirmed && !self.has_answer;
        let Some(phone) = self.phone(leg) else {
            return Ok(());
        };
        let looks_at = early.clone().filter(|_| can_hear);
        phone.early = early.or(phone.early.take());
        phone.looks = phone.looks.saturating_add(looks_at.is_some().into());
        if let Some(time) = self.ring_for.take() {
            self.ring_until = office.now.saturating_add(time);
        }
        match looks_at {
            Some(sdp) => office.sound(SoundOrder::TakeAnswer { leg, id: OURS, sdp }),
            None => self.tell_that_it_rings(leg, office),
        }
        Ok(())
    }

    /// A phone makes the tone itself, but not any more after it has played what came from us. Only
    /// the line that this was from can still leave it to the phone.
    fn tell_that_it_rings(&mut self, who: LegId, office: &mut Office) {
        if self.has_answer {
            self.caller.hears(Some(Clip::Ringing), office);
            return;
        }
        if mem::replace(&mut self.hears_ringing, true) {
            return;
        }
        let leg = self.caller.leg.id;
        if self.heard.is_some_and(|heard| heard != who) {
            let clips = vec![Clip::Ringing];
            let repeat = true;
            office.sound(SoundOrder::Play { leg, clips, repeat });
        } else {
            let early = None;
            office.signal(SignalOrder::Progress { leg, early });
        }
    }

    /// Sound can use what a line has said.
    pub fn agreed(&mut self, leg: LegId, id: OfferId, office: &mut Office) -> Outcome {
        if id != OURS {
            return Ok(());
        }
        if !self.has_looked(leg) {
            // This was its answer. Whoever still waits for our own hears of it with that.
            let first = self.first.as_ref();
            let is_first = first.is_some_and(|line| line.party.leg.id == leg);
            return match self.is_alone() && is_first {
                true => self.is_taken(office),
                false => Ok(()),
            };
        }
        if !self.rings_still(leg) {
            return Ok(());
        }
        if self.has_answer {
            self.tell_that_it_rings(leg, office);
        } else {
            self.reply = Reply::Early(leg);
            self.ask_for_reply(Some(leg), office);
        }
        Ok(())
    }

    /// Sound has looked at something that this line has said before anybody has answered.
    fn has_looked(&mut self, leg: LegId) -> bool {
        let mut called = self.ringing.iter_mut().chain(&mut self.first);
        let Some(line) = called.find(|it| it.party.leg.id == leg && it.looks > 0) else {
            return false;
        };
        line.looks = line.looks.saturating_sub(1);
        true
    }

    fn rings_still(&self, leg: LegId) -> bool {
        let mut ringing = self.ringing.iter();
        ringing.any(|it| it.party.leg.id == leg && it.answer.is_none())
    }

    /// What it hears of its own has an end with that.
    fn hears_line(&mut self, line: LegId, sdp: Sdp, office: &mut Office) {
        if self.rings_still(line) {
            let leg = self.caller.leg.id;
            office.sound(SoundOrder::Join { a: leg, b: line });
            let early = Some(sdp);
            office.signal(SignalOrder::Progress { leg, early });
            (self.heard, self.hears_ringing) = (Some(line), false);
        }
    }

    /// The first one wins, if its sound is of any use.
    pub fn answered(&mut self, leg: LegId, sdp: Option<Sdp>, office: &mut Office) -> Outcome {
        match self.is_on_a_line(leg) {
            true => self.dialling = None,
            false => self.is_reached(),
        }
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
        let is_free = self.first.is_none() && !matches!(self.reply, Reply::Asked);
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
        self.ends = office.now.saturating_add(ROUND_TIME);
        if self.has_answer {
            self.looks_at(phone, office);
            return Ok(());
        }
        self.first = Some(phone);
        if let Reply::Offer(sdp) = mem::replace(&mut self.reply, Reply::Asked) {
            // Sound is asked for nothing then, and whoever answers after a transfer is looked at.
            self.reply = Reply::NotAsked;
            return self.connect(sdp, None, office);
        }
        self.ask_for_reply(Some(like), office);
        Ok(())
    }

    /// `like` is the phone that the caller is going to hear. `None`: it is the engine.
    fn ask_for_reply(&mut self, like: Option<LegId>, office: &mut Office) {
        self.asked = self.asked.saturating_add(1);
        let (leg, id) = (self.caller.leg.id, THEIRS);
        office.sound(if self.has_offered {
            SoundOrder::MakeAnswer { leg, id, like }
        } else {
            SoundOrder::MakeOffer { leg, id, like }
        });
    }

    fn can_reply(&mut self, sdp: Sdp, office: &mut Office) -> Outcome {
        self.asked = self.asked.saturating_sub(1);
        if self.asked > 0 {
            return Ok(());
        }
        match self.reply {
            Reply::Asked => self.reply = Reply::NotAsked,
            Reply::Early(line) => {
                self.reply = Reply::NotAsked;
                self.hears_line(line, sdp, office);
                return Ok(());
            }
            Reply::NotAsked | Reply::Offer(_) => return Ok(()),
        }
        if self.first.is_some() {
            return self.connect(sdp, Some(OURS), office);
        }
        if self.machine.as_ref().is_some_and(Machine::waits_for_reply) {
            return self.has_reply(sdp, office);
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
        join(&self.caller, &phone.party, office);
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
        self.has_answer = true;
        self.is_connected(office)
    }

    /// Whoever calls and whoever has answered hear each other now.
    fn is_connected(&mut self, office: &mut Office) -> Outcome {
        let Some(phone) = &mut self.first else {
            return Ok(());
        };
        self.caller.has_heard_enough();
        phone.party.has_heard_enough();
        let by = phone.party.end.who.clone();
        let instead_of = self.left.as_ref().map(|left| left.who.clone());
        office.journal(self.record.answered(office.now, by, instead_of));
        self.is_joined = true;
        if !self.may_be_help && self.longest.is_none() {
            self.longest = Some(office.now.saturating_add(office.settings.longest_call));
        }
        self.ends = self.longest.unwrap_or(Duration::MAX);
        // Somebody talks, so the way to the outside that was looked for is over. Whatever comes
        // after this call is given to somebody else begins anew.
        self.dialling = None;
        self.stop_ringing(Cause::AnsweredElsewhere, office);
        // One of them can hold the call from the beginning.
        self.play_music(office);
        self.agree(office)
    }

    /// `code` is 0 if no reply has come at all.
    pub fn refused(&mut self, leg: LegId, code: u16, why: Refusal, office: &mut Office) -> Outcome {
        self.not_in_signalling(leg);
        let is_line = self.is_on_a_line(leg);
        if is_line && !is_about_the_line(code) {
            self.dialling = None;
        } else if !is_line && code != 0 {
            self.is_reached();
        }
        let why = match why {
            Refusal::Busy | Refusal::Declined => Cause::Busy,
            Refusal::NoCodec => Cause::NoCodec,
            Refusal::NotFound if is_line => Cause::NotFound,
            Refusal::NotAllowed | Refusal::Full | Refusal::NoReply if is_line => Cause::NoTrunk,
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
        if self.machine.as_ref().is_some_and(Machine::has_answered) {
            // Whoever has left a message has not talked to anybody, so it is still a call that nobody
            // has answered.
            return Err(self.unanswered);
        }
        if self.is_joined || leg == self.caller.leg.id {
            return Err(why);
        }
        let mut ringing = self.ringing.iter();
        let place = ringing.position(|phone| phone.party.leg.id == leg);
        let phone = place.map(|place| self.ringing.remove(place));
        let phone = phone.or_else(|| self.first.take());
        let was_line = phone.as_ref().is_some_and(Called::is_line);
        match phone {
            Some(phone) => {
                match was_line {
                    true => self.no_line(why, phone.whose.as_ref()),
                    false => self.nobody_there(why),
                }
                self.may_ring_again(&phone, why);
                office.end(phone.party.leg, why);
            }
            None => self.nobody_there(why),
        }
        // If someone else has answered, that one has its turn when sound has made its reply. Whoever
        // has our answer needs none.
        if self.is_alone() && self.ringing.iter().any(|it| it.answer.is_some()) {
            return self.try_next(office);
        }
        // An app that still can wake up is waited for as if it rang.
        let is_over = self.ringing.is_empty() && !self.waits_for_an_app();
        if self.first.is_some() || !(is_over || was_line) || self.next_line(office) {
            return Ok(());
        }
        if is_over {
            return self.go_on(office);
        }
        // The phones in the office have not replied so far, and still can.
        self.ring_for = None;
        self.ring_until = office.now.saturating_add(match self.may_be_help {
            true => limits::CALL_BACK_RINGS,
            false => limits::RINGS_WITHIN,
        });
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
        self.is_still_left(devices)
    }

    pub fn due(&mut self, office: &mut Office) -> Outcome {
        if self.is_alone() {
            self.caller.due(office);
            self.agree(office)?;
        }
        if let Some(outcome) = self.machine_due(office) {
            return outcome;
        }
        if self.rings_asleep_at.is_some_and(|at| at <= office.now) {
            self.ring_asleep(office);
            if self.rings_until() > office.now {
                return Ok(());
            }
        }
        if self.is_alone() && self.rings_until() > office.now {
            return Ok(());
        }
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
        if self.unreachable_at.is_some_and(|at| at <= office.now) {
            self.unreachable_at = None;
            // Phones that are further on the way get their turn, and then this comes again.
            let others = self.on_the_way(|place| !place.seems_gone, office);
            let is_time = self.may_be_help || others != OnTheWay::Somebody;
            if is_time && self.leaves_the_office(office) {
                return Ok(());
            }
            if self.ring_until > office.now {
                return Ok(());
            }
        }
        // Of a call to the outside, only one line has it at a time.
        if self.dialling.as_ref().is_some_and(|it| !it.has_reply)
            && let Some(line) = self.ringing.iter().find(|it| it.is_line())
        {
            return self.lost(line.party.leg.id, Cause::NoTrunk, office);
        }
        self.dialling = None;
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
        if is_lost && self.is_up(leg) && self.lane() == Lane::Ordinary {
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
        if !self.is_up(leg) {
            // It has not answered, or not with this. So it goes on, only not to be heard.
            if id == OURS && self.has_looked(leg) {
                if self.rings_still(leg) {
                    self.tell_that_it_rings(leg, office);
                }
                return Ok(());
            }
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
        event: impl FnOnce(&mut Party, Option<&Party>, &mut Office),
    ) -> Outcome {
        let first = self.first.as_mut();
        if leg == self.caller.leg.id {
            let other = first.filter(|_| self.is_joined).map(|phone| &phone.party);
            event(&mut self.caller, other, office);
        } else if let Some(phone) = first.filter(|phone| phone.party.leg.id == leg) {
            event(&mut phone.party, Some(&self.caller), office);
            if self.is_alone() {
                return self.is_taken(office);
            }
        }
        self.agree(office)
    }

    /// Goes on with everything that two phones that talk have to agree on.
    fn agree(&mut self, office: &mut Office) -> Outcome {
        if self.is_alone() {
            if self.caller.is_silent() {
                return Err(Cause::NoCodec);
            }
            while self.caller.go_on(None, office) {}
            return Ok(());
        }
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

    /// What a phone does with its sound from now on.
    pub fn turned(&mut self, leg: LegId, sends: bool, hears: bool, office: &mut Office) {
        if let Some(party) = self.party(leg) {
            party.turned(sends, hears);
            self.play_music(office);
        }
    }

    /// If one of two who talk holds the call, the other one hears music.
    fn play_music(&mut self, office: &mut Office) {
        // In that lane, nothing is done to the sound that does not have to be.
        if self.lane() == Lane::Emergency {
            return;
        }
        if let Some(Called { party, .. }) = self.first.as_mut().filter(|_| self.is_joined) {
            self.caller.hears_music(party, office);
            party.hears_music(&self.caller, office);
        }
    }

    /// One that rings, or whose answer has to wait.
    fn phone(&mut self, leg: LegId) -> Option<&mut Called> {
        let mut ringing = self.ringing.iter_mut();
        ringing.find(|phone| phone.party.leg.id == leg)
    }

    /// Whether this leg calls somebody outside.
    fn is_on_a_line(&self, leg: LegId) -> bool {
        let mut called = self.ringing.iter().chain(&self.first);
        called.any(|it| it.party.leg.id == leg && it.is_line())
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
        self.wakes_nobody();
    }
}

impl Called {
    fn is_line(&self) -> bool {
        matches!(self.party.end.who, link::Party::Line { .. })
    }
}

/// From here on they hear each other.
fn join(one: &Party, other: &Party, office: &mut Office) {
    let (a, b) = (one.leg.id, other.leg.id);
    office.sound(SoundOrder::Join { a, b });
}

/// How the journal calls a limit that is reached.
fn name_of(budget: &Budget) -> &'static str {
    match budget {
        Budget::Site => "minutes",
        Budget::Overseas => "overseas_minutes",
        Budget::Line(_) => "line_minutes",
        Budget::Extension(_) => "extension_minutes",
        Budget::Diversion(_) => "diversion_minutes",
    }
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
