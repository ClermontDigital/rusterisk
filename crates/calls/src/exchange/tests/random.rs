//! A whole office where everything happens that can, in any order.
//!
//! Stand-ins for `crates/sip` and `crates/sound` do what those two promise. What they and the
//! exchange tell each other waits in queues. Each queue keeps its order, and nothing is certain
//! about the order between two of them, so messages about one leg cross all the time.
//!
//! `Ledger` knows only what has gone in and out. After every step it is compared with what the
//! exchange has.

use std::collections::{BTreeSet, VecDeque};

use proptest::{prelude::*, sample::Index};
use types::EMERGENCY_NUMBERS;

use super::*;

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
const NUMBERS: [&str; 9] = [
    "101", "102", "103", "103", "103", "104", "555", "000", "911",
];

#[derive(Debug, Clone)]
enum Action {
    Dial {
        who: Index,
        number: Index,
        offers: bool,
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
    /// The first message of one queue arrives. Sound cannot always do what it is asked.
    Arrives {
        queue: Index,
        works: bool,
    },
    /// Everything that is under way arrives.
    Settle,
    Wait {
        seconds: u64,
    },
    /// Without a reason.
    Due,
}

#[derive(Debug, Clone, Copy)]
enum Does {
    Ring { early: bool },
    Answer { sdp: bool },
    Refuse(Refusal),
    End(Gone),
    Offer,
    Transfer,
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
    prop_oneof![
        3 => any::<bool>().prop_map(|early| Does::Ring { early }),
        6 => prop::bool::weighted(0.8).prop_map(|sdp| Does::Answer { sdp }),
        3 => refusal.prop_map(Does::Refuse),
        2 => gone.prop_map(Does::End),
        1 => Just(Does::Offer),
        1 => Just(Does::Transfer),
    ]
}

fn action() -> impl Strategy<Value = Action> {
    let index = any::<Index>;
    prop_oneof![
        6 => (index(), index(), prop::bool::weighted(0.95))
            .prop_map(|(who, number, offers)| Action::Dial { who, number, offers }),
        24 => (index(), does()).prop_map(|(leg, does)| Action::Touch { leg, does }),
        1 => index().prop_map(|leg| Action::SoundFails { leg }),
        2 => (index(), 0..1000_u64)
            .prop_map(|(phone, contact)| Action::Register { phone, contact }),
        1 => index().prop_map(|phone| Action::Unregister { phone }),
        1 => any::<bool>().prop_map(|large| Action::Site { large }),
        40 => (index(), prop::bool::weighted(0.8))
            .prop_map(|(queue, works)| Action::Arrives { queue, works }),
        8 => Just(Action::Settle),
        2 => (0..20_u64).prop_map(|seconds| Action::Wait { seconds }),
        1 => Just(Action::Due),
    ]
}

/// What a leg is to the outside.
#[derive(Debug, Default)]
struct Ledger {
    /// Whether the exchange has told sip about it, or the other way round, and nobody its end.
    in_signalling: bool,
    in_sound: bool,
    /// For a phone that is called: who calls.
    caller: Option<LegId>,
    /// The sound that sip has to be told.
    offer: Option<Sdp>,
    early: Option<Sdp>,
    rings: bool,
    /// The phone was the first to answer, or the caller has been told that someone did.
    is_answered: bool,
    is_joined: bool,
    /// For a caller: why phones have stopped ringing.
    reasons: Vec<Cause>,
    /// For a caller: when the time is up.
    until: Duration,
}

/// A leg as sip has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SipLeg {
    Calls,
    IsCalled,
    Talks,
}

struct Town {
    bench: Bench,
    large: Arc<Site>,
    small: Arc<Site>,
    site: Arc<Site>,
    ledger: BTreeMap<LegId, Ledger>,
    /// Numbers of calls that have begun and not ended.
    journal: BTreeSet<u64>,
    began: u64,

    sip: BTreeMap<LegId, SipLeg>,
    sound: BTreeSet<LegId>,
    last_leg: u64,
    offers: u32,
    has_stopped: bool,
    /// Emergency legs first, because they have queues of their own.
    from_sip: [VecDeque<SignalEvent>; 2],
    from_sound: VecDeque<SoundEvent>,
    to_sip: [VecDeque<SignalOrder>; 2],
    to_sound: VecDeque<SoundOrder>,
}

impl Town {
    fn new() -> Self {
        let large = Arc::new(site());
        let mut small = site();
        small.extensions.retain(|e| e.number.as_str() != "102");
        small.extensions[1].devices.remove(1);
        Self {
            bench: Bench::new(),
            site: large.clone(),
            large,
            small: Arc::new(small),
            ledger: BTreeMap::new(),
            journal: BTreeSet::new(),
            began: 0,
            sip: BTreeMap::new(),
            sound: BTreeSet::new(),
            last_leg: 0,
            offers: 0,
            has_stopped: false,
            from_sip: Default::default(),
            from_sound: VecDeque::new(),
            to_sip: Default::default(),
            to_sound: VecDeque::new(),
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Dial {
                who,
                number,
                offers,
            } => self.dial(who, number, offers),
            Action::Touch { leg, does } => {
                let legs: Vec<_> = self.sip.keys().copied().collect();
                if !legs.is_empty() {
                    self.touch(*leg.get(&legs), does);
                }
            }
            Action::SoundFails { leg } => {
                let legs: Vec<_> = self.sound.iter().copied().collect();
                if !legs.is_empty() {
                    let leg = *leg.get(&legs);
                    self.from_sound.push_back(SoundEvent::Failed { leg });
                }
            }
            Action::Register { phone, contact } => {
                let (extension, n) = *phone.get(&PHONES);
                self.from_sip[1].push_back(SignalEvent::Registered {
                    device: device(extension, n),
                    contact: ContactId(contact),
                    address: place(extension, n).address,
                });
            }
            Action::Unregister { phone } => {
                let (extension, n) = *phone.get(&PHONES);
                let device = device(extension, n);
                self.from_sip[1].push_back(SignalEvent::Unregistered { device });
            }
            Action::Site { large } => {
                self.site = if large { &self.large } else { &self.small }.clone();
                let site = self.site.clone();
                assert_eq!(self.step(Input::Site(site)), []);
            }
            Action::Arrives { queue, works } => {
                self.arrives(queue.index(6), works);
            }
            Action::Settle => self.settle(),
            Action::Wait { seconds } => {
                self.bench.now += Duration::from_secs(seconds);
                self.due();
            }
            Action::Due => self.due(),
        }
    }

    /// Calls come in with everything that sip lets through, and also with what it should not.
    fn dial(&mut self, who: Index, number: Index, offers: bool) {
        let from = match who.index(20) {
            0 => Caller::Stranger,
            1 => Caller::Trunk(TrunkId(1)),
            n => {
                let (extension, n) = PHONES[(n - 2) % PHONES.len()];
                Caller::Device(device(extension, n))
            }
        };
        let dialled = Dialled::parse(NUMBERS[number.index(NUMBERS.len())]).unwrap();
        self.last_leg += 1;
        let is_emergency = EMERGENCY_NUMBERS.contains(&dialled.as_str());
        let (queue, lane) = if is_emergency {
            (0, Lane::Emergency)
        } else {
            (1, Lane::Ordinary)
        };
        let leg = LegId {
            lane,
            ..theirs(self.last_leg)
        };
        self.sip.insert(leg, SipLeg::Calls);
        self.from_sip[queue].push_back(SignalEvent::Called {
            leg,
            from,
            address: place("101", 1).address,
            dialled,
            sdp: offers.then(|| sdp(&format!("offer of {}", leg.n))),
        });
    }

    fn touch(&mut self, leg: LegId, does: Does) {
        let state = self.sip[&leg];
        let text = |what: &str| sdp(&format!("{what} of {}", leg.n));
        let event = match (does, state) {
            (Does::Ring { early }, SipLeg::IsCalled) => {
                let early = early.then(|| text("early sound"));
                SignalEvent::Rings { leg, early }
            }
            (Does::Answer { sdp }, SipLeg::IsCalled) => {
                self.sip.insert(leg, SipLeg::Talks);
                let sdp = sdp.then(|| text("answer"));
                SignalEvent::Answered { leg, sdp }
            }
            (Does::Refuse(why), SipLeg::IsCalled) => {
                self.sip.remove(&leg);
                SignalEvent::Refused { leg, code: 0, why }
            }
            (Does::End(why), _) => {
                self.sip.remove(&leg);
                SignalEvent::Gone { leg, why }
            }
            (Does::Offer, SipLeg::Talks) => {
                self.offers += 1;
                let (by, n) = (Side::Them, self.offers);
                let id = OfferId { by, n };
                let sdp = Some(text("another offer"));
                SignalEvent::Offered { leg, id, sdp }
            }
            (Does::Transfer, SipLeg::Talks) => SignalEvent::Transfer {
                leg,
                to: Dialled::parse("103").unwrap(),
                joining: None,
            },
            _ => return,
        };
        let queue = usize::from(leg.lane == Lane::Ordinary);
        self.from_sip[queue].push_back(event);
    }

    fn due(&mut self) {
        let is_due = self
            .bench
            .exchange
            .next_due()
            .is_some_and(|due| due <= self.bench.now);
        let out = self.step(Input::Due);
        assert_eq!(is_due, !out.is_empty());
        let next = self.bench.exchange.next_due();
        assert!(next.is_none_or(|next| next > self.bench.now));
    }

    fn settle(&mut self) {
        while (0..6).any(|queue| self.arrives(queue, true)) {}
    }

    /// Says whether there was anything in the queue.
    fn arrives(&mut self, queue: usize, works: bool) -> bool {
        match queue {
            0 | 1 => {
                let Some(event) = self.from_sip[queue].pop_front() else {
                    return false;
                };
                self.step(Input::Signal(event));
            }
            2 => {
                let Some(event) = self.from_sound.pop_front() else {
                    return false;
                };
                self.step(Input::Sound(event));
            }
            3 | 4 => {
                let Some(order) = self.to_sip[queue - 3].pop_front() else {
                    return false;
                };
                self.sip_does(order);
            }
            _ => {
                let Some(order) = self.to_sound.pop_front() else {
                    return false;
                };
                self.sound_does(order, works);
            }
        }
        true
    }

    fn stop(&mut self) {
        self.has_stopped = true;
        self.step(Input::Stop);
        assert!(self.bench.is_empty());
    }

    fn sip_does(&mut self, order: SignalOrder) {
        match order {
            SignalOrder::Call { leg, .. } => {
                assert_eq!(self.sip.insert(leg, SipLeg::IsCalled), None);
            }
            // Its own news about the end of this leg may be on the way.
            SignalOrder::End { leg, .. } => {
                self.sip.remove(&leg);
            }
            SignalOrder::Answer { leg, .. } => {
                if let Some(state) = self.sip.get_mut(&leg) {
                    *state = SipLeg::Talks;
                    self.from_sip[1].push_back(SignalEvent::Confirmed { leg });
                }
            }
            _ => {}
        }
    }

    fn sound_does(&mut self, order: SoundOrder, works: bool) {
        let (leg, id, is_ours) = match order {
            SoundOrder::Open { leg, .. } => {
                assert!(self.sound.insert(leg));
                return;
            }
            SoundOrder::Close { leg } => {
                assert!(self.sound.remove(&leg));
                return;
            }
            SoundOrder::MakeOffer { leg, id, .. } | SoundOrder::MakeAnswer { leg, id, .. } => {
                (leg, id, true)
            }
            SoundOrder::TakeOffer { leg, id, .. } | SoundOrder::TakeAnswer { leg, id, .. } => {
                (leg, id, false)
            }
            _ => return,
        };
        if !works {
            let why = Unusable::NoCommonCodec;
            self.from_sound
                .push_back(SoundEvent::Unusable { leg, id, why });
        } else if is_ours {
            let sdp = sdp(&format!("sound for {leg:?}"));
            self.from_sound.push_back(SoundEvent::Ours { leg, id, sdp });
        }
    }

    /// Hands one thing to the exchange, and checks what it does and what it has afterwards.
    fn step(&mut self, input: Input) -> Vec<Output> {
        let must = self.record(&input);
        let out = self.bench.handle(input.clone());
        for output in &out {
            self.follow(output, &must);
        }
        self.check_must(&input, &must, &out);
        self.compare();
        for output in out.clone() {
            match output {
                Output::Signal(order) => {
                    let is_emergency = matches!(order, SignalOrder::End { leg, .. }
                        if leg.lane == Lane::Emergency);
                    self.to_sip[usize::from(!is_emergency)].push_back(order);
                }
                Output::Sound(order) => self.to_sound.push_back(order),
                Output::Journal(..) => {}
                Output::Tell(event) => panic!("nothing to tell yet: {event:?}"),
            }
        }
        out
    }

    /// Writes down an event, unless its leg is dead, and says what it has to lead to.
    fn record(&mut self, input: &Input) -> Must {
        match input {
            Input::Due => self.expected_of_due(),
            Input::Stop => Must::FinishAll,
            Input::Signal(SignalEvent::Called {
                leg,
                from,
                dialled,
                sdp,
                ..
            }) => {
                let new = Ledger {
                    in_signalling: true,
                    ..Ledger::default()
                };
                assert!(self.ledger.insert(*leg, new).is_none());
                let must = self.expected_of(from, dialled, sdp.is_some());
                if let Must::Ring { .. } = must {
                    let until = self.bench.now + Settings::default().ring;
                    self.ledger.get_mut(leg).unwrap().until = until;
                }
                must
            }
            Input::Signal(SignalEvent::Rings { leg, early }) if self.is_ringing(*leg) => {
                let leg = self.ledger.get_mut(leg).unwrap();
                leg.rings = true;
                leg.early = early.clone().or(leg.early.take());
                Must::GoOn
            }
            Input::Signal(SignalEvent::Answered { leg, sdp }) if self.is_ringing(*leg) => {
                let known = self.ledger.get_mut(leg).unwrap();
                let Some(sdp) = sdp.clone().or(known.early.take()) else {
                    return self.lost(*leg, Cause::NoCodec);
                };
                known.is_answered = true;
                let caller = known.caller.unwrap();
                let until = self.bench.now + limits::LONGEST_CALL;
                self.ledger.get_mut(&caller).unwrap().until = until;
                Must::Take { leg: *leg, sdp }
            }
            Input::Signal(SignalEvent::Refused { leg, why, .. }) if self.is_alive(*leg) => {
                self.ledger.get_mut(leg).unwrap().in_signalling = false;
                let why = match why {
                    Refusal::Busy | Refusal::Declined => Cause::Busy,
                    Refusal::NoCodec => Cause::NoCodec,
                    _ => Cause::Offline,
                };
                self.lost(*leg, why)
            }
            Input::Signal(SignalEvent::Gone { leg, why }) if self.is_alive(*leg) => {
                self.ledger.get_mut(leg).unwrap().in_signalling = false;
                let why = match why {
                    Gone::HungUp | Gone::Cancelled => Cause::HungUp,
                    Gone::Lost | Gone::Broken => Cause::Broken,
                };
                self.lost(*leg, why)
            }
            Input::Sound(SoundEvent::Unusable { leg, .. }) if self.is_alive(*leg) => {
                self.lost(*leg, Cause::NoCodec)
            }
            Input::Sound(SoundEvent::Failed { leg }) if self.is_alive(*leg) => {
                self.lost(*leg, Cause::Broken)
            }
            Input::Sound(SoundEvent::Ours { leg, sdp, .. }) if self.is_alive(*leg) => {
                let known = self.ledger.get_mut(leg).unwrap();
                known.offer = Some(sdp.clone());
                Must::Say { leg: *leg }
            }
            Input::Signal(SignalEvent::Offered { leg, .. } | SignalEvent::Transfer { leg, .. })
                if self.is_alive(*leg) =>
            {
                Must::Reply
            }
            _ => Must::Nothing,
        }
    }

    fn expected_of(&self, from: &Caller, dialled: &Dialled, offers: bool) -> Must {
        if EMERGENCY_NUMBERS.contains(&dialled.as_str()) {
            return Must::Emergency;
        }
        if self.has_stopped {
            return Must::Refuse(Cause::Full);
        }
        let mut devices = self.site.extensions.iter().flat_map(|e| &e.devices);
        let Caller::Device(id) = from else {
            return Must::Refuse(Cause::NotAllowed);
        };
        if !devices.any(|device| device.id == *id) {
            return Must::Refuse(Cause::NotAllowed);
        }
        let mut extensions = self.site.extensions.iter();
        let Some(called) = extensions.find(|e| e.number.as_str() == dialled.as_str()) else {
            return Must::Refuse(Cause::NotFound);
        };
        if !offers {
            return Must::Refuse(Cause::NoCodec);
        }
        let places = &self.bench.exchange.places;
        let others = called.devices.iter().map(|device| &device.id);
        let phones = others.filter(|other| *other != id && places.contains_key(other));
        match phones.count() {
            0 => Must::Refuse(Cause::Offline),
            count => Must::Ring { count },
        }
    }

    fn expected_of_due(&self) -> Must {
        let is_due = |leg: &LegId| self.ledger[leg].until <= self.bench.now;
        let (answered, unanswered): (Vec<_>, Vec<_>) =
            self.callers().filter(is_due).partition(|caller| {
                let mut phones = self.phones_of(*caller);
                phones.any(|phone| self.ledger[&phone].is_answered)
            });
        Must::Due {
            unanswered: unanswered.len(),
            too_long: answered.len(),
        }
    }

    /// Those that wait or talk.
    fn callers(&self) -> impl Iterator<Item = LegId> {
        let is_caller = |leg: &Ledger| leg.in_sound && leg.caller.is_none();
        let legs = self.ledger.iter().filter(move |(_, leg)| is_caller(leg));
        legs.map(|(id, _)| *id)
    }

    fn lost(&mut self, leg: LegId, why: Cause) -> Must {
        let caller = self.ledger[&leg].caller;
        let Some(caller) = caller.filter(|_| !self.ledger[&leg].is_answered) else {
            return Must::Finish(why);
        };
        self.ledger.get_mut(&caller).unwrap().reasons.push(why);
        let others = self.phones_of(caller).filter(|other| *other != leg);
        if others.count() > 0 {
            return Must::Drop(leg);
        }
        let reasons = &self.ledger[&caller].reasons;
        let order = [Cause::Busy, Cause::NoCodec, Cause::Broken];
        let mut best = order.into_iter().filter(|why| reasons.contains(why));
        Must::Finish(best.next().unwrap_or(Cause::Offline))
    }

    fn is_alive(&self, leg: LegId) -> bool {
        self.ledger.get(&leg).is_some_and(|leg| leg.in_sound)
    }

    fn is_ringing(&self, leg: LegId) -> bool {
        self.is_alive(leg) && {
            let leg = &self.ledger[&leg];
            leg.caller.is_some() && !leg.is_answered
        }
    }

    /// Those that still ring or talk.
    fn phones_of(&self, caller: LegId) -> impl Iterator<Item = LegId> {
        let is_alive = |leg: &Ledger| leg.in_sound || leg.in_signalling;
        let of_this = move |leg: &Ledger| leg.caller == Some(caller) && is_alive(leg);
        let legs = self.ledger.iter().filter(move |(_, leg)| of_this(leg));
        legs.map(|(id, _)| *id)
    }

    /// Follows one order, and refuses those that the others could not carry out.
    fn follow(&mut self, output: &Output, must: &Must) {
        match output {
            Output::Signal(SignalOrder::Check { lane, legs }) => {
                let known = self.ledger.iter().filter(|(_, leg)| leg.in_signalling);
                let known = known.map(|(id, _)| id).filter(|leg| leg.lane == *lane);
                assert!(legs.iter().eq(known));
            }
            Output::Sound(SoundOrder::Check { lane, legs }) => {
                let known = self.ledger.iter().filter(|(_, leg)| leg.in_sound);
                let known = known.map(|(id, _)| id).filter(|leg| leg.lane == *lane);
                assert!(legs.iter().eq(known));
            }
            Output::Signal(order) => self.follow_signal(order),
            Output::Sound(order) => self.follow_sound(order, must),
            Output::Journal(Store::Calls, Entry::Began { n, .. }) => {
                assert_eq!(*n, self.began + 1);
                self.began = *n;
                assert!(self.journal.insert(*n));
            }
            Output::Journal(Store::Calls, Entry::Call { n, .. }) => {
                assert!(self.journal.remove(n));
            }
            Output::Journal(Store::Emergency, Entry::Emergency { .. }) => {}
            other => panic!("{other:?}"),
        }
    }

    fn follow_signal(&mut self, order: &SignalOrder) {
        match order {
            SignalOrder::Call { leg, sdp, .. } => {
                let known = self.ledger.get_mut(leg).unwrap();
                assert!(known.in_sound && !known.in_signalling);
                assert_eq!(known.offer.as_ref(), Some(sdp));
                known.in_signalling = true;
            }
            SignalOrder::Progress { leg, .. } => {
                let known = self.ledger.get_mut(leg).unwrap();
                assert!(known.in_signalling && !known.is_answered && !known.rings);
                known.rings = true;
            }
            SignalOrder::Answer { leg, sdp } => {
                let known = self.ledger.get_mut(leg).unwrap();
                assert!(known.in_signalling && !known.is_answered);
                assert_eq!(known.offer.as_ref(), Some(sdp));
                known.is_answered = true;
            }
            SignalOrder::End { leg, .. } => {
                let known = self.ledger.get_mut(leg).unwrap();
                assert!(known.in_signalling, "{leg:?} was over already");
                known.in_signalling = false;
            }
            SignalOrder::Reject { leg, .. } | SignalOrder::TransferResult { leg, .. } => {
                assert!(self.ledger[leg].in_signalling);
            }
            other => panic!("{other:?}"),
        }
    }

    fn follow_sound(&mut self, order: &SoundOrder, must: &Must) {
        match order {
            SoundOrder::Open { leg, .. } => {
                let known = self.ledger.entry(*leg).or_default();
                assert!(!known.in_sound);
                // A phone is opened before sip knows it, and a caller after.
                assert_eq!(known.in_signalling, leg.maker == Maker::Signalling);
                known.in_sound = true;
            }
            SoundOrder::Close { leg } => {
                let known = self.ledger.get_mut(leg).unwrap();
                assert!(known.in_sound, "{leg:?} was closed already");
                known.in_sound = false;
            }
            SoundOrder::MakeOffer { leg, like, .. } => {
                let caller = like.unwrap();
                assert!(self.is_alive(caller) && self.is_alive(*leg));
                self.ledger.get_mut(leg).unwrap().caller = Some(caller);
            }
            SoundOrder::TakeOffer { leg, .. } => assert!(self.is_alive(*leg)),
            SoundOrder::TakeAnswer { leg, sdp, .. } => {
                assert!(self.is_alive(*leg));
                let expected = Must::Take {
                    leg: *leg,
                    sdp: sdp.clone(),
                };
                assert_eq!(*must, expected);
            }
            SoundOrder::MakeAnswer { leg, like, .. } => {
                let phone = like.unwrap();
                assert!(self.is_alive(*leg) && self.is_alive(phone));
                assert_eq!(self.ledger[&phone].caller, Some(*leg));
            }
            SoundOrder::Join { a, b } => {
                assert_eq!(self.ledger[b].caller, Some(*a));
                for leg in [a, b] {
                    let leg = self.ledger.get_mut(leg).unwrap();
                    assert!(leg.in_sound && leg.in_signalling);
                    assert!(leg.is_answered && !leg.is_joined);
                    leg.is_joined = true;
                }
            }
            other => panic!("{other:?}"),
        }
    }

    fn check_must(&self, input: &Input, must: &Must, out: &[Output]) {
        let whys: Vec<_> = out
            .iter()
            .filter_map(|output| match output {
                Output::Journal(_, Entry::Call { why, .. }) => Some(*why),
                _ => None,
            })
            .collect();
        let calls = |order: fn(&SoundOrder) -> bool| {
            let sound = |output: &&Output| matches!(output, Output::Sound(o) if order(o));
            out.iter().filter(sound).count()
        };
        let context = format!("{input:?} has to lead to {must:?} and not to {out:?}");
        match must {
            Must::Nothing => assert!(out.is_empty(), "{context}"),
            Must::GoOn => assert!(whys.is_empty(), "{context}"),
            Must::Reply => assert!(
                matches!(
                    out,
                    [Output::Signal(
                        SignalOrder::Reject { .. } | SignalOrder::TransferResult { .. }
                    )]
                ),
                "{context}"
            ),
            Must::Emergency => {
                let [
                    Output::Signal(SignalOrder::End { why, .. }),
                    Output::Journal(Store::Emergency, _),
                ] = out
                else {
                    panic!("{context}");
                };
                assert_eq!(*why, Cause::NoTrunk);
            }
            Must::Refuse(why) | Must::Finish(why) => assert_eq!(whys, [*why], "{context}"),
            Must::Ring { count } => {
                assert!(whys.is_empty(), "{context}");
                let offers = calls(|order| matches!(order, SoundOrder::MakeOffer { .. }));
                assert_eq!(offers, *count, "{context}");
            }
            Must::Take { .. } => {
                assert!(whys.is_empty(), "{context}");
                let takes = calls(|order| matches!(order, SoundOrder::TakeAnswer { .. }));
                let makes = calls(|order| matches!(order, SoundOrder::MakeAnswer { .. }));
                assert_eq!((takes, makes), (1, 1), "{context}");
            }
            Must::Say { leg } => {
                let Some(Output::Signal(first)) = out.first() else {
                    panic!("{context}");
                };
                let is_right = match first {
                    SignalOrder::Call { leg: called, .. } => called == leg,
                    SignalOrder::Answer { leg: caller, .. } => {
                        caller == leg && matches!(out[1], Output::Sound(SoundOrder::Join { .. }))
                    }
                    _ => false,
                };
                assert!(is_right, "{context}");
            }
            Must::Drop(leg) => {
                assert_eq!(out.last(), Some(&close(*leg)), "{context}");
                assert!(out.len() <= 2, "{context}");
            }
            Must::FinishAll => {
                assert!(whys.iter().all(|why| *why == Cause::HungUp), "{context}");
            }
            Must::Due {
                unanswered,
                too_long,
            } => {
                let count = |why| whys.iter().filter(|known| **known == why).count();
                assert_eq!(count(Cause::NoAnswer), *unanswered, "{context}");
                assert_eq!(count(Cause::TooLong), *too_long, "{context}");
                assert_eq!(whys.len(), unanswered + too_long, "{context}");
            }
        }
    }

    /// What the exchange has is what the ledger says.
    fn compare(&self) {
        let Exchange {
            calls,
            legs,
            timers,
            ..
        } = &self.bench.exchange;

        let mut seen = BTreeSet::new();
        for (n, call) in calls {
            for leg in call.legs() {
                assert!(seen.insert(leg.id), "{:?} is in two calls", leg.id);
                assert_eq!(legs[&leg.id], (*n, leg.clone()));
                let known = &self.ledger[&leg.id];
                assert_eq!(known.in_signalling, leg.in_signalling);
                assert!(known.in_sound);
            }
        }
        assert!(seen.iter().eq(legs.keys()));
        let alive = self.ledger.iter().filter(|(_, leg)| leg.in_sound);
        assert!(seen.iter().eq(alive.map(|(id, _)| id)));

        let expected: BTreeSet<_> = calls.iter().map(|(n, call)| (call.until, *n)).collect();
        assert_eq!(*timers, expected);
        let first = self.callers().map(|caller| self.ledger[&caller].until);
        let check = (!self.has_stopped).then_some(self.bench.exchange.next_check);
        let first = first.chain(check).min();
        assert_eq!(self.bench.exchange.next_due(), first);
        assert!(self.journal.iter().eq(calls.keys()));

        for (id, leg) in &self.ledger {
            if !leg.in_sound {
                assert!(!leg.in_signalling, "{id:?} still rings or talks");
                continue;
            }
            if let Some(caller) = leg.caller {
                assert!(self.is_alive(caller), "{id:?} rings for nobody");
                assert_eq!(legs[id].0, legs[&caller].0);
                assert!(!leg.rings || self.ledger[&caller].rings);
                continue;
            }
            let phones: Vec<_> = self.phones_of(*id).collect();
            assert!(!phones.is_empty(), "{id:?} waits for nobody");
            let is_answered = |phone: &&LegId| self.ledger[phone].is_answered;
            if phones.iter().any(|phone| is_answered(&phone)) {
                assert_eq!(phones.len(), 1, "one talks and others ring");
            }
        }
    }

    /// Nothing is left, neither here nor there.
    fn check_empty(&self) {
        assert!(self.bench.is_empty());
        assert!(self.sip.is_empty(), "{:?}", self.sip);
        assert!(self.sound.is_empty(), "{:?}", self.sound);
        assert!(self.journal.is_empty());
        let mut legs = self.ledger.values();
        assert!(legs.all(|leg| !leg.in_sound && !leg.in_signalling));
    }
}

/// What an event has to lead to.
#[derive(Debug, PartialEq, Eq)]
enum Must {
    Nothing,
    GoOn,
    /// The phone hears that it cannot have that.
    Reply,
    Emergency,
    Refuse(Cause),
    Ring {
        count: usize,
    },
    /// This phone wins, with this sound.
    Take {
        leg: LegId,
        sdp: Sdp,
    },
    /// Sip is told what sound has made.
    Say {
        leg: LegId,
    },
    /// This phone stops, and the others go on.
    Drop(LegId),
    Finish(Cause),
    FinishAll,
    /// So many calls end for each of the two reasons.
    Due {
        unanswered: usize,
        too_long: usize,
    },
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

proptest! {
    // `PROPTEST_CASES` can ask for more.
    #![proptest_config(ProptestConfig::with_cases(ProptestConfig::default().cases.max(4000)))]

    #[test]
    fn any_order_of_events(
        actions in prop::collection::vec(action(), 1..150),
        evening in evening(),
    ) {
        let mut town = Town::new();
        let stop = match &evening {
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
        match evening {
            // Also those who hear only now that they have been called.
            Evening::EveryoneHangsUp => while !town.sip.is_empty() {
                let legs: Vec<_> = town.sip.keys().copied().collect();
                for leg in legs {
                    town.touch(leg, Does::End(Gone::HungUp));
                }
                town.settle();
            },
            Evening::TimePasses => {
                for longest in [Settings::default().ring, limits::LONGEST_CALL] {
                    town.bench.now += longest;
                    town.due();
                    town.settle();
                }
            }
            Evening::Stop { .. } => {}
        }
        town.check_empty();
    }
}
