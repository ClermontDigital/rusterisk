//! Which line a call to emergency services goes out on, and when another one is tried as well.
//!
//! A provider can be down, or say nothing, or ring for ever, and nobody knows that before the call.
//! So a second line is tried early, and the one that has begun goes on beside it. This says what to
//! do and why. It knows no legs and no SIP: it hears what the lines do and how late it is.
//!
//! In short: at most two lines at once, and never two calls on one line. While one rings, nothing
//! new begins, until it has rung for 30 seconds. Every line gets its turn, those of the caller's
//! office first. One that has replied and does not ring ends after 40 seconds. If nobody can be
//! reached for now, the caller hears so, and everything is tried again.

use std::{collections::BTreeSet, fmt, time::Duration};

use types::{
    OfficeId, TrunkId,
    limits::{
        GIVE_UP_LINE, GIVE_UP_WITHOUT_RINGING, LINES_AT_ONCE, MORE_ROUNDS, MORE_ROUNDS_EVERY,
        NEXT_LINE_WHILE_RINGING, NEXT_LINE_WITHOUT_REPLY, NEXT_LINE_WITHOUT_RINGING,
        NOT_ABOUT_ROOM, OTHER_OFFICES_AFTER, REDIRECTION, ROOM_GUESSES_PER_CALL, ROOM_TRIES,
        ROOM_TRIES_APART, SENTENCE_AFTER,
    },
};

/// A line as it is now. In a list they stand in the order of the site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub trunk: TrunkId,
    pub office: OfficeId,
    /// Somebody has set it up for such calls. Any other one is tried after those.
    pub has_route: bool,
    pub room: Room,
    /// If it refuses although it is free, one of its calls can end for this one all the same.
    pub can_guess: bool,
    /// One of our calls has ended there a moment ago, and the provider may still count it.
    pub has_just_ended: bool,
    /// It has replied before, and does not any more.
    pub is_silent: bool,
}

/// By our own count. The provider can see that in another way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Room {
    Free,
    /// It is full, and one of its calls can end for this one.
    CanBeMade,
    /// It is full, and nobody gives way. It is tried all the same.
    Full,
}

#[derive(Debug, Clone, Copy)]
pub struct Caller {
    /// `None`: nobody knows. Then all lines are as good as those of an own office.
    pub office: Option<OfficeId>,
    /// If not, there is no voice for them, and all ends when nobody can be reached for now. An app
    /// then dials with the mobile phone that it is on.
    pub hears_sentence: bool,
    /// This line has rung in vain when the same phone dialled a moment ago.
    pub rang: Option<TrunkId>,
}

/// What a line has done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    /// Something has come back, and it does not say what will become of the call.
    Replies,
    /// Or it sends sound before anybody answers, because the service can begin with a recording.
    Rings,
    Answers,
    /// Somebody has answered, and we cannot use the sound. Or we have none for this line.
    IsUnusable,
    /// Somebody has answered, and has hung up before the caller could be told.
    IsGone,
    /// With this number, or with 0 if there was no reply at all.
    Refuses(u16),
}

/// What has to be done now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// With `makes_room`, an ordinary call there ends first.
    Try {
        trunk: TrunkId,
        makes_room: bool,
        why: Why,
    },
    End {
        trunk: TrunkId,
        why: Why,
    },
    /// The caller hears that it rings, and no sentence any more.
    Ring,
    /// The caller hears the sentence from its first word.
    Sentence(Why),
    /// The caller is told no. Nothing goes on.
    Refuse(Why),
    /// The two can talk. Nothing goes on.
    Connect(TrunkId),
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Try {
                trunk: TrunkId(n),
                makes_room,
                why,
            } => {
                write!(f, "line {n} is tried")?;
                if *makes_room {
                    f.write_str(", and another call there ends")?;
                }
                write!(f, ": {why}")
            }
            Self::End {
                trunk: TrunkId(n),
                why,
            } => write!(f, "line {n} is over: {why}"),
            Self::Ring => f.write_str("the caller hears that it rings"),
            Self::Sentence(why) => write!(f, "the caller hears the sentence: {why}"),
            Self::Refuse(why) => write!(f, "the caller is told no: {why}"),
            Self::Connect(TrunkId(n)) => write!(f, "the caller talks on line {n}"),
        }
    }
}

/// For the record and the log, so that nobody has to guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    First,
    /// The one before has not replied, and goes on.
    Silent,
    /// The one before has replied, and goes on.
    DoesNotRing,
    /// For so long that other offices are asked as well.
    NothingRings,
    Refused(u16),
    Unusable,
    Gone,
    /// Another one goes on ringing.
    RingsForLong,
    /// It rang in vain when the same phone dialled before.
    RangBefore,
    /// The line may have room by now.
    TriesAgain,
    NewRound,

    /// Another line needs the place.
    GivesWay,
    /// It has replied, and nothing more has come for a long time.
    NeverRings,
    OtherAnswered,
    /// The caller has been told no.
    CallerRefused,

    NoLine,
    /// Each line has refused or is given up.
    NoneLeft,
    TooLong,
    /// Too many others call for help.
    NoPlace,
    /// Something of ours has broken, so nobody can say which line is next.
    Fault,
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let for_seconds = |f: &mut fmt::Formatter<'_>, what: &str, time: Duration| {
            write!(f, "{what} for {} s", time.as_secs())
        };
        match self {
            Self::First => f.write_str("the first line"),
            Self::Silent => for_seconds(f, "silent", NEXT_LINE_WITHOUT_REPLY),
            Self::DoesNotRing => for_seconds(f, "does not ring", NEXT_LINE_WITHOUT_RINGING),
            Self::NothingRings => for_seconds(f, "nothing rings", OTHER_OFFICES_AFTER),
            Self::Refused(0) => f.write_str("no reply at all"),
            Self::Refused(code) => write!(f, "refused with {code}"),
            Self::Unusable => f.write_str("without usable sound"),
            Self::Gone => f.write_str("answered and hung up"),
            Self::RingsForLong => for_seconds(f, "rings", NEXT_LINE_WHILE_RINGING),
            Self::RangBefore => f.write_str("rang in vain before"),
            Self::TriesAgain => f.write_str("may have room by now"),
            Self::NewRound => f.write_str("a new round"),
            Self::GivesWay => f.write_str("another line needs the place"),
            Self::NeverRings => for_seconds(f, "does not ring", GIVE_UP_WITHOUT_RINGING),
            Self::OtherAnswered => f.write_str("another line has answered"),
            Self::CallerRefused => f.write_str("the caller was told no"),
            Self::NoLine => f.write_str("there is no line"),
            Self::NoneLeft => f.write_str("no line is left"),
            Self::TooLong => for_seconds(f, "nothing rings", SENTENCE_AFTER),
            Self::NoPlace => f.write_str("too many calls for help"),
            Self::Fault => f.write_str("a fault"),
        }
    }
}

/// A call on a line.
#[derive(Debug, Clone, Copy)]
struct Attempt {
    trunk: TrunkId,
    is_own: bool,
    began: Duration,
    /// When something has come back for the first time.
    replied: Option<Duration>,
    rings: Option<Duration>,
    /// The line had no room, and is tried once more then.
    again: Option<Duration>,
    /// How often that can still happen.
    tries_left: usize,
    /// It has been given such tries. A call that has ended a moment ago is no reason for more.
    had_tries: bool,
}

/// What a refusal leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    /// The line may have room in a moment.
    TriesAgain,
    /// It may have room if one of its calls ends.
    Guesses,
    NextLine,
}

impl Attempt {
    /// Whether another line should begin beside it.
    fn is_slow(&self, now: Duration) -> Option<Why> {
        let (after, why) = match self.replied {
            None => (NEXT_LINE_WITHOUT_REPLY, Why::Silent),
            Some(_) => (NEXT_LINE_WITHOUT_RINGING, Why::DoesNotRing),
        };
        (self.began.saturating_add(after) <= now).then_some(why)
    }

    /// It goes on, but nobody waits for it any more.
    fn is_given_up(&self, now: Duration) -> bool {
        self.replied.is_none() && self.began.saturating_add(GIVE_UP_LINE) <= now
    }

    /// From when another line can have its place, if it does not ring. Many calls ring only after
    /// 8 seconds, so whoever has replied has longer.
    fn gives_way_at(&self) -> Duration {
        match self.replied {
            None => self.began.saturating_add(GIVE_UP_LINE),
            Some(at) => at.saturating_add(OTHER_OFFICES_AFTER),
        }
    }

    /// When it ends although nobody needs its place.
    fn ends_at(&self) -> Option<Duration> {
        let replied = self.replied.filter(|_| self.rings.is_none())?;
        Some(replied.saturating_add(GIVE_UP_WITHOUT_RINGING))
    }

    /// Until when it can still be expected to ring. Several tries because the line is full are one
    /// attempt here.
    fn is_expected_until(&self) -> Duration {
        match self.replied {
            None => self.began.saturating_add(GIVE_UP_LINE),
            Some(at) => at.saturating_add(SENTENCE_AFTER),
        }
    }
}

/// One call to emergency services that looks for a line. Once it is over, nothing comes out of it
/// any more.
#[derive(Debug)]
pub struct Search {
    caller: Caller,
    /// Whether this caller can have a line at all now. If that changes, it counts from the next
    /// step on.
    pub has_place: bool,
    /// The one that began first stands in front.
    going: Vec<Attempt>,
    /// These have not had their turn in this round.
    waiting: BTreeSet<TrunkId>,
    /// An ordinary call has ended there for this one. That happens only once.
    made_room: BTreeSet<TrunkId>,
    /// On how many more lines that can happen although they are free by our count.
    guesses_left: usize,
    /// The next line begins without waiting for the one before.
    at_once: Option<Why>,
    /// Two lines begin together.
    begins_twice: bool,
    asks_other_offices: bool,
    /// Since when nothing has rung.
    quiet_since: Duration,
    /// Nobody can be reached for now, and the caller has heard so. From then on, that is said again
    /// whenever nothing rings.
    has_said_so: bool,
    next_round: Option<Duration>,
    rounds_left: usize,
    /// Whatever was due by then has been done.
    looked_at: Duration,
    is_over: bool,
}

impl Search {
    /// The call has come. `lines` are all that the site has.
    pub fn begin(
        caller: Caller,
        has_place: bool,
        lines: &[Line],
        now: Duration,
    ) -> (Self, Vec<Step>) {
        let mut new = Self {
            caller,
            has_place,
            going: Vec::new(),
            waiting: lines.iter().map(|line| line.trunk).collect(),
            made_room: BTreeSet::new(),
            guesses_left: ROOM_GUESSES_PER_CALL,
            at_once: Some(Why::First),
            begins_twice: false,
            asks_other_offices: false,
            quiet_since: now,
            has_said_so: false,
            next_round: None,
            rounds_left: MORE_ROUNDS,
            looked_at: now,
            is_over: false,
        };
        // If the one that rang in vain is the only one of the office, it begins all the same,
        // because the right address comes first. Another one begins with it.
        let mut own = lines.iter().filter(|line| new.is_own(line));
        let is_alone = own.next().map(|line| line.trunk) == caller.rang && own.next().is_none();
        new.begins_twice = caller.rang.is_some() && is_alone;
        let steps = new.go_on(lines, now);
        (new, steps)
    }

    /// A line has done something. If it has no call of this search any more, nothing happens.
    pub fn hears(
        &mut self,
        trunk: TrunkId,
        news: News,
        lines: &[Line],
        now: Duration,
    ) -> Vec<Step> {
        let mut steps = Vec::new();
        let was_ringing = self.rings();
        let Some(attempt) = self.going.iter_mut().find(|it| it.trunk == trunk) else {
            return steps;
        };
        attempt.replied.get_or_insert(now);
        match news {
            News::Replies => {}
            News::Rings => {
                attempt.rings.get_or_insert(now);
                if !was_ringing {
                    steps.push(Step::Ring);
                }
            }
            News::Answers => {
                self.is_over = true;
                self.forget(trunk);
                steps.push(Step::Connect(trunk));
                self.end_all(Why::OtherAnswered, &mut steps);
            }
            News::IsUnusable | News::IsGone => {
                self.forget(trunk);
                let why = match news {
                    News::IsGone => Why::Gone,
                    _ => Why::Unusable,
                };
                steps.push(Step::End { trunk, why });
                self.at_once = Some(why);
            }
            News::Refuses(code) => {
                let it = *attempt;
                steps.extend(self.is_refused(it, code, lines, now));
            }
        }
        if was_ringing && !self.rings() && !self.is_over {
            if self.has_said_so {
                steps.push(Step::Sentence(self.at_once.unwrap_or(Why::NoneLeft)));
            } else {
                self.quiet_since = now;
            }
        }
        steps.extend(self.go_on(lines, now));
        steps
    }

    /// Whatever has to be done by now. Time has passed, or the site or the room on a line is not
    /// what it was.
    pub fn go_on(&mut self, lines: &[Line], now: Duration) -> Vec<Step> {
        self.looked_at = now;
        let mut steps = Vec::new();
        while !self.is_over && self.step(lines, now, &mut steps) {}
        steps
    }

    /// When `go_on` has to run at the latest. That can be now, if something else happened in the
    /// same moment.
    pub fn next_due(&self) -> Option<Duration> {
        if self.is_over {
            return None;
        }
        let mut times = Vec::new();
        for it in &self.going {
            let from = |at: Duration, after: Duration| at.saturating_add(after);
            times.extend(it.again);
            match (it.rings, it.replied) {
                (Some(at), _) => times.push(from(at, NEXT_LINE_WHILE_RINGING)),
                (None, None) => times.push(from(it.began, NEXT_LINE_WITHOUT_REPLY)),
                (None, Some(_)) => times.push(from(it.began, NEXT_LINE_WITHOUT_RINGING)),
            }
            times.push(it.gives_way_at());
            times.extend(it.ends_at());
        }
        if !self.rings() && !self.has_said_so {
            let quiet = [OTHER_OFFICES_AFTER, SENTENCE_AFTER];
            times.extend(quiet.map(|after| self.quiet_since.saturating_add(after)));
        }
        times.extend(self.next_round);
        times.into_iter().filter(|at| *at > self.looked_at).min()
    }

    /// Until when something can still come of what is tried now.
    pub fn expects_until(&self) -> Duration {
        let going = self.going.iter().map(Attempt::is_expected_until);
        going.max().unwrap_or(Duration::ZERO)
    }

    /// Whether it tries this line now, also if that is between two tries.
    pub fn is_on(&self, trunk: TrunkId) -> bool {
        self.going.iter().any(|it| it.trunk == trunk)
    }

    /// Whether everything is tried again later.
    pub fn has_round(&self) -> bool {
        self.has_place && self.next_round.is_some()
    }

    /// The lines that have a call of this search.
    #[cfg(test)]
    pub fn going(&self) -> impl Iterator<Item = TrunkId> {
        self.going.iter().map(|it| it.trunk)
    }

    /// Does one thing. `false`: there is nothing to do.
    fn step(&mut self, lines: &[Line], now: Duration, steps: &mut Vec<Step>) -> bool {
        let is_over = |it: &&Attempt| it.ends_at().is_some_and(|at| at <= now);
        if let Some(trunk) = self.going.iter().find(is_over).map(|it| it.trunk) {
            let why = Why::NeverRings;
            self.forget(trunk);
            self.at_once = Some(why);
            steps.push(Step::End { trunk, why });
            return true;
        }
        self.look_further(lines, now);
        if let Some(why) = self.is_the_moment(lines, now) {
            self.has_said_so = true;
            if self.caller.hears_sentence {
                self.next_round = Some(now.saturating_add(MORE_ROUNDS_EVERY));
                steps.push(Step::Sentence(why));
            } else {
                self.is_over = true;
                self.end_all(Why::CallerRefused, steps);
                steps.push(Step::Refuse(why));
            }
            return true;
        }
        if let Some(it) = self
            .going
            .iter_mut()
            .find(|it| it.again.is_some_and(|at| at <= now))
        {
            it.again = None;
            it.tries_left = it.tries_left.saturating_sub(1);
            steps.push(Step::Try {
                trunk: it.trunk,
                makes_room: false,
                why: Why::TriesAgain,
            });
            return true;
        }
        self.new_round(lines, now) || self.next_line(lines, now, steps)
    }

    fn rings(&self) -> bool {
        self.going.iter().any(|it| it.rings.is_some())
    }

    fn is_own(&self, line: &Line) -> bool {
        self.caller
            .office
            .is_none_or(|office| office == line.office)
    }

    /// Lines that have not had their turn in this round. One that is gone from the site has none.
    fn left<'a>(&self, lines: &'a [Line]) -> impl Iterator<Item = &'a Line> {
        lines
            .iter()
            .filter(|line| self.waiting.contains(&line.trunk))
    }

    /// Whether other offices are asked as well. Once they are, that stays so.
    fn look_further(&mut self, lines: &[Line], now: Duration) {
        if self.asks_other_offices {
            return;
        }
        let rings = self.going.iter().filter_map(|it| it.rings).min();
        let long_enough = |since: Duration, time: Duration| since.saturating_add(time) <= now;
        let mut own = self.going.iter().filter(|it| it.is_own);
        let is_own_left = self.left(lines).any(|line| self.is_own(line));
        if self.begins_twice || (!is_own_left && own.all(|it| it.is_given_up(now))) {
            self.asks_other_offices = true;
        } else if let Some(since) = rings {
            self.asks_other_offices = long_enough(since, NEXT_LINE_WHILE_RINGING);
        } else if long_enough(self.quiet_since, OTHER_OFFICES_AFTER) {
            self.asks_other_offices = true;
            self.at_once.get_or_insert(Why::NothingRings);
        }
    }

    /// Whether the caller has to hear now that nobody can be reached.
    fn is_the_moment(&self, lines: &[Line], now: Duration) -> Option<Why> {
        if self.has_said_so || self.rings() {
            return None;
        }
        if !self.has_place {
            return Some(Why::NoPlace);
        }
        if self.left(lines).next().is_none() && self.going.iter().all(|it| it.is_given_up(now)) {
            return Some(match lines {
                [] => Why::NoLine,
                _ => Why::NoneLeft,
            });
        }
        let is_too_long = self.quiet_since.saturating_add(SENTENCE_AFTER) <= now;
        is_too_long.then_some(Why::TooLong)
    }

    /// Every line gets another turn, but not before each has had the one before. With many silent
    /// lines, the last ones would never be tried a second time otherwise.
    fn new_round(&mut self, lines: &[Line], now: Duration) -> bool {
        let is_due = self.next_round.is_some_and(|at| at <= now);
        let all_had_theirs = !self.has_place || self.left(lines).next().is_none();
        if !is_due || !all_had_theirs || self.rings() {
            return false;
        }
        let trunks = lines.iter().map(|line| line.trunk);
        let is_free = |trunk: &TrunkId| self.going.iter().all(|it| it.trunk != *trunk);
        self.waiting = trunks.filter(is_free).collect();
        // One in which nothing begins takes none of them away.
        if self.has_place && !self.waiting.is_empty() {
            self.rounds_left = self.rounds_left.saturating_sub(1);
        }
        let next = now.saturating_add(MORE_ROUNDS_EVERY);
        self.next_round = (self.rounds_left > 0).then_some(next);
        self.at_once = Some(Why::NewRound);
        true
    }

    fn next_line(&mut self, lines: &[Line], now: Duration, steps: &mut Vec<Step>) -> bool {
        let Some(line) = self.next(lines) else {
            return false;
        };
        let Some(why) = self.is_due(now) else {
            return false;
        };
        if !self.makes_place(now, steps) {
            return false;
        }
        let trunk = line.trunk;
        let makes_room = line.room == Room::CanBeMade && self.made_room.insert(trunk);
        self.waiting.remove(&trunk);
        self.at_once = std::mem::take(&mut self.begins_twice).then_some(Why::RangBefore);
        self.going.push(Attempt {
            trunk,
            is_own: self.is_own(&line),
            began: now,
            replied: None,
            rings: None,
            again: None,
            tries_left: if makes_room {
                ROOM_TRIES.saturating_sub(1)
            } else {
                0
            },
            had_tries: makes_room,
        });
        steps.push(Step::Try {
            trunk,
            makes_room,
            why,
        });
        true
    }

    /// Of the caller's office first, because emergency services see the address of the line.
    fn next(&self, lines: &[Line]) -> Option<Line> {
        let can_begin = |line: &&Line| self.asks_other_offices || self.is_own(line);
        let left = self.left(lines).filter(can_begin);
        // Of equals, this takes the first one.
        let next = left.min_by_key(|line| {
            let rang = self.caller.rang == Some(line.trunk);
            let is_full = line.room != Room::Free;
            let is_silent = line.is_silent;
            (
                !self.is_own(line),
                rang,
                !line.has_route,
                is_full,
                is_silent,
            )
        });
        next.filter(|_| self.has_place).copied()
    }

    fn is_due(&self, now: Duration) -> Option<Why> {
        if let Some(since) = self.going.iter().filter_map(|it| it.rings).min() {
            let is_long = since.saturating_add(NEXT_LINE_WHILE_RINGING) <= now;
            return is_long.then_some(self.at_once.unwrap_or(Why::RingsForLong));
        }
        self.at_once.or_else(|| self.going.last()?.is_slow(now))
    }

    /// Ends the call on another line if there are two. `false`: neither of them gives way yet.
    ///
    /// One that rings never does, and one that has replied only if no silent one is there, because
    /// it is the only one from which anything has come.
    fn makes_place(&mut self, now: Duration, steps: &mut Vec<Step>) -> bool {
        if self.going.len() < LINES_AT_ONCE {
            return true;
        }
        let quiet = self.going.iter().filter(|it| it.rings.is_none());
        let first = quiet.min_by_key(|it| (it.replied.is_some(), it.gives_way_at()));
        let Some(trunk) = first
            .filter(|it| it.gives_way_at() <= now)
            .map(|it| it.trunk)
        else {
            return false;
        };
        self.forget(trunk);
        let why = Why::GivesWay;
        steps.push(Step::End { trunk, why });
        true
    }

    fn is_refused(
        &mut self,
        mut it: Attempt,
        code: u16,
        lines: &[Line],
        now: Duration,
    ) -> Option<Step> {
        let trunk = it.trunk;
        let after = self.after_refusal(&it, code, lines);
        if after == After::NextLine {
            self.forget(trunk);
            self.at_once = Some(Why::Refused(code));
            return None;
        }
        let makes_room = after == After::Guesses;
        if makes_room {
            self.guesses_left = self.guesses_left.saturating_sub(1);
            self.made_room.insert(trunk);
        } else {
            it.again = Some(now.saturating_add(ROOM_TRIES_APART));
        }
        // A try that is over was counted when it began.
        if makes_room || it.tries_left == 0 {
            it.tries_left = ROOM_TRIES.saturating_sub(1);
        }
        it.had_tries = true;
        let mut going = self.going.iter_mut();
        if let Some(old) = going.find(|it| it.trunk == trunk) {
            *old = it;
        }
        makes_room.then_some(Step::Try {
            trunk,
            makes_room,
            why: Why::Refused(code),
        })
    }

    /// First comes another line with room that is as good, then this one again if that takes only a
    /// moment, and only then a line on which somebody else's call has to end.
    fn after_refusal(&self, it: &Attempt, code: u16, lines: &[Line]) -> After {
        // Once it has rung, there was room.
        if it.rings.is_some() || !is_about_room(code) {
            return After::NextLine;
        }
        if it.tries_left > 0 {
            return After::TriesAgain;
        }
        let is_as_good = |line: &Line| self.is_own(line) || !it.is_own;
        let mut left = self.left(lines);
        if left.any(|line| line.room == Room::Free && is_as_good(line)) {
            return After::NextLine;
        }
        match lines.iter().find(|line| line.trunk == it.trunk) {
            Some(line) if line.has_just_ended && !it.had_tries => After::TriesAgain,
            Some(line) if line.can_guess && self.can_guess(it.trunk) => After::Guesses,
            _ => After::NextLine,
        }
    }

    /// Whether an ordinary call can end for this one on a line that was free by our count and has
    /// refused. The provider can count in another way.
    fn can_guess(&self, trunk: TrunkId) -> bool {
        let is_first_round = self.rounds_left == MORE_ROUNDS;
        is_first_round && self.guesses_left > 0 && !self.made_room.contains(&trunk)
    }

    fn forget(&mut self, trunk: TrunkId) {
        self.going.retain(|it| it.trunk != trunk);
    }

    fn end_all(&mut self, why: Why, steps: &mut Vec<Step>) {
        let all = self.going.drain(..).map(|it| it.trunk);
        steps.extend(all.map(|trunk| Step::End { trunk, why }));
    }
}

/// Whether the call could go through if one there ended. A number about what was dialled, or about
/// our message, does not say that, and neither does silence.
fn is_about_room(code: u16) -> bool {
    code != 0 && !NOT_ABOUT_ROOM.contains(&code) && !REDIRECTION.contains(&code)
}

#[cfg(test)]
mod tests;
