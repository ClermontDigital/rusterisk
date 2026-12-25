//! Calls for help at a site that has lines, where everything happens that can, in any order.
//!
//! `Story` knows only what has gone in and out about one of them. After every step it is compared
//! with what the exchange has.

use link::Tried;
use types::ToSend;

use super::{
    super::{
        emergency::urgent,
        lines::{main_number, site_with_lines},
    },
    *,
};

/// How many calls each line can have, and whether it is set up for calls for help.
type Lines = [(u16, bool)];

#[derive(Debug, Clone)]
enum Act {
    Dial {
        who: Index,
        can: Option<&'static str>,
    },
    /// The provider has heard of the call on this line.
    Arrives {
        leg: Index,
    },
    /// Someone does something with a phone, or at the other end of a line.
    Touch {
        leg: Index,
        does: Does,
    },
    SoundFails {
        leg: Index,
    },
    /// All lines, without the first one, or none.
    Site {
        n: Index,
    },
    /// The first message of one queue gets to where it goes.
    GoesOn {
        queue: Index,
    },
    Settle,
    Wait {
        milliseconds: u64,
    },
    /// A step breaks when so much more has been done.
    Break {
        after: u32,
    },
}

fn act() -> impl Strategy<Value = Act> {
    let index = any::<Index>;
    prop_oneof![
        3 => (index(), prop::option::weighted(0.8, can())).prop_map(|(who, can)| {
            Act::Dial { who, can }
        }),
        4 => index().prop_map(|leg| Act::Arrives { leg }),
        25 => (index(), does()).prop_map(|(leg, does)| Act::Touch { leg, does }),
        1 => index().prop_map(|leg| Act::SoundFails { leg }),
        1 => index().prop_map(|n| Act::Site { n }),
        30 => index().prop_map(|queue| Act::GoesOn { queue }),
        12 => Just(Act::Settle),
        8 => (0..3000_u64).prop_map(|milliseconds| Act::Wait { milliseconds }),
        2 => (0..40_000_u64).prop_map(|milliseconds| Act::Wait { milliseconds }),
        1 => (0..60_u32).prop_map(|after| Act::Break { after }),
    ]
}

/// A call for help, as it looks from outside.
#[derive(Debug, Default)]
struct Story {
    began: Duration,
    /// When a line was tried for the first time.
    tried: Option<Duration>,
    is_up: bool,
    in_signalling: bool,
    has_offered: bool,
    /// What sound has made for the caller.
    made: Option<Sdp>,
    is_told: bool,
    hears: Hears,
    /// When a line has rung for the last time.
    rang: Duration,
    lines: BTreeMap<LegId, OnLine>,
    joined: Option<LegId>,
    /// The line that the caller hears although nobody has answered there.
    heard: Option<LegId>,
    /// The phone has got what it needs to hear something before our answer.
    has_early: bool,
    /// The line that it heard has gone, and nothing has come in its place yet.
    is_left: bool,
    /// Lines that have been called.
    called: BTreeSet<TrunkId>,
    /// The line on which somebody has answered.
    answered: Option<TrunkId>,
    entries: Vec<(Option<TrunkId>, bool)>,
}

#[derive(Debug, Default)]
struct OnLine {
    trunk: Option<TrunkId>,
    in_signalling: bool,
    made: Option<Sdp>,
    rings: bool,
    has_answered: bool,
    is_usable: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Hears {
    #[default]
    Nothing,
    Ringing,
    Sentence,
}

/// What a story was before a step.
struct Before {
    joined: Option<LegId>,
    has_offered: bool,
    /// Lines that ring, and on which nobody has answered.
    ringing: Vec<LegId>,
}

impl Story {
    fn before(&self) -> Before {
        let ringing = self.lines.iter();
        let ringing = ringing.filter(|(_, line)| line.rings && !line.has_answered);
        Before {
            joined: self.joined,
            has_offered: self.has_offered,
            ringing: ringing.map(|(leg, _)| *leg).collect(),
        }
    }
}

struct Storm {
    bench: Bench,
    sites: [Arc<Site>; 3],
    sip: Sip,
    sound: Sound,
    to_sip: Lanes<SignalOrder>,
    to_sound: Lanes<SoundOrder>,
    last: u64,
    /// By the leg of the caller.
    stories: BTreeMap<LegId, Story>,
    /// Legs of lines that have been opened, and nobody knows for whom.
    new: BTreeSet<LegId>,
    written: BTreeSet<RecordId>,
    more: usize,
    more_connected: usize,
    /// An entry had to wait, so others can be missing.
    has_waited: bool,
}

impl Storm {
    fn new(lines: &Lines, most_legs: usize, has_sentence: bool) -> Self {
        let mut all = site_with_lines(lines.len().try_into().unwrap());
        for (n, (trunk, (calls, _))) in (0..).zip(all.trunks.iter_mut().zip(lines)) {
            trunk.calls = *calls;
            trunk.office = OfficeId(n % 2 + 1);
        }
        let mut is_set_up = lines.iter().map(|(_, is_set_up)| *is_set_up);
        all.emergency.retain(|_| is_set_up.next().unwrap());
        let mut fewer = all.clone();
        fewer.trunks.remove(0);
        fewer.emergency.retain(|route| route.trunk != TrunkId(1));
        let mut none = all.clone();
        none.trunks.clear();
        none.emergency.clear();
        let mut storm = Self {
            bench: Bench::new(),
            sites: [all, fewer, none].map(Arc::new),
            sip: Sip::default(),
            sound: Sound::default(),
            to_sip: Lanes::default(),
            to_sound: Lanes::default(),
            last: 0,
            stories: BTreeMap::new(),
            new: BTreeSet::new(),
            written: BTreeSet::new(),
            more: 0,
            more_connected: 0,
            has_waited: false,
        };
        storm.bench.exchange.has_sentence = has_sentence;
        storm.bench.exchange.most_legs = most_legs;
        storm.site(0);
        storm
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Dial { who, can } => self.dial(anyone(who), can),
            Act::Arrives { leg } => {
                if let Some(leg) = self.one_of_sip(leg) {
                    self.sip.has_arrived(leg);
                }
            }
            Act::Touch { leg, does } => {
                if let Some(leg) = self.one_of_sip(leg) {
                    self.sip.touch(leg, does);
                }
            }
            Act::SoundFails { leg } => {
                let legs: Vec<_> = self.sound.legs.keys().copied().collect();
                if !legs.is_empty() {
                    self.sound.fails(*leg.get(&legs));
                }
            }
            Act::Site { n } => self.site(n.index(self.sites.len())),
            Act::GoesOn { queue } => {
                self.goes_on(queue.index(4));
            }
            Act::Settle => self.settle(),
            Act::Wait { milliseconds } => self.wait(Duration::from_millis(milliseconds)),
            Act::Break { after } => self.bench.exchange.fuse = Some(after),
        }
    }

    fn one_of_sip(&self, leg: Index) -> Option<LegId> {
        let legs: Vec<_> = self.sip.legs.keys().copied().collect();
        (!legs.is_empty()).then(|| *leg.get(&legs))
    }

    /// Somebody dials 000, unless so many do already that there is no place. No line does that.
    fn dial(&mut self, from: Caller, can: Option<&str>) {
        let callers = self.sip.legs.keys();
        let callers = callers.filter(|leg| leg.maker == Maker::Signalling);
        if matches!(from, Caller::Trunk(_)) || callers.count() >= MOST_IN_NEED {
            return;
        }
        self.last += 1;
        let dialled = Dialled::parse("000").unwrap();
        self.sip.call(urgent(self.last), from, dialled, can);
    }

    fn site(&mut self, n: usize) {
        let site = self.sites[n].clone();
        self.step(Input::Site(site));
    }

    fn wait(&mut self, time: Duration) {
        self.bench.now += time;
        self.step(Input::Due);
        let next = self.bench.exchange.next_due();
        assert!(next.is_none_or(|next| next > self.bench.now), "due again");
    }

    fn settle(&mut self) {
        while (0..4).any(|queue| self.goes_on(queue)) {}
    }

    /// Says whether there was anything in the queue.
    fn goes_on(&mut self, queue: usize) -> bool {
        let lane = index(Lane::Emergency);
        match queue {
            0 => {
                let event = self.sip.says[lane].pop_front();
                event.map(|event| self.step(Input::Signal(event))).is_some()
            }
            1 => {
                let event = self.sound.says[lane].pop_front();
                event.map(|event| self.step(Input::Sound(event))).is_some()
            }
            2 => {
                let order = self.to_sip[lane].pop_front();
                order.map(|order| self.sip.does(order)).is_some()
            }
            _ => {
                let order = self.to_sound[lane].pop_front();
                order.map(|order| self.sound.does(order)).is_some()
            }
        }
    }

    /// Hands one thing to the exchange, and checks what it does and what it has afterwards.
    fn step(&mut self, input: Input) {
        let is_armed = self.bench.exchange.fuse.is_some();
        let caught = self.bench.exchange.caught();
        let is_known = self.hears(&input);
        for story in self.stories.values_mut() {
            if story.lines.values().any(|line| line.rings) {
                story.rang = self.bench.now;
            }
        }
        let up = self.stories.iter().filter(|(_, story)| story.is_up);
        let before: Vec<_> = up.map(|(leg, story)| (*leg, story.before())).collect();
        let out = self.bench.handle(input.clone());
        let has_broken = is_armed && self.bench.exchange.fuse.is_none();
        let caught = self.bench.exchange.caught() - caught;
        assert_eq!(caught, u64::from(has_broken), "{input:?}");
        assert!(is_known || out.is_empty(), "{input:?} leads to {out:?}");
        for leg in mem::take(&mut self.bench.asked) {
            let is_caller = self.stories.get(&leg).is_some_and(|story| story.is_up);
            let is_other = self.stories.values().any(|story| story.joined == Some(leg));
            assert!(is_caller || is_other, "{leg:?} is asked");
            assert!(self.is_in_signalling(leg));
            self.to_sip[index(leg.lane)].push_back(SignalOrder::Ask { leg });
        }
        for output in &out {
            self.follow(output);
        }
        for (leg, before) in before {
            if !self.stories[&leg].is_up {
                assert!(
                    has_broken || may_end(leg, &before, &input),
                    "{input:?} ends {:?}",
                    self.stories[&leg]
                );
            }
        }
        self.has_waited |= self.bench.exchange.crowd.next_due().is_some();
        self.compare();
        for output in out {
            match output {
                Output::Signal(order) => {
                    if let SignalOrder::Check { lane, .. } = order {
                        self.sip.is_checked(lane);
                    }
                    self.to_sip[index(order.lane())].push_back(order);
                }
                Output::Sound(order) => self.to_sound[index(order.lane())].push_back(order),
                Output::Journal(..) | Output::Tell(_) => {}
                Output::Message(order) => panic!("nobody keeps messages: {order:?}"),
            }
        }
        // The checks of the other lane are of no interest here.
        for order in mem::take(&mut self.to_sip[index(Lane::Ordinary)]) {
            self.sip.does(order);
        }
        for order in mem::take(&mut self.to_sound[index(Lane::Ordinary)]) {
            self.sound.does(order);
        }
    }

    /// Writes down what comes in. `false`: it is about a leg that is gone, and nothing may follow.
    fn hears(&mut self, input: &Input) -> bool {
        let now = self.bench.now;
        let leg = match input {
            Input::Signal(SignalEvent::Called { leg, sdp, .. }) => {
                let new = Story {
                    began: now,
                    in_signalling: true,
                    has_offered: sdp.is_some(),
                    ..Story::default()
                };
                assert!(self.stories.insert(*leg, new).is_none());
                return true;
            }
            Input::Signal(event) => event.leg(),
            Input::Sound(event) => event.leg(),
            _ => None,
        };
        let Some(leg) = leg else {
            return true;
        };
        let ends = matches!(
            input,
            Input::Signal(SignalEvent::Gone { .. } | SignalEvent::Refused { .. })
        );
        if let Some(story) = self.stories.get_mut(&leg) {
            story.in_signalling &= !ends;
            if let Input::Sound(SoundEvent::Ours { id: T0, sdp, .. }) = input {
                story.made = Some(sdp.clone());
            }
            return story.is_up;
        }
        let Some((_, line)) = self.line(leg) else {
            return false;
        };
        line.in_signalling &= !ends;
        match input {
            Input::Signal(SignalEvent::Rings { .. }) => line.rings = true,
            Input::Signal(SignalEvent::Answered { .. }) => {
                line.rings = true;
                line.has_answered = true;
            }
            Input::Sound(SoundEvent::Ours { id: U0, sdp, .. }) => line.made = Some(sdp.clone()),
            Input::Sound(SoundEvent::Agreed { id: U0, .. }) => line.is_usable = true,
            _ => {}
        }
        true
    }

    /// The line with this leg, and who has it.
    fn line(&mut self, leg: LegId) -> Option<(LegId, &mut OnLine)> {
        let mut stories = self.stories.iter_mut();
        stories.find_map(|(caller, story)| Some((*caller, story.lines.get_mut(&leg)?)))
    }

    fn story(&mut self, caller: LegId) -> &mut Story {
        let story = self.stories.get_mut(&caller).unwrap();
        assert!(story.is_up, "{caller:?} is over");
        story
    }

    fn is_in_signalling(&mut self, leg: LegId) -> bool {
        match self.stories.get(&leg) {
            Some(story) => story.in_signalling,
            None => self.line(leg).unwrap().1.in_signalling,
        }
    }

    fn follow(&mut self, output: &Output) {
        match output {
            Output::Signal(order) => self.follow_signal(order),
            Output::Sound(order) => self.follow_sound(order),
            Output::Journal(Store::Emergency, entry) => self.follow_entry(entry),
            other => panic!("{other:?}"),
        }
    }

    fn follow_signal(&mut self, order: &SignalOrder) {
        match order {
            SignalOrder::Call {
                leg,
                record,
                to: Destination::Trunk { trunk, number },
                shown,
                sdp,
                ..
            } => {
                let (caller, line) = self.line(*leg).unwrap();
                assert!(!line.in_signalling && line.trunk.is_none());
                assert_eq!(line.made.as_ref(), Some(sdp));
                line.in_signalling = true;
                line.trunk = Some(*trunk);
                assert_eq!(*record, record_of(caller));
                assert!(matches!(number, ToSend::Emergency(_)));
                let expected = Shown {
                    number: Some(main_number(trunk.0).as_str().into()),
                    name: None,
                };
                assert_eq!(*shown, expected);
                let story = self.story(caller);
                story.called.insert(*trunk);
                let there = story.lines.values().filter(|it| it.trunk == Some(*trunk));
                assert_eq!(there.count(), 1, "two calls on one line");
            }
            SignalOrder::End { leg, .. } => {
                assert!(self.is_in_signalling(*leg), "{leg:?} has ended before");
                match self.stories.get_mut(leg) {
                    Some(story) => story.in_signalling = false,
                    None => self.line(*leg).unwrap().1.in_signalling = false,
                }
            }
            SignalOrder::Progress { leg, early: None } => {
                let story = self.story(*leg);
                assert!(!story.is_told && !story.has_early);
                story.hears = Hears::Ringing;
            }
            SignalOrder::Progress { leg, early } => {
                let story = self.story(*leg);
                assert!(!story.is_told && story.heard.is_some());
                assert_eq!(story.made, *early);
                story.has_early = true;
            }
            SignalOrder::Answer { leg, sdp, .. } => {
                let story = self.story(*leg);
                assert!(!story.is_told);
                assert_eq!(story.made.as_ref(), Some(sdp));
                story.is_told = true;
            }
            SignalOrder::Check { lane, legs } => {
                let known = legs.iter().filter(|leg| self.is_in_signalling(**leg));
                assert_eq!(known.count(), legs.len());
                assert!(*lane == Lane::Emergency || legs.is_empty());
            }
            SignalOrder::LetThrough { .. } => {}
            order => {
                let leg = order.leg().unwrap();
                assert!(self.is_in_signalling(leg), "{order:?}");
            }
        }
    }

    fn follow_sound(&mut self, order: &SoundOrder) {
        match order {
            SoundOrder::Open { leg, kind, .. } => match (leg.maker, kind) {
                (Maker::Signalling, _) => {
                    let story = self.stories.get_mut(leg).unwrap();
                    assert!(!story.is_up);
                    story.is_up = true;
                }
                (
                    Maker::Exchange,
                    SoundKind::Trunk {
                        emergency: true, ..
                    },
                ) => assert!(self.new.insert(*leg)),
                other => panic!("{other:?}"),
            },
            SoundOrder::MakeOffer {
                leg,
                like: Some(caller),
                ..
            } if self.new.remove(leg) => {
                let now = self.bench.now;
                let story = self.story(*caller);
                assert_eq!(story.joined, None);
                story.tried.get_or_insert(now);
                story.lines.insert(*leg, OnLine::default());
            }
            SoundOrder::Close { leg } => {
                if let Some(story) = self.stories.get_mut(leg) {
                    assert!(story.is_up && !story.in_signalling);
                    story.is_up = false;
                } else {
                    let (caller, line) = self.line(*leg).unwrap();
                    assert!(!line.in_signalling);
                    let story = self.stories.get_mut(&caller).unwrap();
                    story.lines.remove(leg);
                    // A phone that got nothing from us goes on with the tone that it makes itself.
                    if story.heard == Some(*leg) {
                        story.is_left = story.is_told || story.has_early;
                        story.heard = None;
                    }
                }
            }
            SoundOrder::Join { a, b } => {
                let story = self.story(*a);
                assert_eq!(story.joined, None);
                let line = &story.lines[b];
                assert!(line.rings && line.is_usable && line.in_signalling);
                story.is_left = false;
                if line.has_answered {
                    story.answered = line.trunk;
                    (story.joined, story.heard) = (Some(*b), None);
                } else {
                    assert!(story.heard.is_none() && story.hears == Hears::Ringing);
                    story.heard = Some(*b);
                }
            }
            SoundOrder::Play {
                leg,
                clips,
                repeat: true,
            } => {
                let story = self.story(*leg);
                assert_eq!((story.joined, story.heard), (None, None));
                story.is_left = false;
                story.hears = match clips[..] {
                    [Clip::NoEmergency] => Hears::Sentence,
                    [Clip::Ringing] => {
                        assert!(story.is_told || story.has_early);
                        Hears::Ringing
                    }
                    _ => panic!("{clips:?}"),
                };
            }
            SoundOrder::Silence { leg } => self.story(*leg).hears = Hears::Nothing,
            SoundOrder::Check { .. } => {}
            order => {
                let leg = order.leg().unwrap();
                let is_up = self.stories.get(&leg).is_some_and(|story| story.is_up);
                assert!(is_up || self.line(leg).is_some(), "{order:?}");
            }
        }
    }

    fn follow_entry(&mut self, entry: &Entry) {
        let Entry::Emergency {
            record,
            tried,
            connected,
            more,
            more_connected,
            ..
        } = entry
        else {
            panic!("{entry:?}");
        };
        let mut stories = self.stories.iter_mut();
        let story = stories.find(|(caller, _)| record_of(**caller) == *record);
        let story = story.unwrap().1;
        let trunk = tried.as_ref().map(|Tried { trunk, shown }| {
            assert_eq!(*shown, main_number(trunk.0));
            *trunk
        });
        let new = (trunk, *connected);
        assert!(!story.entries.contains(&new), "{new:?} twice");
        assert!(trunk.is_none_or(|trunk| story.called.contains(&trunk)));
        assert!(!connected || trunk == story.answered);
        story.entries.push(new);
        self.written.insert(*record);
        self.more += usize::try_from(*more).unwrap();
        self.more_connected += usize::try_from(*more_connected).unwrap();
    }

    /// What the exchange has is what the stories say, and nobody waits in silence.
    fn compare(&self) {
        let now = self.bench.now;
        let exchange = &self.bench.exchange;
        assert!(self.new.is_empty());
        assert!(exchange.calls.is_empty());
        assert!(exchange.legs.len() <= exchange.most_legs);
        let mut legs = BTreeMap::new();
        for (caller, story) in &self.stories {
            if !story.is_up {
                assert!(story.lines.is_empty() && !story.in_signalling);
                continue;
            }
            legs.insert(*caller, story.in_signalling);
            let lines = story.lines.iter();
            legs.extend(lines.map(|(leg, line)| (*leg, line.in_signalling)));
            if let Some(line) = story.joined {
                assert!(story.is_told);
                assert!(story.lines.keys().eq([&line]), "{story:?}");
                continue;
            }
            assert!(story.lines.len() <= limits::LINES_AT_ONCE);
            assert!(!story.is_left, "{story:?}");
            let rings = story.lines.values().any(|line| line.rings);
            let until = match story.hears {
                Hears::Sentence => {
                    assert!(!rings, "{story:?}");
                    continue;
                }
                Hears::Ringing if rings => continue,
                Hears::Ringing => story.rang + limits::SENTENCE_AFTER,
                Hears::Nothing => {
                    assert!(!rings, "{story:?}");
                    // Whoever has dialled so often waits until a line is tried.
                    let tried = story.tried.map(|at| at + limits::SENTENCE_AFTER);
                    tried.unwrap_or(story.began + limits::HUNG_UP_WAIT)
                }
            };
            assert!(until > now, "{story:?}");
            assert!(exchange.next_due().is_some_and(|due| due <= until));
        }
        let known = exchange.legs.iter();
        let known: BTreeMap<_, _> = known
            .map(|(leg, known)| (*leg, known.leg.in_signalling))
            .collect();
        assert_eq!(known, legs);
        for (leg, known) in &exchange.legs {
            let help = exchange.help.get(&known.call);
            assert_eq!(help.is_none(), exchange.pairs.contains_key(&known.call));
            assert_eq!(known.line.is_some(), leg.maker == Maker::Exchange);
            if let Some(help) = help.filter(|help| !help.listener.has_place) {
                assert_eq!(help.caller().leg.id, *leg, "it has a line and no place");
            }
        }
    }

    /// Those that are called on a line.
    fn called(&self) -> Vec<LegId> {
        let legs = self.sip.legs.iter();
        let legs = legs.filter(|(_, leg)| leg.state == State::IsCalled);
        legs.map(|(leg, _)| *leg).collect()
    }

    /// Every line answers whenever it is called, and every phone says yes. `false`: nobody was asked
    /// for anything.
    fn all_say_yes(&mut self) -> bool {
        self.settle();
        let called = self.called();
        let mut was_asked = !called.is_empty();
        for leg in called {
            self.sip.touch(leg, Does::Answer { can: Some("80") });
        }
        let legs: Vec<_> = self.sip.legs.keys().copied().collect();
        for leg in legs {
            let (can, all) = ("80", true);
            was_asked |= self.sip.reply(leg, Reply::Yes { can, all });
        }
        self.settle();
        was_asked
    }

    /// Nobody has a call that is still open. Whoever talks goes on.
    fn calm(&mut self) {
        for _ in 0..200 {
            let was_asked = self.all_say_yes();
            let mut legs = self.bench.exchange.legs.values();
            let is_calm = legs.all(|leg| leg.asks.is_none() && leg.opens.is_none());
            let mut help = self.bench.exchange.help.values();
            if !was_asked && is_calm && help.all(Help::is_joined) {
                return;
            }
            self.wait(Duration::from_secs(4));
        }
        panic!("they never come to rest: {:?}", self.stories);
    }

    /// Whatever has happened before, those that talk can agree on something new, and hear each other
    /// then.
    fn harmony(&mut self) {
        self.calm();
        let pairs = |storm: &Self| -> Vec<_> {
            let help = storm.bench.exchange.help.values();
            help.map(|help| {
                let legs: Vec<_> = help.parties().map(|party| party.leg.id).collect();
                <[_; 2]>::try_from(legs).unwrap()
            })
            .collect()
        };
        for [caller, line] in pairs(self) {
            let leg = if self.last.is_multiple_of(2) {
                caller
            } else {
                line
            };
            self.sip.offer(leg, Some("80"), false);
        }
        self.calm();
        for [caller, line] in pairs(self) {
            assert_eq!(self.sound.legs[&caller].joined, Some(line));
            assert_eq!(self.sound.legs[&line].joined, Some(caller));
            let [one, other] = [caller, line].map(|leg| {
                let agreed = self.sound.legs[&leg].agreed();
                speaks(&agreed.unwrap())
            });
            assert_eq!(one, other);
        }
    }

    fn all_hang_up(&mut self) {
        while !self.sip.legs.is_empty() {
            let legs: Vec<_> = self.sip.legs.keys().copied().collect();
            for leg in legs {
                self.sip.touch(leg, Does::End(Gone::HungUp));
            }
            self.settle();
        }
        assert!(self.bench.is_empty());
        assert!(self.sound.legs.is_empty(), "{:?}", self.sound.legs);
    }

    /// Whatever has happened before, whoever calls now gets through at once, or after a moment if
    /// they have dialled so often.
    fn next_one_gets_through(&mut self) {
        self.site(0);
        self.dial(Caller::Device(device("101", 1)), Some("80"));
        self.settle();
        if self.stories[&urgent(self.last)].tried.is_none() {
            self.wait(limits::HUNG_UP_WAIT);
        }
        self.all_say_yes();
        let story = &self.stories[&urgent(self.last)];
        assert!(story.joined.is_some(), "{story:?}");
    }

    /// Each call has an entry of its own, or is counted in one, and so is each that was answered.
    fn check_record(&mut self) {
        // What has waited to be written is written by now.
        for _ in 0..2 {
            self.wait(limits::RECORD_SELDOM);
        }
        assert_eq!(self.bench.exchange.crowd.next_due(), None);
        assert_eq!(self.written.len() + self.more, self.stories.len());
        let stories = self.stories.values();
        let answered = stories.clone().filter(|story| story.answered.is_some());
        let entries = stories.clone().flat_map(|story| &story.entries);
        let connected = entries.filter(|(_, connected)| *connected);
        assert_eq!(
            connected.count() + self.more_connected,
            answered.clone().count()
        );
        if self.has_waited {
            return;
        }
        for story in stories {
            let of_lines = story.called.iter().map(|trunk| (Some(*trunk), false));
            let expected = of_lines.chain(story.answered.map(|trunk| (Some(trunk), true)));
            let entries = story.entries.iter().copied();
            let entries = entries.filter(|(trunk, _)| trunk.is_some());
            let [expected, entries]: [BTreeSet<_>; 2] = [expected.collect(), entries.collect()];
            assert_eq!(entries, expected);
            assert!(!story.entries.is_empty());
        }
    }
}

/// Whether this can end a call that was so before.
fn may_end(caller: LegId, before: &Before, input: &Input) -> bool {
    let is_over = match input {
        Input::Signal(SignalEvent::Gone { leg, .. } | SignalEvent::Refused { leg, .. })
        | Input::Sound(SoundEvent::Failed { leg }) => Some(*leg),
        Input::Stop => return true,
        _ => None,
    };
    // Nothing but one of the two ends a call in which somebody has answered.
    if let Some(line) = before.joined {
        return is_over == Some(caller) || is_over == Some(line);
    }
    let about = match input {
        // The same phone calls once more.
        Input::Signal(SignalEvent::Called { .. }) => return true,
        Input::Signal(event) => event.leg(),
        Input::Sound(event) => event.leg(),
        _ => None,
    };
    // Whoever never says where to send the sound cannot talk on any line.
    if about == Some(caller) || !before.has_offered {
        return true;
    }
    // As long as a line rings, nothing else ends it.
    before.ringing.iter().all(|leg| about == Some(*leg))
}

proptest! {
    #![proptest_config(at_least(3000))]

    #[test]
    fn whatever_the_lines_do_nobody_who_calls_for_help_is_left_alone(
        lines in prop::collection::vec((1..3_u16, prop::bool::weighted(0.8)), 1..5),
        most_legs in prop_oneof![Just(limits::EMERGENCY_LEGS), 3..12_usize],
        has_sentence in prop::bool::weighted(0.8),
        acts in prop::collection::vec(act(), 1..150),
    ) {
        let mut storm = Storm::new(&lines, most_legs, has_sentence);
        storm.dial(Caller::Device(device("101", 1)), Some("80"));
        for act in acts {
            storm.act(act);
        }
        storm.bench.exchange.fuse = None;
        storm.harmony();
        storm.all_hang_up();
        storm.next_one_gets_through();
        storm.all_hang_up();
        storm.check_record();
        storm.step(Input::Stop);
        storm.settle();
        assert!(storm.bench.is_empty());
    }
}
