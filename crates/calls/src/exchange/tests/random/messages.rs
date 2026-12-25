//! Extensions that take messages, in a house where everything happens at once, in any order.
//!
//! What a caller hears has tests of its own. Here it is about what holds in any order: whoever keeps
//! the messages is asked once for each and hears its end once, nobody is recorded without a yes, a
//! call for help never gets there, and nothing stays behind.

use types::MessageId;

use super::{super::emergency::urgent, *};

const DIALLED: [&str; 6] = ["101", "102", "103", "104", "600", "000"];

#[derive(Debug, Clone)]
enum Act {
    Dial {
        who: Index,
        number: Index,
        can: Option<&'static str>,
    },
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
    /// Whoever keeps the messages comes to the next order, and says this if it is a question.
    Keeps {
        says: Option<bool>,
    },
    /// The extension of a message is gone, or the disk takes nothing more.
    IsStuck {
        leg: Index,
    },
    /// The next thing that sound says about a message: the tone is over, a key, or silence.
    Hears {
        leg: Index,
        what: Index,
    },
    SoundFails {
        leg: Index,
    },
    Registers {
        phone: Index,
        is_there: bool,
    },
    /// Everybody takes messages, or nobody does any more.
    Site {
        takes_them: bool,
    },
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
    let says = prop::sample::select(vec![Some(true), Some(true), Some(true), Some(false), None]);
    prop_oneof![
        6 => (index(), index(), some())
            .prop_map(|(who, number, can)| Act::Dial { who, number, can }),
        15 => (index(), does()).prop_map(|(leg, does)| Act::Touch { leg, does }),
        6 => (index(), index(), prop::option::of(index())).prop_map(|(leg, number, joining)| {
            Act::Transfers { leg, number, joining }
        }),
        8 => says.prop_map(|says| Act::Keeps { says }),
        1 => index().prop_map(|leg| Act::IsStuck { leg }),
        10 => (index(), index()).prop_map(|(leg, what)| Act::Hears { leg, what }),
        1 => index().prop_map(|leg| Act::SoundFails { leg }),
        2 => (index(), any::<bool>())
            .prop_map(|(phone, is_there)| Act::Registers { phone, is_there }),
        1 => any::<bool>().prop_map(|takes_them| Act::Site { takes_them }),
        20 => index().prop_map(|queue| Act::GoesOn { queue }),
        14 => Just(Act::Settle),
        8 => (0..3000_u64).prop_map(|milliseconds| Act::Wait { milliseconds }),
        2 => (0..200_000_u64).prop_map(|milliseconds| Act::Wait { milliseconds }),
        1 => (0..60_u32).prop_map(|after| Act::Break { after }),
    ]
}

/// Whoever has nobody that answers takes messages, and the group has them go to 103.
fn house(takes_them: bool) -> Site {
    let mut site = site();
    for extension in &mut site.extensions {
        extension.takes_messages = takes_them;
        extension.then = takes_them.then_some(Target::Messages(extension.id));
        extension.seconds = 5;
    }
    let then = takes_them.then(|| Target::Messages(id_of("103")));
    site.groups = vec![group("600", &["911", "101", "103"], then)];
    site
}

/// How far a message is, as whoever keeps them has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    IsAsked,
    IsKept,
}

struct House {
    bench: Bench,
    sip: Sip,
    sound: Sound,
    to_sip: Lanes<SignalOrder>,
    to_sound: Lanes<SoundOrder>,
    to_keeper: VecDeque<MessageOrder>,
    keeper_says: VecDeque<MessageEvent>,
    keeps: BTreeMap<LegId, Place>,
    /// What the exchange has asked for and not ended, and whether it has heard a yes.
    asked: BTreeMap<LegId, bool>,
    /// Whoever hears no in this step, if something in it breaks.
    refused: Option<LegId>,
    /// Those that sound records.
    recorded: BTreeSet<LegId>,
    last: u64,
    messages: u64,
    left: u64,
    journal: BTreeSet<RecordId>,
}

impl House {
    fn new() -> Self {
        let mut bench = Bench::new();
        bench.expects_help = true;
        bench.exchange.takes_messages = true;
        let mut house = Self {
            bench,
            sip: Sip::default(),
            sound: Sound::default(),
            to_sip: Lanes::default(),
            to_sound: Lanes::default(),
            to_keeper: VecDeque::new(),
            keeper_says: VecDeque::new(),
            keeps: BTreeMap::new(),
            asked: BTreeMap::new(),
            refused: None,
            recorded: BTreeSet::new(),
            last: 0,
            messages: 0,
            left: 0,
            journal: BTreeSet::new(),
        };
        house.step(Input::Site(Arc::new(self::house(true))));
        house
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Dial { who, number, can } => {
                let from = anyone(who);
                let number = number.get::<&str>(&DIALLED);
                let legs = self.sip.legs.keys();
                let urgent = legs.filter(|leg| leg.lane == Lane::Emergency);
                let is_full = *number == "000" && urgent.count() >= MOST_IN_NEED;
                if !matches!(from, Caller::Trunk(_)) && !is_full {
                    self.dial(from, number, can);
                }
            }
            Act::Touch { leg, does } => {
                let legs: Vec<_> = self.sip.legs.keys().copied().collect();
                if !legs.is_empty() {
                    self.sip.touch(*leg.get(&legs), does);
                }
            }
            Act::Transfers {
                leg,
                number,
                joining,
            } => {
                let legs: Vec<_> = self.sip.legs.keys().copied().collect();
                if !legs.is_empty() {
                    let (leg, exchange) = (*leg.get(&legs), &self.bench.exchange);
                    let joining = joining.and_then(|which| another_of(exchange, leg, which));
                    self.sip
                        .transfer(leg, number.get::<&str>(&DIALLED), joining);
                }
            }
            Act::Keeps { says } => {
                self.keeps(says);
            }
            Act::IsStuck { leg } => {
                let kept = self.keeps.iter().filter(|(_, it)| **it == Place::IsKept);
                let kept: Vec<_> = kept.map(|(leg, _)| *leg).collect();
                if !kept.is_empty() {
                    let leg = *leg.get(&kept);
                    self.keeps.remove(&leg);
                    self.keeper_says.push_back(MessageEvent::No { leg });
                }
            }
            Act::Hears { leg, what } => {
                let recorded: Vec<_> = self.recorded.iter().copied().collect();
                let asked: Vec<_> = self.asked.keys().copied().collect();
                if recorded.is_empty() && !asked.is_empty() {
                    let leg = *leg.get(&asked);
                    let says = &mut self.sound.says[index(leg.lane)];
                    says.push_back(SoundEvent::FirstSound { leg });
                } else if recorded.is_empty() && !self.sound.legs.is_empty() {
                    let legs: Vec<_> = self.sound.legs.keys().copied().collect();
                    let (leg, since) = (*leg.get(&legs), self.bench.now);
                    let says = &mut self.sound.says[index(leg.lane)];
                    says.push_back(SoundEvent::Quiet { leg, since });
                } else if !recorded.is_empty() {
                    let (leg, since) = (*leg.get(&recorded), self.bench.now);
                    let digit = |digit| SoundEvent::Digit { leg, digit };
                    let events = [
                        SoundEvent::Played { leg },
                        SoundEvent::Played { leg },
                        digit(b'#'),
                        digit(b'1'),
                        SoundEvent::Quiet { leg, since },
                    ];
                    let event = what.get(&events).clone();
                    self.sound.says[index(leg.lane)].push_back(event);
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
                let (device, place) = (device(extension, n), place(extension, n));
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
            Act::Site { takes_them } => self.step(Input::Site(Arc::new(house(takes_them)))),
            Act::GoesOn { queue } => {
                self.goes_on(queue.index(QUEUES));
            }
            Act::Settle => self.settle(),
            Act::Wait { milliseconds } => {
                self.bench.now += Duration::from_millis(milliseconds);
                self.step(Input::Due);
                let next = self.bench.exchange.next_due();
                assert!(next.is_none_or(|next| next > self.bench.now), "due again");
            }
            Act::Break { after } => self.bench.exchange.fuse = Some(after),
        }
    }

    fn dial(&mut self, from: Caller, number: &str, can: Option<&str>) {
        self.last += 1;
        let leg = match number {
            "000" => urgent(self.last),
            _ => theirs(self.last),
        };
        self.sip
            .call(leg, from, Dialled::parse(number).unwrap(), can);
    }

    /// Says whether there was an order.
    fn keeps(&mut self, says: Option<bool>) -> bool {
        let Some(order) = self.to_keeper.pop_front() else {
            return false;
        };
        match order {
            MessageOrder::Begin { leg, .. } => {
                assert!(self.keeps.insert(leg, Place::IsAsked).is_none());
                match says {
                    Some(true) => {
                        self.keeps.insert(leg, Place::IsKept);
                        self.keeper_says.push_back(MessageEvent::Go { leg });
                    }
                    Some(false) => {
                        self.keeps.remove(&leg);
                        self.keeper_says.push_back(MessageEvent::No { leg });
                    }
                    // It takes too long. The end of it comes some time.
                    None => {}
                }
            }
            // Its own no can be on its way.
            MessageOrder::End { leg } => {
                if self.keeps.remove(&leg) == Some(Place::IsKept) {
                    self.messages += 1;
                    self.keeper_says.push_back(MessageEvent::Left {
                        record: record_of(leg),
                        extension: id_of("102"),
                        message: MessageId::generate(&mut Repeatable::new(self.messages)),
                        seconds: 3,
                    });
                }
            }
        }
        true
    }

    fn settle(&mut self) {
        while (0..QUEUES).any(|queue| self.goes_on(queue)) || self.keeps(Some(true)) {}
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
            3 => {
                let order = self.to_sound[lane].pop_front();
                order.map(|order| self.sound.does(order)).is_some()
            }
            _ => {
                let event = self.keeper_says.pop_front();
                event
                    .map(|event| self.step(Input::Message(event)))
                    .is_some()
            }
        }
    }

    fn step(&mut self, input: Input) {
        let is_armed = self.bench.exchange.fuse.is_some();
        let caught = self.bench.exchange.caught();
        let was_left = self.left;
        self.refused = None;
        match &input {
            Input::Message(MessageEvent::Go { leg }) => {
                if let Some(has_yes) = self.asked.get_mut(leg) {
                    *has_yes = true;
                }
            }
            // This is an end as well, unless it was a yes before.
            Input::Message(MessageEvent::No { leg }) => {
                if self.asked.get(leg) == Some(&false) {
                    self.asked.remove(leg);
                    self.refused = is_armed.then_some(*leg);
                }
            }
            _ => {}
        }
        let out = self.bench.handle(input.clone());
        let has_broken = is_armed && self.bench.exchange.fuse.is_none();
        let caught = self.bench.exchange.caught() - caught;
        assert_eq!(caught, u64::from(has_broken), "{input:?}");
        if !has_broken {
            self.refused = None;
        }
        for leg in mem::take(&mut self.bench.asked) {
            self.to_sip[index(leg.lane)].push_back(SignalOrder::Ask { leg });
        }
        for output in out {
            self.follow(output);
        }
        let is_left = matches!(input, Input::Message(MessageEvent::Left { .. }));
        if let Input::Signal(SignalEvent::Confirmed { leg }) = &input
            && self.asked.contains_key(leg)
        {
            assert!(self.recorded.contains(leg), "nobody listens to {leg:?}");
        }
        if !has_broken {
            assert_eq!(self.left - was_left, u64::from(is_left), "{input:?}");
        }
        let exchange = &self.bench.exchange;
        for leg in self.asked.keys() {
            assert!(exchange.legs[leg].leg.in_messages, "{leg:?}");
        }
        let there = exchange.legs.values().filter(|it| it.leg.in_messages);
        assert_eq!(there.count(), self.asked.len(), "{:?}", self.asked);
    }

    fn follow(&mut self, output: Output) {
        match output {
            Output::Signal(order) => {
                match &order {
                    SignalOrder::Check { lane, .. } => self.sip.is_checked(*lane),
                    SignalOrder::End { leg, why } if *why == Cause::MadeRoom => {
                        self.sip.has_to_make_room(*leg);
                    }
                    _ => {}
                }
                self.to_sip[index(order.lane())].push_back(order);
            }
            Output::Sound(order) => {
                match &order {
                    SoundOrder::TakeMessage { leg } => {
                        assert_eq!(self.asked.get(leg), Some(&true), "{leg:?}");
                        assert!(self.recorded.insert(*leg), "{leg:?} begins again");
                    }
                    SoundOrder::Close { leg } => {
                        self.recorded.remove(leg);
                    }
                    SoundOrder::Join { a, b } => {
                        assert!(![a, b].iter().any(|leg| self.asked.contains_key(leg)));
                    }
                    _ => {}
                }
                self.to_sound[index(order.lane())].push_back(order);
            }
            Output::Message(order) => {
                match &order {
                    MessageOrder::Begin { leg, record, .. } => {
                        assert_eq!(leg.lane, Lane::Ordinary);
                        assert!(self.journal.contains(record));
                        assert!(self.asked.insert(*leg, false).is_none(), "{leg:?}");
                    }
                    // If the step with the no has broken, the call ends as if nobody had said it.
                    MessageOrder::End { leg } => {
                        let is_open = self.asked.remove(leg).is_some();
                        let is_told_again = self.refused.take() == Some(*leg);
                        assert!(is_open || is_told_again, "{leg:?} has ended before");
                    }
                }
                self.to_keeper.push_back(order);
            }
            Output::Journal(Store::Calls, entry) => match entry {
                Entry::Began { record, .. } => assert!(self.journal.insert(record)),
                Entry::Ended { record, .. } => assert!(self.journal.remove(&record)),
                Entry::Joined { record, into } => {
                    assert!(self.journal.remove(&record) && self.journal.contains(&into));
                }
                Entry::MessageLeft { .. } => self.left += 1,
                _ => {}
            },
            Output::Journal(..) | Output::Tell(_) => {}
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
        assert!(self.journal.is_empty());
        assert!(self.asked.is_empty() && self.recorded.is_empty());
        // Whoever keeps them has heard the end of each.
        assert!(self.keeps.is_empty(), "{:?}", self.keeps);
    }

    /// Whatever was before, somebody can leave a message now.
    fn somebody_leaves_one(&mut self) {
        self.step(Input::Site(Arc::new(house(true))));
        let (before, from) = (self.left, Caller::Device(device("101", 1)));
        // This one has no phone.
        self.dial(from, "104", Some("80"));
        self.settle();
        assert_eq!(self.recorded.len(), 1, "{:?}", self.asked);
        self.all_hang_up();
        assert_eq!(self.left, before + 1);
    }
}

/// Those of the calls, of sound and of what they are told have two lanes each.
const QUEUES: usize = 9;

proptest! {
    #![proptest_config(at_least(2000))]

    #[test]
    fn whoever_keeps_messages_hears_the_end_of_each(
        acts in prop::collection::vec(act(), 1..200),
    ) {
        let mut house = House::new();
        for act in acts {
            house.act(act);
        }
        house.bench.exchange.fuse = None;
        house.all_hang_up();
        house.somebody_leaves_one();
        house.step(Input::Stop);
        house.settle();
        assert!(house.bench.is_empty());
    }
}
