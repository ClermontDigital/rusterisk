//! Up to four lines in up to three offices, and each of them can behave in twelve ways. A model
//! works out from what the lines have done when the next one has to begin and when the caller has to
//! hear that nobody can be reached, and nothing may be earlier or later.

use std::collections::BTreeMap;

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mood {
    Answers,
    RingsForEver,
    Refuses,
    /// The provider sees only after a moment that a call there has ended.
    FullUntilRoomIsMade,
    FullForEver,
    Silent,
    SilentAtFirst,
    OnlyReplies,
    RepliesAndDies,
    RingsAndRefuses,
    /// There is a recording, and nobody answers for a long time.
    PlaysAtFirst,
    IsUnusable,
}

const MOODS: [Mood; 12] = [
    Mood::Answers,
    Mood::RingsForEver,
    Mood::Refuses,
    Mood::FullUntilRoomIsMade,
    Mood::FullForEver,
    Mood::Silent,
    Mood::SilentAtFirst,
    Mood::OnlyReplies,
    Mood::RepliesAndDies,
    Mood::RingsAndRefuses,
    Mood::PlaysAtFirst,
    Mood::IsUnusable,
];

const REPLIES: (u64, News) = (200, News::Replies);
const RINGS: (u64, News) = (1000, News::Rings);
const IS_FULL: &[(u64, News)] = &[(100, News::Refuses(486))];
const ANSWERS: &[(u64, News)] = &[REPLIES, RINGS, (4000, News::Answers)];

impl Mood {
    fn room(self) -> Room {
        match self {
            Self::FullUntilRoomIsMade | Self::FullForEver => Room::CanBeMade,
            _ => Room::Free,
        }
    }

    /// What it does, and how many milliseconds after a call has gone out there.
    fn does(self, is_first: bool) -> &'static [(u64, News)] {
        match self {
            Self::FullUntilRoomIsMade if is_first => IS_FULL,
            Self::Answers | Self::FullUntilRoomIsMade => ANSWERS,
            Self::RingsForEver => &[REPLIES, RINGS],
            Self::Refuses => &[(300, News::Refuses(480))],
            Self::FullForEver => IS_FULL,
            Self::Silent => &[(32_000, News::Refuses(0))],
            Self::SilentAtFirst => &[
                (5000, News::Replies),
                (5200, News::Rings),
                (8000, News::Answers),
            ],
            Self::OnlyReplies => &[REPLIES],
            Self::RepliesAndDies => &[REPLIES, (3000, News::Refuses(0))],
            Self::RingsAndRefuses => &[REPLIES, RINGS, (9000, News::Refuses(480))],
            Self::PlaysAtFirst => &[RINGS, (40_000, News::Answers)],
            Self::IsUnusable => &[REPLIES, RINGS, (3000, News::IsUnusable)],
        }
    }

    fn answers_some_time(self) -> bool {
        let does = self.does(false);
        does.iter().any(|(_, news)| *news == News::Answers)
    }
}

/// A call on a line, as the model knows it.
#[derive(Debug, Clone, Copy)]
struct Going {
    trunk: TrunkId,
    /// Two calls on the same line are not the same.
    call: usize,
    is_own: bool,
    began: Duration,
    replied: Option<Duration>,
    rings: Option<Duration>,
    tries_left: usize,
}

struct World {
    /// Whatever fails, this is all that it says.
    number: usize,
    moods: Vec<Mood>,
    bench: Bench,
    is_app: bool,
    going: Vec<Going>,
    calls: usize,
    /// What the lines are going to do.
    news: BTreeMap<(Duration, usize), (TrunkId, usize, News)>,
    /// Which lines had a call so far.
    begun: BTreeSet<TrunkId>,
    /// Something has happened after which the next line does not wait.
    at_once: bool,
    others_are_asked: bool,
    quiet_since: Duration,
    has_said_so: bool,
    says_so: bool,
    end: Option<Step>,
}

const NEVER: Duration = Duration::MAX;
const LONG: Duration = Duration::from_secs(240);

fn seconds(n: u64) -> Duration {
    Duration::from_secs(n)
}

impl World {
    fn run(number: usize, moods: Vec<Mood>, offices: &[OfficeId], is_app: bool) {
        let lines = (1..).zip(offices).zip(&moods);
        let lines = lines.map(|((n, office), mood)| Line {
            room: mood.room(),
            ..line(TrunkId(n), *office)
        });
        let lines: Vec<Line> = lines.collect();
        let caller = if is_app { app() } else { desk() };
        let (bench, steps) = Bench::begin(caller, &lines);
        let mut world = Self {
            number,
            moods,
            bench,
            is_app,
            going: Vec::new(),
            calls: 0,
            news: BTreeMap::new(),
            begun: BTreeSet::new(),
            at_once: true,
            others_are_asked: false,
            quiet_since: Duration::ZERO,
            has_said_so: false,
            says_so: false,
            end: None,
        };
        world.follow(&steps);
        while world.end.is_none() && world.go_on() {}
        world.look_back();
    }

    #[track_caller]
    fn check(&self, is_right: bool) {
        assert!(is_right, "combination {}", self.number);
    }

    fn now(&self) -> Duration {
        self.bench.now
    }

    fn mood(&self, trunk: TrunkId) -> Mood {
        self.moods[trunk.0 as usize - 1]
    }

    fn rings(&self) -> Option<Duration> {
        self.going.iter().filter_map(|it| it.rings).min()
    }

    /// The next thing that happens. `false`: nothing does any more.
    fn go_on(&mut self) -> bool {
        let due = self.bench.search.next_due().unwrap_or(NEVER);
        let news = self.news.first_key_value();
        let news = news.map_or(NEVER, |((at, _), _)| *at);
        let next = due.min(news);
        // It has not slept through anything.
        self.check(next <= self.next_begins() && next <= self.is_said());
        self.check(next <= self.first_ends().0);
        if next > LONG {
            return false;
        }
        self.bench.now = next;
        if news > next {
            let steps = self.bench.search.go_on(&self.bench.lines, next);
            self.follow(&steps);
        } else if let Some((_, (trunk, call, news))) = self.news.pop_first()
            && self.hears(trunk, call, news)
        {
            let steps = self.bench.hears(trunk, news);
            self.follow(&steps);
        }
        true
    }

    /// `false`: it comes from a call that has ended.
    fn hears(&mut self, trunk: TrunkId, call: usize, news: News) -> bool {
        let (now, was_ringing) = (self.now(), self.rings().is_some());
        let Some(it) = self.going.iter_mut().find(|it| it.call == call) else {
            return false;
        };
        it.replied.get_or_insert(now);
        let is_over = match news {
            News::Replies | News::Answers => false,
            News::Rings => {
                it.rings.get_or_insert(now);
                false
            }
            News::IsUnusable | News::IsGone => true,
            News::Refuses(_) => it.tries_left == 0,
        };
        if is_over {
            self.going.retain(|it| it.trunk != trunk);
            self.at_once = true;
        }
        if was_ringing && self.rings().is_none() {
            self.quiet_since = now;
        }
        true
    }

    /// Does what it says, and checks that nothing is too early and nothing is missing.
    fn follow(&mut self, steps: &[Step]) {
        let now = self.now();
        self.ask_others();
        let (mut begins, mut said) = (self.next_begins(), self.is_said());
        for (n, step) in steps.iter().enumerate() {
            self.check(self.end.is_none() || matches!(step, Step::End { .. }));
            match *step {
                Step::Try {
                    trunk,
                    makes_room,
                    why,
                } => self.tries(trunk, makes_room, why, begins),
                Step::End { trunk, why } => {
                    match why {
                        Why::GivesWay => {
                            self.check(self.going.len() == 2 && self.gives_way() <= now);
                            self.check(self.first_to_give_way() == Some(trunk));
                            self.check(matches!(steps.get(n + 1), Some(Step::Try { .. })));
                        }
                        Why::NeverRings => self.check(self.first_ends() == (now, Some(trunk))),
                        Why::Unusable => self.check(self.mood(trunk) == Mood::IsUnusable),
                        Why::OtherAnswered => self.check(self.end.is_some()),
                        Why::CallerRefused => self.check(self.is_app && said <= now),
                        _ => self.check(false),
                    }
                    self.going.retain(|it| it.trunk != trunk);
                    if why == Why::NeverRings {
                        // As if it had refused.
                        self.at_once = true;
                        self.ask_others();
                        (begins, said) = (self.next_begins(), self.is_said());
                    }
                }
                Step::Ring => {
                    self.check(self.rings() == Some(now));
                    self.says_so = false;
                }
                Step::Sentence(_) => {
                    self.check(!self.is_app && (self.has_said_so || said <= now));
                    (self.has_said_so, self.says_so) = (true, true);
                }
                Step::Refuse(_) => {
                    self.check(self.is_app && said <= now && self.going.is_empty());
                    self.end = Some(*step);
                }
                Step::Connect(trunk) => {
                    self.check(self.going.iter().any(|it| it.trunk == trunk));
                    self.going.retain(|it| it.trunk != trunk);
                    self.end = Some(*step);
                }
            }
        }
        self.ask_others();
        self.check(self.going.len() <= 2);
        if self.end.is_some() {
            self.check(self.going.is_empty());
        } else {
            self.check(self.next_begins() > now && self.is_said() > now);
            self.check(self.first_ends().0 > now);
            self.check(self.says_so == (self.has_said_so && self.rings().is_none()));
        }
    }

    fn tries(&mut self, trunk: TrunkId, makes_room: bool, why: Why, begins: Duration) {
        let now = self.now();
        let is_first = !self.begun.contains(&trunk);
        let call = if why == Why::TriesAgain {
            let mut going = self.going.iter_mut();
            let it = going.find(|it| it.trunk == trunk).unwrap();
            it.tries_left -= 1;
            it.call
        } else {
            self.check(self.going.len() < 2);
            self.check(self.going.iter().all(|it| it.trunk != trunk));
            // When a later round begins has tests of its own.
            self.check(!is_first || begins <= now);
            self.check(makes_room == (is_first && self.mood(trunk).room() == Room::CanBeMade));
            self.at_once = false;
            self.begun.insert(trunk);
            self.calls += 1;
            let mut lines = self.bench.lines.iter();
            let office = lines.find(|line| line.trunk == trunk).unwrap().office;
            self.going.push(Going {
                trunk,
                call: self.calls,
                is_own: office == HOME,
                began: now,
                replied: None,
                rings: None,
                tries_left: if makes_room { 2 } else { 0 },
            });
            self.calls
        };
        for (after, news) in self.mood(trunk).does(is_first) {
            let at = now + Duration::from_millis(*after);
            let mut keys = (0..).map(|n| (at, n));
            let key = keys.find(|key| !self.news.contains_key(key)).unwrap();
            self.news.insert(key, (trunk, call, *news));
        }
    }

    /// From when the next of those lines begins that had no call so far, if nothing else happens.
    fn next_begins(&self) -> Duration {
        let lines = self.bench.lines.iter();
        let left = lines.filter(|line| !self.begun.contains(&line.trunk));
        let left: Vec<&Line> = left.collect();
        if left.is_empty() {
            return NEVER;
        }
        let is_open = match left.iter().any(|line| line.office == HOME) {
            true => Duration::ZERO,
            false => self.others_from().0,
        };
        let is_free = match self.going.len() {
            0 | 1 => Duration::ZERO,
            _ => self.gives_way(),
        };
        let is_due = match (self.rings(), self.going.last()) {
            (Some(at), _) => at + seconds(30),
            _ if self.at_once => Duration::ZERO,
            (None, None) => NEVER,
            (None, Some(it)) => {
                let slow = it.began + seconds(if it.replied.is_some() { 5 } else { 2 });
                match self.others_are_asked {
                    true => slow,
                    false => slow.min(self.quiet_since + seconds(10)),
                }
            }
        };
        is_open.max(is_free).max(is_due)
    }

    /// From when lines of other offices can begin, and whether only because nothing rings.
    fn others_from(&self) -> (Duration, bool) {
        if self.others_are_asked {
            return (Duration::ZERO, false);
        }
        let mut lines = self.bench.lines.iter();
        let is_left = |line: &Line| line.office == HOME && !self.begun.contains(&line.trunk);
        let own_are_done = match lines.any(is_left) {
            true => NEVER,
            false => given_up(self.going.iter().filter(|it| it.is_own)),
        };
        let (other, is_quiet) = match self.rings() {
            Some(at) => (at + seconds(30), false),
            None => (self.quiet_since + seconds(10), true),
        };
        (own_are_done.min(other), is_quiet && other < own_are_done)
    }

    fn ask_others(&mut self) {
        let (from, only_quiet) = self.others_from();
        if !self.others_are_asked && from <= self.now() {
            self.others_are_asked = true;
            self.at_once |= only_quiet;
        }
    }

    /// From when the caller hears that nobody can be reached, if nothing else happens.
    fn is_said(&self) -> Duration {
        if self.has_said_so || self.rings().is_some() {
            return NEVER;
        }
        let too_long = self.quiet_since + seconds(15);
        match self.begun.len() == self.moods.len() {
            true => given_up(self.going.iter()).min(too_long),
            false => too_long,
        }
    }

    /// When one that has replied and does not ring ends, also if nobody needs its place, and which.
    fn first_ends(&self) -> (Duration, Option<TrunkId>) {
        let quiet = self.going.iter().filter(|it| it.rings.is_none());
        let ends = quiet.filter_map(|it| Some((it.replied? + seconds(40), Some(it.trunk))));
        ends.min().unwrap_or((NEVER, None))
    }

    fn first_to_give_way(&self) -> Option<TrunkId> {
        let quiet = || self.going.iter().filter(|it| it.rings.is_none());
        let silent = quiet().find(|it| it.replied.is_none());
        let first = silent.or_else(|| quiet().min_by_key(|it| it.replied));
        first.map(|it| it.trunk)
    }

    /// When that one does.
    fn gives_way(&self) -> Duration {
        let first = self.first_to_give_way();
        let first = self.going.iter().find(|it| Some(it.trunk) == first);
        first.map_or(NEVER, |it| match it.replied {
            None => it.began + seconds(4),
            Some(at) => at + seconds(10),
        })
    }

    /// The call is over, or nothing new happens any more.
    fn look_back(&self) {
        let ring_for_ever = self.moods.iter().filter(|it| **it == Mood::RingsForEver);
        let ring_for_ever = ring_for_ever.count();
        if self.is_app {
            // It does not wait for ever, unless something rings.
            self.check(self.end.is_some() || ring_for_ever > 0);
            return;
        }
        let is_connected = matches!(self.end, Some(Step::Connect(_)));
        let all_begun = self.begun.len() == self.moods.len();
        self.check(is_connected || all_begun || ring_for_ever > 1);
        // Two that ring for ever have both places. And whoever says nothing for more than 4 seconds
        // can lose the place each time, if there are others that need it.
        let has_time = |mood: &Mood| *mood != Mood::SilentAtFirst || self.moods.len() <= 2;
        let has_to_answer =
            |mood: &Mood| ring_for_ever < 2 && mood.answers_some_time() && has_time(mood);
        self.check(is_connected || !self.moods.iter().any(has_to_answer));
    }
}

/// When nobody waits for any of them any more.
fn given_up<'a>(going: impl Iterator<Item = &'a Going>) -> Duration {
    let each = going.map(|it| match it.replied {
        None => it.began + seconds(4),
        Some(_) => NEVER,
    });
    each.max().unwrap_or(Duration::ZERO)
}

/// All ways to put this many lines into the own office and two others, which are alike.
fn offices(lines: usize) -> Vec<Vec<OfficeId>> {
    let mut all = vec![Vec::new()];
    for _ in 0..lines {
        let mut longer = Vec::new();
        for before in &all {
            for office in [HOME, AWAY, FAR] {
                if office != FAR || before.contains(&AWAY) {
                    longer.push([&before[..], &[office]].concat());
                }
            }
        }
        all = longer;
    }
    all
}

/// What the combination with this number means for so many lines.
fn moods(number: usize, lines: usize) -> Vec<Mood> {
    let mut rest = number;
    let mut next = || {
        let mood = MOODS[rest % MOODS.len()];
        rest /= MOODS.len();
        mood
    };
    (0..lines).map(|_| next()).collect()
}

/// With one line or two, everything is tried with everything. With more, each combination of moods
/// has a few of the ways to place the lines, and each of those ways comes again with many others.
#[test]
fn every_line_in_every_mood() {
    for lines in 1..=4 {
        let offices = offices(lines);
        let every = match lines {
            1 | 2 => 1,
            3 => offices.len() / 2,
            _ => offices.len(),
        };
        for number in 0..MOODS.len().pow(lines as u32) {
            for (n, places) in offices.iter().enumerate() {
                if n % every != number % every {
                    continue;
                }
                for is_app in [false, true] {
                    // Four lines are 20,000 combinations, and the two callers take turns.
                    let is_turn = (number / offices.len()).is_multiple_of(2);
                    if lines < 4 || is_app == is_turn {
                        World::run(number, moods(number, lines), places, is_app);
                    }
                }
            }
        }
    }
}

#[test]
fn there_are_so_many_ways_to_place_lines() {
    let ways = [1, 2, 3, 4].map(|lines| offices(lines).len());
    assert_eq!(ways, [2, 5, 14, 41]);
}
