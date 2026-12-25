//! A call for help whose ends are there or not.

use super::{
    emergency::HELP,
    lines::{line, site_with_lines},
    *,
};

const LINE: LegId = line(1);
const HOUR: Duration = Duration::from_secs(3600);
/// After the ten minutes, both ends are asked once more, and until somebody has seen that they do
/// not reply, the call goes on. It takes at most this long.
const AT_LAST: Duration = Duration::from_secs(60);

/// How an end is for some time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Is {
    pub sends: Sends,
    /// What comes of a question.
    pub says: Presence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sends {
    Nothing,
    /// About sound, and no sound (RTCP).
    Reports,
    Sound,
}

pub const fn is(sends: Sends, says: Presence) -> Is {
    Is { sends, says }
}

const MUTE: Is = is(Sends::Nothing, Presence::Mute);
const GONE: Is = is(Sends::Nothing, Presence::Gone);
const SPEAKS: Is = is(Sends::Sound, Presence::Replied);

/// How far a call for help has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// One line rings, and nobody answers there.
    Rings,
    Talks,
    /// The same with a phone that wants our offer and has not replied to it. So sound does not know
    /// yet where it is.
    TalksToNobody,
    /// Something has broken in it, and the two talk on without it.
    HasBroken,
}

#[derive(Debug)]
struct End {
    leg: LegId,
    is: Is,
    /// Sound listens to it. Then this is when it does so the next time.
    listens_at: Option<Duration>,
    heard_at: Duration,
    is_quiet: bool,
    /// When it is known what comes of the question that is out.
    known_at: Option<Duration>,
}

impl End {
    fn replies(&self) -> bool {
        matches!(self.is.says, Presence::Replied | Presence::Outside)
    }

    fn is_heard(&self) -> bool {
        self.listens_at.is_some() && self.is.sends != Sends::Nothing
    }
}

/// One call, and what `crates/sip` and `crates/sound` say about its ends. The caller comes first.
/// After every step it is compared with what really was.
pub struct Ends {
    bench: Bench,
    ends: Vec<End>,
    /// When one of them was there for the last time.
    seen: Duration,
    /// When sound or a report came from one of them for the last time.
    heard: Duration,
    /// When one of them was there again after such a long time that the call could have been over.
    back: Option<Duration>,
    /// How often each end was asked.
    asked: BTreeMap<LegId, usize>,
    /// All since the last look at it.
    out: Vec<Output>,
}

impl Ends {
    pub fn new(stage: Stage) -> Self {
        let mut bench = Bench::new();
        bench.handle(Input::Site(Arc::new(site_with_lines(1))));
        let from = Caller::Device(device("101", 1));
        if stage == Stage::TalksToNobody {
            bench.call_without_offer(HELP);
        } else {
            bench.call_from(HELP, from, "000");
        }
        bench.ours(LINE, U0);
        bench.signal(rings(LINE));
        if stage != Stage::Rings {
            bench.takes(LINE);
            bench.signal(SignalEvent::Confirmed { leg: HELP });
        }
        if stage == Stage::HasBroken {
            bench.exchange.fuse = Some(0);
            bench.signal(rings(LINE));
            assert_eq!(bench.exchange.pairs.len(), 1);
        }
        let now = bench.now;
        let end = |leg, is_heard: bool| End {
            leg,
            is: SPEAKS,
            listens_at: is_heard.then_some(now + limits::EMERGENCY_QUIET_BEFORE_ASKING),
            heard_at: now,
            is_quiet: true,
            known_at: None,
        };
        let mut ends = vec![end(HELP, matches!(stage, Stage::Talks | Stage::HasBroken))];
        ends.extend((stage != Stage::Rings).then(|| end(LINE, true)));
        Self {
            bench,
            ends,
            seen: now,
            heard: now,
            back: None,
            asked: BTreeMap::new(),
            out: Vec::new(),
        }
    }

    pub fn count(&self) -> usize {
        self.ends.len()
    }

    /// From now on, this end is like this.
    pub fn becomes(&mut self, end: usize, is: Is) {
        self.ends[end].is = is;
    }

    fn all_become(&mut self, is: Is) {
        for end in &mut self.ends {
            end.is = is;
        }
    }

    pub fn is_over(&self) -> bool {
        self.bench.exchange.help.is_empty() && self.bench.exchange.pairs.is_empty()
    }

    /// So much time passes, or the call is over before that.
    pub fn pass(&mut self, time: Duration) {
        let until = self.bench.now + time;
        loop {
            self.step();
            if self.is_over() || self.bench.now == until {
                return;
            }
            let times = self
                .ends
                .iter()
                .flat_map(|end| [end.listens_at, end.known_at]);
            let next = times
                .chain([self.bench.exchange.next_due()])
                .flatten()
                .min();
            let next = next.unwrap();
            assert!(next > self.bench.now, "due again at once");
            self.bench.now = next.min(until);
        }
    }

    /// Does all that is due now.
    fn step(&mut self) {
        let now = self.bench.now;
        let heard = self.ends.iter_mut().filter(|end| end.is_heard());
        let mut news = Vec::new();
        for end in heard {
            end.heard_at = now;
            if end.is.sends == Sends::Sound && std::mem::take(&mut end.is_quiet) {
                news.push(SoundEvent::FirstSound { leg: end.leg });
            }
        }
        if self.ends.iter().any(End::is_heard) {
            self.sees();
            if self.heard + limits::LONGEST_CALL <= now {
                self.back = Some(now);
            }
            self.heard = now;
        }
        for event in news {
            self.hears(Input::Sound(event));
        }
        let out = self.bench.wait(0);
        self.out.extend(out);
        for leg in std::mem::take(&mut self.bench.asked) {
            *self.asked.entry(leg).or_default() += 1;
            let mut ends = self.ends.iter_mut();
            let end = ends.find(|end| end.leg == leg).expect("nobody is there");
            let known_at = match end.replies() {
                true => now,
                false => now + limits::EMERGENCY_REPLY_WITHIN,
            };
            end.known_at.get_or_insert(known_at);
        }
        for n in 0..self.ends.len() {
            let end = &mut self.ends[n];
            let leg = end.leg;
            if end.known_at.is_some_and(|at| at <= now) {
                end.known_at = None;
                let phone = end.is.says;
                if end.replies() {
                    self.sees();
                }
                self.hears(Input::Signal(SignalEvent::Asked { leg, phone }));
            }
            let end = &mut self.ends[n];
            if end.listens_at.is_some_and(|at| at <= now) {
                let patience = limits::EMERGENCY_QUIET_BEFORE_ASKING;
                let since = end.heard_at;
                let is_quiet = since + patience <= now;
                end.is_quiet |= is_quiet;
                end.listens_at = Some(if is_quiet { now } else { since } + patience);
                if is_quiet {
                    self.hears(Input::Sound(SoundEvent::Quiet { leg, since }));
                }
            }
        }
        self.compare();
    }

    fn hears(&mut self, input: Input) {
        let out = self.bench.handle(input);
        self.out.extend(out);
    }

    /// One of them is there.
    fn sees(&mut self) {
        let now = self.bench.now;
        if self.seen + limits::EMERGENCY_UNREACHABLE <= now {
            self.back = Some(now);
        }
        self.seen = now;
    }

    fn compare(&self) {
        let now = self.bench.now;
        let over = self.seen + limits::EMERGENCY_UNREACHABLE;
        let over = over.min(self.heard + limits::LONGEST_CALL);
        if self.is_over() {
            let was_over = self.back.is_some_and(|back| now <= back + AT_LAST);
            assert!(over <= now || was_over, "somebody was there");
        } else {
            assert!(now < over + AT_LAST, "nobody was there");
        }
    }
}

const TALK: [Stage; 3] = [Stage::Talks, Stage::TalksToNobody, Stage::HasBroken];
const ALL: [Stage; 4] = [
    Stage::Rings,
    Stage::Talks,
    Stage::TalksToNobody,
    Stage::HasBroken,
];

#[test]
fn one_dead_end_keeps_the_call() {
    for stage in TALK {
        for dead in [0, 1] {
            for is in [MUTE, GONE] {
                let mut ends = Ends::new(stage);
                ends.becomes(dead, is);
                ends.pass(HOUR);
                assert!(!ends.is_over(), "{stage:?}");
            }
        }
    }
}

#[test]
fn two_dead_ends_after_ten_minutes() {
    for stage in TALK {
        for (caller, line) in [(MUTE, MUTE), (GONE, MUTE), (MUTE, GONE), (GONE, GONE)] {
            let mut ends = Ends::new(stage);
            ends.pass(HOUR);
            ends.out.clear();
            ends.becomes(0, caller);
            ends.becomes(1, line);
            ends.pass(limits::EMERGENCY_UNREACHABLE);
            assert!(!ends.is_over(), "{stage:?}");
            assert_eq!(ends.out, []);
            ends.pass(AT_LAST);
            let why = Cause::Broken;
            let expected = [end(HELP, why), close(HELP), end(LINE, why), close(LINE)];
            assert_eq!(ends.out, expected, "{stage:?}");
            assert!(ends.bench.is_empty());
        }
    }
}

/// Whichever end it is, and whatever it sends.
#[test]
fn whoever_comes_back_after_nine_minutes_has_ten_more() {
    let nine = Duration::from_secs(9 * 60);
    let alive = [
        is(Sends::Sound, Presence::Mute),
        is(Sends::Reports, Presence::Gone),
        is(Sends::Nothing, Presence::Replied),
        is(Sends::Nothing, Presence::Outside),
    ];
    for stage in ALL {
        for is in alive {
            for n in 0..Ends::new(stage).count() {
                let mut ends = Ends::new(stage);
                // Nothing comes from there yet.
                if ends.ends[n].listens_at.is_none() && !matches!(is.sends, Sends::Nothing) {
                    continue;
                }
                ends.all_become(MUTE);
                for _ in 0..3 {
                    ends.pass(nine);
                    ends.becomes(n, is);
                    ends.pass(limits::EMERGENCY_ASKED_EVERY + CHECK_EVERY);
                    ends.becomes(n, MUTE);
                }
                ends.pass(nine);
                assert!(!ends.is_over(), "{stage:?} {is:?}");
                ends.pass(limits::EMERGENCY_UNREACHABLE);
                assert!(ends.is_over());
            }
        }
    }
}

/// Somebody hides, and has muted the phone, so that it sends nothing. They still hear.
#[test]
fn whoever_cannot_speak_stays() {
    for stage in ALL {
        for says in [Presence::Replied, Presence::Outside] {
            let mut ends = Ends::new(stage);
            ends.all_become(GONE);
            ends.becomes(0, is(Sends::Nothing, says));
            ends.pass(HOUR);
            assert!(!ends.is_over(), "{stage:?}");
        }
    }
}

/// A machine of the provider can say so for ever, and know nothing of the call.
#[test]
fn a_line_that_does_not_know_the_call_and_sends_sound_stays() {
    for sends in [Sends::Sound, Sends::Reports] {
        for stage in TALK {
            let mut ends = Ends::new(stage);
            ends.becomes(0, MUTE);
            ends.becomes(1, is(sends, Presence::Gone));
            ends.pass(HOUR);
            assert!(!ends.is_over(), "{stage:?}");
        }
    }
}

/// The ten minutes are over, and it is not known yet whether anybody replies.
#[test]
fn whoever_speaks_again_while_the_last_question_is_out_stays() {
    for stage in [Stage::Talks, Stage::HasBroken] {
        for n in [0, 1] {
            let mut ends = Ends::new(stage);
            ends.all_become(MUTE);
            ends.pass(limits::EMERGENCY_UNREACHABLE + Duration::from_secs(2));
            ends.becomes(n, is(Sends::Sound, Presence::Mute));
            ends.pass(HOUR);
            assert!(!ends.is_over(), "{stage:?}");
        }
    }
}

/// Sound says nothing when reports come again after a long silence, only when sound does. What it
/// has said before that is too old to count.
#[test]
fn an_end_that_has_been_away_and_sends_reports_again_is_there() {
    for stage in [Stage::Talks, Stage::HasBroken] {
        for away in [0, 1] {
            let mut ends = Ends::new(stage);
            ends.becomes(away, MUTE);
            ends.pass(2 * limits::EMERGENCY_UNREACHABLE);
            ends.becomes(away, is(Sends::Reports, Presence::Mute));
            ends.pass(AT_LAST);
            ends.becomes(1 - away, MUTE);
            ends.pass(HOUR);
            assert!(!ends.is_over(), "{stage:?}");
        }
    }
}

/// So the line is free for others once the phone has lost its power, and a phone that is there
/// hears it ring for as long as it wants.
#[test]
fn whoever_calls_is_asked_while_a_line_rings() {
    let mut ends = Ends::new(Stage::Rings);
    ends.becomes(0, is(Sends::Nothing, Presence::Replied));
    ends.pass(HOUR);
    assert!(!ends.is_over());
    assert_eq!(ends.asked, BTreeMap::from([(HELP, 120)]));

    ends.becomes(0, MUTE);
    ends.pass(limits::EMERGENCY_UNREACHABLE);
    assert!(!ends.is_over());
    assert_eq!(ends.out, []);
    ends.pass(AT_LAST);
    let why = Cause::NoTrunk;
    let expected = [end(HELP, why), close(HELP), end(LINE, why), close(LINE)];
    assert_eq!(ends.out, expected);
    assert!(ends.bench.is_empty());
}

/// A machine can say for ever that it is there, and a phone that has started again says so too.
#[test]
fn replies_alone_keep_a_call_for_four_hours() {
    let replies = [Presence::Replied, Presence::Outside].map(|says| is(Sends::Nothing, says));
    let minute = Duration::from_secs(60);
    for stage in ALL {
        for there in replies {
            for n in 0..Ends::new(stage).count() {
                for other in [GONE, MUTE, there] {
                    let mut ends = Ends::new(stage);
                    ends.all_become(other);
                    ends.becomes(n, there);
                    ends.pass(limits::LONGEST_CALL - minute);
                    assert!(!ends.is_over(), "{stage:?} {there:?} {other:?}");
                    ends.pass(minute + AT_LAST);
                    assert!(ends.is_over(), "{stage:?} {there:?} {other:?}");
                    assert!(ends.bench.is_empty());
                }
            }
        }
    }
}

/// Somebody who cannot speak, with a phone that sends nothing as long as it is mute.
#[test]
fn one_report_an_hour_from_either_end_keeps_the_call() {
    for stage in [Stage::Talks, Stage::HasBroken] {
        for n in [0, 1] {
            let mut ends = Ends::new(stage);
            for _ in 0..24 {
                ends.all_become(is(Sends::Nothing, Presence::Replied));
                ends.pass(HOUR);
                ends.becomes(n, is(Sends::Reports, Presence::Replied));
                ends.pass(Duration::from_secs(1));
            }
            assert!(!ends.is_over(), "{stage:?}");
        }
    }
}

/// Nobody can try out what a line makes of a question in a call to 000. So it gets none as long as
/// it is heard.
#[test]
fn only_an_end_from_which_nothing_comes_is_asked() {
    for stage in [Stage::Talks, Stage::HasBroken] {
        for sends in [Sends::Sound, Sends::Reports] {
            let mut ends = Ends::new(stage);
            ends.all_become(is(sends, Presence::Replied));
            ends.pass(HOUR);
            assert_eq!(ends.asked, BTreeMap::new(), "{stage:?} {sends:?}");
            for (n, leg) in [(0, HELP), (1, LINE)] {
                ends.asked.clear();
                ends.becomes(n, is(Sends::Nothing, Presence::Replied));
                ends.pass(HOUR);
                let asked = ends.asked.remove(&leg).unwrap();
                assert!((119..=120).contains(&asked), "{stage:?} {sends:?}: {asked}");
                assert_eq!(ends.asked, BTreeMap::new());
                ends.becomes(n, is(sends, Presence::Replied));
                ends.pass(Duration::from_secs(60));
            }
        }
    }
    // Sound does not know yet where this phone is, so it cannot say whether anything comes.
    let mut ends = Ends::new(Stage::TalksToNobody);
    ends.pass(HOUR);
    assert_eq!(ends.asked, BTreeMap::from([(HELP, 120)]));
}

#[test]
fn silent_ends_are_asked_every_thirty_seconds() {
    let mut bench = Bench::one_tried(1);
    let ask = |bench: &mut Bench, seconds| {
        assert_eq!(bench.wait(seconds), []);
        std::mem::take(&mut bench.asked)
    };
    let quiet = |bench: &mut Bench| {
        for leg in [HELP, LINE] {
            let since = bench.now - limits::EMERGENCY_QUIET_BEFORE_ASKING;
            assert_eq!(bench.sound(SoundEvent::Quiet { leg, since }), []);
        }
    };
    bench.signal(rings(LINE));
    assert_eq!(ask(&mut bench, 29), []);
    assert_eq!(ask(&mut bench, 1), [HELP]);
    assert_eq!(ask(&mut bench, 20), []);
    bench.takes(LINE);
    // Sound has not said yet that nothing comes.
    assert_eq!(ask(&mut bench, 10), []);
    assert_eq!(ask(&mut bench, 20), []);
    for _ in 0..100 {
        quiet(&mut bench);
        assert_eq!(ask(&mut bench, 9), []);
        assert_eq!(ask(&mut bench, 1), [HELP, LINE]);
        assert_eq!(ask(&mut bench, 20), []);
    }
    // Once is enough if we were late.
    bench.now += HOUR;
    quiet(&mut bench);
    assert_eq!(ask(&mut bench, 0), [HELP, LINE]);
    bench.ends_with(LINE);
}

/// Whoever only hears the sentence is gone after two minutes in any case.
#[test]
fn nobody_is_asked_as_long_as_no_line_is_tried() {
    let mut bench = Bench::new();
    bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
    bench.ours(HELP, T0);
    bench.ready(HELP);
    bench.wait(100);
    bench.handle(Input::Site(Arc::new(site_with_lines(1))));
    bench.ours(LINE, U0);
    bench.signal(rings(LINE));
    bench.wait(29);
    assert_eq!(bench.asked, []);
    let since = bench.now - limits::EMERGENCY_QUIET_BEFORE_ASKING;
    bench.sound(SoundEvent::Quiet { leg: HELP, since });
    bench.wait(1);
    assert_eq!(bench.asked, [HELP]);
}

/// Only the end itself can have sent any of these.
#[test]
fn whatever_an_end_sends_says_that_it_is_there() {
    let id = OfferId { n: 1, ..T0 };
    let to = Dialled::parse("102").unwrap();
    for leg in [HELP, LINE] {
        for event in [
            SignalEvent::Offered { leg, id, sdp: None },
            SignalEvent::Accepted {
                leg,
                id: OfferId { n: 7, ..U0 },
                sdp: sdp("new"),
            },
            SignalEvent::Transfer {
                leg,
                to: to.clone(),
                joining: None,
            },
        ] {
            for stage in [Stage::Talks, Stage::HasBroken] {
                let mut ends = Ends::new(stage);
                ends.all_become(MUTE);
                ends.pass(limits::EMERGENCY_UNREACHABLE);
                ends.sees();
                ends.hears(Input::Signal(event.clone()));
                ends.pass(limits::EMERGENCY_UNREACHABLE);
                assert!(!ends.is_over(), "{stage:?} {event:?}");
                ends.pass(AT_LAST);
                assert!(ends.is_over());
            }
        }
    }
}

/// Otherwise nobody would find out why it ended.
#[test]
fn the_log_says_that_nobody_could_be_reached() {
    for stage in [Stage::Rings, Stage::Talks, Stage::HasBroken] {
        let lines = log_of(|| {
            let mut ends = Ends::new(stage);
            ends.all_become(MUTE);
            ends.pass(HOUR);
            assert!(ends.is_over());
        });
        let lines = lines.iter();
        let mut lines = lines.filter(|line| line.contains("nobody in it could be reached"));
        let line = lines.next().unwrap();
        assert!(line.contains(&record_of(HELP).to_string()), "{line}");
        assert!(!line.contains(device("101", 1).as_str()), "{line}");
        assert_eq!(lines.next(), None);
    }
}
