//! A call to emergency services.
//!
//! `help` says which lines are tried, and when. This does it: it calls them, connects whoever calls
//! with the first one that answers, and ends the others.
//!
//! As long as nobody can be reached, whoever calls from a desk phone hears that from a voice, again
//! and again, because a tone does not tell anybody to use a mobile phone. The phone has a call with
//! us for that, and once it has one, nothing that goes wrong with its sound ends it.
//!
//! The caller gets one answer from us, with the voice or with the line. So a line that has answered
//! waits until sound has looked at what it says and has made that answer. Until then the others go
//! on, and if this one hangs up or is of no use, nothing is lost.
//!
//! A service may begin to talk, or play something, and answer later or never. So the caller and the
//! first line whose sound can be used hear each other before that. For all the rest, for what is
//! written down and for which line is next, such a line only rings.

use std::{
    collections::{BTreeSet, VecDeque},
    iter,
    time::Duration,
};

use link::Tried;
use types::{
    Cause, Clip, Destination, Dialled, EmergencyNumber, FullNumber, Gone, LegId, OfferId, Sdp,
    Shown, SignalEvent, SignalOrder, SoundEvent, SoundKind, SoundOrder, ToSend, TrunkId,
    limits::{
        ANSWER_SILENT_PHONE_AFTER, GIVE_UP_LINE, LINES_AT_ONCE, SENTENCE_AFTER,
        SENTENCE_READY_WITHIN, SENTENCE_TIME,
    },
};

use crate::{
    call::{OURS, Outcome, cause_of},
    help::{Caller, Line, News, Room, Search, Step, Why},
    leg::{End, Leg, Office},
    places::{Listener, Stage},
    reach::Reach,
    record::{Attempt, Record, Whose},
    room::Does,
    round::{Party, THEIRS},
};

/// What is known when the call comes, and stays as it is.
#[derive(Debug)]
pub struct About {
    pub number: EmergencyNumber,
    /// If not, whoever calls is told no when nobody can be reached.
    pub can_hear: bool,
    /// What the phone shows while it hears the sentence. `None`: whatever it wants.
    pub shown: Option<Shown>,
    /// For whom the time counts in which the sentence is heard. `None`: nobody knows.
    pub whose: Option<Whose>,
    /// Not before that, a line is tried or the sentence begins.
    pub goes_out: Duration,
    /// What each entry about it says. This one is for a call that no line gets.
    pub entry: Attempt,
}

#[derive(Debug)]
pub struct Help {
    pub record: Record,
    pub listener: Listener,
    /// All that the site has now, before each step.
    pub lines: Vec<Line>,
    /// The same without a question that can break.
    pub site_has_lines: bool,
    about: About,
    caller: Party,
    /// If not, it wants our offer.
    has_offered: bool,
    reply: Reply,
    tone: Tone,
    /// The sentence has to have begun by then.
    begins_by: Option<Duration>,
    /// Since when no line has a call of this one.
    idle_since: Duration,
    /// Since when nothing rings, if nothing does.
    quiet_since: Duration,
    /// `None`: it has broken, or the call still waits.
    search: Option<Search>,
    broken_at: Option<Duration>,
    /// Calls on lines, until one of them has the caller.
    tried: Vec<OnLine>,
    /// Of those that have answered, the one that the caller gets.
    first: Option<TrunkId>,
    /// Who talks to the caller.
    other: Option<OnLine>,
    /// The line that the caller hears although nobody has answered there.
    heard: Option<TrunkId>,
    /// The phone plays what comes from us, and makes no tone itself, although it has no answer.
    has_early: bool,
    /// The line that it heard has gone.
    needs_tone: bool,
    /// Sound has come from the phone.
    has_spoken: bool,
    /// See `ANSWER_SILENT_PHONE_AFTER`.
    answers_at: Option<Duration>,
    reach: Reach,
    /// It ends because nobody could be reached any more.
    is_lost: bool,
    has_heard_sentence: bool,
    dial: Option<Dial>,
    /// Lines that have an entry.
    written: BTreeSet<TrunkId>,
    has_entry: bool,
    entries: Vec<Attempt>,
    tries: Vec<Try>,
    /// For the log, until the first time that it is clear what comes of the call.
    steps: Vec<Step>,
    is_logged: bool,
}

/// What the caller gets from us with the answer.
#[derive(Debug)]
enum Reply {
    NotAsked,
    /// Sound makes it, for this line. `None`: for the sentence.
    Asked(Option<LegId>),
    Here(Sdp, Option<LegId>),
    Given,
}

/// What we have ordered for the ear of the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Nothing,
    Ringing,
    Sentence,
}

/// A call on a line.
#[derive(Debug)]
struct OnLine {
    trunk: TrunkId,
    party: Party,
    /// The number that emergency services see.
    shown: FullNumber,
    /// What the caller had said when sound made our offer for this line.
    tells: Option<OfferId>,
    /// The last thing that it has said about its sound.
    said: Option<Sdp>,
    /// How often sound still has to say whether that can be used.
    looks: u32,
    is_usable: bool,
    rings: bool,
    answered: Option<Duration>,
}

/// This line is tried now.
#[derive(Debug, Clone, Copy)]
pub struct Try {
    pub trunk: TrunkId,
    /// An ordinary call there ends first.
    pub makes_room: bool,
}

/// What counts for the next call of the same caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dial {
    HungUp,
    Answered,
}

/// What the exchange has to do after a step.
#[derive(Debug, Default)]
pub struct Report {
    pub tries: Vec<Try>,
    pub entries: Vec<Attempt>,
    pub steps: Vec<Step>,
    pub hears_sentence: bool,
    pub has_caught: bool,
    pub is_lost: bool,
    pub dial: Option<Dial>,
}

impl OnLine {
    /// Lets sound look at what the line says. The same words again are no news.
    fn says(&mut self, sdp: Option<Sdp>, office: &mut Office) {
        let Some(sdp) = sdp.filter(|sdp| self.said.as_ref() != Some(sdp)) else {
            return;
        };
        self.said = Some(sdp.clone());
        self.looks = self.looks.saturating_add(1);
        let (leg, id) = (self.party.leg.id, OURS);
        office.sound(SoundOrder::TakeAnswer { leg, id, sdp });
    }

    /// It has answered, and nobody can talk there, or it is not clear in time whether anybody can.
    fn is_useless(&self, now: Duration) -> bool {
        self.answered.is_some_and(|at| {
            let is_late = at.saturating_add(GIVE_UP_LINE) <= now;
            is_late || (!self.is_usable && self.looks == 0)
        })
    }

    fn can_talk(&self) -> bool {
        self.answered.is_some() && self.is_usable
    }
}

impl Help {
    pub fn new(record: Record, caller: Party, listener: Listener, about: About) -> Self {
        let mut reach = Reach::new(listener.since);
        reach.joins(caller.leg.id, listener.since);
        Self {
            record,
            reach,
            is_lost: false,
            has_heard_sentence: false,
            dial: None,
            idle_since: listener.since,
            quiet_since: listener.since,
            listener,
            lines: Vec::new(),
            site_has_lines: false,
            about,
            caller,
            has_offered: false,
            reply: Reply::NotAsked,
            tone: Tone::Nothing,
            begins_by: None,
            search: None,
            broken_at: None,
            tried: Vec::new(),
            first: None,
            other: None,
            heard: None,
            has_early: false,
            needs_tone: false,
            has_spoken: false,
            answers_at: None,
            written: BTreeSet::new(),
            has_entry: false,
            entries: Vec::new(),
            tries: Vec::new(),
            steps: Vec::new(),
            is_logged: false,
        }
    }

    pub fn begin(&mut self, sdp: Option<Sdp>, office: &mut Office) -> Outcome {
        self.listener.stage = Stage::Waits;
        let steps = self.next(None, office);
        // Whoever is told no at once gets no place in sound.
        if !matches!(steps[..], [Step::Refuse(_)]) {
            self.caller.open(office);
            if let Some(sdp) = sdp {
                self.has_offered = true;
                let (leg, id) = (self.caller.leg.id, THEIRS);
                office.sound(SoundOrder::TakeOffer { leg, id, sdp });
            }
        }
        self.follow(steps, office)?;
        self.go_on(office)
    }

    /// The caller comes first.
    pub fn parties(&self) -> impl Iterator<Item = &Party> {
        let lines = self.tried.iter().chain(&self.other);
        iter::once(&self.caller).chain(lines.map(|line| &line.party))
    }

    pub fn caller(&self) -> &Party {
        &self.caller
    }

    /// Somebody talks to the caller.
    pub fn is_joined(&self) -> bool {
        self.other.is_some()
    }

    /// A phone of the office has made this call, and has proved that it is that one.
    pub fn is_signed(&self) -> bool {
        matches!(self.about.entry.by, types::Caller::Device(_))
    }

    pub fn whose(&self) -> Option<&Whose> {
        self.about.whose.as_ref()
    }

    /// Whoever has called does not want this call any more. If a line had it by then, and nothing
    /// has come of that, it counts.
    pub fn hangs_up(&mut self) {
        let is_called = self.tried.iter().any(|line| line.party.leg.in_signalling);
        let has_answered = self.tried.iter().any(|line| line.answered.is_some());
        if is_called && !has_answered && !self.has_heard_sentence {
            self.dial = Some(Dial::HungUp);
        }
    }

    fn waits(&self) -> bool {
        self.listener.stage == Stage::Waits
    }

    pub fn hears_sentence(&self) -> bool {
        self.tone == Tone::Sentence
    }

    /// How far it has come on this line.
    pub fn does(&self, trunk: TrunkId) -> Does {
        let mut lines = self.tried.iter().chain(&self.other);
        match lines.find(|line| line.trunk == trunk) {
            Some(line) if line.rings => Does::Rings,
            Some(_) => Does::IsTried,
            None => {
                let search = self.search.as_ref();
                match search.is_some_and(|search| search.is_on(trunk)) {
                    true => Does::IsTried,
                    false => Does::Nothing,
                }
            }
        }
    }

    /// How many more legs it can need now.
    pub fn more_legs(&self) -> usize {
        if self.is_joined() || !self.site_has_lines || !self.listener.has_place {
            return 0;
        }
        LINES_AT_ONCE.saturating_sub(self.tried.len())
    }

    /// What is written if it ends without any other entry. `None`: it has one.
    pub fn last_entry(&self) -> Option<Attempt> {
        (!self.has_entry).then(|| self.about.entry.clone())
    }

    /// What there is to say after a step.
    pub fn report(&mut self, is_over: bool, has_caught: bool) -> Report {
        let is_clear = |step: &Step| match step {
            Step::Sentence(_) | Step::Refuse(_) | Step::Connect(_) => true,
            Step::Try { .. } | Step::End { .. } | Step::Ring => false,
        };
        let is_time = is_over || self.steps.iter().any(is_clear);
        self.is_logged |= is_time;
        Report {
            tries: std::mem::take(&mut self.tries),
            entries: std::mem::take(&mut self.entries),
            steps: if is_time {
                std::mem::take(&mut self.steps)
            } else {
                Vec::new()
            },
            hears_sentence: !is_over && self.hears_sentence(),
            has_caught,
            is_lost: self.is_lost,
            dial: self.dial.take(),
        }
    }

    // When something is due.

    /// When `due` has to run.
    pub fn until(&self) -> Duration {
        let line = self.other.as_ref().map(|line| &line.party);
        let rounds = [
            self.caller.next_due(line),
            line.and_then(|line| line.next_due(Some(&self.caller))),
        ];
        // Without a line and without a place, there is nothing to look for. But that is for the
        // search to say, until the caller hears it.
        let can_look = !self.hears_sentence()
            || !self.tried.is_empty()
            || (self.site_has_lines && self.listener.has_place);
        let search = self.search.as_ref().filter(|_| can_look);
        let search = search.filter(|_| !self.is_joined());
        let answered = self.tried.iter().filter_map(|line| line.answered);
        let answered = answered.map(|at| at.saturating_add(GIVE_UP_LINE));
        let times = [
            self.begins_by,
            self.answers_at,
            self.ends(),
            self.waits().then_some(self.about.goes_out),
            search.and_then(Search::next_due),
            (!self.is_idle()).then(|| self.reach.asks_at()),
        ];
        let times = times.into_iter().chain(rounds).flatten().chain(answered);
        times.min().unwrap_or(Duration::MAX)
    }

    /// Nobody hears the sentence for ever, and nobody else is cut off by the time.
    fn ends(&self) -> Option<Duration> {
        if self.is_idle() {
            return Some(self.idle_since.saturating_add(SENTENCE_TIME));
        }
        // Then nobody ends what is tried, and a call that never rings would go on for ever.
        let broken_at = self
            .broken_at
            .filter(|_| !self.is_joined() && !self.rings())?;
        Some(if self.about.can_hear {
            let since = broken_at.max(self.quiet_since);
            since.saturating_add(SENTENCE_TIME)
        } else {
            self.quiet_since.saturating_add(SENTENCE_AFTER)
        })
    }

    fn rings(&self) -> bool {
        self.tried.iter().any(|line| line.rings)
    }

    /// No line has a call of this one.
    fn is_idle(&self) -> bool {
        self.tried.is_empty() && !self.is_joined()
    }

    pub fn due(&mut self, office: &mut Office) -> Outcome {
        let now = office.now;
        let is_over = |time: Duration| time <= now;
        if self.ends().is_some_and(is_over) || self.begins_by.is_some_and(is_over) {
            return Err(Cause::NoTrunk);
        }
        if !self.is_idle() {
            let hears_caller = self.caller.now().is_some();
            for leg in self.reach.asks(hears_caller, office.now) {
                office.signal(SignalOrder::Ask { leg });
            }
        }
        if self.answers_at.is_some_and(is_over) {
            self.answers_at = None;
            self.give(None, None, office);
        }
        self.caller.due(office);
        if let Some(line) = &mut self.other {
            line.party.due(office);
        }
        self.look_again(office)
    }

    /// Time has passed, or the site has changed.
    pub fn look_again(&mut self, office: &mut Office) -> Outcome {
        if !self.is_joined() {
            let steps = self.next(None, office);
            self.follow(steps, office)?;
        }
        self.go_on(office)
    }

    // What happens.

    pub fn signal(&mut self, event: SignalEvent, office: &mut Office) -> Outcome {
        self.reach.signal(&event, office.now);
        if let Some(leg) = event.leg()
            && leg != self.caller.leg.id
        {
            return self.line_signals(leg, event, office);
        }
        match event {
            SignalEvent::Gone { why, .. } => {
                if matches!(why, Gone::HungUp | Gone::Cancelled) {
                    self.hangs_up();
                }
                self.caller.leg.in_signalling = false;
                return Err(cause_of(why));
            }
            SignalEvent::Refused { .. } => {
                self.caller.leg.in_signalling = false;
                return Err(Cause::NoTrunk);
            }
            SignalEvent::Offered { id, sdp, .. } => self.caller.offered(id, sdp, office),
            SignalEvent::Accepted { id, sdp, .. } => {
                self.caller.accepted(id, sdp, office);
                let waits = self.hears_sentence() && self.listener.heard_since.is_none();
                if id == THEIRS && waits {
                    // Before that, sound did not know where this phone listens.
                    self.begins_by = Some(office.now.saturating_add(SENTENCE_READY_WITHIN));
                }
            }
            SignalEvent::Rejected { id, why, .. } => self.caller.rejected(id, why, office),
            // Nothing that a phone does that calls us, or nothing about a call. To a transfer, the
            // exchange has said no.
            SignalEvent::Called { .. }
            | SignalEvent::Transfer { .. }
            | SignalEvent::Trying { .. }
            | SignalEvent::Rings { .. }
            | SignalEvent::Answered { .. }
            | SignalEvent::Confirmed { .. }
            | SignalEvent::Asked { .. }
            | SignalEvent::Registered { .. }
            | SignalEvent::Unregistered { .. }
            | SignalEvent::Contact { .. }
            | SignalEvent::Trunk { .. }
            | SignalEvent::InVain { .. } => {}
        }
        self.go_on(office)
    }

    fn line_signals(&mut self, leg: LegId, event: SignalEvent, office: &mut Office) -> Outcome {
        let is_joined = self.is_joined();
        let lines = self.tried.iter_mut().chain(&mut self.other);
        let mut lines = lines.filter(|line| line.party.leg.id == leg);
        let Some(line) = lines.next() else {
            return Ok(());
        };
        let trunk = line.trunk;
        match event {
            SignalEvent::Gone { why, .. } if is_joined => {
                line.party.leg.in_signalling = false;
                return Err(cause_of(why));
            }
            SignalEvent::Gone { .. } => {
                line.party.leg.in_signalling = false;
                self.lose(trunk, News::IsGone, Cause::HungUp, office)?;
            }
            SignalEvent::Refused { .. } if is_joined => {
                line.party.leg.in_signalling = false;
                return Err(Cause::NoTrunk);
            }
            SignalEvent::Refused { code, .. } => {
                line.party.leg.in_signalling = false;
                self.lose(trunk, News::Refuses(code), Cause::NoTrunk, office)?;
            }
            SignalEvent::Offered { id, sdp, .. } => line.party.offered(id, sdp, office),
            SignalEvent::Accepted { id, sdp, .. } => line.party.accepted(id, sdp, office),
            SignalEvent::Rejected { id, why, .. } => line.party.rejected(id, why, office),
            // The exchange has said no.
            SignalEvent::Transfer { .. } => {}
            // From here on, what a line says before somebody talks there.
            _ if is_joined => {}
            SignalEvent::Trying { .. } => self.tell(trunk, News::Replies, office)?,
            SignalEvent::Rings { early, .. } => {
                line.says(early, office);
                line.rings = true;
                self.tell(trunk, News::Rings, office)?;
            }
            SignalEvent::Answered { sdp, .. } => {
                line.says(sdp, office);
                line.rings = true;
                line.answered.get_or_insert(office.now);
                // Until the caller is told, it is one that rings, so that it does not give way.
                self.tell(trunk, News::Rings, office)?;
            }
            SignalEvent::Called { .. }
            | SignalEvent::Confirmed { .. }
            | SignalEvent::Asked { .. }
            | SignalEvent::Registered { .. }
            | SignalEvent::Unregistered { .. }
            | SignalEvent::Contact { .. }
            | SignalEvent::Trunk { .. }
            | SignalEvent::InVain { .. } => {}
        }
        self.go_on(office)
    }

    pub fn sound(&mut self, event: SoundEvent, office: &mut Office) -> Outcome {
        self.reach.sound(&event, office.now);
        if let Some(leg) = event.leg()
            && leg != self.caller.leg.id
        {
            return self.line_sounds(leg, event, office);
        }
        let line = self.other.as_ref().map(|line| &line.party);
        match event {
            SoundEvent::Ours { id, sdp, .. } => match self.reply {
                Reply::Asked(made_for) => self.reply = Reply::Here(sdp, made_for),
                Reply::Given => self.caller.ours(line, id, sdp, office),
                Reply::NotAsked | Reply::Here(..) => {}
            },
            // It can also be the ringing tone that is ready.
            SoundEvent::Ready { .. } if self.hears_sentence() => {
                self.listener.heard_since = Some(office.now);
                if self.is_given() {
                    self.begins_by = None;
                }
            }
            SoundEvent::NoNews { id, .. } => self.caller.no_news(id),
            SoundEvent::Unusable { id, .. } if self.is_given() => {
                self.caller.unusable(id, office);
            }
            // It cannot get an answer from us any more.
            SoundEvent::Unusable { .. } | SoundEvent::Failed { .. } => {
                return Err(Cause::NoTrunk);
            }
            SoundEvent::Quiet { .. } => self.listener.falls_quiet(office.now),
            SoundEvent::FirstSound { .. } => {
                self.listener.is_heard();
                (self.has_spoken, self.answers_at) = (true, None);
            }
            SoundEvent::Agreed { .. }
            | SoundEvent::Unlisted { .. }
            | SoundEvent::Ready { .. }
            | SoundEvent::Direction { .. }
            | SoundEvent::Played { .. }
            | SoundEvent::Digit { .. } => {}
        }
        self.go_on(office)
    }

    fn line_sounds(&mut self, leg: LegId, event: SoundEvent, office: &mut Office) -> Outcome {
        if let Some(line) = self.other.as_mut().filter(|line| line.party.leg.id == leg) {
            match event {
                SoundEvent::Ours { id, sdp, .. } => {
                    line.party.ours(Some(&self.caller), id, sdp, office);
                }
                SoundEvent::NoNews { id, .. } => line.party.no_news(id),
                // It has said two things before its answer or with it, and one of them can be used.
                SoundEvent::Unusable { id: OURS, .. } => {}
                SoundEvent::Unusable { id, .. } => line.party.unusable(id, office),
                SoundEvent::Failed { .. } => return Err(Cause::NoTrunk),
                _ => {}
            }
            return self.go_on(office);
        }
        let mut lines = self.tried.iter_mut();
        let Some(line) = lines.find(|line| line.party.leg.id == leg) else {
            return Ok(());
        };
        let trunk = line.trunk;
        let is_called = line.party.leg.in_signalling;
        match event {
            SoundEvent::Ours { id: OURS, sdp, .. } if !is_called => self.call(trunk, sdp, office),
            SoundEvent::Agreed { id: OURS, .. } => {
                line.looks = line.looks.saturating_sub(1);
                line.is_usable = true;
            }
            SoundEvent::Unusable { id: OURS, .. } if is_called => {
                line.looks = line.looks.saturating_sub(1);
            }
            SoundEvent::Unusable { .. } | SoundEvent::Failed { .. } => {
                self.lose(trunk, News::IsUnusable, Cause::NoCodec, office)?;
            }
            _ => {}
        }
        self.go_on(office)
    }

    // Which line is next.

    /// Asks the search. If that breaks, the calls that the lines have go on, and no other one
    /// begins.
    fn next(&mut self, news: Option<(TrunkId, News)>, office: &mut Office) -> Vec<Step> {
        if self.waits() {
            return if office.now < self.about.goes_out {
                Vec::new()
            } else {
                self.begin_search(office)
            };
        }
        if let Some(mut search) = self.search.take() {
            let (lines, now) = (&self.lines, office.now);
            let answer = office.catch(|| {
                let steps = match news {
                    Some((trunk, news)) => search.hears(trunk, news, lines, now),
                    None => search.go_on(lines, now),
                };
                (search, steps)
            });
            if let Some((search, steps)) = answer {
                self.search = Some(search);
                return steps;
            }
            self.broken_at = Some(now);
        }
        self.without_search(news, office.now)
    }

    fn begin_search(&mut self, office: &mut Office) -> Vec<Step> {
        self.listener.stage = Stage::Tries;
        self.quiet_since = office.now;
        let caller = Caller {
            office: self.about.entry.office,
            hears_sentence: self.about.can_hear,
            rang: None,
        };
        let (has_place, lines, now) = (self.listener.has_place, &self.lines, office.now);
        let begun = office.catch(|| Search::begin(caller, has_place, lines, now));
        if let Some((search, steps)) = begun {
            self.search = Some(search);
            return steps;
        }
        self.broken_at = Some(now);
        let tries = self.first_lines().map(|trunk| Step::Try {
            trunk,
            makes_room: false,
            why: Why::Fault,
        });
        let steps: Vec<_> = tries.collect();
        if self.about.can_hear || steps.is_empty() {
            return [steps, self.without_search(None, now)].concat();
        }
        steps
    }

    /// The lines to call if nobody can say which one is next. The right address still comes first,
    /// but not before a line that has room.
    fn first_lines(&self) -> impl Iterator<Item = TrunkId> {
        let office = self.about.entry.office;
        let is_other = |line: &Line| office.is_some_and(|office| office != line.office);
        let mut lines = self.lines.clone();
        lines.retain(|_| self.listener.has_place);
        lines.sort_by_key(|line| {
            let is_full = line.room != Room::Free;
            (is_full, is_other(line), !line.has_route, line.is_silent)
        });
        lines.into_iter().take(LINES_AT_ONCE).map(|line| line.trunk)
    }

    fn without_search(&self, news: Option<(TrunkId, News)>, now: Duration) -> Vec<Step> {
        if let Some((trunk, News::Answers)) = news {
            let others = self.tried.iter().map(|line| line.trunk);
            let others = others.filter(|other| *other != trunk);
            let why = Why::OtherAnswered;
            let ends = others.map(|trunk| Step::End { trunk, why });
            return iter::once(Step::Connect(trunk)).chain(ends).collect();
        }
        let step = if self.rings() {
            (self.tone != Tone::Ringing).then_some(Step::Ring)
        } else if self.about.can_hear {
            (!self.hears_sentence()).then_some(Step::Sentence(Why::Fault))
        } else {
            // What is tried can still ring, and `ends` says how long that may take. It can have
            // broken just when that was over.
            let is_over = self.ends().is_some_and(|at| at <= now);
            (is_over || self.tried.is_empty()).then_some(Step::Refuse(Why::Fault))
        };
        step.into_iter().collect()
    }

    fn tell(&mut self, trunk: TrunkId, news: News, office: &mut Office) -> Outcome {
        let steps = self.next(Some((trunk, news)), office);
        self.follow(steps, office)
    }

    /// This line has no call any more. Its leg goes first, so that another one can have its place.
    fn lose(&mut self, trunk: TrunkId, news: News, why: Cause, office: &mut Office) -> Outcome {
        self.end_line(trunk, why, office);
        self.tell(trunk, news, office)
    }

    fn end_line(&mut self, trunk: TrunkId, why: Cause, office: &mut Office) {
        if let Some(line) = self.take_line(trunk, office.now) {
            office.end(line.party.leg, why);
        }
    }

    fn take_line(&mut self, trunk: TrunkId, now: Duration) -> Option<OnLine> {
        let n = self.tried.iter().position(|line| line.trunk == trunk)?;
        let line = self.tried.remove(n);
        self.idle_since = now;
        if line.rings {
            self.quiet_since = now;
        }
        if self.heard == Some(trunk) {
            (self.heard, self.answers_at, self.needs_tone) = (None, None, true);
        }
        Some(line)
    }

    fn follow(&mut self, steps: Vec<Step>, office: &mut Office) -> Outcome {
        let mut steps = VecDeque::from(steps);
        while let Some(step) = steps.pop_front() {
            if !self.is_logged || matches!(step, Step::Connect(_)) {
                self.steps.push(step);
            }
            match step {
                Step::Try {
                    trunk, makes_room, ..
                } => {
                    if self.try_line(trunk, office) {
                        self.tries.push(Try { trunk, makes_room });
                    } else {
                        steps.extend(self.next(Some((trunk, News::IsUnusable)), office));
                    }
                }
                Step::End { trunk, why } => {
                    let why = match why {
                        Why::OtherAnswered => Cause::AnsweredElsewhere,
                        _ => Cause::NoAnswer,
                    };
                    self.end_line(trunk, why, office);
                }
                Step::Ring => self.ring(office),
                Step::Sentence(_) => self.say_sentence(office),
                Step::Refuse(_) => return Err(Cause::NoTrunk),
                Step::Connect(trunk) => self.connect(trunk, office),
            }
        }
        Ok(())
    }

    // What the lines do.

    /// Begins with an offer for this line. `false`: there is no leg for it, or it has just gone from
    /// the site.
    fn try_line(&mut self, trunk: TrunkId, office: &mut Office) -> bool {
        let mut lines = office.site.trunks.iter();
        let line = lines.find(|it| it.id == trunk);
        let Some(line) = line.filter(|_| office.room > 0) else {
            return false;
        };
        let end = End {
            who: link::Party::Line {
                trunk,
                number: Dialled::parse(self.about.number.dialled()),
            },
            sound: SoundKind::Trunk {
                networks: line.networks.clone(),
                emergency: true,
                inside: line.inside,
            },
            pays: Vec::new(),
            ours: Some(line.main_number.clone()),
        };
        let caller = self.caller.leg.id;
        let mut party = Party::new(Leg::of_called(caller.lane, office), end, 1);
        party.open(office);
        office.sound(SoundOrder::MakeOffer {
            leg: party.leg.id,
            id: OURS,
            like: Some(caller),
        });
        if self.is_idle() {
            self.reach.begins_to_ask(office.now);
        }
        self.tried.push(OnLine {
            trunk,
            party,
            shown: line.main_number.clone(),
            tells: self
                .caller
                .now()
                .or_else(|| self.has_offered.then_some(THEIRS)),
            said: None,
            looks: 0,
            is_usable: false,
            rings: false,
            answered: None,
        });
        true
    }

    /// Our offer is ready. Emergency services see the main number of the line, because that is the
    /// one that has an address.
    fn call(&mut self, trunk: TrunkId, sdp: Sdp, office: &mut Office) {
        let mut lines = self.tried.iter_mut();
        let Some(line) = lines.find(|line| line.trunk == trunk) else {
            return;
        };
        line.party.leg.in_signalling = true;
        office.signal(SignalOrder::Call {
            leg: line.party.leg.id,
            record: self.record.id,
            to: Destination::Trunk {
                trunk,
                number: ToSend::Emergency(self.about.number),
            },
            shown: Shown {
                number: Some(line.shown.as_str().into()),
                name: None,
            },
            call: None,
            may_be_help: false,
            sdp,
        });
        let tried = Tried {
            trunk,
            shown: line.shown.clone(),
        };
        // However many rounds there are, each line has one.
        if self.written.insert(trunk) {
            self.write(tried, false, office.now);
        }
    }

    fn write(&mut self, tried: Tried, connected: bool, now: Duration) {
        self.has_entry = true;
        self.entries.push(Attempt {
            heard: now,
            tried: Some(tried),
            connected,
            ..self.about.entry.clone()
        });
    }

    // What the caller hears.

    fn ring(&mut self, office: &mut Office) {
        let leg = self.caller.leg.id;
        if self.hears_us() {
            // What a line plays is more than a tone.
            if self.heard.is_none() {
                self.play_tone(office);
            }
        } else {
            if self.hears_sentence() {
                office.sound(SoundOrder::Silence { leg });
            }
            office.signal(SignalOrder::Progress { leg, early: None });
        }
        self.tone = Tone::Ringing;
        self.listener.stops_listening(office.now);
        self.begins_by = None;
    }

    fn play_tone(&mut self, office: &mut Office) {
        self.needs_tone = false;
        office.sound(SoundOrder::Play {
            leg: self.caller.leg.id,
            clips: vec![Clip::Ringing],
            repeat: true,
        });
    }

    fn say_sentence(&mut self, office: &mut Office) {
        self.needs_tone = false;
        let entry = self.last_entry();
        self.entries.extend(entry);
        self.has_entry = true;
        self.has_heard_sentence = true;
        self.tone = Tone::Sentence;
        self.listener.begins_to_listen(office.now);
        if !self.is_given() {
            self.begins_by = Some(office.now.saturating_add(SENTENCE_READY_WITHIN));
        }
        if matches!(self.reply, Reply::NotAsked) {
            self.ask_for_reply(None, office);
        }
        office.sound(SoundOrder::Play {
            leg: self.caller.leg.id,
            clips: vec![Clip::NoEmergency],
            repeat: true,
        });
    }

    /// The phone plays what comes from us. Before that, it makes the tone itself.
    fn hears_us(&self) -> bool {
        self.is_given() || self.has_early
    }

    fn is_given(&self) -> bool {
        matches!(self.reply, Reply::Given)
    }

    fn ask_for_reply(&mut self, like: Option<LegId>, office: &mut Office) {
        let (leg, id) = (self.caller.leg.id, THEIRS);
        office.sound(if self.has_offered {
            SoundOrder::MakeAnswer { leg, id, like }
        } else {
            SoundOrder::MakeOffer { leg, id, like }
        });
        self.reply = Reply::Asked(like);
    }

    /// Of the lines that have answered, the first one whose sound can be used. That stays so.
    fn winner(&mut self) -> Option<(TrunkId, LegId)> {
        let is_first = |line: &&OnLine| self.first == Some(line.trunk);
        let lines = || self.tried.iter().filter(|line| line.can_talk());
        let line = lines().find(is_first).or_else(|| lines().next());
        let winner = line.map(|line| (line.trunk, line.party.leg.id));
        self.first = winner.map(|(trunk, _)| trunk);
        winner
    }

    /// Of the lines that only ring, the first one whose sound can be used. That stays so as well.
    fn sounding(&self) -> Option<(TrunkId, LegId)> {
        let lines = || {
            self.tried
                .iter()
                .filter(|line| line.rings && line.is_usable)
        };
        let is_heard = |line: &&OnLine| self.heard == Some(line.trunk);
        let line = lines().find(is_heard).or_else(|| lines().next());
        line.filter(|_| !self.hears_sentence())
            .map(|line| (line.trunk, line.party.leg.id))
    }

    /// The caller and this line hear each other from now on.
    fn hears_line(&mut self, (trunk, line): (TrunkId, LegId), office: &mut Office) {
        if self.heard == Some(trunk) {
            return;
        }
        (self.heard, self.needs_tone) = (Some(trunk), false);
        let leg = self.caller.leg.id;
        office.sound(SoundOrder::Join { a: leg, b: line });
        if let Reply::Here(sdp, _) = &self.reply
            && self.has_offered
        {
            let early = Some(sdp.clone());
            office.signal(SignalOrder::Progress { leg, early });
            self.has_early = true;
        }
        // An app that has an answer from us would not dial with the mobile phone any more if this
        // comes to nothing. A phone that wants our offer hears nobody before it has that.
        if self.is_given() || self.has_spoken || !self.about.can_hear {
            return;
        }
        if self.has_offered {
            self.answers_at = Some(office.now.saturating_add(ANSWER_SILENT_PHONE_AFTER));
        } else {
            self.give(None, None, office);
        }
    }

    /// Whoever calls gets our answer as soon as there is one to give.
    fn answer(&mut self, office: &mut Office) -> Outcome {
        let winner = self.winner();
        let line = winner.or_else(|| self.sounding());
        if line.is_none() && !self.hears_sentence() {
            if self.needs_tone && self.hears_us() && self.tone == Tone::Ringing {
                self.play_tone(office);
            }
            return Ok(());
        }
        let like = line.map(|(_, leg)| leg);
        // It was made for a line that has gone since, or for the sentence. An offer is made only
        // once, so that one stays, and the phone hears the rest later.
        if self.has_offered
            && let Reply::Here(_, made_for) = &self.reply
            && *made_for != like
        {
            self.reply = Reply::NotAsked;
        }
        // The line that the caller heard has gone, and the next one is heard only once there is an
        // answer that was made for it. Until then the caller hears the tone, and not nothing.
        let waits_for_answer = matches!(self.reply, Reply::NotAsked | Reply::Asked(_));
        if waits_for_answer && self.needs_tone && self.hears_us() && self.tone == Tone::Ringing {
            self.play_tone(office);
        }
        match self.reply {
            Reply::NotAsked => self.ask_for_reply(like, office),
            Reply::Asked(_) => {}
            Reply::Here(..) | Reply::Given => {
                if let Some((trunk, _)) = winner {
                    return self.tell(trunk, News::Answers, office);
                }
                if let Some(line) = line {
                    self.hears_line(line, office);
                    return Ok(());
                }
                // The phone gets an answer when the sentence can begin, and until then it can still
                // hear that we have none. One that wants our offer only says where it listens when
                // it has that, so it gets it at once.
                if self.listener.heard_since.is_some() || !self.has_offered {
                    let shown = self.about.shown.take();
                    self.give(shown, None, office);
                }
            }
        }
        Ok(())
    }

    /// Our answer to the call, if the caller does not have it yet. `line` is the one that they get
    /// with it.
    fn give(&mut self, shown: Option<Shown>, line: Option<LegId>, office: &mut Office) {
        if self.is_given() {
            return;
        }
        let Reply::Here(sdp, made_for) = std::mem::replace(&mut self.reply, Reply::Given) else {
            return;
        };
        let leg = self.caller.leg.id;
        office.signal(SignalOrder::Answer { leg, shown, sdp });
        self.begins_by = None;
        let tells = line.filter(|_| made_for == line).map(|_| OURS);
        if self.has_offered {
            self.caller.has_agreed(THEIRS, tells);
        } else {
            self.caller.has_offer(THEIRS, tells, office.now);
        }
    }

    /// Only one line comes to this.
    fn connect(&mut self, trunk: TrunkId, office: &mut Office) {
        let Some(mut line) = self.take_line(trunk, office.now) else {
            return;
        };
        let (a, b) = (self.caller.leg.id, line.party.leg.id);
        // In this order, or the first words of a caller who speaks at once could get lost.
        office.sound(SoundOrder::Join { a, b });
        self.reach.joins(b, office.now);
        self.give(None, Some(b), office);
        line.party.has_agreed(OURS, line.tells);
        (self.tone, self.needs_tone) = (Tone::Nothing, false);
        self.dial = Some(Dial::Answered);
        self.listener.stage = Stage::Talks;
        self.begins_by = None;
        let shown = line.shown.clone();
        self.write(Tried { trunk, shown }, true, office.now);
        self.other = Some(line);
    }

    /// What counts of it when somebody else needs the place.
    fn look_ahead(&mut self) {
        let has_broken = self.broken_at.filter(|_| !self.tried.is_empty());
        let (expects_until, has_round) = match &self.search {
            Some(search) => (search.expects_until(), search.has_round()),
            None => (
                has_broken.map_or(Duration::ZERO, |at| at.saturating_add(SENTENCE_AFTER)),
                false,
            ),
        };
        self.listener.expects_until = expects_until;
        self.listener.has_round = has_round && self.site_has_lines;
    }

    /// Does what can be done now.
    fn go_on(&mut self, office: &mut Office) -> Outcome {
        let now = office.now;
        self.is_lost = self.reach.is_lost(self.caller.now().is_some(), now);
        if self.is_lost {
            return Err(match self.is_joined() {
                true => cause_of(Gone::Lost),
                false => Cause::NoTrunk,
            });
        }
        let useless = |this: &Self| {
            let mut lines = this.tried.iter();
            lines
                .find(|line| line.is_useless(now))
                .map(|line| line.trunk)
        };
        while let Some(trunk) = useless(self) {
            self.lose(trunk, News::IsUnusable, Cause::NoCodec, office)?;
        }
        if !self.is_joined() {
            self.answer(office)?;
        }
        if let Some(OnLine { party, .. }) = &mut self.other {
            // Nothing that one of them says about its sound ends this call.
            while self.caller.go_on(Some(party), office) | party.go_on(Some(&self.caller), office) {
            }
        } else if self.is_given() {
            if self.caller.is_silent() {
                return Err(Cause::NoTrunk);
            }
            while self.caller.go_on(None, office) {}
        }
        self.look_ahead();
        Ok(())
    }
}
