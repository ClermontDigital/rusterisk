//! A whole office where everything happens that can, in any order.
//!
//! Stand-ins for `crates/sip` and `crates/sound` do what those two promise. What they and the
//! exchange tell each other waits in queues. Each queue keeps its order, and nothing is certain
//! about the order between two of them, so messages about one leg cross all the time.
//!
//! `Ledger` knows only what has gone in and out. After every step it is compared with what the
//! exchange has.

use std::{
    collections::{BTreeSet, VecDeque},
    mem,
};

use proptest::{prelude::*, sample::Index};
use types::{Clip, EMERGENCY_NUMBERS};

use super::*;
use stand_ins::{Lanes, Reply, Sip, Sound, State, index, speaks};

mod lines;
mod messages;
mod outside;
mod reach;
mod stand_ins;

/// Everyone who could call or be called. The last one belongs to no site.
const PHONES: [(&str, u8); 7] = [
    ("101", 1),
    ("102", 1),
    ("103", 1),
    ("103", 2),
    ("103", 3),
    ("911", 1),
    ("999", 9),
];
const NUMBERS: [&str; 10] = [
    "101", "102", "103", "103", "103", "104", "555", "000", "911", "600",
];
/// With a crowd, most calls are for the group.
const NUMBERS_IN_A_CROWD: [&str; 6] = ["600", "600", "103", "600", "102", "000"];
/// When many call for help.
const NUMBERS_IN_NEED: [&str; 5] = ["000", "000", "103", "000", "102"];
/// How many of those there are at most. The limits for all have tests of their own.
const MOST_IN_NEED: usize = limits::EMERGENCY_CALLS - 1;
/// How long sound can take to look at an answer, and a phone to answer an offer.
const PATIENCE: Duration = Duration::from_secs(100);

#[derive(Debug, Clone)]
enum Action {
    Dial {
        who: Index,
        number: Index,
        /// In the lane of calls to emergency services, whatever the number is.
        is_urgent: bool,
        /// `None`: it wants our offer.
        can: Option<&'static str>,
    },
    /// The same, but someone answers at once.
    Talk {
        who: Index,
        number: Index,
        is_urgent: bool,
        can: Option<&'static str>,
    },
    /// Signalling cannot take so many calls for help.
    InVain {
        who: Index,
        number: Index,
        count: u32,
    },
    /// Someone does something with a phone in a call.
    Touch {
        leg: Index,
        does: Does,
    },
    SoundFails {
        leg: Index,
    },
    Register {
        phone: Index,
        contact: u64,
    },
    Unregister {
        phone: Index,
    },
    /// The large site, or the one without some phones.
    Site {
        large: bool,
    },
    /// The first message of one queue arrives.
    Arrives {
        queue: Index,
    },
    /// Everything that is under way arrives.
    Settle,
    /// The phones answer everything, until nobody waits for anything.
    Rest,
    Wait {
        milliseconds: u64,
    },
    /// Without a reason.
    Due,
    /// A step breaks when so much more has been done.
    Break {
        after: u32,
    },
}

#[derive(Debug, Clone, Copy)]
enum Does {
    Ring {
        early: Option<&'static str>,
    },
    Answer {
        can: Option<&'static str>,
    },
    Refuse(Refusal),
    End(Gone),
    /// Something new, or the same `again`.
    Offer {
        can: Option<&'static str>,
        again: bool,
    },
    Reply(Reply),
    TakeBack,
    Transfer,
}

/// What a phone can do. Most of them can do the same.
fn can() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec!["80", "80", "80", "08", "8", "0", "809", "9", "?"])
}

fn reply() -> impl Strategy<Value = Does> {
    let reply = prop_oneof![
        8 => (can(), any::<bool>()).prop_map(|(can, all)| Reply::Yes { can, all }),
        1 => Just(Reply::No),
        1 => Just(Reply::Cross),
        1 => Just(Reply::Silent),
    ];
    reply.prop_map(Does::Reply)
}

fn does() -> impl Strategy<Value = Does> {
    let refusal = prop::sample::select(vec![
        Refusal::Busy,
        Refusal::Declined,
        Refusal::NoCodec,
        Refusal::Unavailable,
        Refusal::NoReply,
    ]);
    let gone = prop::sample::select(vec![
        Gone::HungUp,
        Gone::Cancelled,
        Gone::Lost,
        Gone::Broken,
    ]);
    let some = || prop::option::weighted(0.8, can());
    prop_oneof![
        3 => prop::option::of(can()).prop_map(|early| Does::Ring { early }),
        6 => some().prop_map(|can| Does::Answer { can }),
        2 => refusal.prop_map(Does::Refuse),
        2 => gone.prop_map(Does::End),
        6 => (some(), prop::bool::weighted(0.2))
            .prop_map(|(can, again)| Does::Offer { can, again }),
        12 => reply(),
        1 => Just(Does::TakeBack),
        1 => Just(Does::Transfer),
    ]
}

fn action() -> impl Strategy<Value = Action> {
    let index = any::<Index>;
    let call = || {
        let is_urgent = prop::bool::weighted(0.3);
        let can = prop::option::weighted(0.8, can());
        (index(), index(), is_urgent, can)
    };
    prop_oneof![
        4 => call().prop_map(|(who, number, is_urgent, can)| {
            Action::Dial { who, number, is_urgent, can }
        }),
        3 => call().prop_map(|(who, number, is_urgent, can)| {
            Action::Talk { who, number, is_urgent, can }
        }),
        2 => (index(), index(), 1..50_u32)
            .prop_map(|(who, number, count)| Action::InVain { who, number, count }),
        30 => (index(), does()).prop_map(|(leg, does)| Action::Touch { leg, does }),
        1 => index().prop_map(|leg| Action::SoundFails { leg }),
        2 => (index(), 0..1000_u64)
            .prop_map(|(phone, contact)| Action::Register { phone, contact }),
        1 => index().prop_map(|phone| Action::Unregister { phone }),
        1 => any::<bool>().prop_map(|large| Action::Site { large }),
        40 => index().prop_map(|queue| Action::Arrives { queue }),
        6 => Just(Action::Settle),
        2 => Just(Action::Rest),
        3 => (0..20_000_u64).prop_map(|milliseconds| Action::Wait { milliseconds }),
        1 => Just(Action::Due),
        2 => (0..60_u32).prop_map(|after| Action::Break { after }),
    ]
}

/// Two phones begin to talk.
fn talk() -> impl Strategy<Value = Action> {
    let index = any::<Index>;
    let call = (index(), index(), any::<bool>());
    call.prop_map(|(who, number, is_urgent)| Action::Talk {
        who,
        number,
        is_urgent,
        can: Some("80"),
    })
}

/// Phones that talk want something and take it back, and hardly anything else happens. So the news
/// of that often crosses with what we have begun since.
fn undecided() -> impl Strategy<Value = Action> {
    let index = any::<Index>;
    let does = prop_oneof![
        4 => (prop::option::weighted(0.8, can()), any::<bool>())
            .prop_map(|(can, again)| Does::Offer { can, again }),
        3 => Just(Does::TakeBack),
        4 => reply(),
    ];
    prop_oneof![
        20 => (index(), does).prop_map(|(leg, does)| Action::Touch { leg, does }),
        60 => index().prop_map(|queue| Action::Arrives { queue }),
        1 => Just(Action::Settle),
        1 => Just(Action::Rest),
        1 => (0..20_000_u64).prop_map(|milliseconds| Action::Wait { milliseconds }),
    ]
}

/// What a leg is to the outside.
#[derive(Debug, Default)]
struct Ledger {
    /// The number of its call in the journal.
    call: u64,
    /// Whether the exchange has told sip about it, or the other way round, and nobody its end.
    in_signalling: bool,
    in_sound: bool,
    /// For a phone that is called: who calls.
    caller: Option<LegId>,
    device: Option<DeviceId>,
    /// What sound has made and what the phone has said, in each round.
    made: BTreeMap<OfferId, Sdp>,
    said: BTreeMap<OfferId, Sdp>,
    /// Its offer that has had no answer.
    asks: Option<OfferId>,
    /// What it said while it rang.
    early: Option<Sdp>,
    /// What it said when it answered.
    answer: Option<Sdp>,
    rings: bool,
    /// Its answer is looked at, and the caller will be told if it is of use.
    is_tried: bool,
    /// For a caller: sound makes what it will be told.
    is_asked: bool,
    /// For a caller: it knows that someone has answered.
    is_told: bool,
    is_joined: bool,
    /// Still connected, but without a call.
    is_pair: bool,
    /// It cannot go on, so it has to be gone after this step.
    is_lost: bool,
    /// For a caller: where the call goes next, and how many steps it has taken.
    way: Option<Target>,
    steps: usize,
    /// For a caller: the phones that have to ring from this step on, and those that do.
    wanted: BTreeSet<DeviceId>,
    rung: BTreeSet<DeviceId>,
    /// For a caller: who rings from this step on, as the journal has it.
    named: Vec<ExtensionId>,
    /// For a caller: why phones have stopped ringing.
    reasons: Vec<Cause>,
    /// For a caller: how long the phones ring once the first one says that it does, when they stop,
    /// and when it is over after an answer.
    ring_for: Option<Duration>,
    rings_until: Duration,
    ends: Duration,
    /// For somebody who has called for help.
    help: Option<Plea>,
}

/// Somebody hears that there is no line.
#[derive(Debug)]
struct Plea {
    /// With whom it counts, see `have_called`.
    whose: (Option<DeviceId>, bool),
    has_place: bool,
    has_offered: bool,
    /// Sound has said that the sentence can begin.
    is_ready: bool,
    /// Something has to happen by then, or it is over.
    goes_on_by: Option<Duration>,
    ends: Duration,
    /// Until it is known that it is over.
    is_up: bool,
}

impl Plea {
    fn until(&self) -> Duration {
        self.goes_on_by.map_or(self.ends, |by| by.min(self.ends))
    }
}

/// Everybody leads to somebody else, and in the end to where it began. It follows no rule, as a site
/// that was kept on the disk may not.
fn roundabout() -> Site {
    let mut site = site();
    let to = |number| Some(Target::Extension(id_of(number)));
    let outside = Target::Outside {
        number: FullNumber::parse("+61491570156").unwrap(),
        seconds: 20,
        then: to("103").map(Box::new),
    };
    let ways = [
        to("102"),
        Some(outside),
        Some(Target::Group(GroupId(1))),
        Some(Target::Say(Prompt::Closed)),
        to("104"),
    ];
    for (extension, (then, seconds)) in site.extensions.iter_mut().zip(ways.into_iter().zip(5..)) {
        extension.then = then;
        extension.seconds = seconds;
    }
    site.groups = vec![group("600", &["911", "101", "103"], to("101"))];
    site
}

/// Everyone who is there, or could be.
fn everyone() -> impl Iterator<Item = (&'static str, u8)> {
    let phones = |extension| (1..=PHONES_OF_EACH).map(move |n| (extension, n));
    PHONES.into_iter().chain(CROWD.into_iter().flat_map(phones))
}

/// The extension that has this phone.
fn owner(phone: &DeviceId) -> ExtensionId {
    let whose = everyone().find(|(extension, n)| device(extension, *n) == *phone);
    id_of(whose.unwrap().0)
}

fn anyone(who: Index) -> Caller {
    match who.index(21) {
        0 => STRANGER,
        1 => Caller::Trunk(TrunkId(1)),
        2 => over_tls("102", 1),
        n => {
            let (extension, n) = PHONES[(n - 3) % PHONES.len()];
            Caller::Device(device(extension, n))
        }
    }
}

/// Those that have to ring if so many can: each time one that replies, as long as there is any, and
/// of whoever has the fewest so far. `phones` says of each whose it is and whether it is silent.
fn choose(mut phones: Vec<(usize, bool, DeviceId)>, most: usize) -> BTreeSet<DeviceId> {
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    let mut chosen = BTreeSet::new();
    while chosen.len() < most {
        let rank = |n: &usize| {
            let (who, is_silent, _) = &phones[*n];
            (*is_silent, counts.get(who).copied().unwrap_or(0))
        };
        let Some(next) = (0..phones.len()).min_by_key(rank) else {
            break;
        };
        let (who, _, device) = phones.remove(next);
        *counts.entry(who).or_insert(0) += 1;
        chosen.insert(device);
    }
    chosen
}

struct Town {
    bench: Bench,
    /// What can be dialled.
    dialled: &'static [&'static str],
    /// Phones that have not replied to the last question.
    silent: BTreeSet<ContactId>,
    /// How many legs each call has, as far as the step has got that is looked at.
    taken: BTreeMap<u64, (Lane, usize)>,
    large: Arc<Site>,
    small: Arc<Site>,
    site: Arc<Site>,
    ledger: BTreeMap<LegId, Ledger>,
    /// Numbers of calls that have begun and not ended.
    journal: BTreeSet<u64>,
    began: u64,
    /// The number of each call that the journal has ever named.
    numbers: BTreeMap<RecordId, u64>,
    /// How many calls for help there were, those that have an entry, and how many others the
    /// entries speak for.
    for_help: u32,
    written: BTreeSet<RecordId>,
    more: u32,
    /// Who has called for help: a phone at its home or elsewhere, or a stranger.
    have_called: BTreeSet<(Option<DeviceId>, bool)>,
    /// Calls for help that this step has to end.
    over: BTreeSet<LegId>,
    has_stopped: bool,
    last_leg: u64,
    sip: Sip,
    sound: Sound,
    to_sip: Lanes<SignalOrder>,
    to_sound: Lanes<SoundOrder>,
    /// The last thing that these phones have said was of no use. So they do not think what sound
    /// thinks, until we offer them something again.
    are_wrong: BTreeSet<LegId>,
    /// The same, because it came too late. Sound does not know that, and may think that they need
    /// no offer.
    are_late: BTreeSet<LegId>,
}

impl Town {
    fn new() -> Self {
        Self::with(roundabout(), Bench::new())
    }

    /// The group has a crowd of members, some of them with phones that do not reply, and there is
    /// room for so few legs in each lane.
    fn crowded(most_legs: usize, silent: &[Index]) -> Self {
        let mut large = roundabout();
        let crowd = CROWD.map(|number| extension(number, PHONES_OF_EACH));
        large.extensions.extend(crowd);
        let members = &mut large.groups[0].members;
        members.extend(CROWD.map(id_of));
        // No site from the server has a member twice, but one from the disk may.
        members.push(id_of(CROWD[0]));
        let mut town = Self::with(large, Bench::with_a_crowd());
        town.dialled = &NUMBERS_IN_A_CROWD;
        town.bench.exchange.most_legs = most_legs;
        let phones: Vec<_> = everyone().collect();
        for phone in silent {
            let (extension, n) = *phone.get(&phones);
            let (contact, state) = (place(extension, n).contact, ContactState::Failed);
            town.step(Input::Signal(SignalEvent::Contact { contact, state }));
        }
        town
    }

    /// Every other call is one for help.
    fn in_need() -> Self {
        let mut town = Self::new();
        town.dialled = &NUMBERS_IN_NEED;
        town
    }

    fn with(large: Site, mut bench: Bench) -> Self {
        let mut small = large.clone();
        let large = Arc::new(large);
        small.extensions.retain(|e| e.number.as_str() != "102");
        small.extensions[1].devices.remove(1);
        // 911 has another password there.
        let phone = &mut small.extensions[3].devices[0];
        phone.digest = Some(password(&phone.id, "another"));
        small.extensions[3].away = true;
        assert_eq!(bench.handle(Input::Site(large.clone())), []);
        Self {
            bench,
            dialled: &NUMBERS,
            silent: BTreeSet::new(),
            taken: BTreeMap::new(),
            site: large.clone(),
            large,
            small: Arc::new(small),
            ledger: BTreeMap::new(),
            journal: BTreeSet::new(),
            began: 0,
            numbers: BTreeMap::new(),
            for_help: 0,
            written: BTreeSet::new(),
            more: 0,
            have_called: BTreeSet::new(),
            over: BTreeSet::new(),
            has_stopped: false,
            last_leg: 0,
            sip: Sip::default(),
            sound: Sound {
                tells_who_holds: true,
                ..Sound::default()
            },
            to_sip: Lanes::default(),
            to_sound: Lanes::default(),
            are_wrong: BTreeSet::new(),
            are_late: BTreeSet::new(),
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Dial {
                who,
                number,
                is_urgent,
                can,
            } => {
                let number = number.get(self.dialled);
                self.dial(anyone(who), number, is_urgent, can);
            }
            Action::InVain { who, number, count } => {
                self.last_leg += 1;
                let number = number.get(&EMERGENCY_NUMBERS);
                let event = SignalEvent::InVain {
                    record: record_of(theirs(self.last_leg)),
                    from: anyone(who),
                    address: whence(&anyone(who), place("101", 1).address),
                    is_at_home: self.last_leg.is_multiple_of(2),
                    dialled: Dialled::parse(number).unwrap(),
                    count,
                };
                self.sip.says[index(Lane::Emergency)].push_back(event);
            }
            Action::Talk {
                who,
                number,
                is_urgent,
                can,
            } => {
                let (extension, n) = *who.get(&PHONES[..5]);
                let from = Caller::Device(device(extension, n));
                let number = number.get(&self.dialled[..3]);
                self.dial(from, number, is_urgent, can);
                self.settle();
                let mut legs = self.sip.legs.iter();
                let called = legs.find(|(_, leg)| leg.state == State::IsCalled);
                if let Some(leg) = called.map(|(leg, _)| *leg) {
                    self.sip.touch(leg, Does::Answer { can: Some("80") });
                }
                self.settle();
            }
            Action::Touch { leg, does } => {
                let legs: Vec<_> = self.sip.legs.keys().copied().collect();
                if !legs.is_empty() {
                    self.sip.touch(*leg.get(&legs), does);
                }
            }
            Action::SoundFails { leg } => {
                let legs: Vec<_> = self.sound.legs.keys().copied().collect();
                if !legs.is_empty() {
                    self.sound.fails(*leg.get(&legs));
                }
            }
            Action::Register { phone, contact } => {
                let (extension, n) = *phone.get(&PHONES);
                // Two phones never have the same one.
                let new = ContactId(contact * 10_000 + place(extension, n).contact.0);
                self.sip.says[1].push_back(SignalEvent::Registered {
                    device: device(extension, n),
                    contact: new,
                    address: place(extension, n).address,
                });
                // Some do not reply later on, and some of those are back after that.
                let states: &[_] = match contact % 4 {
                    2 => &[ContactState::Failed],
                    3 => &[ContactState::Failed, ContactState::Alive],
                    _ => &[],
                };
                for state in states {
                    let (contact, state) = (new, *state);
                    self.sip.says[1].push_back(SignalEvent::Contact { contact, state });
                }
            }
            Action::Unregister { phone } => {
                let (extension, n) = *phone.get(&PHONES);
                let device = device(extension, n);
                self.sip.says[1].push_back(SignalEvent::Unregistered { device });
            }
            Action::Site { large } => {
                self.site = if large { &self.large } else { &self.small }.clone();
                let site = self.site.clone();
                self.step(Input::Site(site));
            }
            Action::Arrives { queue } => {
                self.arrives(queue.index(8));
            }
            Action::Settle => self.settle(),
            Action::Rest => self.rest(),
            Action::Wait { milliseconds } => self.wait(Duration::from_millis(milliseconds)),
            Action::Due => self.due(),
            // A call that breaks gives its places back, and the ledger does not think of that.
            Action::Break { .. } if self.bench.exchange.most_legs < limits::LEGS => {}
            Action::Break { after } => self.bench.exchange.fuse = Some(after),
        }
    }

    /// Calls come in with everything that sip lets through, and also with what it should not.
    fn dial(&mut self, from: Caller, number: &str, is_urgent: bool, can: Option<&str>) {
        let is_for_help = EMERGENCY_NUMBERS.contains(&number);
        let urgent = self
            .sip
            .legs
            .keys()
            .filter(|leg| leg.lane == Lane::Emergency && leg.maker == Maker::Signalling);
        if is_for_help && urgent.count() >= MOST_IN_NEED {
            return;
        }
        self.last_leg += 1;
        let lane = if is_urgent || is_for_help {
            Lane::Emergency
        } else {
            Lane::Ordinary
        };
        let leg = LegId {
            lane,
            ..theirs(self.last_leg)
        };
        let dialled = Dialled::parse(number).unwrap();
        self.sip.call(leg, from, dialled, can);
    }

    fn wait(&mut self, time: Duration) {
        self.bench.now += time;
        self.due();
    }

    fn due(&mut self) {
        let now = self.bench.now;
        let exchange = &self.bench.exchange;
        let is_past = |due: Option<Duration>| due.is_some_and(|due| due <= now);
        let is_due = is_past(exchange.next_due());
        // What has waited to be written can have been counted since.
        let is_sure = exchange.fuse.is_none() && !is_past(exchange.crowd.next_due());
        let out = self.step(Input::Due);
        assert!(is_due || out.is_empty(), "nothing was due");
        assert!(!is_due || !is_sure || !out.is_empty(), "due for nothing");
        let next = self.bench.exchange.next_due();
        assert!(next.is_none_or(|next| next > now));
    }

    fn settle(&mut self) {
        while (0..8).any(|queue| self.arrives(queue)) {}
    }

    /// Says whether there was anything in the queue.
    fn arrives(&mut self, queue: usize) -> bool {
        let lane = queue % 2;
        match queue / 2 {
            0 => {
                let Some(event) = self.sip.says[lane].pop_front() else {
                    return false;
                };
                self.step(Input::Signal(event));
            }
            1 => {
                let Some(event) = self.sound.says[lane].pop_front() else {
                    return false;
                };
                self.step(Input::Sound(event));
            }
            2 => {
                let Some(order) = self.to_sip[lane].pop_front() else {
                    return false;
                };
                self.sip.does(order);
            }
            _ => {
                let Some(order) = self.to_sound[lane].pop_front() else {
                    return false;
                };
                let answers = match &order {
                    SoundOrder::TakeAnswer { leg, .. } => Some(*leg),
                    _ => None,
                };
                let is_good = self.sound.does(order);
                if let Some(leg) = answers {
                    self.are_late.remove(&leg);
                    self.are_wrong.remove(&leg);
                    self.are_wrong.extend((!is_good).then_some(leg));
                }
            }
        }
        true
    }

    fn stop(&mut self) {
        self.has_stopped = true;
        self.step(Input::Stop);
        assert!(self.bench.is_empty());
    }

    /// Those that talk in a call: who called, and who answered.
    fn talking(&self) -> Vec<(LegId, LegId)> {
        let talks = |leg: &Ledger| leg.in_sound && leg.is_joined && !leg.is_pair;
        let legs = self.ledger.iter().filter(|(_, leg)| talks(leg));
        legs.filter_map(|(id, leg)| Some((leg.caller?, *id)))
            .collect()
    }

    fn calm(&mut self) {
        let can_all = Reply::Yes {
            can: "80",
            all: true,
        };
        for _ in 0..100 {
            self.settle();
            let legs: Vec<_> = self.sip.legs.keys().copied().collect();
            let mut has_replied = false;
            for leg in legs {
                has_replied |= self.sip.reply(leg, can_all);
            }
            if has_replied {
                continue;
            }
            let calls = self.bench.exchange.calls.values();
            let mut calls = calls.filter(|call| call.is_joined());
            if calls.all(|call| call.until() == self.ends_of(call.record.n)) {
                return;
            }
            // Some have to wait before they can try again.
            self.wait(Duration::from_secs(4));
        }
        panic!("they never agree");
    }

    /// When a call of two phones that talk is over.
    fn ends_of(&self, n: u64) -> Duration {
        let mut legs = self.ledger.values();
        let caller = legs.find(|leg| leg.call == n && leg.caller.is_none());
        caller.unwrap().ends
    }

    /// Each call comes to rest. After that, one of the two wants something new, and gets it, and
    /// they hear each other, whatever has happened before.
    fn rest(&mut self) {
        self.calm();
        self.check_rest();
        let mut wanted = BTreeMap::new();
        for (caller, phone) in self.talking() {
            let leg = if self.last_leg.is_multiple_of(2) {
                caller
            } else {
                phone
            };
            self.sip.offer(leg, Some("80"), false);
            let round = self.sip.legs[&leg].round.as_ref();
            wanted.insert(leg, round.unwrap().theirs());
        }
        self.calm();
        let talking = self.talking();
        for (caller, phone) in &talking {
            for leg in [caller, phone] {
                self.are_wrong.remove(leg);
                let agreed = self.sip.legs[leg].agreed.as_ref();
                let theirs = agreed.map(|(_, theirs, _)| theirs.clone());
                if let Some(wanted) = wanted.get(leg) {
                    assert_eq!(*wanted, theirs);
                    self.are_late.remove(leg);
                }
            }
        }
        self.check_rest();
        for (caller, phone) in talking {
            let [one, other] = [caller, phone].map(|leg| {
                let agreed = self.sound.legs[&leg].agreed();
                speaks(&agreed.unwrap())
            });
            assert_eq!(one, other);
        }
    }

    /// Nothing is open, and each phone thinks what sound thinks.
    fn check_rest(&self) {
        for call in self.bench.exchange.calls.values() {
            self.sound.check_music(call);
        }
        for (caller, phone) in self.talking() {
            for (leg, other) in [(caller, phone), (phone, caller)] {
                let known = &self.bench.exchange.legs[&leg];
                assert_eq!((known.asks, known.opens), (None, None));
                let (sip, sound) = (&self.sip.legs[&leg], &self.sound.legs[&leg]);
                assert!(sip.round.is_none(), "{sip:?}");
                assert_eq!(sound.joined, Some(other));
                if !self.are_wrong.contains(&leg) && !self.are_late.contains(&leg) {
                    assert_eq!(sip.agreed, sound.agreed(), "{leg:?}");
                }
            }
        }
    }

    /// Hands one thing to the exchange, and checks what it does and what it has afterwards.
    fn step(&mut self, input: Input) -> Vec<Output> {
        let is_armed = self.bench.exchange.fuse.is_some();
        let must = self.record(&input);
        let caught = self.bench.exchange.caught();
        let out = self.bench.handle(input.clone());
        let has_broken = is_armed && self.bench.exchange.fuse.is_none();
        let caught = self.bench.exchange.caught() - caught;
        assert_eq!(caught, u64::from(has_broken), "{input:?}");
        for output in &out {
            self.follow(output);
        }
        if matches!(input, Input::Due) {
            // Its round has taken too long, and the phone may still answer.
            let withdrawn = out.iter().filter_map(|output| match output {
                Output::Sound(SoundOrder::Withdraw { leg, .. }) => Some(*leg),
                _ => None,
            });
            self.are_late.extend(withdrawn);
        }
        self.check(&input, &must, &out, has_broken);
        self.compare();
        for output in out.clone() {
            match output {
                Output::Signal(order) => {
                    if let SignalOrder::Check { lane, .. } = order {
                        self.sip.is_checked(lane);
                    }
                    self.to_sip[index(order.lane())].push_back(order);
                }
                Output::Sound(order) => self.to_sound[index(order.lane())].push_back(order),
                Output::Journal(..) => {}
                Output::Message(order) => panic!("nobody keeps messages: {order:?}"),
                Output::Tell(event) => panic!("nothing to tell yet: {event:?}"),
            }
        }
        out
    }

    /// Writes down an event, unless its leg is dead, and says what it has to lead to.
    fn record(&mut self, input: &Input) -> Must {
        self.taken.clear();
        self.over.clear();
        for (id, leg) in self.ledger.iter().filter(|(_, leg)| leg.in_sound) {
            self.taken.entry(leg.call).or_insert((id.lane, 0)).1 += 1;
        }
        let leg = match input {
            Input::Due => return self.expected_of_due(),
            Input::Stop => {
                self.over = self.listeners().map(|(leg, _)| leg).collect();
                let all = self.journal.iter().map(|n| (*n, Cause::HungUp));
                return Must::End(all.collect());
            }
            Input::Site(_) => return self.expected_of_site(),
            Input::Signal(SignalEvent::Called {
                leg,
                from,
                is_at_home,
                dialled,
                sdp,
                ..
            }) => {
                let mut new = Ledger {
                    in_signalling: true,
                    ..Ledger::default()
                };
                let first = match (self.expected_of(leg.lane, from, dialled), from) {
                    (Err(Must::Emergency { .. }), _) => {
                        let is_first = self.asks_for_help(from, *is_at_home, 1);
                        let plea = self.pleads(from, *is_at_home, sdp.is_some());
                        let why = plea.as_ref().err().copied();
                        if let Ok(plea) = plea {
                            // Its number is not in the journal.
                            self.began += 1;
                            new.call = self.began;
                            new.said.extend(sdp.clone().map(|sdp| (T0, sdp)));
                            new.help = Some(plea);
                        }
                        Some(Must::Emergency { is_first, why })
                    }
                    (Ok(target), Caller::Device(device)) => {
                        new.call = self.began + 1;
                        new.device = Some(device.clone());
                        new.said.extend(sdp.clone().map(|sdp| (T0, sdp)));
                        new.way = Some(target);
                        None
                    }
                    (Ok(target), _) => panic!("a stranger gets to {target:?}"),
                    (Err(must), _) => Some(must),
                };
                assert!(self.ledger.insert(*leg, new).is_none());
                return first
                    .unwrap_or_else(|| Must::End(self.goes_on(*leg).into_iter().collect()));
            }
            Input::Signal(SignalEvent::InVain {
                from,
                is_at_home,
                count,
                ..
            }) => {
                return match from {
                    Caller::Trunk(_) => Must::Nothing,
                    Caller::Device(_) | Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) => {
                        Must::WriteDown {
                            count: *count,
                            is_first: self.asks_for_help(from, *is_at_home, *count),
                        }
                    }
                };
            }
            Input::Signal(event) => match leg_of(event) {
                Some(leg) => leg,
                None => {
                    self.record_place(event);
                    return Must::Nothing;
                }
            },
            Input::Sound(
                SoundEvent::Ours { leg, .. }
                | SoundEvent::NoNews { leg, .. }
                | SoundEvent::Unusable { leg, .. }
                | SoundEvent::Ready { leg }
                | SoundEvent::Direction { leg, .. }
                | SoundEvent::Failed { leg },
            ) => *leg,
            other => panic!("{other:?}"),
        };
        if !self.is_alive(leg) {
            return Must::Nothing;
        }
        if self.ledger[&leg].help.is_some() {
            if self.record_help(leg, input) {
                self.over.insert(leg);
            }
            return Must::End(BTreeMap::new());
        }
        if matches!(input, Input::Signal(SignalEvent::Confirmed { .. })) {
            return Must::Nothing;
        }
        if matches!(input, Input::Signal(SignalEvent::Rings { .. })) {
            let caller = self.ledger[&leg].caller.unwrap();
            let caller = self.ledger.get_mut(&caller).unwrap();
            if let Some(time) = caller.ring_for.take() {
                caller.rings_until = self.bench.now + time;
            }
        }
        let known = self.ledger.get_mut(&leg).unwrap();
        let is_pair = known.is_pair;
        let why = match input {
            Input::Signal(event) => match known.hears(event) {
                Heard::Reply => return Must::Reply,
                Heard::Offer if is_pair => return Must::Reply,
                Heard::Offer | Heard::GoesOn => None,
                Heard::Ends(why) => Some(why),
            },
            Input::Sound(SoundEvent::Ours { id, sdp, .. }) => {
                known.made.insert(*id, sdp.clone());
                known.is_asked &= *id != T0;
                None
            }
            Input::Sound(SoundEvent::NoNews { .. }) => {
                assert!(known.is_joined, "{leg:?} has agreed on nothing yet");
                None
            }
            Input::Sound(SoundEvent::Direction { .. }) => None,
            Input::Sound(SoundEvent::Failed { .. }) => Some(Cause::Broken),
            // What was agreed before still counts, if anything was.
            _ => (!known.is_joined).then_some(Cause::NoCodec),
        };
        match why {
            Some(why) => Must::End(self.lost(leg, why).into_iter().collect()),
            None if is_pair => Must::Nothing,
            None => Must::End(BTreeMap::new()),
        }
    }

    /// Somebody who has called for help hears or says something. Says whether that is the end.
    fn record_help(&mut self, leg: LegId, input: &Input) -> bool {
        let now = self.bench.now;
        let known = self.ledger.get_mut(&leg).unwrap();
        let is_told = known.is_told;
        match input {
            Input::Signal(SignalEvent::Transfer { .. } | SignalEvent::Confirmed { .. }) => false,
            Input::Signal(event) => {
                let is_over = matches!(known.hears(event), Heard::Ends(_));
                let help = known.help.as_mut().unwrap();
                match event {
                    SignalEvent::Accepted { id: T0, .. } => {
                        help.goes_on_by = Some(now + limits::SENTENCE_READY_WITHIN);
                    }
                    // It has never said where it listens.
                    SignalEvent::Rejected { id: T0, .. } => return true,
                    _ => {}
                }
                is_over
            }
            Input::Sound(SoundEvent::Ours { id, sdp, .. }) => {
                known.made.insert(*id, sdp.clone());
                false
            }
            Input::Sound(SoundEvent::Ready { .. }) => {
                let help = known.help.as_mut().unwrap();
                help.is_ready = true;
                if is_told {
                    help.goes_on_by = None;
                }
                false
            }
            Input::Sound(SoundEvent::Direction { .. }) => false,
            Input::Sound(SoundEvent::Unusable { .. }) => !is_told,
            Input::Sound(SoundEvent::Failed { .. }) => true,
            other => panic!("{other:?}"),
        }
    }

    /// What somebody finds who calls for help now. The error is what the phone is told if it hears
    /// nothing.
    fn pleads(
        &mut self,
        from: &Caller,
        is_at_home: bool,
        has_offered: bool,
    ) -> Result<Plea, Cause> {
        if self.has_stopped {
            return Err(Cause::NoTrunk);
        }
        let whose = whose(from, is_at_home);
        let own = self
            .listeners()
            .filter(|(_, it)| it.has_place && it.whose == whose);
        let own: Vec<_> = own.map(|(leg, _)| leg).collect();
        let most = if whose.0.is_some() { 2 } else { 1 };
        let has_all = own.len() == most;
        // Nobody can prove a name that they have given, and nobody here is silent for long enough.
        let is_over_tls = whose == (None, true);
        // All are at the same address, and the one with the lowest number has called first.
        let gives_way = own.into_iter().min().filter(|_| has_all && !is_over_tls);
        // So of all others, only one that something broken has let in has no place.
        let given_up = self
            .listeners()
            .filter(|(_, it)| !it.has_place && it.whose == whose && !is_over_tls);
        let mut over: BTreeSet<_> = given_up.map(|(leg, _)| leg).collect();
        over.extend(gives_way);
        if over.is_empty() && self.free(Lane::Emergency) == 0 {
            return Err(Cause::Full);
        }
        self.over = over;
        Ok(Plea {
            whose,
            has_place: !has_all || gives_way.is_some(),
            has_offered,
            is_ready: false,
            goes_on_by: Some(self.bench.now + limits::SENTENCE_READY_WITHIN),
            ends: self.bench.now + limits::SENTENCE_TIME,
            is_up: true,
        })
    }

    /// Those who hear that there is no line, or will in a moment.
    fn listeners(&self) -> impl Iterator<Item = (LegId, &Plea)> {
        let all = self.ledger.iter().filter(|(_, leg)| leg.in_sound);
        all.filter_map(|(id, leg)| Some((*id, leg.help.as_ref()?)))
    }

    /// So many calls for help. Says whether they are the first ones of whoever that is.
    fn asks_for_help(&mut self, from: &Caller, is_at_home: bool, count: u32) -> bool {
        self.for_help += count;
        self.have_called.insert(whose(from, is_at_home))
    }

    fn record_place(&mut self, event: &SignalEvent) {
        match event {
            SignalEvent::Contact {
                contact,
                state: ContactState::Failed,
            } => {
                self.silent.insert(*contact);
            }
            SignalEvent::Contact { contact, .. } | SignalEvent::Registered { contact, .. } => {
                self.silent.remove(contact);
            }
            _ => {}
        }
    }

    /// How many legs are free in this lane now.
    fn free(&self, lane: Lane) -> usize {
        let most = match lane {
            Lane::Emergency => limits::EMERGENCY_LEGS,
            Lane::Ordinary => limits::LEGS,
        };
        let taken = self.taken.values().filter(|(its, _)| *its == lane);
        let taken: usize = taken.map(|(_, count)| count).sum();
        most.min(self.bench.exchange.most_legs) - taken
    }

    /// Where a new call goes first, or what happens to it if it is none.
    fn expected_of(&self, lane: Lane, from: &Caller, dialled: &Dialled) -> Result<Target, Must> {
        let is_phone = !matches!(from, Caller::Trunk(_));
        if is_phone && EMERGENCY_NUMBERS.contains(&dialled.as_str()) {
            return Err(Must::Emergency {
                is_first: false,
                why: None,
            });
        }
        // There is no line here, so none of them can have this call.
        if !is_phone {
            return Err(Must::TurnAway(match (lane, self.has_stopped) {
                (Lane::Emergency, _) => Cause::NotAllowed,
                (Lane::Ordinary, true) => Cause::Full,
                (Lane::Ordinary, false) => Cause::NoTrunk,
            }));
        }
        if self.has_stopped {
            return Err(Must::Refuse(Cause::Full));
        }
        let mut devices = self.site.extensions.iter().flat_map(|e| &e.devices);
        let Caller::Device(id) = from else {
            return Err(Must::Refuse(Cause::NotAllowed));
        };
        if !devices.any(|device| device.id == *id) {
            return Err(Must::Refuse(Cause::NotAllowed));
        }
        let mut extensions = self.site.extensions.iter();
        let called = extensions.find(|e| e.number.as_str() == dialled.as_str());
        let target = match called {
            Some(extension) => Target::Extension(extension.id),
            None if dialled.as_str() == "600" => Target::Group(GroupId(1)),
            None => return Err(Must::Refuse(Cause::NotFound)),
        };
        let is_theirs = |leg: &LegId, known: &Ledger| {
            let is_caller = known.in_sound && known.caller.is_none();
            leg.lane == Lane::Ordinary && is_caller && known.device.as_ref() == Some(id)
        };
        let calls = self
            .ledger
            .iter()
            .filter(|(leg, known)| is_theirs(leg, known));
        let has_enough =
            lane == Lane::Ordinary && calls.count() == limits::CALLS_STARTED_PER_DEVICE;
        if has_enough {
            return Err(Must::Refuse(Cause::DeviceFull));
        }
        if self.free(lane) == 0 {
            return Err(Must::Refuse(Cause::Full));
        }
        Ok(target)
    }

    /// Finds the next phones that have to ring for this caller, or the end of its call.
    fn goes_on(&mut self, caller: LegId) -> Option<(u64, Cause)> {
        let site = self.site.clone();
        // Its phones have stopped, and only the caller is left.
        let (n, lane) = (self.ledger[&caller].call, caller.lane);
        self.taken.insert(n, (lane, 1));
        let free = self.free(lane);
        let places = &self.bench.exchange.places;
        let known = self.ledger.get_mut(&caller).unwrap();
        let find = |id: &ExtensionId| site.extensions.iter().find(|it| it.id == *id);
        while let Some(target) = known.way.take() {
            if known.steps == limits::TARGET_STEPS {
                break;
            }
            known.steps += 1;
            let is_group = matches!(target, Target::Group(_));
            let (extensions, seconds) = match target {
                Target::Extension(id) => {
                    let Some(it) = find(&id) else { break };
                    known.way.clone_from(&it.then);
                    (vec![it], it.seconds)
                }
                Target::Group(_) => {
                    let it = &site.groups[0];
                    known.way.clone_from(&it.then);
                    let mut members = it.members.clone();
                    let mut seen = BTreeSet::new();
                    members.retain(|id| seen.insert(*id));
                    (members.iter().filter_map(find).collect(), it.seconds)
                }
                Target::Outside { then, .. } => {
                    known.way = then.map(|then| *then);
                    continue;
                }
                _ => break,
            };
            let caller = known.device.as_ref();
            let is_caller = |it: &Device| Some(&it.id) == caller;
            // Whoever calls a group is no member of it for that call, and no way leads back to them.
            let no_own = is_group || known.steps > 1;
            let is_out = |it: &Extension| it.away || no_own && it.devices.iter().any(is_caller);
            let here: Vec<_> = extensions.iter().filter(|it| !is_out(it)).collect();
            if here.is_empty() {
                known.reasons.push(Cause::NoAnswer);
            }
            let mut phones = Vec::new();
            for (who, extension) in here.into_iter().enumerate() {
                let others = extension.devices.iter().filter(|it| !is_caller(it));
                for id in others.map(|it| &it.id) {
                    let is_silent = places.get(id).map(|it| self.silent.contains(&it.contact));
                    phones.extend(is_silent.map(|is_silent| (who, is_silent, id.clone())));
                }
            }
            if phones.is_empty() {
                continue;
            }
            if free == 0 {
                known.reasons.push(Cause::Full);
                continue;
            }
            let most = free.saturating_sub(40).max(5).min(free).min(32);
            known.wanted = choose(phones, most);
            known.ring_for = Some(Duration::from_secs(seconds.into()));
            known.rings_until = self.bench.now + limits::RINGS_WITHIN;
            self.taken.insert(n, (lane, 1 + known.wanted.len()));
            return None;
        }
        self.taken.remove(&n);
        // The reason that says most to the caller, and the first one of those.
        let order: [&[Cause]; 4] = [
            &[Cause::Busy],
            &[Cause::NoCodec],
            &[Cause::Broken, Cause::HungUp],
            &[Cause::NoAnswer, Cause::Full],
        ];
        let reasons = &known.reasons;
        let first = |whys: &&[Cause]| reasons.iter().copied().find(|why| whys.contains(why));
        let why = order.iter().find_map(first).unwrap_or(Cause::Offline);
        Some((known.call, why))
    }

    fn expected_of_due(&mut self) -> Must {
        let now = self.bench.now;
        let over = self.listeners().filter(|(_, help)| help.until() <= now);
        self.over = over.map(|(leg, _)| leg).collect();
        // One after the other in this order, and what one gives back the next one can have.
        let turns = self.bench.exchange.timers.iter().map(|(_, n)| *n);
        let turns: Vec<_> = turns.collect();
        let mut callers: Vec<_> = self.callers().collect();
        callers.sort_by_key(|caller| {
            let n = self.ledger[caller].call;
            turns.iter().position(|turn| *turn == n)
        });
        let mut ends = BTreeMap::new();
        for caller in callers {
            let leg = &self.ledger[&caller];
            let is_tried = self.phones_of(caller).any(|(_, phone)| phone.is_tried);
            let (until, why) = match (leg.is_joined, is_tried) {
                (true, _) => (leg.ends, Some(Cause::TooLong)),
                (false, true) => (leg.ends, Some(Cause::Broken)),
                (false, false) => (leg.rings_until, None),
            };
            if until > self.bench.now {
                continue;
            }
            if let Some(why) = why {
                self.taken.remove(&leg.call);
                ends.insert(leg.call, why);
                continue;
            }
            let known = self.ledger.get_mut(&caller).unwrap();
            match known.ring_for {
                // Whatever was before, someone could have answered for the whole time.
                None => known.reasons = vec![Cause::NoAnswer],
                Some(_) => known.reasons.push(Cause::NoAnswer),
            }
            ends.extend(self.goes_on(caller));
        }
        Must::End(ends)
    }

    /// Everyone who has no place in the new site, or a new password, is out of their calls, but
    /// not in the lane of calls to emergency services.
    fn expected_of_site(&mut self) -> Must {
        let devices = |site: &Site| -> Vec<_> {
            let devices = site.extensions.iter().flat_map(|e| &e.devices);
            let devices = devices.map(|device| (device.id.clone(), device.digest.clone()));
            devices.collect()
        };
        let (old, new) = (devices(&self.bench.exchange.site), devices(&self.site));
        let is_removed = |leg: &Ledger| {
            let stays = |id: &DeviceId| {
                let mut same = new.iter().filter(|device| old.contains(device));
                same.any(|(device, _)| device == id)
            };
            leg.device.as_ref().is_some_and(|device| !stays(device))
        };
        let callers = self.callers().filter(|leg| leg.lane == Lane::Ordinary);
        let callers: Vec<_> = callers.collect();
        let mut ends = BTreeMap::new();
        for caller in callers {
            let phones = self.phones_of(caller);
            let phones = phones.filter(|(_, phone)| is_removed(phone));
            let mut removed: Vec<_> = phones.map(|(id, _)| id).collect();
            if is_removed(&self.ledger[&caller]) {
                removed = vec![caller];
            }
            for leg in removed {
                ends.extend(self.lost(leg, Cause::DeviceRemoved));
            }
        }
        Must::End(ends)
    }

    /// Those that wait or talk.
    fn callers(&self) -> impl Iterator<Item = LegId> {
        let is_caller = |leg: &Ledger| {
            leg.in_sound && leg.caller.is_none() && !leg.is_pair && leg.help.is_none()
        };
        let legs = self.ledger.iter().filter(move |(_, leg)| is_caller(leg));
        legs.map(|(id, _)| *id)
    }

    /// This one cannot go on. Gives the end of the call if that is over too.
    fn lost(&mut self, leg: LegId, why: Cause) -> Option<(u64, Cause)> {
        let known = self.ledger.get_mut(&leg).unwrap();
        known.is_lost = true;
        let n = known.call;
        let Some(caller) = known.caller.filter(|_| !known.is_joined) else {
            self.taken.remove(&n);
            return Some((n, why));
        };
        self.ledger.get_mut(&caller).unwrap().reasons.push(why);
        if self.phones_of(caller).any(|(_, phone)| !phone.is_lost) {
            self.taken.get_mut(&n).unwrap().1 -= 1;
            return None;
        }
        self.goes_on(caller)
    }

    fn is_alive(&self, leg: LegId) -> bool {
        self.ledger.get(&leg).is_some_and(|leg| leg.in_sound)
    }

    /// Those that still ring or talk.
    fn phones_of(&self, caller: LegId) -> impl Iterator<Item = (LegId, &Ledger)> {
        let of_this = move |leg: &Ledger| leg.caller == Some(caller) && leg.in_sound;
        let legs = self.ledger.iter().filter(move |(_, leg)| of_this(leg));
        legs.map(|(id, leg)| (*id, leg))
    }

    /// The one whose answer has to be looked at now.
    fn next_to_try(&self, caller: LegId) -> Option<LegId> {
        let is_tried = self.phones_of(caller).any(|(_, phone)| phone.is_tried);
        if is_tried || self.ledger[&caller].is_asked {
            return None;
        }
        let mut phones = self.phones_of(caller);
        let next = phones.find(|(_, phone)| phone.answer.is_some());
        next.map(|(id, _)| id)
    }

    /// Follows one order, and refuses those that the others could not carry out.
    fn follow(&mut self, output: &Output) {
        match output {
            Output::Signal(order) => self.follow_signal(order),
            Output::Sound(order) => self.follow_sound(order),
            Output::Journal(Store::Calls, Entry::Began { record, .. }) => {
                self.began += 1;
                assert_eq!(self.numbers.insert(*record, self.began), None);
                assert!(self.journal.insert(self.began));
            }
            Output::Journal(Store::Calls, Entry::Rings { record, extensions }) => {
                let n = self.numbers[record];
                assert!(self.journal.contains(&n));
                let mut legs = self.ledger.values_mut();
                let caller = legs.find(|leg| leg.call == n && leg.caller.is_none());
                caller.unwrap().named.extend(extensions);
            }
            Output::Journal(Store::Calls, Entry::Ended { record, .. }) => {
                assert!(self.journal.remove(&self.numbers[record]));
            }
            Output::Journal(Store::Emergency, Entry::Emergency { record, more, .. }) => {
                assert!(self.written.insert(*record), "it is written twice");
                self.more += more;
            }
            other => panic!("{other:?}"),
        }
    }

    /// A leg that sip has.
    fn in_signalling(&mut self, leg: LegId) -> &mut Ledger {
        let known = self.ledger.get_mut(&leg).unwrap();
        assert!(known.in_signalling, "sip does not have {leg:?}");
        known
    }

    fn follow_signal(&mut self, order: &SignalOrder) {
        match order {
            SignalOrder::Call {
                leg,
                record,
                to,
                sdp,
                ..
            } => {
                let known = self.ledger.get_mut(leg).unwrap();
                assert!(known.in_sound && !known.in_signalling);
                assert_eq!(known.caller.map(record_of), Some(*record));
                assert_eq!(known.made.get(&U0), Some(sdp));
                known.in_signalling = true;
                let Destination::Contact { device, .. } = to else {
                    panic!("{to:?}");
                };
                assert_eq!(known.device.as_ref(), Some(device));
            }
            SignalOrder::Progress { leg, .. } => {
                let known = self.in_signalling(*leg);
                assert!(!known.is_told && !known.rings);
                known.rings = true;
            }
            SignalOrder::Answer { leg, shown, sdp } => {
                let now = self.bench.now;
                let known = self.in_signalling(*leg);
                let is_heard = known.is_joined || known.help.is_some();
                assert!(is_heard, "{leg:?} could speak to nobody");
                assert!(shown.is_none() || known.help.is_some());
                assert!(!known.is_told && !known.is_asked);
                assert_eq!(known.made.get(&T0), Some(sdp));
                known.is_told = true;
                if let Some(help) = &mut known.help {
                    // One that wanted our offer has to answer it.
                    help.goes_on_by = (!help.has_offered).then_some(now + PATIENCE);
                }
            }
            SignalOrder::End { leg, .. } => self.in_signalling(*leg).in_signalling = false,
            SignalOrder::Offer { leg, id, sdp } => {
                let known = self.in_signalling(*leg);
                assert!(known.is_joined && id.by == Side::Us);
                assert_eq!(known.made.get(id), Some(sdp));
            }
            SignalOrder::Accept { leg, id, sdp } => {
                let known = self.in_signalling(*leg);
                assert_eq!(known.asks.take(), Some(*id));
                assert_eq!(known.made.get(id), Some(sdp));
            }
            SignalOrder::Reject { leg, id, .. } => {
                assert_eq!(self.in_signalling(*leg).asks.take(), Some(*id));
            }
            SignalOrder::TransferResult { leg, .. } | SignalOrder::Ask { leg } => {
                self.in_signalling(*leg);
            }
            SignalOrder::LetThrough { .. } => {}
            SignalOrder::Check { lane, legs } => {
                let known = self.ledger.iter().filter(|(_, leg)| leg.in_signalling);
                let known = known.map(|(id, _)| id).filter(|leg| leg.lane == *lane);
                assert!(legs.iter().eq(known));
            }
        }
    }

    fn follow_sound(&mut self, order: &SoundOrder) {
        match order {
            SoundOrder::Open { leg, kind, .. } => {
                let known = self.ledger.entry(*leg).or_default();
                assert!(!known.in_sound);
                // A phone is opened before sip knows it, and a caller after.
                assert_eq!(known.in_signalling, leg.maker == Maker::Signalling);
                known.in_sound = true;
                if leg.maker == Maker::Exchange {
                    let phone = everyone().find(|(extension, n)| {
                        let signed_in_from = place(extension, *n).address;
                        *kind == SoundKind::Desk { signed_in_from }
                    });
                    let (extension, n) = phone.unwrap();
                    known.device = Some(device(extension, n));
                }
            }
            SoundOrder::Close { leg } => {
                let known = self.ledger.get_mut(leg).unwrap();
                assert!(known.in_sound, "{leg:?} was closed already");
                known.in_sound = false;
            }
            // There is nobody else in a call for help.
            SoundOrder::MakeOffer {
                leg, like: None, ..
            }
            | SoundOrder::MakeAnswer {
                leg, like: None, ..
            } => assert!(self.is_alive(*leg) && self.ledger[leg].help.is_some()),
            SoundOrder::Play {
                leg,
                clips,
                repeat: true,
            } => {
                assert!(self.is_alive(*leg));
                let known = &self.ledger[leg];
                let clip = match known.help {
                    Some(_) => Clip::NoEmergency,
                    None => Clip::Hold,
                };
                assert!(known.help.is_some() || known.is_joined);
                assert_eq!(*clips, [clip]);
            }
            SoundOrder::Silence { leg } => {
                assert!(self.is_alive(*leg) && self.ledger[leg].is_joined);
            }
            SoundOrder::MakeOffer { leg, id, like } => {
                let like = like.unwrap();
                assert!(self.is_alive(*leg) && self.is_alive(like));
                if leg.maker == Maker::Exchange && *id == U0 {
                    let call = self.ledger[&like].call;
                    let known = self.ledger.get_mut(leg).unwrap();
                    assert!(known.caller.is_none() && known.made.is_empty());
                    known.caller = Some(like);
                    known.call = call;
                    let device = known.device.clone().unwrap();
                    let caller = self.ledger.get_mut(&like).unwrap();
                    assert!(caller.rung.insert(device), "it rings twice");
                } else {
                    self.follow_ours(*leg, *id, like, false);
                }
            }
            SoundOrder::MakeAnswer { leg, id, like } => {
                let like = like.unwrap();
                assert!(self.is_alive(*leg) && self.is_alive(like));
                self.follow_ours(*leg, *id, like, true);
            }
            SoundOrder::TakeOffer { leg, id, sdp } => {
                assert!(self.is_alive(*leg));
                let known = &self.ledger[leg];
                assert_eq!(known.said.get(id), Some(sdp));
                assert!(known.is_joined || known.help.is_some() || *id == T0);
            }
            SoundOrder::TakeAnswer { leg, id, sdp } => {
                assert!(self.is_alive(*leg));
                let known = &self.ledger[leg];
                if known.is_joined || known.help.is_some() {
                    assert_eq!(known.said.get(id), Some(sdp));
                    return;
                }
                assert_eq!((*id, Some(sdp)), (U0, known.answer.as_ref()));
                let caller = known.caller.unwrap();
                assert_eq!(self.next_to_try(caller), Some(*leg));
                self.ledger.get_mut(leg).unwrap().is_tried = true;
                self.ledger.get_mut(&caller).unwrap().ends = self.bench.now + PATIENCE;
            }
            SoundOrder::Withdraw { leg, .. } => assert!(self.is_alive(*leg)),
            SoundOrder::Join { a, b } => {
                assert_eq!(self.ledger[b].caller, Some(*a));
                assert!(!self.ledger[a].is_told && self.ledger[b].is_tried);
                self.ledger.get_mut(a).unwrap().ends = self.bench.now + limits::LONGEST_CALL;
                match &self.bench.answered[&record_of(*a)] {
                    link::Party::Extension { device, .. } => {
                        assert_eq!(self.ledger[b].device.as_ref(), Some(device));
                    }
                    other => panic!("{other:?}"),
                }
                for leg in [a, b] {
                    let leg = self.in_signalling(*leg);
                    assert!(leg.in_sound && !leg.is_joined);
                    leg.is_joined = true;
                }
            }
            SoundOrder::Check { lane, legs } => {
                let known = self.ledger.iter().filter(|(_, leg)| leg.in_sound);
                let known = known.map(|(id, _)| id).filter(|leg| leg.lane == *lane);
                assert!(legs.iter().eq(known));
            }
            other => panic!("{other:?}"),
        }
    }

    /// Sound makes something for a phone that fits what the other one can do.
    fn follow_ours(&mut self, leg: LegId, id: OfferId, like: LegId, is_answer: bool) {
        let other = &self.ledger[&like];
        let known = &self.ledger[&leg];
        if known.is_joined {
            assert!(other.is_joined);
            assert!(known.caller == Some(like) || other.caller == Some(leg));
            return;
        }
        // It is for the caller, about the one that has answered.
        assert_eq!((id, other.caller), (T0, Some(leg)));
        assert!(other.is_tried && !known.is_asked && !known.is_told);
        assert_eq!(known.said.contains_key(&T0), is_answer);
        self.ledger.get_mut(&leg).unwrap().is_asked = true;
    }

    fn check(&mut self, input: &Input, must: &Must, out: &[Output], has_broken: bool) {
        let context = format!("{input:?} has to lead to {must:?} and not to {out:?}");
        let ends = out.iter().filter_map(|output| match output {
            Output::Journal(_, Entry::Ended { record, why, .. }) => {
                Some((self.numbers[record], *why))
            }
            _ => None,
        });
        let ends: BTreeMap<_, _> = ends.collect();
        let mut expected = BTreeMap::new();
        let mut can_break = false;
        let is_right = match must {
            Must::Nothing => out.is_empty(),
            Must::Reply => {
                // Whether that is possible is asked apart from the call.
                can_break = matches!(input, Input::Signal(SignalEvent::Transfer { .. }));
                let [Output::Signal(order)] = out else {
                    panic!("{context}");
                };
                matches!(
                    order,
                    SignalOrder::Reject { .. } | SignalOrder::TransferResult { .. }
                )
            }
            Must::Emergency { is_first, why } => {
                can_break = true;
                let Input::Signal(SignalEvent::Called { leg, .. }) = input else {
                    panic!("{context}");
                };
                let told = out.iter().find_map(|output| match output {
                    Output::Signal(SignalOrder::End { leg: ended, why }) => {
                        (ended == leg).then_some(*why)
                    }
                    _ => None,
                });
                // The phone comes first.
                let entries = out
                    .iter()
                    .skip_while(|it| !matches!(it, Output::Journal(..)));
                let entries: Vec<_> = entries.cloned().collect();
                let has_place = self.listener(*leg).map(|it| it.has_place);
                if has_broken && (has_place == Some(false) || told == Some(Cause::Full)) {
                    // Whoever has a place may not be known then, and nobody gives way.
                    self.over.clear();
                }
                if has_broken && let Some(has_place) = has_place {
                    let known = self.ledger.get_mut(leg).unwrap();
                    known.help.as_mut().unwrap().has_place = has_place;
                }
                (told == *why || has_broken && told.is_some())
                    && is_written_down(input, &entries, has_broken, *is_first, 1)
            }
            Must::WriteDown { count, is_first } => {
                can_break = true;
                is_written_down(input, out, has_broken, *is_first, *count)
            }
            Must::Refuse(why) => {
                can_break = true;
                expected.insert(self.began, *why);
                let Output::Signal(SignalOrder::End { why: told, .. }) = &out[0] else {
                    panic!("{context}");
                };
                told == why || has_broken && *told == Cause::Broken
            }
            Must::TurnAway(why) => {
                can_break = true;
                let [Output::Signal(SignalOrder::End { why: told, .. })] = out else {
                    panic!("{context}");
                };
                told == why || has_broken && *told == Cause::Broken
            }
            Must::End(ends) => {
                can_break = true;
                expected = ends.clone();
                true
            }
        };
        assert!(is_right && (can_break || !has_broken), "{context}");
        for caller in self.ledger.values_mut() {
            let (wanted, rung) = (mem::take(&mut caller.wanted), mem::take(&mut caller.rung));
            assert!(has_broken || wanted == rung, "{context}: {wanted:?} ring");
            let whose: BTreeSet<_> = rung.iter().map(owner).collect();
            let mut named = mem::take(&mut caller.named);
            named.sort();
            assert!(whose.into_iter().eq(named), "{context}");
        }

        // Whoever hears that there is no line goes on with that, except those that have to end, one
        // that has broken, and one that has never said anything useful.
        let mut unexpected = 0;
        for (id, leg) in &mut self.ledger {
            let Some(help) = leg.help.as_mut().filter(|help| help.is_up) else {
                continue;
            };
            help.is_up = leg.in_sound;
            if help.is_up == self.over.contains(id) {
                let sound = self.sound.legs.get(id);
                let is_silent = leg.is_told && sound.is_none_or(|leg| !leg.has_agreed());
                unexpected += usize::from(help.is_up || !is_silent);
            }
        }
        assert!(unexpected <= usize::from(has_broken), "{context}");

        let pairs: Vec<_> = self.bench.exchange.pairs.keys().copied().collect();
        let mut others: BTreeSet<_> = expected.keys().chain(ends.keys()).copied().collect();
        others.retain(|n| expected.get(n) != ends.get(n));
        // Two phones talk, and only now it is certain that one of them has never said anything
        // useful.
        others.retain(|n| {
            let is_silent = ends.get(n) == Some(&Cause::NoCodec) && self.is_silent(*n);
            expected.contains_key(n) || !is_silent
        });
        assert!(others.len() <= usize::from(has_broken), "{context}");
        for n in others.iter().filter(|n| !pairs.contains(n)) {
            assert_eq!(ends.get(n), Some(&Cause::Broken), "{context}");
            // Two that could go on may not lose an emergency call because of a fault. They cannot if
            // one of them has not said yet where it listens.
            let told = out.iter().filter(|output| {
                let Output::Signal(SignalOrder::End { leg, .. }) = output else {
                    return false;
                };
                let known = &self.ledger[leg];
                known.call == *n && known.is_joined && leg.lane == Lane::Emergency
            });
            assert!(told.count() < 2 || self.is_silent(*n), "{context}");
        }
        for (id, leg) in &mut self.ledger {
            if leg.in_sound && !leg.is_pair && pairs.contains(&leg.call) {
                assert!(
                    has_broken && leg.is_joined && leg.in_signalling,
                    "{context}"
                );
                assert_eq!(id.lane, Lane::Emergency);
                leg.is_pair = true;
            }
        }
    }

    fn is_silent(&self, n: u64) -> bool {
        let legs = self.ledger.iter().filter(|(_, leg)| leg.call == n);
        let mut legs = legs.filter(|(_, leg)| leg.is_joined);
        legs.any(|(id, _)| !self.sound.legs[id].has_agreed())
    }

    fn listener(&self, leg: LegId) -> Option<&Listener> {
        let known = self.bench.exchange.legs.get(&leg)?;
        let help = self.bench.exchange.help.get(&known.call)?;
        Some(&help.listener)
    }

    /// What the exchange has is what the ledger says.
    fn compare(&self) {
        let Exchange {
            calls,
            help,
            pairs,
            legs,
            timers,
            next_check,
            crowd,
            ..
        } = &self.bench.exchange;

        let mut seen = BTreeSet::new();
        for (n, call) in calls {
            for party in call.parties() {
                let leg = party.leg.id;
                assert!(seen.insert(leg), "{leg:?} is in two calls");
                assert_eq!(legs[&leg], Known::new(*n, party, true));
                assert_eq!(self.ledger[&leg].is_joined, call.is_joined());
            }
        }
        for (n, help) in help {
            let party = help.caller();
            let leg = party.leg.id;
            assert!(seen.insert(leg), "{leg:?} is in two calls");
            assert_eq!(legs[&leg], Known::new(*n, party, true));
            self.compare_help(leg, help);
        }
        for (id, known) in legs {
            let leg = &self.ledger[id];
            assert_eq!(leg.is_pair, pairs.contains_key(&known.call));
            assert_eq!(leg.is_pair, !seen.contains(id));
            assert_eq!(known.call, leg.call);
            assert_eq!(known.leg.in_signalling, leg.in_signalling);
            assert!(known.leg.in_sound);
            assert_eq!(known.asks, leg.asks);
        }
        let alive = self.ledger.iter().filter(|(_, leg)| leg.in_sound);
        assert!(alive.map(|(id, _)| id).eq(legs.keys()));
        let open: BTreeSet<_> = calls.keys().chain(pairs.keys()).copied().collect();
        assert_eq!(self.journal, open);

        let expected = calls.iter().map(|(n, call)| (call.until(), *n));
        let expected = expected.chain(help.iter().map(|(n, help)| (help.until(), *n)));
        let expected: BTreeSet<_> = expected.collect();
        assert_eq!(*timers, expected);
        let first = expected.iter().map(|(until, _)| *until);
        let check = (!self.has_stopped).then_some(*next_check);
        let first = first.chain(check).chain(crowd.next_due()).min();
        assert_eq!(self.bench.exchange.next_due(), first);
        assert!(*next_check <= self.bench.now + CHECK_EVERY);

        for (id, leg) in &self.ledger {
            if !leg.in_sound {
                assert!(!leg.in_signalling, "{id:?} still rings or talks");
            } else if let Some(caller) = leg.caller {
                assert!(self.is_alive(caller), "{id:?} rings for nobody");
                assert_eq!(leg.call, self.ledger[&caller].call);
                assert!(!leg.rings || self.ledger[&caller].rings);
                assert!(!leg.is_lost);
                let is_ready = leg.made.contains_key(&U0);
                assert!(leg.in_signalling || !is_ready, "{id:?} does not ring");
            } else if leg.help.is_none() {
                self.compare_caller(*id, leg);
            }
        }
    }

    fn compare_help(&self, id: LegId, help: &Help) {
        let leg = &self.ledger[&id];
        let plea = leg.help.as_ref().unwrap();
        assert_eq!(help.listener.has_place, plea.has_place);
        // The phone has its answer as soon as it is of any use.
        let can_begin = plea.is_ready || !plea.has_offered;
        assert_eq!(leg.is_told, leg.made.contains_key(&T0) && can_begin);
        // Nothing makes it longer, and a round can only make it shorter.
        assert!(help.until() <= plea.until());
        if self.bench.exchange.legs[&id].opens.is_none() {
            assert_eq!(help.until(), plea.until());
        }
    }

    fn compare_caller(&self, id: LegId, leg: &Ledger) {
        assert!(!leg.is_lost);
        let phones: Vec<_> = self.phones_of(id).collect();
        assert!(!phones.is_empty(), "{id:?} waits for nobody");
        if leg.is_joined {
            assert_eq!(phones.len(), 1, "one talks and others ring");
        } else {
            assert_eq!(self.next_to_try(id), None, "it waits for nothing");
        }
        if leg.is_pair {
            return;
        }
        let until = self.bench.exchange.calls[&leg.call].until();
        let is_tried = phones.iter().any(|(_, phone)| phone.is_tried);
        match (leg.is_joined, is_tried) {
            (true, _) => {
                assert!(until <= leg.ends);
                let is_open = leg.asks.is_some() || phones[0].1.asks.is_some();
                assert!(!is_open || until <= self.bench.now + PATIENCE);
            }
            (false, true) => {
                assert!(leg.is_asked, "{id:?} has to be told");
                assert_eq!(until, leg.ends);
            }
            (false, false) => assert_eq!(until, leg.rings_until),
        }
    }

    /// Nothing is left, neither here nor there.
    fn check_empty(&self) {
        assert!(self.bench.is_empty());
        assert!(self.sip.legs.is_empty(), "{:?}", self.sip.legs);
        assert!(self.sound.legs.is_empty(), "{:?}", self.sound.legs);
        assert!(self.journal.is_empty());
        let mut legs = self.ledger.values();
        assert!(legs.all(|leg| !leg.in_sound && !leg.in_signalling));
        // Whoever has called for help is written down or counted.
        assert_eq!(self.bench.exchange.crowd.next_due(), None);
        let written = u32::try_from(self.written.len()).unwrap();
        assert_eq!(written + self.more, self.for_help);
    }
}

/// With whom a call for help counts: a phone at its home or elsewhere, or a stranger.
fn whose(from: &Caller, is_at_home: bool) -> (Option<DeviceId>, bool) {
    match from {
        Caller::Device(id) => (Some(id.clone()), is_at_home),
        Caller::Stranger(WayIn::LocalNetwork) | Caller::Trunk(_) => (None, false),
        // Those are others, however many come in the other way.
        Caller::Stranger(WayIn::Tls(_)) => (None, true),
    }
}

/// Whether this is what the journal has to hear at once about a call for help, or about so many. It
/// can be nothing, but not for the first one of somebody. After a fault only the office is missing.
fn is_written_down(
    input: &Input,
    entries: &[Output],
    has_broken: bool,
    is_first: bool,
    count: u32,
) -> bool {
    let Input::Signal(
        SignalEvent::Called { record: call, .. } | SignalEvent::InVain { record: call, .. },
    ) = input
    else {
        panic!("{input:?}");
    };
    match entries {
        [] => !is_first,
        [Output::Journal(Store::Emergency, entry)] => {
            let Entry::Emergency {
                record,
                office,
                more,
                waited: 0,
                ..
            } = entry
            else {
                panic!("{entry:?}");
            };
            record == call && (office.is_some() || has_broken) && *more >= count - 1
        }
        _ => false,
    }
}

/// Another leg of whoever has this one, for a transfer. Now and then it is that of somebody else.
fn another_of(exchange: &Exchange, leg: LegId, which: Index) -> Option<LegId> {
    let device = |leg: LegId| {
        let call = exchange.calls.get(&exchange.legs.get(&leg)?.call)?;
        call.device_at(leg)
    };
    let own = device(leg);
    let all = exchange.legs.keys().copied();
    let (mine, others): (Vec<_>, Vec<_>) = all
        .filter(|other| *other != leg)
        .partition(|other| device(*other) == own);
    let from = match mine.is_empty() || which.index(10) == 0 {
        true => others,
        false => mine,
    };
    (!from.is_empty()).then(|| *which.get(&from))
}

/// What it means that a phone has done something.
enum Heard {
    GoesOn,
    Offer,
    /// It wants something that needs an answer at once.
    Reply,
    Ends(Cause),
}

impl Ledger {
    fn hears(&mut self, event: &SignalEvent) -> Heard {
        match event {
            SignalEvent::Rings { early, .. } => {
                assert!(self.caller.is_some() && !self.is_tried);
                self.rings = true;
                self.early = early.clone().or(self.early.take());
            }
            SignalEvent::Answered { sdp, .. } => {
                assert!(self.caller.is_some() && !self.is_tried);
                self.answer = sdp.clone().or(self.early.take());
                if self.answer.is_none() {
                    return Heard::Ends(Cause::NoCodec);
                }
            }
            SignalEvent::Refused { why, .. } => {
                self.in_signalling = false;
                return Heard::Ends(match why {
                    Refusal::Busy | Refusal::Declined => Cause::Busy,
                    Refusal::NoCodec => Cause::NoCodec,
                    _ => Cause::Offline,
                });
            }
            SignalEvent::Gone { why, .. } => {
                self.in_signalling = false;
                return Heard::Ends(match why {
                    Gone::HungUp | Gone::Cancelled => Cause::HungUp,
                    Gone::Lost | Gone::Broken => Cause::Broken,
                });
            }
            SignalEvent::Offered { id, sdp, .. } => {
                assert_eq!(self.asks.replace(*id), None);
                self.said.extend(sdp.clone().map(|sdp| (*id, sdp)));
                return Heard::Offer;
            }
            SignalEvent::Accepted { id, sdp, .. } => {
                self.said.insert(*id, sdp.clone());
            }
            SignalEvent::Rejected { leg, id, why } => {
                if self.asks == Some(*id) {
                    self.asks = None;
                }
                let is_silent = *why == Rejection::NoReply && id.by == Side::Us;
                if is_silent && leg.lane == Lane::Ordinary {
                    return Heard::Ends(Cause::Broken);
                }
            }
            SignalEvent::Transfer { .. } => return Heard::Reply,
            other => panic!("{other:?}"),
        }
        Heard::GoesOn
    }
}

/// What an event has to lead to.
#[derive(Debug)]
enum Must {
    Nothing,
    /// The phone hears that it cannot have that.
    Reply,
    /// The first call for help of somebody has its entry at once. Without a reason, the phone hears
    /// that there is no line.
    Emergency {
        is_first: bool,
        why: Option<Cause>,
    },
    /// So many calls for help that nobody could take.
    WriteDown {
        count: u32,
        is_first: bool,
    },
    Refuse(Cause),
    /// A call on a line. The same, but the journal hears nothing of it.
    TurnAway(Cause),
    /// These calls end, and no other one.
    End(BTreeMap<u64, Cause>),
}

/// The leg that something in a call is about.
fn leg_of(event: &SignalEvent) -> Option<LegId> {
    match event {
        SignalEvent::Trying { leg }
        | SignalEvent::Rings { leg, .. }
        | SignalEvent::Answered { leg, .. }
        | SignalEvent::Refused { leg, .. }
        | SignalEvent::Gone { leg, .. }
        | SignalEvent::Confirmed { leg }
        | SignalEvent::Asked { leg, .. }
        | SignalEvent::Offered { leg, .. }
        | SignalEvent::Accepted { leg, .. }
        | SignalEvent::Rejected { leg, .. }
        | SignalEvent::Transfer { leg, .. } => Some(*leg),
        SignalEvent::Called { .. }
        | SignalEvent::Registered { .. }
        | SignalEvent::Unregistered { .. }
        | SignalEvent::Contact { .. }
        | SignalEvent::Trunk { .. }
        | SignalEvent::InVain { .. } => None,
    }
}

/// How a day ends. Nothing may be left after any of them.
#[derive(Debug, Clone)]
enum Evening {
    EveryoneHangsUp,
    /// And nobody does anything any more.
    TimePasses,
    /// The program is told to stop after so many of the actions. The rest goes on around it.
    Stop {
        after: Index,
    },
}

fn evening() -> impl Strategy<Value = Evening> {
    prop_oneof![
        Just(Evening::EveryoneHangsUp),
        Just(Evening::TimePasses),
        any::<Index>().prop_map(|after| Evening::Stop { after }),
    ]
}

/// Everything happens in this order, and nothing is left in the end.
fn day(actions: Vec<Action>, evening: &Evening) {
    day_in(Town::new(), actions, evening);
}

fn day_in(mut town: Town, actions: Vec<Action>, evening: &Evening) {
    let stop = match evening {
        Evening::Stop { after } => Some(after.index(actions.len())),
        _ => None,
    };
    for (n, action) in actions.into_iter().enumerate() {
        if stop == Some(n) {
            town.stop();
        }
        town.act(action);
    }
    town.settle();
    if let Evening::TimePasses = evening {
        // As often as phones can ring in one call, and longer than any of them does.
        let ringing = [Duration::from_secs(20); limits::TARGET_STEPS];
        for longest in ringing.into_iter().chain([PATIENCE, limits::LONGEST_CALL]) {
            town.wait(longest);
            town.settle();
        }
        // Only phones without a call can still talk.
        assert!(town.bench.exchange.calls.is_empty());
        assert!(town.bench.exchange.help.is_empty());
        // What has waited to be written is written by now.
        for _ in 0..2 {
            town.wait(limits::RECORD_SELDOM);
            town.settle();
        }
        assert_eq!(town.bench.exchange.crowd.next_due(), None);
    }
    if stop.is_none() {
        // Also those who hear only now that they have been called.
        while !town.sip.legs.is_empty() {
            let legs: Vec<_> = town.sip.legs.keys().copied().collect();
            for leg in legs {
                town.sip.touch(leg, Does::End(Gone::HungUp));
            }
            town.settle();
        }
    }
    town.stop();
    town.check_empty();
}

/// `PROPTEST_CASES` can ask for more.
fn at_least(cases: u32) -> ProptestConfig {
    ProptestConfig::with_cases(ProptestConfig::default().cases.max(cases))
}

proptest! {
    #![proptest_config(at_least(4000))]

    #[test]
    fn any_order_of_events(
        actions in prop::collection::vec(action(), 1..150),
        evening in evening(),
    ) {
        day(actions, &evening);
    }
}

proptest! {
    #![proptest_config(at_least(2000))]

    #[test]
    fn phones_that_do_not_know_what_they_want(
        calls in prop::collection::vec(talk(), 1..3),
        actions in prop::collection::vec(undecided(), 1..150),
        evening in evening(),
    ) {
        let rest = [Action::Rest];
        day(calls.into_iter().chain(actions).chain(rest).collect(), &evening);
    }
}

proptest! {
    #![proptest_config(at_least(500))]

    /// Every phone of a large group could ring, and there is hardly any room.
    #[test]
    fn a_crowd_in_a_small_house(
        most_legs in 0..100_usize,
        silent in prop::collection::vec(any::<Index>(), 0..40),
        actions in prop::collection::vec(action(), 1..60),
        evening in evening(),
    ) {
        day_in(Town::crowded(most_legs, &silent), actions, &evening);
    }
}

proptest! {
    #![proptest_config(at_least(2000))]

    #[test]
    fn many_call_for_help_at_once(
        actions in prop::collection::vec(action(), 1..150),
        evening in evening(),
    ) {
        day_in(Town::in_need(), actions, &evening);
    }
}
