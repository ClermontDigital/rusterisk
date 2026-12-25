//! A site with lines where everything happens at once, in any order: people call each other and
//! somebody outside, others call in and are passed on to a mobile, and somebody dials 000 and is
//! called back.
//!
//! What comes of each call has tests of its own. Here it is about what holds in any order: no line
//! has more calls than it can, whatever begins has an end, nothing stays behind, and whoever calls
//! for help gets through although all lines are full.

use types::TrunkState;

use super::{
    super::{
        emergency::urgent,
        lines::main_number,
        passed_on::{change, person, site_for},
    },
    *,
};

/// The lines, and how many calls each of them can have.
const LINES: [(TrunkId, u16); 3] = [(TrunkId(1), 1), (TrunkId(2), 2), (TrunkId(3), 4)];
/// Inside, a group, nobody, two numbers in Australia and one in New Zealand.
const DIALLED: [&str; 8] = [
    "101",
    "102",
    "104",
    "600",
    "0491570156",
    "0491570156",
    "0255501234",
    "001164212345678",
];
/// A mobile has no number of ours, and the last one is no number of the site.
const CALLED: [&str; 5] = [
    "+61733334401",
    "+61733334402",
    "+61733334403",
    "+61733334401",
    "+61733334499",
];

#[derive(Debug, Clone)]
enum Act {
    Dial {
        who: Index,
        number: Index,
        can: Option<&'static str>,
    },
    DialHelp {
        who: Index,
        can: Option<&'static str>,
    },
    /// Somebody calls one of our numbers. Now and then the line is not the one that it belongs to.
    ComesIn {
        line: Index,
        number: Index,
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
    /// Somebody gives a call to a number, or to the other one of their calls.
    Transfers {
        leg: Index,
        number: Index,
        joining: Option<Index>,
    },
    SoundFails {
        leg: Index,
    },
    Registers {
        phone: Index,
        is_there: bool,
    },
    Line {
        line: Index,
        state: TrunkState,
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
    let some = || prop::option::weighted(0.8, can());
    let state = prop::sample::select(vec![
        TrunkState::Ready,
        TrunkState::Ready,
        TrunkState::NoReply,
        TrunkState::SignInFailed,
    ]);
    prop_oneof![
        5 => (index(), index(), some()).prop_map(|(who, number, can)| {
            Act::Dial { who, number, can }
        }),
        1 => (index(), some()).prop_map(|(who, can)| Act::DialHelp { who, can }),
        5 => (index(), index(), some()).prop_map(|(line, number, can)| {
            Act::ComesIn { line, number, can }
        }),
        4 => index().prop_map(|leg| Act::Arrives { leg }),
        25 => (index(), does()).prop_map(|(leg, does)| Act::Touch { leg, does }),
        8 => (index(), index(), prop::option::of(index())).prop_map(|(leg, number, joining)| {
            Act::Transfers { leg, number, joining }
        }),
        1 => index().prop_map(|leg| Act::SoundFails { leg }),
        3 => (index(), any::<bool>())
            .prop_map(|(phone, is_there)| Act::Registers { phone, is_there }),
        2 => (index(), state).prop_map(|(line, state)| Act::Line { line, state }),
        1 => index().prop_map(|n| Act::Site { n }),
        30 => index().prop_map(|queue| Act::GoesOn { queue }),
        14 => Just(Act::Settle),
        8 => (0..3000_u64).prop_map(|milliseconds| Act::Wait { milliseconds }),
        2 => (0..40_000_u64).prop_map(|milliseconds| Act::Wait { milliseconds }),
        1 => (0..60_u32).prop_map(|after| Act::Break { after }),
    ]
}

/// The number of line 1 leads to somebody who passes the call on, that of line 2 to a group, and
/// that of line 3 outside at once.
fn village() -> Site {
    let mut site = site_for(person("102"), 3);
    let mobile = |then| Target::Outside {
        number: FullNumber::parse("+61491570157").unwrap(),
        seconds: 15,
        then,
    };
    let first = site.numbers[0].clone();
    let ways = [Target::Group(GroupId(1)), mobile(None)];
    let others = (2..).zip(ways).map(|(line, target)| OutsideNumber {
        number: main_number(line),
        trunk: TrunkId(line),
        target,
        ..first.clone()
    });
    site.numbers.extend(others);
    site.groups = vec![group("600", &["911", "101", "103"], Some(person("104")))];
    change(&mut site, "102").then = Some(mobile(Some(Box::new(person("103")))));
    change(&mut site, "104").then = Some(mobile(None));
    for (n, (trunk, (_, calls))) in (0..).zip(site.trunks.iter_mut().zip(LINES)) {
        trunk.calls = calls;
        trunk.office = OfficeId(n % 2 + 1);
    }
    site
}

/// A leg, as it looks from outside.
#[derive(Debug, Default, Clone, Copy)]
struct Seen {
    in_signalling: bool,
    in_sound: bool,
    line: Option<TrunkId>,
}

struct Village {
    bench: Bench,
    sites: [Arc<Site>; 3],
    sip: Sip,
    sound: Sound,
    to_sip: Lanes<SignalOrder>,
    to_sound: Lanes<SoundOrder>,
    last: u64,
    legs: BTreeMap<LegId, Seen>,
    /// Calls that have begun and not ended.
    journal: BTreeSet<RecordId>,
    uses: BTreeSet<UseId>,
}

impl Village {
    fn new() -> Self {
        let all = village();
        let mut fewer = all.clone();
        fewer.trunks.remove(0);
        fewer.numbers.remove(0);
        fewer.emergency.retain(|route| route.trunk != TrunkId(1));
        let mut none = all.clone();
        none.trunks.clear();
        none.numbers.clear();
        none.emergency.clear();
        let mut bench = Bench::for_calls_out(village());
        bench.expects_help = true;
        Self {
            bench,
            sites: [all, fewer, none].map(Arc::new),
            sip: Sip::default(),
            sound: Sound {
                tells_who_holds: true,
                ..Sound::default()
            },
            to_sip: Lanes::default(),
            to_sound: Lanes::default(),
            last: 0,
            legs: BTreeMap::new(),
            journal: BTreeSet::new(),
            uses: BTreeSet::new(),
        }
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Dial { who, number, can } => {
                let from = anyone(who);
                if !matches!(from, Caller::Trunk(_)) {
                    self.last += 1;
                    let dialled = Dialled::parse(number.get::<&str>(&DIALLED)).unwrap();
                    self.sip.call(theirs(self.last), from, dialled, can);
                }
            }
            Act::DialHelp { who, can } => {
                let from = anyone(who);
                let legs = self.sip.legs.keys();
                let urgent = legs.filter(|leg| leg.lane == Lane::Emergency);
                if !matches!(from, Caller::Trunk(_)) && urgent.count() < MOST_IN_NEED {
                    self.dial_help(from, can);
                }
            }
            Act::ComesIn { line, number, can } => {
                self.comes_in(line.get(&LINES).0, number.get::<&str>(&CALLED), can);
            }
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
            Act::Transfers {
                leg,
                number,
                joining,
            } => {
                if let Some(leg) = self.one_of_sip(leg) {
                    let exchange = &self.bench.exchange;
                    let joining = joining.and_then(|which| another_of(exchange, leg, which));
                    let number = number.get::<&str>(&DIALLED);
                    self.sip.transfer(leg, number, joining);
                }
            }
            Act::SoundFails { leg } => {
                let legs: Vec<_> = self.sound.legs.keys().copied().collect();
                if !legs.is_empty() {
                    self.sound.fails(*leg.get(&legs));
                }
            }
            Act::Registers { phone, is_there } => {
                let (extension, n) = *phone.get(&PHONES);
                self.registers(extension, n, is_there);
            }
            Act::Line { line, state } => {
                let trunk = line.get(&LINES).0;
                self.step(Input::Signal(SignalEvent::Trunk { trunk, state }));
            }
            Act::Site { n } => self.site(n.index(self.sites.len())),
            Act::GoesOn { queue } => {
                self.goes_on(queue.index(8));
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

    fn dial_help(&mut self, from: Caller, can: Option<&str>) {
        self.last += 1;
        let dialled = Dialled::parse("000").unwrap();
        self.sip.call(urgent(self.last), from, dialled, can);
    }

    fn comes_in(&mut self, line: TrunkId, number: &str, can: Option<&str>) {
        self.last += 1;
        let dialled = Dialled::parse(number).unwrap();
        let from = Caller::Trunk(line);
        self.sip.call(theirs(self.last), from, dialled, can);
    }

    fn registers(&mut self, extension: &str, n: u8, is_there: bool) {
        let device = device(extension, n);
        let place = place(extension, n);
        self.step(Input::Signal(if is_there {
            SignalEvent::Registered {
                device,
                contact: place.contact,
                address: place.address,
            }
        } else {
            SignalEvent::Unregistered { device }
        }));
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
        while (0..8).any(|queue| self.goes_on(queue)) {}
        for call in self.bench.exchange.calls.values() {
            self.sound.check_music(call);
        }
    }

    /// Says whether there was anything in the queue.
    fn goes_on(&mut self, queue: usize) -> bool {
        let lane = queue % 2;
        match queue / 2 {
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
        match &input {
            Input::Signal(SignalEvent::Called { leg, from, .. }) => {
                let line = match from {
                    Caller::Trunk(trunk) => Some(*trunk),
                    _ => None,
                };
                let in_signalling = true;
                let new = Seen {
                    in_signalling,
                    line,
                    ..Seen::default()
                };
                assert!(self.legs.insert(*leg, new).is_none());
            }
            Input::Signal(SignalEvent::Gone { leg, .. } | SignalEvent::Refused { leg, .. }) => {
                if let Some(seen) = self.legs.get_mut(leg) {
                    seen.in_signalling = false;
                }
            }
            _ => {}
        }
        let out = self.bench.handle(input.clone());
        let has_broken = is_armed && self.bench.exchange.fuse.is_none();
        let caught = self.bench.exchange.caught() - caught;
        assert_eq!(caught, u64::from(has_broken), "{input:?}");
        for leg in mem::take(&mut self.bench.asked) {
            assert!(self.legs[&leg].in_signalling, "{leg:?} is asked");
            self.to_sip[index(leg.lane)].push_back(SignalOrder::Ask { leg });
        }
        for entry in mem::take(&mut self.bench.uses) {
            match entry {
                Entry::LineBegan { id, .. } => assert!(self.uses.insert(id)),
                Entry::LineEnded { id, .. } => assert!(self.uses.remove(&id)),
                other => panic!("{other:?}"),
            }
        }
        for output in out {
            self.follow(output);
        }
        self.legs.retain(|_, it| it.in_signalling || it.in_sound);
        self.compare();
    }

    fn follow(&mut self, output: Output) {
        match output {
            Output::Signal(order) => {
                match &order {
                    SignalOrder::Call { leg, to, .. } => {
                        let line = match to {
                            Destination::Trunk { trunk, .. } => Some(*trunk),
                            Destination::Contact { .. } => None,
                        };
                        let seen = self.legs.get_mut(leg).unwrap();
                        assert!(seen.in_sound && !seen.in_signalling);
                        (seen.in_signalling, seen.line) = (true, line);
                    }
                    SignalOrder::End { leg, why } => {
                        let seen = self.legs.get_mut(leg).unwrap();
                        assert!(seen.in_signalling, "{leg:?} has ended before");
                        seen.in_signalling = false;
                        if *why == Cause::MadeRoom {
                            self.sip.has_to_make_room(*leg);
                        }
                    }
                    SignalOrder::Check { lane, .. } => self.sip.is_checked(*lane),
                    order => {
                        if let Some(leg) = order.leg() {
                            assert!(self.legs[&leg].in_signalling, "{order:?}");
                        }
                    }
                }
                self.to_sip[index(order.lane())].push_back(order);
            }
            Output::Sound(order) => {
                match &order {
                    SoundOrder::Open { leg, .. } => {
                        let seen = self.legs.entry(*leg).or_default();
                        assert!(!mem::replace(&mut seen.in_sound, true));
                    }
                    SoundOrder::Close { leg } => {
                        let seen = self.legs.get_mut(leg).unwrap();
                        assert!(mem::replace(&mut seen.in_sound, false));
                    }
                    order => {
                        if let Some(leg) = order.leg() {
                            assert!(self.legs[&leg].in_sound, "{order:?}");
                        }
                    }
                }
                self.to_sound[index(order.lane())].push_back(order);
            }
            Output::Journal(Store::Calls, Entry::Began { record, .. }) => {
                assert!(self.journal.insert(record));
            }
            Output::Journal(Store::Calls, Entry::Ended { record, .. }) => {
                assert!(self.journal.remove(&record));
            }
            Output::Journal(Store::Calls, Entry::Joined { record, into }) => {
                assert!(self.journal.remove(&record) && self.journal.contains(&into));
            }
            Output::Journal(..) | Output::Tell(_) => {}
            Output::Message(order) => panic!("nobody keeps messages: {order:?}"),
        }
    }

    fn compare(&self) {
        let exchange = &self.bench.exchange;
        let known = exchange.legs.iter();
        let known = known.map(|(leg, known)| (*leg, known.leg.in_signalling));
        let seen = self.legs.iter().map(|(leg, it)| (*leg, it.in_signalling));
        assert!(known.eq(seen), "{:?}", self.legs);
        let on_lines = exchange.legs.values().filter(|it| it.line.is_some());
        assert_eq!(on_lines.count(), self.uses.len());
        for (leg, seen) in &self.legs {
            let line = exchange.legs[leg].line;
            assert!(seen.line.is_none() || seen.line == line, "{leg:?}");
        }
        let calls = exchange.calls.values().map(|call| Kept::record(call).id);
        assert_eq!(calls.collect::<BTreeSet<_>>(), self.journal);
        // Something happens to each of them at some time, whatever the others do.
        let timers: BTreeSet<_> = exchange.timers.iter().map(|(_, n)| *n).collect();
        assert!(exchange.calls.keys().all(|n| timers.contains(n)));
        for (trunk, calls) in LINES {
            let there = exchange.ordinary_on(trunk).count();
            assert!(there <= calls.into(), "{there} on {trunk:?}");
        }
    }

    fn all_hang_up(&mut self) {
        self.settle();
        let transfers = &self.sip.transfers;
        assert!(transfers.is_empty(), "nobody has answered {transfers:?}");
        while !self.sip.legs.is_empty() {
            let legs: Vec<_> = self.sip.legs.keys().copied().collect();
            for leg in legs {
                self.sip.touch(leg, Does::End(Gone::HungUp));
            }
            self.settle();
        }
        assert!(self.bench.is_empty());
        assert!(self.sound.legs.is_empty(), "{:?}", self.sound.legs);
        assert!(self.journal.is_empty() && self.uses.is_empty());
    }

    fn all_are_there(&mut self) {
        self.site(0);
        for (extension, n) in &PHONES[..6] {
            self.registers(extension, *n, true);
        }
        for (trunk, _) in LINES {
            let state = TrunkState::Ready;
            self.step(Input::Signal(SignalEvent::Trunk { trunk, state }));
        }
    }

    /// 101 calls 102, who gives the call to somebody outside. Those two talk, with sound that both
    /// can use.
    fn a_call_is_given_away(&mut self, [caller, first, second]: [&'static str; 3]) {
        self.all_are_there();
        self.last += 1;
        let (leg, from) = (theirs(self.last), Caller::Device(device("101", 1)));
        let number = Dialled::parse("102").unwrap();
        self.sip.call(leg, from, number, Some(caller));
        self.settle();
        let mut legs = self.sip.legs.iter();
        let phone = legs.find(|(_, it)| it.state == State::IsCalled);
        let phone = *phone.expect("nobody rings").0;
        self.sip.touch(phone, Does::Answer { can: Some(first) });
        self.settle();
        self.sip.transfer(phone, "0491570156", None);
        self.settle();
        let line = self.bench.line_for(leg).expect("no line is tried");
        self.sip.touch(line, Does::Answer { can: Some(second) });
        self.settle();
        for (leg, can) in [(leg, caller), (line, second)].repeat(3) {
            self.sip.reply(leg, Reply::Yes { can, all: true });
            self.settle();
        }
        assert_eq!(self.sound.legs[&leg].joined, Some(line));
        let [one, other] = [leg, line].map(|leg| {
            let (sip, sound) = (&self.sip.legs[&leg], &self.sound.legs[&leg]);
            assert!(sip.round.is_none(), "{sip:?}");
            assert_eq!(sip.agreed, sound.agreed(), "{leg:?}");
            speaks(&sound.agreed().unwrap())
        });
        assert_eq!(one, other);
    }

    fn all_lines_are_busy(&mut self) {
        for (trunk, calls) in LINES {
            for _ in 0..calls {
                self.comes_in(trunk, main_number(2).as_str(), Some("80"));
            }
        }
        self.settle();
    }

    /// Every line has as many calls as it takes, and somebody dials 000.
    fn help_gets_through(&mut self) {
        self.all_are_there();
        self.all_lines_are_busy();
        if self.bench.exchange.calls.len() < 4 {
            // Calls for help have shown before that some line takes less, and for a while it is
            // believed.
            self.all_hang_up();
            self.wait(limits::ROOM_KEPT.max(limits::ROOM_GUESSED_EVERY));
            self.all_are_there();
            self.all_lines_are_busy();
        }
        assert!(self.bench.exchange.calls.len() >= 4, "{:?}", self.legs);
        self.dial_help(Caller::Device(device("101", 1)), Some("80"));
        let caller = urgent(self.last);
        self.settle();
        // Whoever has dialled so often waits for a moment.
        if self.bench.line_for(caller).is_none() {
            self.wait(limits::HUNG_UP_WAIT);
            self.settle();
        }
        let line = self.bench.line_for(caller).expect("no line is tried");
        self.sip.touch(line, Does::Answer { can: Some("80") });
        self.settle();
        let mut help = self.bench.exchange.help.values();
        assert!(help.all(Help::is_joined));
        assert_eq!(self.sound.legs[&caller].joined, Some(line));
    }
}

proptest! {
    #![proptest_config(at_least(2000))]

    #[test]
    fn whatever_happens_on_the_lines_everything_ends_and_help_gets_through(
        acts in prop::collection::vec(act(), 1..200),
        can in prop::sample::select(vec![
            ["80", "80", "80"],
            ["80", "8", "80"],
            ["80", "0", "8"],
            ["809", "9", "08"],
            ["08", "80", "80"],
        ]),
    ) {
        let mut village = Village::new();
        for act in acts {
            village.act(act);
        }
        village.bench.exchange.fuse = None;
        village.all_hang_up();
        village.a_call_is_given_away(can);
        village.all_hang_up();
        village.help_gets_through();
        village.all_hang_up();
        village.step(Input::Stop);
        village.settle();
        assert!(village.bench.is_empty());
    }
}
