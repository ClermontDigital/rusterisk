use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::Duration,
};

use link::{Budget, Entry, Event, Site, Store, Trunk, Way};
use types::{
    CallId, Caller, Cause, ContactState, DeviceId, DeviceKind, Dialled, EmergencyNumber,
    ExtensionId, FullNumber, GivenName, Gone, Lane, LegId, Maker, MessageEvent, MessageOrder, Now,
    OfferId, Random, RecordId, Rejection, ScheduleId, SignalEvent, SignalOrder, SipDigest,
    SoundEvent, SoundOrder, Timestamp, TrunkId, TrunkState, Unusable, UseId, WayIn, Where, limits,
};

use crate::{
    back::{Back, CalledForHelp},
    call::{Arrival, Call, Outcome, cause_of},
    complaints::{Complaints, Reports},
    emergency::{About, Dial, Help, Try},
    help,
    leg::{End, Leg, LineNow, Office, Place},
    minutes::{Minutes, OnLine, OnLines, UsedUp},
    places::{Listener, New, Room, Stage, Who},
    plan::{
        ForHelp, OrdinaryPlan, Step, can_hear, emergency, kind_of, lines, not_connected, office,
        owner, plan, written,
    },
    reach::Reach,
    record::{Attempt, Crowd, Earlier, Record, Whose, Written},
    redials::Redials,
    room::{Made, Rooms},
    round::Party,
    strange::Strange,
    uses::{Begins, Uses},
};

/// How often signalling and sound are told which legs there are.
const CHECK_EVERY: Duration = Duration::from_secs(10);

/// What is the same for every site. Only tests change it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// How long phones ring, in place of what the site says.
    pub ring: Option<Duration>,
    pub longest_call: Duration,
    /// How many minutes of calls to the outside there can be in 24 hours, whatever the site says.
    /// Whoever sets this can sign in to the machine. Without it only calls for help go out.
    pub most_minutes: u32,
    /// The same for calls to other countries. They count in `most_minutes` as well.
    pub most_overseas_minutes: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ring: None,
            longest_call: limits::LONGEST_CALL,
            most_minutes: 0,
            most_overseas_minutes: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// The time that `next_due` gave has come.
    Due,
    Signal(SignalEvent),
    Sound(SoundEvent),
    /// From whoever keeps the messages that callers leave.
    Message(MessageEvent),
    /// A site that has passed `link::check`.
    Site(Arc<Site>),
    /// The schedules that are closed now. It takes the place of the list before it, and one that is
    /// not in it is open. Whoever says this looks at the clock after each new site and at each full
    /// minute, because there is no clock of the world in here.
    Closed(Vec<ScheduleId>),
    ServerHere(bool),
    /// What the disk has of calls to emergency services from before the start, so that the counts go
    /// on and calls back find their way. It comes once and all in one, the oldest first: a call
    /// whose entries came apart would count twice.
    Attempts(Vec<Earlier>),
    /// The minutes to the outside that an earlier engine has used up. They count as well as those of
    /// this one.
    UsedUp(Vec<UsedUp>),
    Drain(bool),
    /// The program is about to end. Every call ends now, also one to emergency services, because a
    /// phone that knows it can dial again at once. No new call begins.
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Signal(SignalOrder),
    Sound(SoundOrder),
    /// Only after `with_messages`.
    Message(MessageOrder),
    Journal(Store, Entry),
    Tell(Event),
}

/// A leg, and all that has to be known to end it, or to keep it, without its call.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Known {
    call: u64,
    leg: Leg,
    /// Whose place it takes, if it is on a line.
    line: Option<TrunkId>,
    /// See `End::pays`.
    pays: Vec<Budget>,
    /// The offer of the phone that has no answer yet.
    asks: Option<OfferId>,
    /// The round that is open in sound.
    opens: Option<OfferId>,
    /// It has said where it listens, so whoever it talks to can be heard there.
    has_agreed: bool,
    /// See `Call::is_confirmed`.
    is_confirmed: bool,
}

impl Known {
    fn new(call: u64, party: &Party, is_confirmed: bool) -> Self {
        Self {
            call,
            is_confirmed,
            leg: party.leg.clone(),
            line: match party.end.who {
                link::Party::Line { trunk, .. } => Some(trunk),
                link::Party::Extension { .. } | link::Party::Stranger(_) => None,
            },
            pays: party.end.pays.clone(),
            asks: party.asks(),
            opens: party.opens(),
            has_agreed: party.now().is_some(),
        }
    }

    /// Whether it can go on without its call.
    fn is_on_its_own(&self) -> bool {
        self.leg.id.lane == Lane::Emergency && self.leg.in_signalling && self.has_agreed
    }
}

#[derive(Debug, Clone, Copy)]
struct LineState {
    state: TrunkState,
    /// Now, or at any time before.
    was_ready: bool,
}

/// Each of these can come again and again, and the log has to have room for the rest.
#[derive(Default)]
struct Faults {
    same_leg: Complaints,
    too_many_phones: Complaints,
    turned_away: Complaints,
    no_answer: Complaints,
    call_ends: Complaints,
    record_begins_anew: Complaints,
    useless_sound: Complaints,
    no_transfer: Complaints,
    help: Reports,
    /// Somebody talks to emergency services. However many call in vain, that is not left out.
    help_that_came: Reports,
}

/// Two ends of a call for help that has broken.
struct Pair {
    record: Record,
    reach: Reach,
}

/// How a step has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    GoesOn,
    Over,
    Broken,
}

/// Of a call for help: what there is to write down of it, and for whom it counts.
struct Heard<'a> {
    record: RecordId,
    whose: Option<&'a Whose>,
    entries: Vec<Attempt>,
    /// Nothing more comes.
    is_over: bool,
}

/// What the exchange has to know of a call to let it take a step.
trait Kept: Sized {
    /// Where the calls of this kind are between their steps.
    fn table(exchange: &mut Exchange) -> &mut BTreeMap<u64, Self>;
    fn record(&self) -> Record;
    fn parties(&self) -> impl Iterator<Item = &Party>;
    fn lane(&self) -> Lane;
    /// When it has to take one if nothing happens before.
    fn until(&self) -> Duration;
    /// Two of them talk, and there is no other one.
    fn is_joined(&self) -> bool;
    /// Whoever calls is there for sure.
    fn is_confirmed(&self) -> bool;
    /// Whether its next step may be to call on a line, so that it has to know how those are.
    fn may_need_a_line(&self) -> bool;
    /// For whom it wants apps to be woken now, and under which name each of them knows the call.
    fn wakes(&self) -> Vec<(CallId, ExtensionId)>;
}

impl Kept for Call {
    fn table(exchange: &mut Exchange) -> &mut BTreeMap<u64, Self> {
        &mut exchange.calls
    }

    fn record(&self) -> Record {
        self.record
    }

    fn parties(&self) -> impl Iterator<Item = &Party> {
        self.parties()
    }

    fn lane(&self) -> Lane {
        self.lane()
    }

    fn until(&self) -> Duration {
        self.until()
    }

    fn is_joined(&self) -> bool {
        self.is_joined()
    }

    fn is_confirmed(&self) -> bool {
        self.is_confirmed()
    }

    fn may_need_a_line(&self) -> bool {
        self.may_need_a_line()
    }

    fn wakes(&self) -> Vec<(CallId, ExtensionId)> {
        self.wakes()
    }
}

impl Kept for Help {
    fn table(exchange: &mut Exchange) -> &mut BTreeMap<u64, Self> {
        &mut exchange.help
    }

    fn record(&self) -> Record {
        self.record
    }

    fn parties(&self) -> impl Iterator<Item = &Party> {
        self.parties()
    }

    fn lane(&self) -> Lane {
        self.caller().leg.id.lane
    }

    fn until(&self) -> Duration {
        self.until()
    }

    fn is_joined(&self) -> bool {
        self.is_joined()
    }

    /// No line makes such a call, and its lane has a room of its own.
    fn is_confirmed(&self) -> bool {
        true
    }

    /// It has a look of its own at them. See `look_at_lines`.
    fn may_need_a_line(&self) -> bool {
        false
    }

    /// Every phone that can take it rings at once, asleep or not.
    fn wakes(&self) -> Vec<(CallId, ExtensionId)> {
        Vec::new()
    }
}

/// Every call is in `calls` or in `help`, except while it takes a step. Then it is taken out with
/// its timer, and put back when the step is finished. A step that breaks ends its call and no other.
pub struct Exchange {
    settings: Settings,
    /// See `with_sentence`.
    has_sentence: bool,
    /// See `with_messages`.
    takes_messages: bool,
    site: Arc<Site>,
    /// The schedules that are closed now. All others are open.
    closed: BTreeSet<ScheduleId>,
    random: Box<dyn Random>,
    /// The phones that have signed in.
    places: BTreeMap<DeviceId, Place>,
    /// How the lines are, as far as signalling knows.
    states: BTreeMap<TrunkId, LineState>,
    minutes: Minutes,
    uses: Uses,
    strange: Strange,
    /// What the clock of the world said when the last input came. Only for the journal.
    wall: Timestamp,
    calls: BTreeMap<u64, Call>,
    /// Calls to emergency services. The two tables share their numbers.
    help: BTreeMap<u64, Help>,
    /// Emergency calls that have broken while two phones talked. Those stay connected until one of
    /// them hangs up, or neither can be reached any more, and nothing else can be done with them.
    pairs: BTreeMap<u64, Pair>,
    /// Every leg that exists. While its call takes a step, it stays here as it was, so that it can
    /// be ended if the call breaks. How many there are is always counted here.
    legs: BTreeMap<LegId, Known>,
    /// One for each call: when, and which.
    timers: BTreeSet<(Duration, u64)>,
    /// The server is there, so it can send a push to an app.
    server_is_here: bool,
    /// What the server was told last about the apps that each call wants to be woken. It is kept
    /// here, so that the server hears of the end also if the call breaks.
    waking: BTreeMap<u64, Vec<(CallId, ExtensionId)>>,
    next_check: Duration,
    /// Who has called for help.
    crowd: Crowd,
    /// And how often in the last minute.
    redials: Redials,
    /// What was made for them on full lines.
    rooms: Rooms,
    /// Whom emergency services may call back.
    called_for_help: CalledForHelp,
    /// See `SignalOrder::LetThrough`. This is what signalling was told last.
    let_through: Vec<FullNumber>,
    has_stopped: bool,
    caught: u64,
    faults: Faults,
    /// Numbers are not used again.
    last_call: u64,
    last_leg: u64,
    /// Someone has dialled the number after which the next search for an office breaks.
    #[cfg(any(test, feature = "faults"))]
    breaks_an_office: bool,
    /// How many things in a row break: the next one that is done with the record of calls for help,
    /// and then the writing of what waits there.
    #[cfg(test)]
    breaks_the_count: u8,
    /// After how many more steps something breaks in the middle of that.
    #[cfg(test)]
    breaks_in_the_count: Option<u32>,
    #[cfg(test)]
    fuse: Option<u32>,
    /// How many legs each lane can have, if that is fewer than usual. So a test need not fill them.
    #[cfg(test)]
    most_legs: usize,
}

impl Exchange {
    pub fn new(settings: Settings, site: Arc<Site>, random: Box<dyn Random>) -> Self {
        Self {
            settings,
            has_sentence: false,
            takes_messages: false,
            site,
            closed: BTreeSet::new(),
            random,
            places: BTreeMap::new(),
            states: BTreeMap::new(),
            minutes: Minutes::default(),
            uses: Uses::default(),
            strange: Strange::default(),
            wall: Timestamp::UNIX_EPOCH,
            calls: BTreeMap::new(),
            help: BTreeMap::new(),
            pairs: BTreeMap::new(),
            legs: BTreeMap::new(),
            timers: BTreeSet::new(),
            server_is_here: false,
            waking: BTreeMap::new(),
            next_check: CHECK_EVERY,
            crowd: Crowd::default(),
            redials: Redials::default(),
            rooms: Rooms::default(),
            called_for_help: CalledForHelp::default(),
            let_through: Vec::new(),
            has_stopped: false,
            caught: 0,
            faults: Faults::default(),
            last_call: 0,
            last_leg: 0,
            #[cfg(any(test, feature = "faults"))]
            breaks_an_office: false,
            #[cfg(test)]
            breaks_the_count: 0,
            #[cfg(test)]
            breaks_in_the_count: None,
            #[cfg(test)]
            fuse: None,
            #[cfg(test)]
            most_legs: usize::MAX,
        }
    }

    /// Whether sound can say that no line takes a call for help. Without that, people would wait in
    /// a call that their phone shows as connected. So as long as nobody says that it can, they get
    /// a 503.
    pub fn with_sentence(mut self, can_say_it: bool) -> Self {
        self.has_sentence = can_say_it;
        self
    }

    /// Whether somebody keeps the messages that callers leave. If not, a call that leads to them ends
    /// as if nobody was there.
    pub fn with_messages(mut self, takes_them: bool) -> Self {
        self.takes_messages = takes_them;
        self
    }

    pub fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>) {
        let Now {
            since_start: now,
            wall,
        } = now;
        self.wall = wall;
        match input {
            Input::Due => self.due(now, out),
            Input::Signal(event) => self.signal(now, event, out),
            Input::Sound(event) => self.sound(now, event, out),
            Input::Message(event) => self.message(now, event, out),
            Input::Site(site) => self.change_site(now, site, out),
            Input::Stop => self.stop(now, out),
            Input::Attempts(entries) => {
                self.called_for_help.remember(now, wall, &entries);
                self.lets_through(now, false, out);
                self.count(now, out, |crowd, _| crowd.remember(now, wall, entries));
            }
            Input::UsedUp(earlier) => {
                self.minutes.go_on(now, earlier);
                self.look_at_minutes(now, out);
            }
            Input::Closed(closed) => self.closed = closed.into_iter().collect(),
            Input::ServerHere(is_here) => self.server_here(now, is_here, out),
            // For later stages.
            Input::Drain(_) => {}
        }
    }

    /// When to call `handle` with `Due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        let timer = self.timers.first().map(|(until, _)| *until);
        let check = (!self.has_stopped).then_some(self.next_check);
        let entry = self.crowd.next_due();
        let minute = self.minutes.next_due();
        [timer, check, entry, minute].into_iter().flatten().min()
    }

    /// How many legs this lane has.
    pub fn legs(&self, lane: Lane) -> usize {
        self.legs.keys().filter(|leg| leg.lane == lane).count()
    }

    /// What the next engine has to know of the minutes that are used up, if there are more than when
    /// somebody last asked.
    pub fn used_up(&mut self, now: Duration) -> Option<Vec<UsedUp>> {
        self.minutes.for_the_disk(now)
    }

    /// How much there is on the lines of the site.
    pub fn on_lines(&mut self, now: Duration) -> OnLines {
        self.minutes.forget(now);
        let lines = self.site.trunks.iter().map(|line| {
            let (unknown, unlisted) = self.strange.of(line.id);
            OnLine {
                trunk: line.id,
                calls: self.calls_on(line.id).count(),
                minutes: self.minutes.used(&Budget::Line(line.id)),
                unknown,
                unlisted,
            }
        });
        OnLines {
            minutes: self.minutes.used(&Budget::Site),
            overseas_minutes: self.minutes.used(&Budget::Overseas),
            lines: lines.collect(),
        }
    }

    /// How often something has broken here and was caught, so that at most one call has noticed it.
    pub fn caught(&self) -> u64 {
        self.caught
    }

    /// Each timer runs once, also if its call wants to be woken again at once.
    fn due(&mut self, now: Duration, out: &mut Vec<Output>) {
        let timers = self.timers.iter().take_while(|(until, _)| *until <= now);
        let due: Vec<_> = timers.map(|(_, n)| *n).collect();
        for n in due {
            if let Some(call) = self.take_out(n) {
                self.step(now, call, out, Call::due);
            } else if let Some(help) = self.take_out(n) {
                self.step_help(now, help, out, Help::due);
            }
        }
        if self.crowd.next_due().is_some_and(|due| due <= now) {
            self.count(now, out, |crowd, written| crowd.due(now, written));
        }
        if self.minutes.next_due().is_some_and(|due| due <= now) {
            self.minutes.due(now);
            self.look_at_minutes(now, out);
        }
        if !self.has_stopped && self.next_check <= now {
            self.next_check = now.saturating_add(CHECK_EVERY);
            self.check(out);
            self.lets_through(now, true, out);
            let asked = self.pairs.values_mut();
            let asked = asked.flat_map(|pair| pair.reach.asks(true, now));
            out.extend(asked.map(|leg| Output::Signal(SignalOrder::Ask { leg })));
        }
    }

    /// A message can get lost when a queue is full or when something breaks. So the others are told
    /// now and then which legs there are. They end those that are not on the list, and say so if
    /// they lack one that is.
    fn check(&self, out: &mut Vec<Output>) {
        for lane in [Lane::Emergency, Lane::Ordinary] {
            let legs = |is_there: fn(&Leg) -> bool| {
                let legs = self.legs.values().map(|known| &known.leg);
                let legs = legs.filter(|leg| leg.id.lane == lane && is_there(leg));
                legs.map(|leg| leg.id).collect()
            };
            out.push(Output::Signal(SignalOrder::Check {
                lane,
                legs: legs(|leg| leg.in_signalling),
            }));
            out.push(Output::Sound(SoundOrder::Check {
                lane,
                legs: legs(|leg| leg.in_sound),
            }));
        }
    }

    /// Which calls signalling takes although memory is short. This is said once more now and then as
    /// well, as long as there are any.
    fn lets_through(&mut self, now: Duration, once_more: bool, out: &mut Vec<Output>) {
        let numbers = self.called_for_help.numbers(now);
        if numbers != self.let_through || once_more && !numbers.is_empty() {
            self.let_through.clone_from(&numbers);
            out.push(Output::Signal(SignalOrder::LetThrough { numbers }));
        }
    }

    fn stop(&mut self, now: Duration, out: &mut Vec<Output>) {
        self.has_stopped = true;
        let calls: Vec<_> = self.calls.keys().copied().collect();
        for n in calls {
            if let Some(call) = self.take_out(n) {
                self.step(now, call, out, |_: &mut Call, _| Err(Cause::HungUp));
            }
        }
        let help: Vec<_> = self.help.keys().copied().collect();
        for n in help {
            self.end_help(now, n, Cause::NoTrunk, out);
        }
        while let Some((_, pair)) = self.pairs.pop_first() {
            self.end(now, &pair.record, Cause::HungUp, out);
        }
        self.count(now, out, |crowd, written| crowd.flush(now, written));
    }

    fn signal(&mut self, now: Duration, event: SignalEvent, out: &mut Vec<Output>) {
        self.note(now, &event);
        let is_new = matches!(event, SignalEvent::Called { .. });
        let leg = event.leg().filter(|_| !is_new);
        if let Some(help) = leg.and_then(|leg| self.take_help(leg)) {
            // A call for help is given to nobody else. That needs no look at the call, so whoever
            // asks hears it also if the step breaks.
            if let SignalEvent::Transfer { leg, .. } = &event {
                let (leg, result) = (*leg, Err(Cause::NotAllowed));
                out.push(Output::Signal(SignalOrder::TransferResult { leg, result }));
            }
            return self.step_help(now, help, out, |help, office| help.signal(event, office));
        }
        self.look_at_pair(now, leg, out, |reach| reach.signal(&event, now));
        if let SignalEvent::Answered { leg, .. } = &event {
            self.pays(now, *leg, out);
        }
        match event {
            SignalEvent::Called {
                leg,
                record,
                from,
                address,
                is_at_home,
                dialled,
                unknown,
                shown,
                sdp,
            } => {
                if let (Caller::Trunk(trunk), Some(number)) = (&from, unknown) {
                    self.strange.number(*trunk, number);
                }
                let arrival = Arrival {
                    leg,
                    record,
                    from,
                    address,
                    is_at_home,
                    dialled,
                    shown,
                    sdp,
                };
                self.called(now, arrival, out);
            }
            SignalEvent::Rings { leg, early } => {
                self.leg(now, leg, out, |call, office| call.rings(leg, early, office));
            }
            SignalEvent::Answered { leg, sdp } => {
                self.leg(now, leg, out, |call, office| {
                    call.answered(leg, sdp, office)
                });
            }
            SignalEvent::Refused { leg, code, why } => {
                self.leg(now, leg, out, |call, office| {
                    call.refused(leg, code, why, office)
                });
            }
            SignalEvent::Trying { leg } => {
                self.leg(now, leg, out, |call, office| call.trying(leg, office));
            }
            SignalEvent::Trunk { trunk, state } => {
                let before = self.states.get(&trunk);
                let was_ready = before.is_some_and(|it| it.was_ready);
                let was_ready = was_ready || state == TrunkState::Ready;
                self.states.insert(trunk, LineState { state, was_ready });
            }
            SignalEvent::Gone { leg, why } => {
                self.leg(now, leg, out, |call, office| call.gone(leg, why, office));
                self.end_pair(now, leg, cause_of(why), out);
            }
            SignalEvent::Registered {
                device,
                contact,
                address,
            } => {
                let place = Place {
                    contact,
                    address,
                    seems_gone: false,
                };
                self.registered(now, device.clone(), place);
                self.has_signed_in(now, &device, out);
            }
            SignalEvent::Unregistered { device } => {
                self.places.remove(&device);
            }
            SignalEvent::Contact { contact, state } => {
                let mut places = self.places.values_mut();
                // It may have signed in from somewhere else since.
                if let Some(place) = places.find(|place| place.contact == contact) {
                    place.seems_gone = state != ContactState::Alive;
                }
            }
            SignalEvent::Offered { leg, id, sdp } => {
                self.leg(now, leg, out, |call, office| {
                    call.offered(leg, id, sdp, office)
                });
                self.refuse_pair(leg, id, out);
            }
            SignalEvent::Accepted { leg, id, sdp } => {
                self.leg(now, leg, out, |call, office| {
                    call.accepted(leg, id, sdp, office)
                });
            }
            SignalEvent::Rejected { leg, id, why } => {
                self.leg(now, leg, out, |call, office| {
                    call.rejected(leg, id, why, office)
                });
            }
            // Nobody waits for an answer to this, and it takes nothing from anybody who calls.
            SignalEvent::InVain {
                record,
                from,
                address,
                is_at_home,
                dialled,
                count,
            } => {
                if emergency(&from, &dialled).is_ok() {
                    let mut attempt = Attempt::new(now, record, from, address, dialled);
                    attempt.left_out.calls = count.saturating_sub(1);
                    self.attempt(now, attempt, is_at_home, out);
                }
            }
            SignalEvent::Transfer { leg, to, joining } => {
                self.transfer(now, leg, &to, joining, out);
            }
            SignalEvent::Confirmed { leg } => self.hears_us(now, leg, false, out),
            SignalEvent::Asked { leg, phone } => {
                self.leg(now, leg, out, |call, office| call.asked(leg, phone, office));
            }
        }
    }

    /// Somebody has answered, and from now on that costs something if it is on a line.
    fn pays(&mut self, now: Duration, leg: LegId, out: &mut Vec<Output>) {
        let known = self.legs.get(&leg);
        if let Some(known) = known.filter(|known| !known.pays.is_empty()) {
            self.minutes.begins(now, leg, &known.pays);
            self.look_at_minutes(now, out);
        }
    }

    /// Some minutes have begun. Says so if many are used up, and ends the calls that may not go on.
    fn look_at_minutes(&mut self, now: Duration, out: &mut Vec<Output>) {
        for (what, percent) in self.minutes.news(&self.site, &self.settings) {
            tracing::warn!(
                ?what,
                percent,
                "minutes of calls to the outside are used up"
            );
            let entry = Entry::Spent { what, percent };
            out.push(Output::Journal(Store::Lines, entry));
        }
        for leg in self.minutes.too_long(&self.site, &self.settings) {
            self.leg(now, leg, out, |_, _| Err(Cause::LimitReached));
        }
    }

    /// What a leg needs to be ended without its call. This is known also if the step breaks that
    /// comes of it.
    fn note(&mut self, now: Duration, event: &SignalEvent) {
        match event {
            SignalEvent::Answered { leg, .. } => self.uses.answered(*leg, now, self.wall),
            SignalEvent::Refused { leg, code, .. } => self.uses.refused(*leg, *code),
            _ => {}
        }
        let known = event.leg().and_then(|leg| self.legs.get_mut(&leg));
        let Some(known) = known else {
            return;
        };
        match event {
            SignalEvent::Gone { .. } | SignalEvent::Refused { .. } => {
                known.leg.in_signalling = false;
            }
            SignalEvent::Offered { id, .. } => known.asks = Some(*id),
            SignalEvent::Rejected { id, .. } if known.asks == Some(*id) => known.asks = None,
            _ => {}
        }
    }

    fn sound(&mut self, now: Duration, event: SoundEvent, out: &mut Vec<Output>) {
        match &event {
            SoundEvent::FirstSound { leg } => self.uses.has_heard(*leg),
            SoundEvent::Unlisted { leg, address }
            | SoundEvent::Unusable {
                leg,
                why: Unusable::Unlisted(address),
                ..
            } => {
                self.uses.is_unlisted(*leg, *address);
                self.is_unlisted(*leg, *address);
            }
            _ => {}
        }
        let leg = event.leg();
        if let Some(mut help) = leg.and_then(|leg| self.take_help(leg)) {
            // The sentence begins, perhaps not for the first time. Whether the place is kept until
            // it has been heard whole goes by the time that is left now.
            if matches!(event, SoundEvent::Ready { .. }) && help.hears_sentence() {
                let has_time = self.has_time(now, help.whose(), out);
                help.listener.is_protected = has_time && !help.listener.has_had_its_time(now);
            }
            if let SoundEvent::Unusable { leg, why, .. } = &event
                && let Some(left_out) = self.faults.useless_sound.add(now)
            {
                tracing::warn!(
                    record = %help.record.id,
                    is_line = *leg != help.caller().leg.id,
                    ?why,
                    left_out,
                    "what one end of a call for help says about its sound is of no use"
                );
            }
            return self.step_help(now, help, out, |help, office| help.sound(event, office));
        }
        self.look_at_pair(now, leg, out, |reach| reach.sound(&event, now));
        match event {
            SoundEvent::Ours { leg, id, sdp } => {
                self.leg(now, leg, out, |call, office| {
                    call.ours(leg, id, sdp, office)
                });
            }
            SoundEvent::NoNews { leg, id } => {
                self.leg(now, leg, out, |call, office| call.no_news(leg, id, office));
            }
            SoundEvent::Unusable { leg, id, .. } => {
                self.leg(now, leg, out, |call, office| call.unusable(leg, id, office));
            }
            SoundEvent::Agreed { leg, id } => {
                self.leg(now, leg, out, |call, office| call.agreed(leg, id, office));
            }
            SoundEvent::Failed { leg } => {
                self.leg(now, leg, out, |call, office| {
                    call.lost(leg, Cause::Broken, office)
                });
                self.end_pair(now, leg, Cause::Broken, out);
            }
            SoundEvent::Played { leg } => self.leg(now, leg, out, Call::played),
            SoundEvent::Digit { leg, digit } => {
                self.leg(now, leg, out, |call, _| call.digit(digit));
            }
            SoundEvent::Quiet { leg, .. } => {
                self.leg(now, leg, out, |call, office| call.is_quiet(leg, office));
            }
            SoundEvent::Direction { leg, sends, hears } => {
                self.leg(now, leg, out, |call, office| {
                    call.turned(leg, sends, hears, office);
                    Ok(())
                });
            }
            SoundEvent::FirstSound { leg } => self.hears_us(now, leg, true, out),
            SoundEvent::Unlisted { .. } | SoundEvent::Ready { .. } => {}
        }
    }

    fn message(&mut self, now: Duration, event: MessageEvent, out: &mut Vec<Output>) {
        let (leg, may) = match event {
            MessageEvent::Go { leg } => (leg, true),
            MessageEvent::No { leg } => (leg, false),
            // The call is over by then.
            MessageEvent::Left {
                record,
                extension,
                message,
                seconds,
            } => {
                let entry = Entry::MessageLeft {
                    record,
                    extension,
                    message,
                    seconds,
                };
                return out.push(Output::Journal(Store::Calls, entry));
            }
        };
        self.leg(now, leg, out, |call, office| {
            call.may_leave_message(may, office)
        });
    }

    fn called(&mut self, now: Duration, mut arrival: Arrival, out: &mut Vec<Output>) {
        let leg = arrival.leg;
        if self.legs.contains_key(&leg) {
            if let Some(left_out) = self.faults.same_leg.add(now) {
                tracing::error!(?leg, left_out, "a call came in with the ID of another one");
            }
            // It gets no answer, but nobody calls for help without an entry.
            if emergency(&arrival.from, &arrival.dialled).is_ok() {
                self.attempt(now, arrival.attempt(now), arrival.is_at_home, out);
            }
            return;
        }
        // First and alone, so that nothing that breaks in the rest can end a call for help.
        let ordinary = match emergency(&arrival.from, &arrival.dialled) {
            Ok(number) => return self.emergency(now, number, arrival, out),
            Err(ordinary) => ordinary,
        };
        #[cfg(any(test, feature = "faults"))]
        if crate::plan::breaks_an_office(&arrival.dialled) {
            self.breaks_an_office = true;
        }
        let trunk = match arrival.from {
            Caller::Trunk(trunk) => Some(trunk),
            Caller::Device(_) | Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) => None,
        };
        if trunk.is_some() && leg.lane == Lane::Emergency {
            // That lane is for those who call for help, and nobody does that on a line.
            return self.turn_away(now, &arrival, Cause::NotAllowed, out);
        }
        let mut from = party(&arrival, None);
        let mut dialled = arrival.dialled.clone();
        let plan = self.ask(now, arrival.record, "where it goes", |exchange| {
            from = party(&arrival, Some(&exchange.site));
            dialled = written(&exchange.site, ordinary, arrival.address);
            let shown = arrival.shown.as_ref();
            let plan = plan(&exchange.site, ordinary, arrival.address, shown)?;
            Ok(
                match trunk.and_then(|trunk| exchange.may_be_help(now, trunk, &dialled)) {
                    Some(back) => plan.may_be_help(back),
                    None => plan,
                },
            )
        });
        arrival.dialled = dialled;
        let plan = plan.unwrap_or(Err(Cause::Broken));
        // The journal hears nothing of a sound check, whether it gets a place or not.
        let is_check = matches!(&plan, Ok(plan) if plan.first == Step::Check);
        let plan = match plan {
            _ if self.has_stopped => Err(Cause::Full),
            // This comes before the question whether the engine is full, because the phone itself
            // can do something about it.
            Ok(plan) if !self.can_start(&arrival, plan.goes_out()) => Err(Cause::DeviceFull),
            Ok(_) if self.room_for(leg.lane, trunk.is_none()) == 0 => Err(Cause::Full),
            Ok(plan) if trunk.is_some_and(|trunk| !self.can_come_in(now, trunk, &plan)) => {
                Err(Cause::Busy)
            }
            plan => plan,
        };
        match plan {
            Ok(plan) => self.begin(now, arrival, from, plan, out),
            Err(why) if is_check => out.push(Output::Signal(SignalOrder::End { leg, why })),
            Err(why) => self.refuse(now, arrival, from, why, out),
        }
    }

    /// Whether whoever calls has started so few calls that there can be one more. Those that a phone
    /// receives do not count, and neither does anything in the lane for emergency calls. Of those to
    /// the outside there can be fewer.
    fn can_start(&self, arrival: &Arrival, goes_out: bool) -> bool {
        let device = match &arrival.from {
            Caller::Device(device) => device,
            Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) | Caller::Trunk(_) => {
                return true;
            }
        };
        let calls = self.calls.values();
        let calls = calls.filter(|call| call.lane() == Lane::Ordinary);
        let calls = calls.filter(|call| call.is_started_by(device));
        let (mut all, mut outside) = (0, 0);
        for call in calls {
            all += 1;
            outside += usize::from(call.goes_out());
        }
        let is_full = all >= limits::CALLS_STARTED_PER_DEVICE
            || goes_out && outside >= limits::OUTSIDE_CALLS_PER_DEVICE;
        arrival.leg.lane == Lane::Emergency || !is_full
    }

    /// Asks `what` about a call. `None`: that broke. Then only this call has to do without the
    /// answer.
    fn ask<T>(
        &mut self,
        now: Duration,
        record: RecordId,
        what: &str,
        question: impl FnOnce(&Self) -> T,
    ) -> Option<T> {
        let ask = || {
            #[cfg(test)]
            crate::leg::burn(&mut self.fuse);
            let answer = question(self);
            #[cfg(test)]
            crate::leg::burn(&mut self.fuse);
            answer
        };
        let answer = catch_unwind(AssertUnwindSafe(ask)).ok();
        if answer.is_none() {
            self.no_answer(now, record, what);
        }
        answer
    }

    fn no_answer(&mut self, now: Duration, record: RecordId, what: &str) {
        self.caught += 1;
        if let Some(left_out) = self.faults.no_answer.add(now) {
            tracing::error!(
                %record,
                what,
                left_out,
                "a fault: a question about a call has no answer"
            );
        }
    }

    /// The lines are tried, and if none can take it, whoever calls hears that from a voice, or gets
    /// a 503 if that is of no use to them. This needs no phone that has signed in: that event may
    /// still be on its way, because emergency calls overtake everything else.
    fn emergency(
        &mut self,
        now: Duration,
        number: EmergencyNumber,
        arrival: Arrival,
        out: &mut Vec<Output>,
    ) {
        // The phone comes first, and what is written about it after that.
        let mut entries = Vec::new();
        let attempt = arrival.attempt(now);
        let (entry, whose) = self.recognise(now, attempt, arrival.is_at_home, &mut entries);
        let kind = self.ask(now, arrival.record, "what its phone is", |exchange| {
            kind_of(&exchange.site, &arrival.from)
        });
        let kind = kind.unwrap_or(DeviceKind::Desk);
        let can_hear = self.has_sentence && can_hear(kind, number);
        let found = match kind {
            // A page does not know where it is, and it says so before it sends anything. So this is
            // a page that is broken, and no line is of use to anybody there.
            DeviceKind::Browser => Err(Cause::NoTrunk),
            DeviceKind::Desk | DeviceKind::App => {
                self.find_place(now, can_hear, &arrival, whose.as_ref(), &mut entries)
            }
        };
        match found {
            Ok((listener, over)) => {
                for n in over {
                    if let Some(help) = self.help.get_mut(&n)
                        && help.listener.who == listener.who
                    {
                        help.hangs_up();
                    }
                    self.end_help(now, n, Cause::MadeRoom, out);
                }
                // Whoever gets no line has nothing to wait for.
                let is_tried = listener.has_place && !self.site.trunks.is_empty();
                let goes_out = whose.as_ref().filter(|_| is_tried).and_then(|whose| {
                    self.dial_again(now, arrival.record, |redials| redials.goes_out(now, whose))
                });
                let shown = self.ask(now, arrival.record, "what its phone shows", |exchange| {
                    not_connected(&exchange.site, number)
                });
                let about = About {
                    number,
                    can_hear,
                    shown: shown.flatten(),
                    whose,
                    goes_out: goes_out.unwrap_or(now),
                    entry,
                };
                self.begin_help(now, arrival, kind, listener, about, out);
            }
            Err(why) => {
                let leg = arrival.leg;
                out.push(Output::Signal(SignalOrder::End { leg, why }));
                let heard = Heard {
                    record: arrival.record,
                    whose: whose.as_ref(),
                    entries: vec![entry],
                    is_over: true,
                };
                self.write(now, heard, &mut entries);
            }
        }
        out.append(&mut entries);
    }

    /// Whether whoever calls for help can have a line, or can at least hear that there is none, and
    /// which calls have to end for that. The error is why not.
    fn find_place(
        &mut self,
        now: Duration,
        can_hear: bool,
        arrival: &Arrival,
        whose: Option<&Whose>,
        out: &mut Vec<Output>,
    ) -> Result<(Listener, Vec<u64>), Cause> {
        let (record, from) = (arrival.record, &arrival.from);
        let is_of_use = can_hear || !self.site.trunks.is_empty();
        if self.has_stopped || !is_of_use {
            return Err(Cause::NoTrunk);
        }
        let new = New {
            who: Who::new(from, arrival.address, arrival.is_at_home),
            address: arrival.address,
            has_time: self.has_time(now, whose, out),
            without_time: self.without_time(now, out),
            now,
        };
        let found = self.ask(now, record, "who has a place", |exchange| {
            let calls = || exchange.help.iter().map(|(n, help)| (*n, &help.listener));
            let room = new.room(calls(), exchange.site.nobody_can_sign_in());
            (room, new.given_up(calls()))
        });
        // Whatever breaks here, they can hear it as long as there is a leg.
        let (room, mut over) = found.unwrap_or((Room::OnlyToListen, Vec::new()));
        let has_place = match room {
            Room::Free => true,
            Room::InPlaceOf(n) => {
                over.push(n);
                true
            }
            Room::OnlyToListen => false,
            Room::Taken => return Err(Cause::Full),
        };
        if over.is_empty() && self.room(arrival.leg.lane) == 0 {
            let without_place = self.without_place().filter(|_| has_place);
            over.push(without_place.ok_or(Cause::Full)?);
        }
        let listener = Listener {
            who: new.who,
            address: new.address,
            stage: Stage::Tries,
            has_place,
            since: now,
            heard_since: None,
            is_protected: new.has_time,
            heard: Duration::ZERO,
            expects_until: Duration::ZERO,
            has_round: false,
            quiet_until: Duration::ZERO,
        };
        Ok((listener, over))
    }

    fn begin_help(
        &mut self,
        now: Duration,
        arrival: Arrival,
        kind: DeviceKind,
        listener: Listener,
        about: About,
        out: &mut Vec<Output>,
    ) {
        let record = Record::of_help(self.new_call(), arrival.record, now);
        // Who that is stands in the entry for the attempt, and nobody asks for it here.
        let end = End::of_device(party(&arrival, None), kind, arrival.address.ip());
        let caller = Party::new(Leg::of_caller(arrival.leg), end, 0);
        let help = Help::new(record, caller, listener, about);
        self.know(&help, out);
        self.step_help(now, help, out, |help, office| {
            help.begin(arrival.sdp, office)
        });
    }

    /// Every step of a call for help goes through here, because each of them can need a line, and
    /// each of them can have something to write down.
    fn step_help(
        &mut self,
        now: Duration,
        mut help: Help,
        out: &mut Vec<Output>,
        run: impl FnOnce(&mut Help, &mut Office) -> Outcome,
    ) {
        self.look_at_lines(now, &mut help, out);
        let (n, record) = (help.record.n, help.record.id);
        let is_signed = help.is_signed();
        let whose = help.whose().cloned();
        let last_entry = help.last_entry();
        let has_listened = help.hears_sentence();
        let mut report = None;
        let after = self.step(now, help, out, |help, office| {
            let outcome = run(help, office);
            report = Some(help.report(outcome.is_err(), office.has_caught));
            outcome
        });
        // Of a step that has broken, nothing was done.
        let report = report.filter(|_| after != After::Broken);
        let mut report = report.unwrap_or_default();
        if report.has_caught {
            self.no_answer(now, record, "which line is next");
        }
        let whose = whose.as_ref();
        if let (Some(whose), Some(dial)) = (whose, report.dial) {
            self.dial_again(now, record, |redials| match dial {
                Dial::HungUp => redials.hung_up(now, whose),
                Dial::Answered => redials.answered(whose),
            });
        }
        let is_over = after != After::GoesOn;
        if !is_over {
            for new in &report.tries {
                self.takes_room(now, *new, (n, is_signed), out);
            }
            if let Some(help) = self.help.get(&n) {
                self.rooms.hears(n, |trunk| help.does(trunk));
            }
        } else if !self.pairs.contains_key(&n) {
            self.rooms.over(now, n);
        }
        if report.is_lost {
            self.log_lost(now, record);
        }
        if is_over && report.entries.is_empty() {
            report.entries.extend(last_entry);
        }
        let heard = Heard {
            record,
            whose,
            entries: report.entries,
            is_over,
        };
        self.write(now, heard, out);
        // Whoever calls for the first time is known only now.
        if let Some(whose) = whose.filter(|_| report.hears_sentence != has_listened) {
            let listens = report.hears_sentence;
            self.count(now, out, |crowd, _| match listens {
                true => crowd.listens(now, whose),
                false => crowd.has_listened(now, whose),
            });
        }
        let has_come = |step: &help::Step| matches!(step, help::Step::Connect(_));
        let reports = match report.steps.iter().any(has_come) {
            true => &mut self.faults.help_that_came,
            false => &mut self.faults.help,
        };
        if !report.steps.is_empty()
            && !self.site.trunks.is_empty()
            && let Some(left_out) = reports.add(now)
        {
            let steps: Vec<_> = report.steps.iter().map(ToString::to_string).collect();
            let steps = steps.join("; ");
            tracing::info!(call = n, %record, is_over, left_out, "a call for help: {steps}");
        }
    }

    /// What the site has for this call now, and room for its legs. Those who only hear the sentence
    /// and have no place give way for that, the oldest one first.
    fn look_at_lines(&mut self, now: Duration, help: &mut Help, out: &mut Vec<Output>) {
        help.site_has_lines = !self.site.trunks.is_empty();
        if !help.site_has_lines {
            help.lines.clear();
            return;
        }
        if help.is_joined() {
            return;
        }
        let Record { n, id, .. } = help.record;
        let is_signed = help.is_signed();
        let found = self.ask(now, id, "which lines there are", |exchange| {
            lines(&exchange.site, |trunk| {
                let is_full = exchange.is_full(now, trunk.id, n);
                let can_make = exchange.rooms.can_make(now, trunk.id, is_full, is_signed)
                    && exchange.ordinary_on(trunk.id).next().is_some();
                let room = match (is_full, can_make) {
                    (false, _) => help::Room::Free,
                    (true, true) => help::Room::CanBeMade,
                    (true, false) => help::Room::Full,
                };
                ForHelp {
                    room,
                    can_guess: can_make,
                    has_just_ended: exchange.rooms.has_just_ended(now, trunk.id),
                    is_silent: exchange
                        .states
                        .get(&trunk.id)
                        .is_some_and(|it| it.was_ready && it.state == TrunkState::NoReply),
                }
            })
        });
        // If that breaks, the next step asks again.
        if let Some(lines) = found {
            help.lines = lines;
        }
        while self.room(help.lane()) < help.more_legs() {
            let Some(n) = self.without_place() else {
                break;
            };
            self.end_help(now, n, Cause::MadeRoom, out);
        }
    }

    /// Whether this line has no room for the call for help with this number. Its own calls there do
    /// not count, because it never has two at once.
    fn is_full(&self, now: Duration, trunk: TrunkId, n: u64) -> bool {
        let others = self.calls_on(trunk).filter(|other| *other != n).count();
        let most = self.rooms.most(now, trunk, self.most_on(trunk));
        others >= most && !self.rooms.is_kept(now, trunk)
    }

    /// How many calls this line can have, as the site says.
    fn most_on(&self, trunk: TrunkId) -> usize {
        let mut lines = self.site.trunks.iter();
        let line = lines.find(|line| line.id == trunk);
        line.map_or(0, |line| usize::from(line.calls))
    }

    /// The calls on this line, once for each leg that they have there.
    fn calls_on(&self, trunk: TrunkId) -> impl Iterator<Item = u64> {
        let legs = self.legs.values();
        let legs = legs.filter(move |known| known.line == Some(trunk));
        legs.map(|known| known.call)
    }

    fn ordinary_on(&self, trunk: TrunkId) -> impl Iterator<Item = u64> {
        self.calls_on(trunk).filter(|n| self.calls.contains_key(n))
    }

    /// Which of two ordinary calls ends first if a call for help needs room: the greater one, and
    /// that is the newest. One that may be from emergency services goes after all others, and among
    /// those one that nobody has answered.
    fn gives_way(&self, now: Duration, n: u64) -> (bool, bool, u64) {
        let call = self.calls.get(&n).filter(|call| call.is_kept(now));
        let is_joined = call.is_some_and(Call::is_joined);
        (call.is_none(), !is_joined, n)
    }

    /// Who rings before all others if emergency services may be calling this number of ours. So many
    /// of those calls at once on a line are kept.
    fn may_be_help(&self, now: Duration, trunk: TrunkId, number: &Dialled) -> Option<Back> {
        let mut back = self.called_for_help.who(now, number.as_str())?;
        let calls = self.ordinary_on(trunk);
        let kept = calls.filter(|n| self.calls.get(n).is_some_and(|call| call.is_kept(now)));
        let kept: BTreeSet<_> = kept.collect();
        if kept.len() >= limits::CALL_BACKS_FIRST {
            back.first_until = Duration::ZERO;
        }
        Some(back)
    }

    /// Whether there is a place for a call that has come in on this line. The one that is kept for
    /// calls for help is good for whoever may be calling back.
    fn can_come_in(&self, now: Duration, trunk: TrunkId, plan: &OrdinaryPlan) -> bool {
        let back = plan.back.as_ref();
        let is_kept = back.is_some_and(|back| back.first_until > now);
        let most = self.rooms.most(now, trunk, self.most_on(trunk));
        self.has_room(now, trunk) || is_kept && self.calls_on(trunk).count() < most
    }

    /// A call for help is tried on this line now. If that needs room, an ordinary call there ends.
    /// Our message for the new one goes out in a later step, so the provider hears of the end first.
    fn takes_room(
        &mut self,
        now: Duration,
        new: Try,
        (n, is_signed): (u64, bool),
        out: &mut Vec<Output>,
    ) {
        let Try { trunk, makes_room } = new;
        let newest = self
            .ordinary_on(trunk)
            .max_by_key(|n| self.gives_way(now, *n))
            .filter(|_| makes_room);
        let made = newest.map(|_| Made {
            by: n,
            is_signed,
            is_full: self.is_full(now, trunk, n),
            calls: self.calls_on(trunk).filter(|other| *other != n).count(),
        });
        self.rooms.takes(now, trunk, n, made);
        if let Some(call) = newest.and_then(|n| self.take_out(n)) {
            self.step(now, call, out, |_: &mut Call, _| Err(Cause::MadeRoom));
        }
    }

    /// Whether an ordinary call can have a place on this line.
    fn has_room(&self, now: Duration, trunk: TrunkId) -> bool {
        let calls = (self.calls_on(trunk).count(), self.most_on(trunk));
        let is_there = |n| self.calls_on(trunk).any(|call| call == n);
        self.rooms.is_open(now, trunk, calls, is_there)
    }

    /// A line wants its sound at an address that the site does not have. Whoever has called us and
    /// has not confirmed our answer can be anybody, so what they say does not count.
    fn is_unlisted(&mut self, leg: LegId, address: IpAddr) {
        let known = self.legs.get(&leg);
        let known = known.filter(|it| it.is_confirmed || leg.maker == Maker::Exchange);
        if let Some(trunk) = known.and_then(|known| known.line) {
            self.strange.address(trunk, address);
        }
    }

    /// How all lines are, for an ordinary call.
    fn lines_now(&self, now: Duration) -> BTreeMap<TrunkId, LineNow> {
        let lines = self.site.trunks.iter().map(|line| {
            let line_now = LineNow {
                has_room: self.has_room(now, line.id),
                is_down: self
                    .states
                    .get(&line.id)
                    .is_some_and(|it| it.state != TrunkState::Ready),
            };
            (line.id, line_now)
        });
        lines.collect()
    }

    /// The oldest call for help that only hears the sentence, and has a leg that others may need.
    fn without_place(&self) -> Option<u64> {
        let mut calls = self.help.iter();
        let call = calls.find(|(_, help)| !help.listener.has_place);
        call.map(|(n, _)| *n)
    }

    /// Whether nobody takes a place from them as long as they hear for the first time that there is
    /// no line.
    fn has_time(&mut self, now: Duration, whose: Option<&Whose>, out: &mut Vec<Output>) -> bool {
        let Some(whose) = whose else {
            return true;
        };
        let has_time = self.count(now, out, |crowd, _| crowd.has_time(now, whose));
        has_time.unwrap_or(true)
    }

    /// Of the calls that wait for a round, those whose callers have no time left.
    fn without_time(&mut self, now: Duration, out: &mut Vec<Output>) -> BTreeSet<u64> {
        let calls = self.help.iter();
        let calls = calls.filter(|(_, help)| help.listener.waits_for_a_round());
        let calls = calls.filter_map(|(n, help)| Some((*n, help.whose()?.clone())));
        let calls: Vec<_> = calls.collect();
        if calls.is_empty() {
            return BTreeSet::new();
        }
        let found = self.count(now, out, |crowd, _| {
            let calls = calls
                .iter()
                .filter(|(_, whose)| !crowd.has_time(now, whose));
            calls.map(|(n, _)| *n).collect()
        });
        found.unwrap_or_default()
    }

    /// Works on the record of those who dial again. `None`: that broke, and it begins anew. Then
    /// nobody waits.
    fn dial_again<T>(
        &mut self,
        now: Duration,
        record: RecordId,
        work: impl FnOnce(&mut Redials) -> T,
    ) -> Option<T> {
        let work = || {
            #[cfg(test)]
            crate::leg::burn(&mut self.fuse);
            let result = work(&mut self.redials);
            #[cfg(test)]
            crate::leg::burn(&mut self.fuse);
            result
        };
        let result = catch_unwind(AssertUnwindSafe(work)).ok();
        if result.is_none() {
            self.redials = Redials::default();
            self.no_answer(now, record, "how often its phone has dialled");
        }
        result
    }

    fn end_help(&mut self, now: Duration, n: u64, why: Cause, out: &mut Vec<Output>) {
        if let Some(help) = self.take_out(n) {
            self.step_help(now, help, out, |_, _| Err(why));
        }
    }

    /// A call for help that never gets anything from us. It is written down or counted all the same,
    /// also after the end of all other calls.
    fn attempt(
        &mut self,
        now: Duration,
        attempt: Attempt,
        is_at_home: bool,
        out: &mut Vec<Output>,
    ) {
        let (attempt, whose) = self.recognise(now, attempt, is_at_home, out);
        let heard = Heard {
            record: attempt.record,
            whose: whose.as_ref(),
            entries: vec![attempt],
            is_over: true,
        };
        self.write(now, heard, out);
    }

    /// From which office somebody calls for help, and with whom that counts, if anybody knows.
    fn recognise(
        &mut self,
        now: Duration,
        mut attempt: Attempt,
        is_at_home: bool,
        out: &mut Vec<Output>,
    ) -> (Attempt, Option<Whose>) {
        #[cfg(any(test, feature = "faults"))]
        let breaks = std::mem::take(&mut self.breaks_an_office);
        // If this breaks, nobody knows the office, and the call goes on all the same.
        let office = self.ask(now, attempt.record, "from which office", |exchange| {
            #[cfg(any(test, feature = "faults"))]
            assert!(!breaks, "the fault that someone has dialled");
            office(&exchange.site, &attempt.by, attempt.address)
        });
        attempt.office = office.flatten();
        let whose = self.count(now, out, |crowd, _| {
            crowd.whose(now, &attempt.by, attempt.address, is_at_home)
        });
        (attempt, whose)
    }

    /// Writes down or counts what has happened in a call for help. If nobody knows with whom it
    /// counts, it is written at once.
    fn write(&mut self, now: Duration, heard: Heard, out: &mut Vec<Output>) {
        let Heard {
            record,
            whose,
            entries,
            is_over,
        } = heard;
        let hears = || {
            for Attempt { by, tried, .. } in &entries {
                if let Some(tried) = tried {
                    self.called_for_help.hears(now, Duration::ZERO, by, tried);
                }
            }
        };
        if catch_unwind(AssertUnwindSafe(hears)).is_err() {
            self.no_answer(now, record, "who may be called back");
        }
        self.lets_through(now, false, out);
        let Some(whose) = whose else {
            return write_down(entries, now, out);
        };
        if entries.is_empty() && !is_over {
            return;
        }
        let copies = entries.clone();
        let before = out.len();
        let written = self.count(now, out, |crowd, written| {
            for entry in entries {
                crowd.hear(now, whose, entry, written);
                #[cfg(test)]
                crate::leg::burn(&mut written.fuse);
            }
            if is_over {
                crowd.over(whose, record);
            }
        });
        if written.is_some() {
            return;
        }
        // It may have broken after some of them were in there.
        let new: Vec<_> = out.iter().skip(before).cloned().collect();
        let is_there = |copy: &Attempt| {
            new.iter().any(|output| match output {
                Output::Journal(Store::Emergency, entry) => copy.is_in(entry),
                _ => false,
            })
        };
        let lost = copies.into_iter().filter(|copy| !is_there(copy));
        write_down(lost.collect(), now, out);
    }

    /// Works on the record of calls for help, writes down what comes of that, and gives back the
    /// rest. `None`: that broke. Then the record begins anew. What was taken out of the old one is
    /// written all the same, and so is what still waits in there, if that can be done.
    fn count<T>(
        &mut self,
        now: Duration,
        out: &mut Vec<Output>,
        work: impl FnOnce(&mut Crowd, &mut Written) -> T,
    ) -> Option<T> {
        #[cfg(test)]
        let breaks = std::mem::take(&mut self.breaks_the_count);
        let mut written = Written::default();
        #[cfg(test)]
        {
            written.fuse = self.breaks_in_the_count.take();
        }
        let work = || {
            #[cfg(test)]
            assert!(breaks == 0, "a fault");
            work(&mut self.crowd, &mut written)
        };
        let result = catch_unwind(AssertUnwindSafe(work)).ok();
        if result.is_none() {
            self.caught += 1;
            let mut broken = std::mem::take(&mut self.crowd);
            let rest = || {
                #[cfg(test)]
                assert!(breaks <= 1, "a fault");
                broken.flush(now, &mut written);
            };
            let what_waited_is_lost = catch_unwind(AssertUnwindSafe(rest)).is_err();
            if let Some(left_out) = self.faults.record_begins_anew.add(now) {
                tracing::error!(
                    what_waited_is_lost,
                    left_out,
                    "a fault: the record of calls for help begins anew"
                );
            }
        }
        #[cfg(test)]
        {
            self.breaks_in_the_count = written.fuse;
        }
        write_down(written.attempts, now, out);
        result
    }

    /// A call on a line that gets no place here. That is a line in the log and no entry.
    fn turn_away(&mut self, now: Duration, arrival: &Arrival, why: Cause, out: &mut Vec<Output>) {
        let leg = arrival.leg;
        out.push(Output::Signal(SignalOrder::End { leg, why }));
        if let Some(left_out) = self.faults.turned_away.add(now) {
            tracing::warn!(
                record = %arrival.record,
                from = ?arrival.from,
                ?why,
                left_out,
                "a call on a phone line gets no place"
            );
        }
    }

    /// Without ever having a leg here.
    fn refuse(
        &mut self,
        now: Duration,
        arrival: Arrival,
        from: link::Party,
        why: Cause,
        out: &mut Vec<Output>,
    ) {
        if matches!(arrival.from, Caller::Trunk(_)) {
            return self.turn_away(now, &arrival, why, out);
        }
        let leg = arrival.leg;
        out.push(Output::Signal(SignalOrder::End { leg, why }));
        let record = Record::new(self.new_call(), arrival.record, now);
        let began = record.began(from, arrival.dialled);
        let entries = std::iter::once(began).chain(record.ended(now, why));
        out.extend(entries.map(|entry| Output::Journal(Store::Calls, entry)));
    }

    fn begin(
        &mut self,
        now: Duration,
        arrival: Arrival,
        from: link::Party,
        plan: OrdinaryPlan,
        out: &mut Vec<Output>,
    ) {
        let Arrival {
            leg,
            record,
            dialled,
            sdp,
            ..
        } = arrival;
        let record = Record::new(self.new_call(), record, now);
        // Of a phone it says nothing about a line.
        let ours = FullNumber::parse(dialled.as_str()).ok();
        let record = match plan.first {
            Step::Check => record.unwritten(),
            _ => {
                let began = record.began(from.clone(), dialled);
                out.push(Output::Journal(Store::Calls, began));
                record
            }
        };
        // It costs nothing to be called.
        let end = End {
            who: from,
            sound: plan.sound.clone(),
            pays: Vec::new(),
            ours,
        };
        let caller = Party::new(Leg::of_caller(leg), end, 0);
        let call = Call::new(record, caller, plan);
        self.know(&call, out);
        self.step(now, call, out, |call, office| call.begin(sdp, office));
    }

    fn new_call(&mut self) -> u64 {
        self.last_call += 1;
        self.last_call
    }

    fn registered(&mut self, now: Duration, device: DeviceId, place: Place) {
        // The site that this phone belongs to may still be on its way, so do not look it up.
        if self.places.len() < limits::PHONES_SIGNED_IN || self.places.contains_key(&device) {
            self.places.insert(device, place);
        } else if let Some(left_out) = self.faults.too_many_phones.add(now) {
            tracing::error!(left_out, "more phones have signed in than there can be");
        }
    }

    /// A phone that was removed is out of its calls at once, except out of an emergency call. So is
    /// one with a new password, because someone else may have the old one, or the phone, and one that
    /// is of another kind now. A line that was removed is out of them in the same way, and so is one
    /// that has another provider now.
    fn change_site(&mut self, now: Duration, site: Arc<Site>, out: &mut Vec<Output>) {
        let old = std::mem::replace(&mut self.site, Arc::clone(&site));
        let before = sign_ins(&old);
        let mut devices = sign_ins(&site);
        // Signalling says who has to sign in again, and may know of some who have done that.
        self.places.retain(|device, _| devices.contains_key(device));
        let all = devices.keys().copied().collect();
        let lines = site.trunks.iter().map(|trunk| trunk.id).collect();
        let loses_its_calls = |trunk: &&Trunk| {
            let mut before = old.trunks.iter().filter(|it| it.id == trunk.id);
            before.any(|it| it.loses_its_calls(trunk))
        };
        let unchanged = site.trunks.iter().filter(|it| !loses_its_calls(it));
        let unchanged = unchanged.map(|trunk| trunk.id).collect();
        devices.retain(|device, now| before.get(device).is_none_or(|old| *old == *now));
        let devices: BTreeSet<_> = devices.into_keys().collect();
        self.count(now, out, |crowd, written| {
            crowd.keep_only(now, &all, &lines, written);
        });
        self.called_for_help.keep_only(&lines, &all);
        self.lets_through(now, false, out);
        self.rooms.keep_only(&lines);
        self.states.retain(|line, _| lines.contains(line));
        self.strange.keep_only(&site);
        let calls = self.calls.iter();
        let calls = calls.filter(|(_, call)| call.lane() == Lane::Ordinary);
        let calls: Vec<_> = calls.map(|(n, _)| *n).collect();
        for n in calls {
            if let Some(call) = self.take_out(n) {
                self.step(now, call, out, |call: &mut Call, office| {
                    call.keep_only(&devices, &unchanged, office)
                });
            }
        }
        // Whoever has no line yet may get one of these.
        if old.trunks.is_empty() && site.trunks.is_empty() {
            return;
        }
        let help: Vec<_> = self.help.keys().copied().collect();
        for n in help {
            if let Some(help) = self.take_out(n) {
                self.step_help(now, help, out, Help::look_again);
            }
        }
    }

    /// How many more legs this lane can have.
    fn room(&self, lane: Lane) -> usize {
        let most = match lane {
            Lane::Emergency => limits::EMERGENCY_LEGS,
            Lane::Ordinary => limits::LEGS,
        };
        #[cfg(test)]
        let most = most.min(self.most_legs);
        most.saturating_sub(self.legs(lane))
    }

    /// How many more legs a call can have there. Those on lines that have not confirmed our answer
    /// have a share for all of them together, so that the others always find a place.
    fn room_for(&self, lane: Lane, is_confirmed: bool) -> usize {
        let room = self.room(lane);
        if is_confirmed {
            return room;
        }
        let unconfirmed = self.legs.values().filter(|known| !known.is_confirmed);
        room.min(limits::UNCONFIRMED_LEGS.saturating_sub(unconfirmed.count()))
    }

    fn know(&mut self, call: &impl Kept, out: &mut Vec<Output>) {
        let (record, is_confirmed) = (call.record(), call.is_confirmed());
        for party in call.parties() {
            let known = Known::new(record.n, party, is_confirmed);
            self.legs.insert(party.leg.id, known);
            self.begins_to_use(&record, party, out);
        }
    }

    /// If this is a line that nobody has written down yet, that is done now.
    fn begins_to_use(&mut self, record: &Record, party: &Party, out: &mut Vec<Output>) {
        let leg = party.leg.id;
        let link::Party::Line { trunk, number } = &party.end.who else {
            return;
        };
        let Some(ours) = party.end.ours.clone().filter(|_| !self.uses.knows(leg)) else {
            return;
        };
        let mut pays = party.end.pays.iter();
        let extension = pays.find_map(|budget| match budget {
            Budget::Extension(id) => Some(*id),
            _ => None,
        });
        let begins = Begins {
            leg,
            record: record.id,
            trunk: *trunk,
            way: match leg.maker {
                Maker::Signalling => Way::In,
                Maker::Exchange => Way::Out,
            },
            outside: number.clone(),
            ours,
            extension,
            is_for_help: record.is_for_help,
        };
        let id = UseId::generate(&mut *self.random);
        let entry = self.uses.begins(id, begins);
        out.push(Output::Journal(Store::Lines, entry));
    }

    /// Gives an event to the call that this leg belongs to. After `End` or `Gone` there is none:
    /// what still comes was on its way and means nothing any more.
    fn leg(
        &mut self,
        now: Duration,
        leg: LegId,
        out: &mut Vec<Output>,
        event: impl FnOnce(&mut Call, &mut Office) -> Outcome,
    ) {
        let n = self.legs.get(&leg).map(|known| known.call);
        if let Some(call) = n.and_then(|n| self.take_out::<Call>(n)) {
            self.step(now, call, out, event);
        }
    }

    /// Each phone gets our answer, and hardly ever does a call wait for that.
    fn hears_us(&mut self, now: Duration, leg: LegId, by_sound: bool, out: &mut Vec<Output>) {
        let n = self.legs.get(&leg).map(|known| known.call);
        let call = n.and_then(|n| self.calls.get_mut(&n));
        if call.is_some_and(|call| call.hears_us(leg, by_sound)) {
            self.leg(now, leg, out, |call, office| call.confirmed(leg, office));
        }
    }

    /// The call for help that this leg belongs to, if it does.
    fn take_help(&mut self, leg: LegId) -> Option<Help> {
        let n = self.legs.get(&leg)?.call;
        self.take_out(n)
    }

    fn take_out<C: Kept>(&mut self, n: u64) -> Option<C> {
        let call = C::table(self).remove(&n)?;
        self.timers.remove(&(call.until(), n));
        Some(call)
    }

    /// Lets a call that is not in the table take a step. What it wants to have done counts only
    /// when the step has come to its end.
    fn step<C: Kept>(
        &mut self,
        now: Duration,
        mut call: C,
        out: &mut Vec<Output>,
        run: impl FnOnce(&mut C, &mut Office) -> Outcome,
    ) -> After {
        let n = call.record().n;
        let woken = self.waking.remove(&n).unwrap_or_default();
        let was_joined = call.is_joined();
        let was_confirmed = call.is_confirmed();
        let room = self.room_for(call.lane(), was_confirmed);
        let (mut lines, mut passed_on) = (BTreeMap::new(), BTreeSet::new());
        if call.may_need_a_line() {
            self.minutes.forget(now);
            lines = self.lines_now(now);
            passed_on.extend(self.calls.values().flat_map(Call::passed_on));
        }
        let mut done = Vec::new();
        let mut office = Office {
            now,
            settings: &self.settings,
            site: &self.site,
            closed: &self.closed,
            takes_messages: self.takes_messages,
            can_push: self.server_is_here,
            places: &self.places,
            lines: &lines,
            passed_on: &passed_on,
            minutes: &self.minutes,
            random: &mut *self.random,
            room,
            last_leg: &mut self.last_leg,
            out: &mut done,
            ended: Vec::new(),
            has_caught: false,
            #[cfg(test)]
            fuse: &mut self.fuse,
        };
        let work = || {
            #[cfg(test)]
            office.burn();
            let outcome = run(&mut call, &mut office);
            #[cfg(test)]
            office.burn();
            outcome
        };
        let Ok(outcome) = catch_unwind(AssertUnwindSafe(work)) else {
            // Of the call, only its record is still good: a step hardly touches it.
            self.tell_who_wakes(n, &woken, Vec::new(), false, out);
            self.broken(now, call.record(), was_joined, out);
            return After::Broken;
        };
        #[cfg(test)]
        let room_left = office.room;
        let ended: BTreeMap<_, _> = office.ended.into_iter().collect();
        let before = self.take_legs(n);
        for output in &done {
            if let Output::Signal(SignalOrder::Answer { leg, .. }) = output {
                self.uses.answered(*leg, now, self.wall);
            }
        }
        out.append(&mut done);
        let left: BTreeSet<_> = match outcome {
            Ok(()) => call.parties().map(|party| party.leg.id).collect(),
            Err(_) => BTreeSet::new(),
        };
        for (leg, known) in before.iter().filter(|(leg, _)| !left.contains(leg)) {
            // A leg that the step has not ended itself is over because the call is.
            let why = ended.get(leg).copied().or(outcome.err());
            self.has_ended(now, *leg, known, why.unwrap_or(Cause::HungUp), out);
        }
        match outcome {
            Ok(()) => {
                self.know(&call, out);
                #[cfg(test)]
                if call.is_confirmed() == was_confirmed {
                    let room = self.room_for(call.lane(), was_confirmed);
                    assert_eq!(room_left, room, "a leg was not counted");
                }
                self.tell_who_wakes(n, &woken, call.wakes(), call.is_joined(), out);
                self.timers.insert((call.until(), n));
                C::table(self).insert(n, call);
                After::GoesOn
            }
            Err(why) => {
                self.tell_who_wakes(n, &woken, Vec::new(), call.is_joined(), out);
                for party in call.parties() {
                    party.leg.clone().end(why, out);
                }
                let entry = call.record().ended(now, why);
                out.extend(entry.map(|entry| Output::Journal(Store::Calls, entry)));
                After::Over
            }
        }
    }

    /// The server hears for whom the call `n` wants apps to be woken from now on, and of whom it
    /// knows that the ringing is over for them. `before` is what it was told last.
    fn tell_who_wakes(
        &mut self,
        n: u64,
        before: &[(CallId, ExtensionId)],
        wakes: Vec<(CallId, ExtensionId)>,
        answered: bool,
        out: &mut Vec<Output>,
    ) {
        let over = before.iter().filter(|it| !wakes.contains(it));
        out.extend(over.map(|(call, _)| {
            let call = *call;
            Output::Tell(Event::RingOver { call, answered })
        }));
        let new = wakes.iter().filter(|it| !before.contains(it));
        out.extend(new.map(|(call, extension)| {
            let (call, extension) = (*call, *extension);
            Output::Tell(Event::Ring { call, extension })
        }));
        if !wakes.is_empty() {
            self.waking.insert(n, wakes);
        }
    }

    /// A phone has signed in. Each call that wakes it hears of that.
    fn has_signed_in(&mut self, now: Duration, device: &DeviceId, out: &mut Vec<Output>) {
        let waking: Vec<_> = self.waking.keys().copied().collect();
        for n in waking {
            let call = self.calls.get(&n);
            if call.is_some_and(|call| call.wakes_app(device))
                && let Some(call) = self.take_out::<Call>(n)
            {
                self.step(now, call, out, |call, office| {
                    call.has_signed_in(device, office)
                });
            }
        }
    }

    /// Without the server no push goes out. So an app that a call waits for rings now where it has
    /// signed in last, asleep or not. New calls wait for none.
    fn server_here(&mut self, now: Duration, is_here: bool, out: &mut Vec<Output>) {
        let was_here = self.server_is_here;
        self.server_is_here = is_here;
        if is_here || !was_here {
            return;
        }
        let waking: Vec<_> = self.waking.keys().copied().collect();
        for n in waking {
            if let Some(call) = self.take_out::<Call>(n) {
                self.step(now, call, out, Call::push_is_off);
            }
        }
    }

    fn take_legs(&mut self, n: u64) -> Vec<(LegId, Known)> {
        let legs = self.legs.extract_if(.., |_, known| known.call == n);
        legs.collect()
    }

    /// This leg is over. If it was on a line that has not said so itself, that hears of it now.
    fn has_ended(
        &mut self,
        now: Duration,
        leg: LegId,
        known: &Known,
        why: Cause,
        out: &mut Vec<Output>,
    ) {
        self.minutes.ends(leg);
        let entry = self.uses.ends(leg, now, why);
        out.extend(entry.map(|entry| Output::Journal(Store::Lines, entry)));
        if let Some(trunk) = known.line.filter(|_| known.leg.in_signalling) {
            self.rooms.has_ended(now, trunk);
        }
    }

    /// A step has panicked, and its call is lost. The legs are still known as they were before it.
    /// Two that talk in a call for help go on. If they do not hear each other yet, nobody would tell
    /// them that they never will, so then it ends, and the phone can dial again.
    fn broken(&mut self, now: Duration, record: Record, was_joined: bool, out: &mut Vec<Output>) {
        self.caught += 1;
        let n = record.n;
        let mut legs = self.legs.values().filter(|known| known.call == n);
        if !was_joined || !legs.all(Known::is_on_its_own) {
            if let Some(left_out) = self.faults.call_ends.add(now) {
                tracing::error!(call = n, left_out, "a fault: the call ends");
            }
            return self.end(now, &record, record.broken(), out);
        }
        tracing::error!(
            call = n,
            "a fault: two phones stay connected without their call"
        );
        for known in self.legs.values_mut().filter(|known| known.call == n) {
            let leg = known.leg.id;
            if let Some(id) = known.asks.take() {
                let why = Rejection::NotAcceptable;
                out.push(Output::Signal(SignalOrder::Reject { leg, id, why }));
            }
            if let Some(id) = known.opens.take() {
                out.push(Output::Sound(SoundOrder::Withdraw { leg, id }));
            }
        }
        let mut reach = Reach::new(now);
        for known in self.legs.values().filter(|known| known.call == n) {
            reach.joins(known.leg.id, now);
        }
        self.pairs.insert(n, Pair { record, reach });
    }

    /// Something is known about an end of a call for help that has broken.
    fn look_at_pair(
        &mut self,
        now: Duration,
        leg: Option<LegId>,
        out: &mut Vec<Output>,
        hears: impl FnOnce(&mut Reach),
    ) {
        let n = leg.and_then(|leg| self.legs.get(&leg));
        let n = n.map(|known| known.call);
        let pair = n.and_then(|n| self.pairs.get_mut(&n));
        let (Some(leg), Some(pair)) = (leg, pair) else {
            return;
        };
        hears(&mut pair.reach);
        if pair.reach.is_lost(true, now) {
            let record = pair.record.id;
            self.log_lost(now, record);
            self.end_pair(now, leg, cause_of(Gone::Lost), out);
        }
    }

    fn log_lost(&mut self, now: Duration, record: RecordId) {
        if let Some(left_out) = self.faults.help.add(now) {
            tracing::warn!(
                %record,
                left_out,
                "a call for help ends, because nobody in it could be reached or was heard for a \
                 long time"
            );
        }
    }

    /// What two phones without a call have agreed on stays as it is.
    fn refuse_pair(&mut self, leg: LegId, id: OfferId, out: &mut Vec<Output>) {
        if let Some(known) = self.legs.get_mut(&leg)
            && self.pairs.contains_key(&known.call)
            && known.asks.take() == Some(id)
        {
            let why = Rejection::NotAcceptable;
            out.push(Output::Signal(SignalOrder::Reject { leg, id, why }));
        }
    }

    /// Two phones that have outlived their call are over as soon as one of them is.
    fn end_pair(&mut self, now: Duration, leg: LegId, why: Cause, out: &mut Vec<Output>) {
        let n = self.legs.get(&leg).map(|known| known.call);
        if let Some(Pair { record, .. }) = n.and_then(|n| self.pairs.remove(&n)) {
            self.rooms.over(now, record.n);
            self.end(now, &record, why, out);
        }
    }

    /// Ends all the legs of a call that is not in any table.
    fn end(&mut self, now: Duration, record: &Record, why: Cause, out: &mut Vec<Output>) {
        for (leg, known) in self.take_legs(record.n) {
            self.has_ended(now, leg, &known, why, out);
            known.leg.end(why, out);
        }
        let entry = record.ended(now, why);
        out.extend(entry.map(|entry| Output::Journal(Store::Calls, entry)));
    }
}

fn write_down(attempts: Vec<Attempt>, now: Duration, out: &mut Vec<Output>) {
    for attempt in attempts {
        out.push(Output::Journal(Store::Emergency, attempt.entry(now)));
    }
}

/// Who is calling, as the journal has it. Without the site, a phone is one that nobody knows, and
/// nobody says who calls on a line.
fn party(arrival: &Arrival, site: Option<&Site>) -> link::Party {
    match &arrival.from {
        Caller::Device(id) => match site.and_then(|site| owner(site, id)) {
            Some((extension, _)) => link::Party::Extension {
                id: extension.id,
                number: extension.number.clone(),
                device: id.clone(),
            },
            // It was removed after it has signed in, so now its name is only one that it gives.
            None => link::Party::Stranger(match arrival.address {
                Where::Direct(_) => WayIn::LocalNetwork,
                Where::Front(_) => WayIn::Tls(GivenName::new(id.clone())),
            }),
        },
        Caller::Stranger(way) => link::Party::Stranger(way.clone()),
        Caller::Trunk(trunk) => {
            let shown = site.and(arrival.shown.as_ref());
            let number = shown.and_then(|shown| shown.number.as_deref());
            link::Party::Line {
                trunk: *trunk,
                number: number.and_then(Dialled::parse),
            }
        }
    }
}

/// How each device proves that it is this one.
fn sign_ins(site: &Site) -> BTreeMap<&DeviceId, (DeviceKind, Option<&SipDigest>)> {
    let devices = site.extensions.iter().flat_map(|e| &e.devices);
    let sign_ins = devices.map(|device| (&device.id, (device.kind, device.digest.as_ref())));
    sign_ins.collect()
}

mod transfer;

#[cfg(test)]
mod tests;
