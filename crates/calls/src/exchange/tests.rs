use std::{fmt::Write, net::IpAddr, sync::mpsc};

use link::{
    Device, Extension, Group, NumberFormat, Office, OutsideNumber, Prompt, ShownIn, Target, Trunk,
};
use types::{
    Caller, ContactId, DatabaseId, Destination, DeviceKind, Dialled, DisplayName, ExtensionId,
    ExtensionNumber, FullNumber, GivenName, Gone, GroupId, Lane, Maker, NumberKind, OfferId,
    OfficeId, Presence, RecordId, Refusal, Repeatable, Sdp, Secret, Shown, Side, SipDigest,
    SoundKind, Timestamp, TrunkId, Unusable, WayIn, Where,
};

use super::*;

mod called_back;
mod calls_out;
mod crowd;
mod emergency;
mod faults;
mod lines;
mod messages;
mod music;
mod outside;
mod passed_on;
mod places;
mod random;
mod reach;
mod redials;
mod room;
mod rounds;
mod sound_check;
mod transfer;
mod uses;
mod waking;
mod ways;

const STRANGER: Caller = Caller::Stranger(WayIn::LocalNetwork);
const T0: OfferId = OfferId {
    by: Side::Them,
    n: 0,
};
const U0: OfferId = OfferId { by: Side::Us, n: 0 };
/// The leg of the first caller.
const A: LegId = theirs(1);
/// The first three legs that the exchange makes.
const B: LegId = ours(1);
const C: LegId = ours(2);
const D: LegId = ours(3);

const fn theirs(n: u64) -> LegId {
    LegId {
        maker: Maker::Signalling,
        lane: Lane::Ordinary,
        n,
    }
}

const fn ours(n: u64) -> LegId {
    LegId {
        maker: Maker::Exchange,
        lane: Lane::Ordinary,
        n,
    }
}

/// Twelve more people for a large group. Each of them has four phones.
const CROWD: [&str; 12] = [
    "121", "122", "123", "124", "125", "126", "127", "128", "129", "130", "131", "132",
];
const PHONES_OF_EACH: u8 = 4;

/// 101 and 102 have one phone each, 103 has three and 104 has none. 911 has one, as an extension
/// that was made before emergency numbers were refused.
fn site() -> Site {
    let phones = [("101", 1), ("102", 1), ("103", 3), ("104", 0), ("911", 1)];
    Site {
        revision: 1,
        offices: vec![office(1, "192.168.0.0/16")],
        extensions: phones
            .map(|(number, count)| extension(number, count))
            .into(),
        ..Site::empty(DatabaseId::generate(&mut Repeatable::new(1)))
    }
}

/// With so many phones.
fn extension(number: &str, count: u8) -> Extension {
    Extension {
        id: id_of(number),
        number: ExtensionNumber::parse(number).unwrap(),
        name: DisplayName::parse(&format!("Phone {number}")).unwrap(),
        devices: (1..=count).map(|n| desk(&device(number, n))).collect(),
        takes_messages: false,
        shows: None,
        minutes_a_day: None,
        seconds: 30,
        then: None,
        away: false,
    }
}

fn id_of(extension: &str) -> ExtensionId {
    ExtensionId::parse(&format!("{extension:0>32}")).unwrap()
}

fn group(number: &str, members: &[&str], then: Option<Target>) -> Group {
    Group {
        id: GroupId(1),
        number: Some(ExtensionNumber::parse(number).unwrap()),
        name: DisplayName::parse("Sales").unwrap(),
        members: members.iter().map(|member| id_of(member)).collect(),
        seconds: 10,
        then,
    }
}

fn office(id: u32, network: &str) -> Office {
    Office {
        id: OfficeId(id),
        name: DisplayName::parse("Office").unwrap(),
        networks: vec![network.parse().unwrap()],
        area_code: "07".into(),
    }
}

fn password(id: &DeviceId, password: &str) -> SipDigest {
    SipDigest::new(id, &Secret::parse(password).unwrap())
}

fn desk(id: &DeviceId) -> Device {
    Device {
        id: id.clone(),
        kind: DeviceKind::Desk,
        digest: Some(password(id, "example")),
        connection_key: None,
        can_wake: false,
        office: None,
    }
}

/// The phone `n` of an extension, counted from 1.
fn device(extension: &str, n: u8) -> DeviceId {
    DeviceId::parse(&format!("d{extension:0>14}{n:02}")).unwrap()
}

/// Somebody who has not signed in and has given the name of this phone.
fn over_tls(extension: &str, n: u8) -> Caller {
    let given = GivenName::new(device(extension, n));
    Caller::Stranger(WayIn::Tls(given))
}

/// Whoever comes over TLS says so. Everybody else here is on a local network.
fn whence(from: &Caller, address: impl Into<IpAddr>) -> Where {
    match from {
        Caller::Stranger(WayIn::Tls(_)) => Where::Front(address.into()),
        _ => Where::Direct(address.into()),
    }
}

/// Different for each phone, so that a test notices when two are mixed up.
fn place(extension: &str, n: u8) -> Place {
    let number: u64 = extension.parse().unwrap();
    let last = u8::try_from(number % 100).unwrap();
    Place {
        contact: ContactId(number * 10 + u64::from(n)),
        address: IpAddr::from([192, 168, n, last]),
        seems_gone: false,
    }
}

fn to(extension: &str, n: u8) -> Destination {
    Destination::Contact {
        device: device(extension, n),
        contact: place(extension, n).contact,
    }
}

fn sdp(text: &str) -> Sdp {
    Sdp::new(text).unwrap()
}

/// The name of a call, by the leg of its caller.
fn record_of(leg: LegId) -> RecordId {
    RecordId::parse(&format!("{:032x}", leg.n)).unwrap()
}

fn party(extension: &str, n: u8) -> link::Party {
    link::Party::Extension {
        id: id_of(extension),
        number: ExtensionNumber::parse(extension).unwrap(),
        device: device(extension, n),
    }
}

/// Who starts the call `n` in a large office, where nobody starts more than they can.
fn someone(n: u64) -> Caller {
    let phones = CROWD.map(|extension| (1..=PHONES_OF_EACH).map(move |n| device(extension, n)));
    let mut phones = phones.into_iter().flatten();
    let n = usize::try_from(n).unwrap() / limits::CALLS_STARTED_PER_DEVICE;
    Caller::Device(phones.nth(n).unwrap())
}

/// Nobody has told it yet that sound can say that there is no line.
fn new_exchange() -> Exchange {
    let random = Box::new(Repeatable::new(1));
    Exchange::new(Settings::default(), Arc::new(site()), random)
}

struct Bench {
    exchange: Exchange,
    now: Duration,
    /// What the journal says about who has answered which call. After a transfer, somebody else has.
    answered: BTreeMap<RecordId, link::Party>,
    /// Which call was transferred, and by whom.
    transferred: Vec<(RecordId, link::Party)>,
    /// Ends of calls for help that signalling has to ask whether they are there.
    asked: Vec<LegId>,
    /// What the journal says about uses of lines.
    uses: Vec<Entry>,
    /// Whether signalling hears of each call to a phone that emergency services may be calling back.
    expects_help: bool,
    /// Which numbers signalling lets through, each time that it is told.
    let_through: Vec<Vec<FullNumber>>,
}

impl Bench {
    /// Every phone has signed in.
    fn new() -> Self {
        let mut bench = Self::empty();
        for (extension, count) in [("101", 1), ("102", 1), ("103", 3), ("911", 1)] {
            for n in 1..=count {
                bench.register(extension, n);
            }
        }
        bench
    }

    fn empty() -> Self {
        let mut bench = Self {
            exchange: new_exchange().with_sentence(true),
            now: Duration::from_secs(1000),
            answered: BTreeMap::new(),
            transferred: Vec::new(),
            asked: Vec::new(),
            uses: Vec::new(),
            expects_help: false,
            let_through: Vec::new(),
        };
        assert_eq!(bench.wait(0), []);
        bench
    }

    /// The same, with the phones of the crowd. They are not in the site yet.
    fn with_a_crowd() -> Self {
        let mut bench = Self::new();
        for extension in CROWD {
            for n in 1..=PHONES_OF_EACH {
                bench.register(extension, n);
            }
        }
        bench
    }

    /// The crowd is in the site too, so that there are enough phones for many calls.
    fn in_a_large_office() -> Self {
        let mut bench = Self::with_a_crowd();
        let mut site = site();
        let crowd = CROWD.map(|number| extension(number, PHONES_OF_EACH));
        site.extensions.extend(crowd);
        assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
        bench
    }

    fn register(&mut self, extension: &str, n: u8) {
        let place = place(extension, n);
        let event = SignalEvent::Registered {
            device: device(extension, n),
            contact: place.contact,
            address: place.address,
        };
        assert_eq!(self.signal(event), []);
    }

    /// Keeps apart who has answered, who is asked, and which lines are used.
    fn handle(&mut self, input: Input) -> Vec<Output> {
        let now = Now {
            since_start: self.now,
            wall: Timestamp::UNIX_EPOCH,
        };
        let mut out = Vec::new();
        self.exchange.handle(now, input, &mut out);
        let is_answer = |output: &mut Output| {
            matches!(
                output,
                Output::Journal(Store::Calls, Entry::Answered { .. })
            )
        };
        for output in out.extract_if(.., is_answer) {
            let Output::Journal(
                _,
                Entry::Answered {
                    record,
                    by,
                    instead_of,
                },
            ) = output
            else {
                continue;
            };
            let had_answer = self.answered.insert(record, by).is_some();
            assert_eq!(had_answer, instead_of.is_some(), "{instead_of:?}");
            self.transferred.extend(instead_of.map(|by| (record, by)));
        }
        out.retain(|output| match output {
            Output::Signal(SignalOrder::Ask { leg }) => {
                self.asked.push(*leg);
                false
            }
            Output::Signal(SignalOrder::LetThrough { numbers }) => {
                self.let_through.push(numbers.clone());
                false
            }
            Output::Journal(
                Store::Lines,
                entry @ (Entry::LineBegan { .. } | Entry::LineEnded { .. }),
            ) => {
                self.uses.push(entry.clone());
                false
            }
            _ => true,
        });
        out
    }

    /// The end of the first call, which has to be the last thing: who had answered, seconds of
    /// ringing and of talking, and why it ended.
    #[track_caller]
    fn record(&self, out: &[Output]) -> (Option<link::Party>, u32, u32, Cause) {
        let first = record_of(A);
        match out.last() {
            Some(Output::Journal(
                Store::Calls,
                Entry::Ended {
                    record,
                    rang,
                    talked,
                    why,
                },
            )) if *record == first => (self.answered.get(&first).cloned(), *rang, *talked, *why),
            _ => panic!("{out:?}"),
        }
    }

    fn signal(&mut self, event: SignalEvent) -> Vec<Output> {
        self.handle(Input::Signal(event))
    }

    fn sound(&mut self, event: SoundEvent) -> Vec<Output> {
        self.handle(Input::Sound(event))
    }

    /// Whether this phone has replied to the last question.
    fn replies(&mut self, extension: &str, n: u8, state: ContactState) {
        let contact = place(extension, n).contact;
        let event = SignalEvent::Contact { contact, state };
        assert_eq!(self.signal(event), []);
    }

    /// 101 dials.
    fn call(&mut self, number: &str) -> Vec<Output> {
        self.call_from(A, Caller::Device(device("101", 1)), number)
    }

    fn call_from(&mut self, leg: LegId, from: Caller, number: &str) -> Vec<Output> {
        self.signal(SignalEvent::Called {
            leg,
            record: record_of(leg),
            address: whence(&from, place("101", 1).address),
            from,
            is_at_home: true,
            dialled: Dialled::parse(number).unwrap(),
            unknown: None,
            shown: None,
            sdp: Some(sdp("offer of the caller")),
        })
    }

    /// 101 has dialled, and all phones of that number ring.
    fn ringing(number: &str) -> Self {
        let mut bench = Self::new();
        bench.call(number);
        let legs: Vec<_> = bench.exchange.legs.keys().copied().collect();
        for leg in legs.into_iter().filter(|leg| *leg != A) {
            let out = bench.ours(leg, U0);
            assert!(matches!(
                out[..],
                [Output::Signal(SignalOrder::Call { .. })]
            ));
            bench.signal(SignalEvent::Rings { leg, early: None });
        }
        bench
    }

    /// 101 talks with the only phone of 102.
    fn talking() -> Self {
        let mut bench = Self::ringing("102");
        bench.answer(B);
        assert_eq!(bench.ours(A, T0).len(), 2);
        bench
    }

    fn ours(&mut self, leg: LegId, id: OfferId) -> Vec<Output> {
        let sdp = sdp("ours");
        self.sound(SoundEvent::Ours { leg, id, sdp })
    }

    fn answer(&mut self, leg: LegId) -> Vec<Output> {
        let sdp = Some(sdp("their answer"));
        self.signal(SignalEvent::Answered { leg, sdp })
    }

    fn refuse(&mut self, leg: LegId, why: Refusal) -> Vec<Output> {
        let code = 0;
        self.signal(SignalEvent::Refused { leg, code, why })
    }

    fn gone(&mut self, leg: LegId, why: Gone) -> Vec<Output> {
        self.signal(SignalEvent::Gone { leg, why })
    }

    /// Does what `crates/engine` does when time passes. Leaves out the lists of legs.
    fn wait(&mut self, seconds: u64) -> Vec<Output> {
        let mut out = self.wait_and_check(seconds);
        let is_check = |output: &Output| {
            matches!(
                output,
                Output::Signal(SignalOrder::Check { .. }) | Output::Sound(SoundOrder::Check { .. })
            )
        };
        out.retain(|output| !is_check(output));
        out
    }

    fn wait_and_check(&mut self, seconds: u64) -> Vec<Output> {
        self.now += Duration::from_secs(seconds);
        let is_due = self.exchange.next_due().is_some_and(|due| due <= self.now);
        if !is_due {
            return Vec::new();
        }
        let out = self.handle(Input::Due);
        let next = self.exchange.next_due();
        assert!(next.is_none_or(|due| due > self.now), "due again at once");
        out
    }

    fn is_empty(&self) -> bool {
        let Exchange {
            calls,
            help,
            pairs,
            legs,
            timers,
            uses,
            minutes,
            waking,
            ..
        } = &self.exchange;
        let has_calls = !calls.is_empty() || !help.is_empty() || !pairs.is_empty();
        let has_uses = !uses.is_empty() || minutes.next_due().is_some();
        // No call, so no app that one of them still wakes.
        let is_quiet = legs.is_empty() && timers.is_empty() && waking.is_empty();
        !has_calls && !has_uses && is_quiet
    }
}

fn rings(leg: LegId) -> SignalEvent {
    SignalEvent::Rings { leg, early: None }
}

fn open(leg: LegId, address: IpAddr) -> Output {
    Output::Sound(SoundOrder::Open {
        leg,
        kind: SoundKind::Desk {
            signed_in_from: address,
        },
        wait: false,
    })
}

fn end(leg: LegId, why: Cause) -> Output {
    Output::Signal(SignalOrder::End { leg, why })
}

fn close(leg: LegId) -> Output {
    Output::Sound(SoundOrder::Close { leg })
}

/// What is not for the journal.
fn orders(out: Vec<Output>) -> Vec<Output> {
    let is_order = |output: &Output| !matches!(output, Output::Journal(..));
    out.into_iter().filter(is_order).collect()
}

/// The sequence of a call as the plan of the engine has it.
#[test]
fn one_call() {
    let mut bench = Bench::new();

    let out = orders(bench.call("102"));
    let expected = [
        open(A, place("101", 1).address),
        Output::Sound(SoundOrder::TakeOffer {
            leg: A,
            id: T0,
            sdp: sdp("offer of the caller"),
        }),
        open(B, place("102", 1).address),
        Output::Sound(SoundOrder::MakeOffer {
            leg: B,
            id: U0,
            like: Some(A),
        }),
    ];
    assert_eq!(out, expected);

    let out = bench.sound(SoundEvent::Ours {
        leg: B,
        id: U0,
        sdp: sdp("our offer"),
    });
    let [
        Output::Signal(SignalOrder::Call {
            leg: B,
            record,
            to: called,
            shown,
            call: Some(_),
            may_be_help: false,
            sdp: offer,
        }),
    ] = &out[..]
    else {
        panic!("{out:?}");
    };
    assert_eq!((*record, called), (record_of(A), &to("102", 1)));
    let caller = Shown {
        number: Some("101".into()),
        name: Some("Phone 101".into()),
    };
    assert_eq!(*shown, caller);
    assert_eq!(*offer, sdp("our offer"));

    let rings = SignalEvent::Rings {
        leg: B,
        early: None,
    };
    let progress = Output::Signal(SignalOrder::Progress {
        leg: A,
        early: None,
    });
    assert_eq!(bench.signal(rings), [progress]);

    let out = bench.signal(SignalEvent::Answered {
        leg: B,
        sdp: Some(sdp("their answer")),
    });
    let expected = [
        Output::Sound(SoundOrder::TakeAnswer {
            leg: B,
            id: U0,
            sdp: sdp("their answer"),
        }),
        Output::Sound(SoundOrder::MakeAnswer {
            leg: A,
            id: T0,
            like: Some(B),
        }),
    ];
    assert_eq!(out, expected);

    let out = bench.sound(SoundEvent::Ours {
        leg: A,
        id: T0,
        sdp: sdp("our answer"),
    });
    // The caller may speak as soon as it knows, so by then the two have to hear each other.
    let expected = [
        Output::Sound(SoundOrder::Join { a: A, b: B }),
        Output::Signal(SignalOrder::Answer {
            leg: A,
            shown: None,
            sdp: sdp("our answer"),
        }),
    ];
    assert_eq!(out, expected);
    assert_eq!(bench.signal(SignalEvent::Confirmed { leg: A }), []);

    let gone = SignalEvent::Gone {
        leg: A,
        why: Gone::HungUp,
    };
    let out = orders(bench.signal(gone));
    assert_eq!(out, [close(A), end(B, Cause::HungUp), close(B)]);
    assert!(bench.is_empty());
}

#[test]
fn all_phones_ring_and_the_first_that_answers_wins() {
    let mut bench = Bench::new();
    let out = orders(bench.call("103"));
    for (leg, n) in [(B, 1), (C, 2), (D, 3)] {
        assert!(out.contains(&open(leg, place("103", n).address)));
    }
    let mut ids = Vec::new();
    for (leg, n) in [(D, 3), (B, 1), (C, 2)] {
        let out = bench.ours(leg, U0);
        let [
            Output::Signal(SignalOrder::Call {
                to: called, call, ..
            }),
        ] = &out[..]
        else {
            panic!("{out:?}");
        };
        assert_eq!(*called, to("103", n));
        ids.push(call.unwrap());
    }
    // The phones of an extension are told that it is the same call.
    ids.dedup();
    assert_eq!(ids.len(), 1);

    // The caller hears once that it rings.
    let rings = |leg| SignalEvent::Rings { leg, early: None };
    assert_eq!(bench.signal(rings(B)).len(), 1);
    assert_eq!(bench.signal(rings(C)), []);
    assert_eq!(bench.signal(rings(B)), []);

    // Until the caller can be told, the others go on.
    assert_eq!(bench.answer(C).len(), 2);
    let expected = [
        end(B, Cause::AnsweredElsewhere),
        close(B),
        end(D, Cause::AnsweredElsewhere),
        close(D),
    ];
    assert_eq!(bench.ours(A, T0)[2..], expected);
    // One that answers at the same moment is too late, and so is one that refuses.
    assert_eq!(bench.answer(B), []);
    assert_eq!(bench.refuse(D, Refusal::Declined), []);

    bench.now += Duration::from_secs(5);
    let out = bench.gone(C, Gone::HungUp);
    assert_eq!(out[..3], [end(A, Cause::HungUp), close(A), close(C)]);
    let who = Some(party("103", 2));
    assert_eq!(bench.record(&out), (who, 0, 5, Cause::HungUp));
    assert!(bench.is_empty());
}

#[test]
fn each_call_has_an_id_of_its_own() {
    let mut bench = Bench::new();
    let mut ids = Vec::new();
    for n in 1..=2 {
        bench.call_from(theirs(n), Caller::Device(device("101", 1)), "102");
        let out = bench.ours(ours(n), U0);
        let [Output::Signal(SignalOrder::Call { call, .. })] = &out[..] else {
            panic!("{out:?}");
        };
        ids.push(call.unwrap());
    }
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn the_caller_gives_up() {
    // Before anything is ready, the phones have never heard of the call.
    let mut bench = Bench::new();
    bench.call("103");
    bench.ours(C, U0);
    let out = orders(bench.gone(A, Gone::Cancelled));
    let expected = [
        close(A),
        close(B),
        end(C, Cause::HungUp),
        close(C),
        close(D),
    ];
    assert_eq!(out, expected);
    assert!(bench.is_empty());

    let mut bench = Bench::ringing("102");
    bench.now += Duration::from_secs(7);
    let out = bench.gone(A, Gone::Cancelled);
    assert_eq!(out[..3], [close(A), end(B, Cause::HungUp), close(B)]);
    assert_eq!(bench.record(&out), (None, 7, 0, Cause::HungUp));
    assert!(bench.is_empty());
}

#[test]
fn nobody_answers() {
    let mut bench = Bench::ringing("102");
    assert_eq!(bench.wait(29), []);
    let out = bench.wait(1);
    let expected = [
        end(B, Cause::NoAnswer),
        close(B),
        end(A, Cause::NoAnswer),
        close(A),
    ];
    assert_eq!(out[..4], expected);
    assert_eq!(bench.record(&out), (None, 30, 0, Cause::NoAnswer));
    assert!(bench.is_empty());

    // Someone who answers in time talks for longer than it can ring.
    let mut bench = Bench::ringing("102");
    bench.wait(29);
    bench.answer(B);
    bench.ours(A, T0);
    assert_eq!(bench.wait(60), []);
    assert_eq!(bench.exchange.legs.len(), 2);
}

#[test]
fn numbers_that_ring_nobody() {
    for (number, why) in [
        ("999999", Cause::NotFound),
        ("10", Cause::NotFound),
        ("1010", Cause::NotFound),
        ("+102", Cause::NotFound),
        ("102#", Cause::NotFound),
        ("*98", Cause::NotFound),
        ("*99#", Cause::NotFound),
        ("0733334444", Cause::NotFound),
        // Has no phones.
        ("104", Cause::Offline),
        // The caller's own number, and there is no other phone.
        ("101", Cause::Offline),
    ] {
        let mut bench = Bench::new();
        let out = bench.call(number);
        assert!(out.contains(&end(A, why)), "{number}: {out:?}");
        assert_eq!(bench.record(&out), (None, 0, 0, why), "{number}");
        let is_call = |o: &Output| matches!(o, Output::Signal(SignalOrder::Call { .. }));
        assert!(!out.iter().any(is_call), "{number}");
        assert!(bench.is_empty(), "{number}");
    }
}

#[test]
fn only_phones_that_have_signed_in_ring() {
    let mut bench = Bench::empty();
    let out = bench.call("103");
    assert_eq!(bench.record(&out).3, Cause::Offline);

    bench.register("103", 2);
    let caller = || Caller::Device(device("101", 1));
    let out = bench.call_from(theirs(2), caller(), "103");
    assert!(out.contains(&open(ours(1), place("103", 2).address)));
    assert_eq!(bench.exchange.legs.len(), 2);
    bench.gone(theirs(2), Gone::Cancelled);

    // It rings where it has signed in last.
    let (device, moved) = (device("103", 2), ContactId(9999));
    let address = IpAddr::from([10, 0, 0, 1]);
    bench.signal(SignalEvent::Registered {
        device: device.clone(),
        contact: moved,
        address,
    });
    let out = bench.call_from(theirs(3), caller(), "103");
    assert!(out.contains(&open(ours(2), address)));
    let out = bench.ours(ours(2), U0);
    let [Output::Signal(SignalOrder::Call { to, .. })] = &out[..] else {
        panic!("{out:?}");
    };
    let expected = Destination::Contact {
        device: device.clone(),
        contact: moved,
    };
    assert_eq!(*to, expected);
    bench.gone(theirs(3), Gone::Cancelled);

    bench.signal(SignalEvent::Unregistered { device });
    let out = bench.call_from(theirs(4), caller(), "103");
    assert!(out.contains(&end(theirs(4), Cause::Offline)));
}

#[test]
fn your_own_number_rings_your_other_phones() {
    let mut bench = Bench::new();
    bench.call_from(A, Caller::Device(device("103", 2)), "103");
    let legs: Vec<_> = bench.exchange.legs.keys().copied().collect();
    assert_eq!(legs, [A, B, C]);
    let mut called = Vec::new();
    for leg in [B, C] {
        if let [Output::Signal(SignalOrder::Call { to, .. })] = &bench.ours(leg, U0)[..] {
            called.push(to.clone());
        }
    }
    let others = [1, 3].map(|n| to("103", n));
    assert_eq!(called, others);
}

#[test]
fn why_a_phone_did_not_answer() {
    for (refusal, why) in [
        (Refusal::Busy, Cause::Busy),
        (Refusal::Declined, Cause::Busy),
        (Refusal::NoCodec, Cause::NoCodec),
        (Refusal::NotFound, Cause::Offline),
        (Refusal::NotAllowed, Cause::Offline),
        (Refusal::Full, Cause::Offline),
        (Refusal::Unavailable, Cause::Offline),
        (Refusal::NoReply, Cause::Offline),
    ] {
        let mut bench = Bench::ringing("102");
        bench.now += Duration::from_secs(3);
        let out = bench.refuse(B, refusal);
        assert_eq!(out[..3], [close(B), end(A, why), close(A)], "{refusal:?}");
        assert_eq!(bench.record(&out), (None, 3, 0, why));
        assert!(bench.is_empty());
    }
}

#[test]
fn a_phone_that_does_not_answer_leaves_the_others_ringing() {
    let mut bench = Bench::ringing("103");
    assert_eq!(bench.refuse(C, Refusal::Declined), [close(C)]);
    assert_eq!(bench.refuse(B, Refusal::NoReply), [close(B)]);
    // The reason that says most counts, and not the last one.
    let out = bench.refuse(D, Refusal::NoCodec);
    assert_eq!(bench.record(&out).3, Cause::Busy);
    assert!(bench.is_empty());

    let mut bench = Bench::ringing("103");
    bench.refuse(C, Refusal::Declined);
    assert_eq!(bench.answer(D).len(), 2);
    assert_eq!(bench.ours(A, T0).len(), 4);

    // Someone could still have answered when the time was up.
    let mut bench = Bench::ringing("103");
    bench.refuse(C, Refusal::Busy);
    let out = bench.wait(30);
    assert_eq!(bench.record(&out).3, Cause::NoAnswer);
}

#[test]
fn an_answer_without_sound_means_what_the_phone_said_before() {
    let mut bench = Bench::ringing("102");
    for early in [Some(sdp("early")), None] {
        bench.signal(SignalEvent::Rings { leg: B, early });
    }
    let answered = SignalEvent::Answered { leg: B, sdp: None };
    let take = Output::Sound(SoundOrder::TakeAnswer {
        leg: B,
        id: U0,
        sdp: sdp("early"),
    });
    assert_eq!(bench.signal(answered.clone())[0], take);

    // If it said nothing, nobody can talk to it. The others go on ringing.
    let mut bench = Bench::ringing("103");
    let out = bench.signal(answered);
    assert_eq!(out, [end(B, Cause::NoCodec), close(B)]);
    assert_eq!(bench.exchange.legs.len(), 3);
}

#[test]
fn sound_that_does_not_work() {
    let unusable = |leg, id| SoundEvent::Unusable {
        leg,
        id,
        why: Unusable::NoCommonCodec,
    };
    // The offer of the caller.
    let mut bench = Bench::ringing("102");
    let out = bench.sound(unusable(A, T0));
    let expected = [
        end(A, Cause::NoCodec),
        close(A),
        end(B, Cause::NoCodec),
        close(B),
    ];
    assert_eq!(out[..4], expected);
    assert!(bench.is_empty());

    // The answer of the phone.
    let mut bench = Bench::ringing("102");
    bench.answer(B);
    let out = bench.sound(unusable(B, U0));
    let expected = [
        end(B, Cause::NoCodec),
        close(B),
        end(A, Cause::NoCodec),
        close(A),
    ];
    assert_eq!(out[..4], expected);
    assert_eq!(bench.record(&out), (None, 0, 0, Cause::NoCodec));
    assert!(bench.is_empty());

    // One phone of several. It has never heard of the call.
    let mut bench = Bench::new();
    bench.call("103");
    assert_eq!(bench.sound(unusable(C, U0)), [close(C)]);
    assert_eq!(bench.sound(SoundEvent::Failed { leg: B }), [close(B)]);
    let out = bench.sound(SoundEvent::Failed { leg: D });
    assert_eq!(orders(out), [close(D), end(A, Cause::NoCodec), close(A)]);
    assert!(bench.is_empty());

    let mut bench = Bench::talking();
    let out = orders(bench.sound(SoundEvent::Failed { leg: B }));
    let expected = [
        end(A, Cause::Broken),
        close(A),
        end(B, Cause::Broken),
        close(B),
    ];
    assert_eq!(out, expected);
    assert!(bench.is_empty());
}

#[test]
fn a_phone_that_answers_and_hangs_up_before_the_caller_is_told() {
    let mut bench = Bench::ringing("102");
    bench.answer(B);
    let out = orders(bench.gone(B, Gone::HungUp));
    assert_eq!(out, [close(B), end(A, Cause::HungUp), close(A)]);
    assert!(bench.is_empty());
    assert_eq!(bench.ours(A, T0), []);
}

/// 101 calls 103, and one of its three phones has answered.
fn one_of_three_has_answered() -> Bench {
    let mut bench = Bench::ringing("103");
    let expected = [
        Output::Sound(SoundOrder::TakeAnswer {
            leg: C,
            id: U0,
            sdp: sdp("their answer"),
        }),
        make_reply(C),
    ];
    assert_eq!(bench.answer(C), expected);
    bench
}

fn make_reply(like: LegId) -> Output {
    let (leg, id, like) = (A, T0, Some(like));
    Output::Sound(SoundOrder::MakeAnswer { leg, id, like })
}

#[test]
fn a_phone_with_sound_of_no_use_leaves_the_others_ringing() {
    let unusable = SoundEvent::Unusable {
        leg: C,
        id: U0,
        why: Unusable::NoCommonCodec,
    };
    let mut bench = one_of_three_has_answered();
    let out = bench.sound(unusable.clone());
    assert_eq!(out, [end(C, Cause::NoCodec), close(C)]);
    // Sound has made this for the phone that has gone, so nobody hears it.
    assert_eq!(bench.ours(A, T0), []);
    let out = bench.answer(B);
    assert_eq!(out[1..], [make_reply(B)]);
    let out = bench.ours(A, T0);
    let expected = [end(D, Cause::AnsweredElsewhere), close(D)];
    assert_eq!(out[2..], expected);
    bench.now += Duration::from_secs(5);
    let who = Some(party("103", 1));
    let out = bench.gone(A, Gone::HungUp);
    assert_eq!(bench.record(&out), (who, 0, 5, Cause::HungUp));

    // The next one has answered before that was clear.
    let mut bench = one_of_three_has_answered();
    assert_eq!(bench.answer(D), []);
    // Only its first answer counts.
    let (leg, again) = (D, Some(sdp("another answer")));
    let out = bench.signal(SignalEvent::Answered { leg, sdp: again });
    assert_eq!(out, []);
    let out = bench.sound(unusable.clone());
    assert_eq!(out, [end(C, Cause::NoCodec), close(C)]);
    let (leg, id, sdp) = (D, U0, sdp("their answer"));
    let take_answer = Output::Sound(SoundOrder::TakeAnswer { leg, id, sdp });
    assert_eq!(bench.ours(A, T0), [take_answer, make_reply(D)]);
    let expected = [end(B, Cause::AnsweredElsewhere), close(B)];
    assert_eq!(bench.ours(A, T0)[2..], expected);

    // The others can still say no, and then nobody is left.
    let mut bench = one_of_three_has_answered();
    assert_eq!(bench.refuse(B, Refusal::NoReply), [close(B)]);
    assert_eq!(bench.refuse(D, Refusal::NoReply), [close(D)]);
    let out = bench.sound(unusable);
    assert_eq!(bench.record(&out).3, Cause::NoCodec);
    assert!(bench.is_empty());
}

#[test]
fn the_time_is_up_while_an_answer_is_looked_at() {
    // Someone has answered in time.
    let mut bench = Bench::ringing("103");
    bench.wait(29);
    bench.answer(C);
    assert_eq!(bench.wait(2), []);
    assert_eq!(bench.ours(A, T0).len(), 6);
    assert_eq!(bench.wait(60), []);

    // But not if it was of no use.
    let mut bench = Bench::ringing("103");
    bench.wait(29);
    bench.answer(C);
    bench.wait(2);
    assert_eq!(bench.gone(C, Gone::HungUp), [close(C)]);
    let out = bench.wait(0);
    assert_eq!(bench.record(&out), (None, 31, 0, Cause::NoAnswer));
    assert!(bench.is_empty());

    // Sound never says anything about it.
    let mut bench = one_of_three_has_answered();
    assert_eq!(bench.wait(99), []);
    let out = bench.wait(1);
    assert_eq!(bench.record(&out), (None, 100, 0, Cause::Broken));
    assert!(bench.is_empty());
}

#[test]
fn no_call_is_endless() {
    let mut bench = Bench::talking();
    let longest = limits::LONGEST_CALL.as_secs();
    assert_eq!(bench.wait(longest - 1), []);
    let out = bench.wait(1);
    let expected = [
        end(A, Cause::TooLong),
        close(A),
        end(B, Cause::TooLong),
        close(B),
    ];
    assert_eq!(out[..4], expected);
    let talked = u32::try_from(longest).unwrap();
    let who = Some(party("102", 1));
    assert_eq!(bench.record(&out), (who, 0, talked, Cause::TooLong));
    assert!(bench.is_empty());
}

/// Whoever has a phone, whatever extensions there are, and whether anyone has signed in or not.
#[test]
fn emergency_numbers_come_first() {
    let known = Caller::Device(device("101", 1));
    let removed = Caller::Device(device("999", 9));
    let callers = [known, removed, STRANGER, over_tls("101", 1)];
    let leg = LegId {
        lane: Lane::Emergency,
        ..A
    };
    let forms = types::EMERGENCY_NUMBERS
        .map(|number| ["", "#"].map(|key| ["", "+61"].map(|code| format!("{code}{number}{key}"))));
    for bench in [Bench::empty, Bench::new] {
        for form in forms.as_flattened().as_flattened() {
            // On a line it is a number that is not ours.
            let mut on_line = bench();
            on_line.handle(Input::Site(Arc::new(site_with_a_trunk())));
            for (lane, why) in [
                (Lane::Ordinary, Cause::NotFound),
                (Lane::Emergency, Cause::NotAllowed),
            ] {
                let leg = LegId { lane, ..A };
                let line = Caller::Trunk(TrunkId(1));
                assert_eq!(
                    on_line.call_from(leg, line, form),
                    [end(leg, why)],
                    "{form}"
                );
                assert!(on_line.is_empty());
            }
            for from in &callers {
                let mut bench = bench();
                let entry = Entry::Emergency {
                    record: record_of(leg),
                    by: from.clone(),
                    address: whence(from, place("101", 1).address),
                    dialled: Dialled::parse(form).unwrap(),
                    office: Some(OfficeId(1)),
                    tried: None,
                    connected: false,
                    more: 0,
                    more_tried: 0,
                    more_connected: 0,
                    waited: 0,
                };
                let entry = Output::Journal(Store::Emergency, entry);
                let mut out = bench.call_from(leg, from.clone(), form);
                assert_eq!(out.pop(), Some(entry));
                // Whoever has a text phone hears nothing.
                if form.contains("106") {
                    assert_eq!(out, [end(leg, Cause::NoTrunk)]);
                } else {
                    assert_eq!(out, emergency::speaks(leg));
                    assert_eq!(bench.gone(leg, Gone::Cancelled), [close(leg)]);
                }
                assert!(bench.is_empty());
            }
        }
    }
}

/// Someone calls for help from a text phone, and hangs up if the call is not over at once. The
/// journal names this office.
fn office_of_help(bench: &mut Bench, from: Caller, address: Where) -> Option<OfficeId> {
    let leg = LegId {
        lane: Lane::Emergency,
        ..A
    };
    let mut out = bench.signal(SignalEvent::Called {
        leg,
        record: record_of(leg),
        from,
        address,
        is_at_home: true,
        dialled: Dialled::parse("106").unwrap(),
        unknown: None,
        shown: None,
        sdp: None,
    });
    let has_line = !bench.exchange.site.trunks.is_empty();
    assert_eq!(out[0] == end(leg, Cause::NoTrunk), !has_line, "{out:?}");
    out.extend(bench.gone(leg, Gone::Cancelled));
    assert!(bench.exchange.help.is_empty());
    let offices = out.iter().filter_map(|output| match output {
        Output::Journal(Store::Emergency, Entry::Emergency { office, .. }) => Some(*office),
        _ => None,
    });
    let offices: Vec<_> = offices.collect();
    let [office] = offices[..] else {
        panic!("{out:?}");
    };
    office
}

/// Whoever comes to help has to know where that is.
#[test]
fn the_journal_says_from_which_office_someone_has_called_for_help() {
    let mut bench = Bench::new();
    let mut site = site_with_a_trunk();
    // Two phones say in which office they are. One of those offices is gone.
    site.extensions[1].devices.push(Device {
        office: Some(OfficeId(2)),
        ..desk(&device("102", 2))
    });
    site.extensions[2].devices[0].office = Some(OfficeId(9));
    bench.handle(Input::Site(Arc::new(site)));
    let phone = |extension| Caller::Device(device(extension, 1));
    let direct = |address: [u8; 4]| Where::Direct(address.into());
    let front = |address: [u8; 4]| Where::Front(address.into());
    let elsewhere = direct([203, 0, 113, 9]);
    for (from, address, expected) in [
        // The network decides, whoever it is.
        (phone("101"), direct([192, 168, 2, 9]), 2),
        (phone("102"), direct([192, 168, 2, 9]), 2),
        (STRANGER, direct([192, 168, 3, 9]), 3),
        (
            Caller::Device(device("102", 2)),
            direct([192, 168, 1, 9]),
            1,
        ),
        // From somewhere else, what the phone says.
        (Caller::Device(device("102", 2)), elsewhere, 2),
        // Or else the number that this person shows.
        (phone("102"), elsewhere, 3),
        // Nobody knows.
        (phone("101"), elsewhere, 1),
        (phone("103"), elsewhere, 1),
        (phone("999"), elsewhere, 1),
        (STRANGER, elsewhere, 1),
        // Over TLS the address says nothing, whatever it looks like. The phone does.
        (phone("101"), front([192, 168, 2, 9]), 1),
        (phone("102"), front([192, 168, 2, 9]), 3),
        (Caller::Device(device("102", 2)), front([192, 168, 1, 9]), 2),
        (phone("999"), front([192, 168, 2, 9]), 1),
        // And without a sign-in the phone of the given name.
        (over_tls("102", 2), front([192, 168, 1, 9]), 2),
        (over_tls("102", 2), front([203, 0, 113, 9]), 2),
        (over_tls("102", 1), front([192, 168, 1, 9]), 3),
        (over_tls("101", 1), front([192, 168, 2, 9]), 1),
        (over_tls("103", 1), front([192, 168, 2, 9]), 1),
        (over_tls("999", 1), front([192, 168, 2, 9]), 1),
    ] {
        let office = office_of_help(&mut bench, from.clone(), address);
        assert_eq!(office, Some(OfficeId(expected)), "{from:?} {address:?}");
    }

    // The office of the trunk is gone as well.
    let mut site = site_with_a_trunk();
    site.trunks[0].office = OfficeId(9);
    bench.handle(Input::Site(Arc::new(site)));
    let office = office_of_help(&mut bench, phone("102"), elsewhere);
    assert_eq!(office, Some(OfficeId(1)));

    // The engine has no site yet.
    let empty = Site::empty(DatabaseId::generate(&mut Repeatable::new(1)));
    bench.handle(Input::Site(Arc::new(empty)));
    let office = office_of_help(&mut bench, STRANGER, elsewhere);
    assert_eq!(office, None);
}

/// Signalling could not take so many calls, of which it describes one.
fn in_vain(from: &Caller, number: &str, count: u32) -> SignalEvent {
    SignalEvent::InVain {
        record: record_of(A),
        from: from.clone(),
        address: whence(from, place("101", 1).address),
        is_at_home: matches!(from, Caller::Device(_)),
        dialled: Dialled::parse(number).unwrap(),
        count,
    }
}

#[test]
fn a_call_for_help_that_was_not_taken_has_its_entry_and_nothing_else() {
    let phone = Caller::Device(device("101", 1));
    let line = Caller::Trunk(TrunkId(1));
    for has_stopped in [false, true] {
        let bench = || {
            let mut bench = Bench::new();
            if has_stopped {
                assert_eq!(bench.handle(Input::Stop), []);
            }
            bench
        };
        for from in [&phone, &STRANGER] {
            for (count, more) in [(1, 0), (7, 6), (0, 0), (u32::MAX, u32::MAX - 1)] {
                let mut bench = bench();
                let entry = Entry::Emergency {
                    record: record_of(A),
                    by: from.clone(),
                    address: whence(from, place("101", 1).address),
                    dialled: Dialled::parse("000").unwrap(),
                    office: Some(OfficeId(1)),
                    tried: None,
                    connected: false,
                    more,
                    more_tried: 0,
                    more_connected: 0,
                    waited: 0,
                };
                let out = bench.signal(in_vain(from, "000", count));
                assert_eq!(out, [Output::Journal(Store::Emergency, entry)]);
                assert!(bench.is_empty());
            }
        }
        // Signalling says this only of phones, and only of calls for help.
        for (from, number) in [(&line, "000"), (&phone, "102")] {
            assert_eq!(bench().signal(in_vain(from, number, 1)), []);
        }
    }
}

/// However many there are, whoever is in a call notices nothing.
#[test]
fn calls_for_help_that_were_not_taken_change_no_call() {
    let state = |bench: &Bench| {
        let Exchange {
            calls,
            help,
            legs,
            timers,
            last_call,
            last_leg,
            ..
        } = &bench.exchange;
        format!("{calls:?} {help:?} {legs:?} {timers:?} {last_call} {last_leg}")
    };
    for mut bench in [Bench::talking(), faults::emergency()] {
        let before = state(&bench);
        for from in [Caller::Device(device("101", 1)), STRANGER] {
            for _ in 0..1000 {
                let out = bench.signal(in_vain(&from, "000", 7));
                assert_eq!(orders(out), []);
            }
        }
        assert_eq!(state(&bench), before);
        let mut legs = bench.exchange.legs.keys().copied();
        let caller = legs.find(|leg| leg.maker == Maker::Signalling);
        let out = bench.gone(caller.unwrap(), Gone::HungUp);
        assert_eq!(orders(out).len(), 3);
        assert!(bench.is_empty());
    }
}

/// Three offices. 102 shows the number of the only trunk, which belongs to the third one.
fn site_with_a_trunk() -> Site {
    let number = FullNumber::parse("+61733334444").unwrap();
    let mut site = site();
    site.offices = (1..=3)
        .map(|n| office(n, &format!("192.168.{n}.0/24")))
        .collect();
    site.extensions[1].shows = Some(number.clone());
    site.numbers = vec![OutsideNumber {
        number: number.clone(),
        name: None,
        trunk: TrunkId(1),
        target: Target::Extension(id_of("102")),
        if_unreachable: None,
    }];
    site.trunks = vec![Trunk {
        id: TrunkId(1),
        name: DisplayName::parse("Main line").unwrap(),
        office: OfficeId(3),
        server: "sip.example.com".into(),
        port: None,
        networks: vec!["203.0.113.0/24".parse().unwrap()],
        our_port: 5062,
        inside: false,
        sign_in: None,
        domain: None,
        from_user: None,
        shown_in: ShownIn::From,
        main_number: number,
        sends: NumberFormat::National,
        calls: 4,
        minutes_a_day: 1000,
    }];
    site
}

#[test]
fn an_emergency_call_does_not_need_an_offer_or_a_free_leg() {
    let mut bench = Bench::in_a_large_office();
    for n in 1..=100 {
        bench.call_from(theirs(n), someone(n), "102");
    }
    assert_eq!(bench.exchange.legs.len(), limits::LEGS);
    let leg = LegId {
        lane: Lane::Emergency,
        ..theirs(101)
    };
    let out = bench.signal(SignalEvent::Called {
        leg,
        record: record_of(leg),
        from: STRANGER,
        address: Where::Direct(place("101", 1).address),
        is_at_home: false,
        dialled: Dialled::parse("000").unwrap(),
        unknown: None,
        shown: None,
        sdp: None,
    });
    assert_eq!(out[0], open(leg, place("101", 1).address));
    assert_eq!(out[2], emergency::play(leg));
    assert!(matches!(out[3], Output::Journal(Store::Emergency, _)));
}

#[test]
fn only_phones_of_the_office_can_call() {
    let removed = Caller::Device(device("999", 9));
    for from in [removed, STRANGER, over_tls("101", 1)] {
        let mut bench = Bench::new();
        let out = bench.call_from(A, from.clone(), "102");
        assert_eq!(orders(out), [end(A, Cause::NotAllowed)], "{from:?}");
        assert!(bench.is_empty());
    }
}

#[test]
fn there_is_a_largest_number_of_legs() {
    let mut bench = Bench::in_a_large_office();
    for n in 1..100 {
        bench.call_from(theirs(n), someone(n), "102");
    }
    assert_eq!(bench.exchange.legs.len(), limits::LEGS - 2);
    // Three phones could ring, and there is room for one.
    bench.call_from(theirs(100), someone(100), "103");
    assert_eq!(bench.exchange.legs.len(), limits::LEGS);
    let out = orders(bench.call_from(theirs(102), someone(102), "102"));
    assert_eq!(out, [end(theirs(102), Cause::Full)]);

    // As soon as someone hangs up, there is room again.
    bench.gone(theirs(1), Gone::Cancelled);
    bench.call_from(theirs(103), someone(103), "102");
    assert_eq!(bench.exchange.legs.len(), limits::LEGS);
}

/// Those that it receives do not count for it, and neither do calls for help.
#[test]
fn a_phone_starts_four_calls_at_once() {
    let phone = |extension, n| Caller::Device(device(extension, n));
    let (one, another) = (phone("101", 1), phone("103", 1));
    let mut bench = Bench::new();
    let urgent = |n| LegId {
        lane: Lane::Emergency,
        ..theirs(n)
    };
    bench.call_from(urgent(1), one.clone(), "102");
    for n in 2..6 {
        bench.call_from(theirs(n), another.clone(), "101");
    }
    for n in 6..10 {
        bench.call_from(theirs(n), one.clone(), "102");
    }
    assert_eq!(bench.exchange.calls.len(), 9);
    for (n, from) in [(10, &one), (11, &another)] {
        let out = bench.call_from(theirs(n), from.clone(), "102");
        // The journal has its beginning and its end.
        assert_eq!(out.len(), 3, "{out:?}");
        assert_eq!(orders(out), [end(theirs(n), Cause::DeviceFull)]);
    }

    // Whoever has two phones can go on with the other one, and everybody can call for help.
    bench.call_from(theirs(12), phone("103", 2), "102");
    bench.call_from(urgent(13), one.clone(), "102");
    assert_eq!(bench.exchange.calls.len(), 11);
    for n in 14..20 {
        let out = bench.call_from(urgent(n), one.clone(), "000");
        assert!(out.contains(&emergency::play(urgent(n))), "{out:?}");
    }

    // Once a call is over, there can be another one.
    bench.gone(theirs(6), Gone::Cancelled);
    bench.call_from(theirs(20), one.clone(), "102");
    assert_eq!(bench.exchange.calls.len(), 11);
    let out = orders(bench.call_from(theirs(21), one, "102"));
    assert_eq!(out, [end(theirs(21), Cause::DeviceFull)]);
}

/// Then the reason in the journal is the one that this phone can do something about.
#[test]
fn a_phone_can_have_all_its_calls_while_the_engine_is_full() {
    let mut bench = Bench::in_a_large_office();
    for n in 1..=100 {
        bench.call_from(theirs(n), someone(n), "102");
    }
    assert_eq!(bench.exchange.legs.len(), limits::LEGS);
    let (busy, other) = (someone(4), Caller::Device(device("911", 1)));
    for (n, from, why) in [(101, &busy, Cause::DeviceFull), (102, &other, Cause::Full)] {
        let out = bench.call_from(theirs(n), from.clone(), "102");
        assert_eq!(out[0], end(theirs(n), why));
        let Some(Output::Journal(Store::Calls, Entry::Ended { why: written, .. })) = out.last()
        else {
            panic!("{out:?}");
        };
        assert_eq!(*written, why);
        // Neither of the two keeps anybody from calling for help.
        let leg = LegId {
            lane: Lane::Emergency,
            ..theirs(n + 100)
        };
        let out = bench.call_from(leg, from.clone(), "000");
        assert!(out.contains(&emergency::play(leg)), "{out:?}");
        assert!(matches!(
            out.last(),
            Some(Output::Journal(Store::Emergency, _))
        ));
    }
}

#[test]
fn each_lane_has_its_own_room() {
    let mut bench = Bench::in_a_large_office();
    let caller = || Caller::Device(device("101", 1));
    let urgent = |n| LegId {
        lane: Lane::Emergency,
        ..theirs(n)
    };
    let calls = u64::try_from(limits::EMERGENCY_LEGS / 2).unwrap();
    for n in 1..=calls {
        bench.call_from(urgent(n), caller(), "102");
    }
    assert_eq!(bench.exchange.legs.len(), limits::EMERGENCY_LEGS);
    let out = bench.call_from(urgent(calls + 1), caller(), "102");
    assert!(out.contains(&end(urgent(calls + 1), Cause::Full)));

    // That takes nothing from the others.
    for n in 101..=200 {
        bench.call_from(theirs(n), someone(n - 100), "102");
    }
    let all = limits::LEGS + limits::EMERGENCY_LEGS;
    assert_eq!(bench.exchange.legs.len(), all);
    let out = bench.call_from(theirs(201), someone(101), "102");
    assert!(out.contains(&end(theirs(201), Cause::Full)));
    bench.gone(urgent(1), Gone::Cancelled);
    bench.call_from(urgent(calls + 2), caller(), "102");
    assert_eq!(bench.exchange.legs.len(), all);
}

#[test]
fn the_phones_that_are_kept_have_a_limit() {
    let mut bench = Bench::empty();
    let address = place("101", 1).address;
    for n in 0..3000 {
        let device = DeviceId::parse(&format!("d{n:016x}")).unwrap();
        let contact = ContactId(n);
        bench.signal(SignalEvent::Registered {
            device,
            contact,
            address,
        });
    }
    assert_eq!(bench.exchange.places.len(), 2 * limits::DEVICES);
    // Those that are known can still move.
    let device = DeviceId::parse("d0000000000000001").unwrap();
    let contact = ContactId(5000);
    bench.signal(SignalEvent::Registered {
        device: device.clone(),
        contact,
        address,
    });
    assert_eq!(bench.exchange.places[&device].contact, contact);
}

#[test]
fn a_new_site() {
    let mut bench = Bench::new();
    let mut new = site();
    new.extensions.retain(|e| e.number.as_str() != "102");
    new.extensions[0].name = DisplayName::parse("Front desk").unwrap();
    // The phone of an extension that the exchange does not know yet can be faster than the site.
    bench.register("105", 1);
    new.extensions.push(extension("105", 1));
    assert_eq!(bench.handle(Input::Site(Arc::new(new))), []);
    assert!(!bench.exchange.places.contains_key(&device("102", 1)));

    let caller = || Caller::Device(device("101", 1));
    let out = bench.call_from(theirs(2), caller(), "102");
    assert!(out.contains(&end(theirs(2), Cause::NotFound)));
    bench.call_from(theirs(3), caller(), "105");
    let out = bench.ours(ours(1), U0);
    let [
        Output::Signal(SignalOrder::Call {
            to: called, shown, ..
        }),
    ] = &out[..]
    else {
        panic!("{out:?}");
    };
    assert_eq!(*called, to("105", 1));
    assert_eq!(shown.name.as_deref(), Some("Front desk"));
}

/// The site without these phones, counted from 1.
fn site_without(phones: &[(&str, u8)]) -> Input {
    let mut site = site();
    let removed: Vec<_> = phones.iter().map(|(e, n)| device(e, *n)).collect();
    for extension in &mut site.extensions {
        extension.devices.retain(|it| !removed.contains(&it.id));
    }
    Input::Site(Arc::new(site))
}

#[test]
fn a_phone_that_is_removed_is_out_of_its_calls_at_once() {
    let why = Cause::DeviceRemoved;
    for phone in ["101", "102"] {
        let mut bench = Bench::talking();
        // The others go on, also those of the same extension.
        bench.call_from(theirs(2), Caller::Device(device("103", 1)), "103");
        bench.now += Duration::from_secs(5);
        assert_eq!(bench.handle(site_without(&[("104", 1)])), []);
        let out = bench.handle(site_without(&[(phone, 1)]));
        assert_eq!(out[..4], [end(A, why), close(A), end(B, why), close(B)]);
        assert_eq!(bench.record(&out), (Some(party("102", 1)), 0, 5, why));
        let left: Vec<_> = bench.exchange.legs.keys().copied().collect();
        assert_eq!(left, [theirs(2), ours(2), ours(3)]);
    }

    // The caller of a call that rings.
    let mut bench = Bench::ringing("102");
    let out = bench.handle(site_without(&[("101", 1)]));
    assert_eq!(out[..4], [end(A, why), close(A), end(B, why), close(B)]);
    assert_eq!(bench.record(&out), (None, 0, 0, why));
    assert!(bench.is_empty());

    // Some of several phones that ring.
    let mut bench = Bench::ringing("103");
    let out = bench.handle(site_without(&[("103", 1), ("103", 3)]));
    assert_eq!(out, [end(B, why), close(B), end(D, why), close(D)]);
    assert_eq!(bench.answer(C).len(), 2);
    assert_eq!(bench.ours(A, T0).len(), 2);

    // The one that has just answered. The others can still do so.
    let mut bench = one_of_three_has_answered();
    let out = bench.handle(site_without(&[("103", 2)]));
    assert_eq!(out, [end(C, why), close(C)]);
    bench.ours(A, T0);
    assert_eq!(bench.answer(B).len(), 2);

    // All of them.
    let mut bench = Bench::ringing("103");
    let mut empty = site();
    empty.extensions[2].devices.clear();
    let out = bench.handle(Input::Site(Arc::new(empty)));
    assert_eq!(orders(out.clone()).len(), 8);
    assert_eq!(bench.record(&out).3, Cause::Offline);
    assert!(bench.is_empty());
}

/// The site in which this phone has another password.
fn site_with_new_password(extension: &str, n: u8) -> Input {
    let mut site = site();
    let id = device(extension, n);
    let devices = site.extensions.iter_mut().flat_map(|e| &mut e.devices);
    for device in devices.filter(|device| device.id == id) {
        device.digest = Some(password(&id, "another"));
    }
    Input::Site(Arc::new(site))
}

/// Someone may have lost it, and whoever has it now must not go on listening.
#[test]
fn a_phone_with_a_new_password_is_out_of_its_calls_at_once() {
    let why = Cause::DeviceRemoved;
    for phone in ["101", "102"] {
        let mut bench = Bench::talking();
        bench.call_from(theirs(2), Caller::Device(device("103", 1)), "103");
        assert_eq!(bench.handle(site_with_new_password("911", 1)), []);
        let out = bench.handle(site_with_new_password(phone, 1));
        assert_eq!(out[..4], [end(A, why), close(A), end(B, why), close(B)]);
        assert_eq!(bench.record(&out).3, why);
        let left: Vec<_> = bench.exchange.legs.keys().copied().collect();
        assert_eq!(left, [theirs(2), ours(2), ours(3)]);
        // Signalling has signed it out. If it has signed in again since, that counts.
        assert!(bench.exchange.places.contains_key(&device(phone, 1)));
        // The same password again is not a new one.
        assert_eq!(bench.handle(site_with_new_password(phone, 1)), []);
    }

    // One of several phones that ring.
    let mut bench = Bench::ringing("103");
    let out = bench.handle(site_with_new_password("103", 2));
    assert_eq!(out, [end(C, why), close(C)]);
}

#[test]
fn nobody_loses_an_emergency_call_because_the_site_changes() {
    let [a, b] = [A, B].map(|leg| LegId {
        lane: Lane::Emergency,
        ..leg
    });
    let mut bench = Bench::new();
    bench.call_from(a, Caller::Device(device("101", 1)), "102");
    bench.ours(b, U0);
    bench.answer(b);
    bench.ours(a, T0);
    for phone in ["101", "102"] {
        assert_eq!(bench.handle(site_with_new_password(phone, 1)), []);
        assert_eq!(bench.handle(site_without(&[(phone, 1)])), []);
    }
    assert_eq!(orders(bench.gone(a, Gone::HungUp)).len(), 3);
    assert!(bench.is_empty());
}

#[test]
fn an_app_has_its_own_kind_of_sound() {
    let mut site = site();
    site.extensions[1].devices[0].kind = DeviceKind::App;
    let mut bench = Bench::new();
    bench.handle(Input::Site(Arc::new(site)));
    let app = |leg| {
        Output::Sound(SoundOrder::Open {
            leg,
            kind: SoundKind::App { browser_at: None },
            wait: false,
        })
    };
    let out = bench.call("102");
    assert!(out.contains(&open(A, place("101", 1).address)) && out.contains(&app(B)));
    let out = bench.call_from(theirs(2), Caller::Device(device("102", 1)), "101");
    assert!(out.contains(&app(theirs(2))));
    assert!(out.contains(&open(C, place("101", 1).address)));
}

/// It is told one address only, so sound has to know where the browser is.
#[test]
fn a_browser_has_the_sound_of_an_app_and_an_address() {
    let mut site = site();
    let browser = &mut site.extensions[1].devices[0];
    browser.kind = DeviceKind::Browser;
    browser.digest = None;
    let mut bench = Bench::new();
    bench.handle(Input::Site(Arc::new(site)));
    let expected = |leg| {
        Output::Sound(SoundOrder::Open {
            leg,
            kind: SoundKind::App {
                browser_at: Some(place("102", 1).address),
            },
            wait: false,
        })
    };
    let out = bench.call("102");
    assert!(out.contains(&expected(B)), "{out:?}");
}

#[test]
fn a_phone_that_becomes_another_kind_is_out_of_its_calls_at_once() {
    let mut site = site();
    let phone = &mut site.extensions[1].devices[0];
    phone.kind = DeviceKind::App;
    let mut bench = Bench::talking();
    let out = bench.handle(Input::Site(Arc::new(site.clone())));
    assert_eq!(bench.record(&out).3, Cause::DeviceRemoved);
    // And one that needs no password any more.
    let phone = &mut site.extensions[1].devices[0];
    phone.kind = DeviceKind::Browser;
    phone.digest = None;
    bench.call_from(theirs(2), Caller::Device(device("101", 1)), "102");
    bench.ours(C, U0);
    let out = bench.handle(Input::Site(Arc::new(site)));
    assert!(out.contains(&end(C, Cause::DeviceRemoved)), "{out:?}");
}

#[test]
fn before_the_program_ends_every_phone_is_told() {
    let mut bench = Bench::talking();
    let caller = || Caller::Device(device("101", 1));
    // One of these phones rings, and two have not heard of the call yet.
    bench.call_from(theirs(2), caller(), "103");
    bench.ours(C, U0);
    let out = bench.handle(Input::Stop);
    let expected = [
        end(A, Cause::HungUp),
        close(A),
        end(B, Cause::HungUp),
        close(B),
        end(theirs(2), Cause::HungUp),
        close(theirs(2)),
        end(C, Cause::HungUp),
        close(C),
        close(D),
        close(ours(4)),
    ];
    let who = Some(party("102", 1));
    assert_eq!(bench.record(&out[..5]), (who, 0, 0, Cause::HungUp));
    assert_eq!(orders(out), expected);
    assert!(bench.is_empty());
    assert_eq!(bench.handle(Input::Stop), []);

    // Nobody can call any more. Phones hear that they can try again.
    for (n, number) in [(3, "102"), (4, "555")] {
        let out = orders(bench.call_from(theirs(n), caller(), number));
        assert_eq!(out, [end(theirs(n), Cause::Full)]);
    }
    let out = bench.call_from(theirs(5), caller(), "000");
    assert_eq!(out[0], end(theirs(5), Cause::NoTrunk));
    assert!(matches!(out[1], Output::Journal(Store::Emergency, _)));
    assert!(bench.is_empty());
}

#[test]
fn what_comes_after_the_end_means_nothing() {
    let mut bench = Bench::ringing("102");
    bench.gone(A, Gone::Cancelled);
    for leg in [A, B, ours(77)] {
        let id = if leg == A { T0 } else { U0 };
        assert_eq!(bench.ours(leg, id), []);
        assert_eq!(bench.answer(leg), []);
        assert_eq!(bench.refuse(leg, Refusal::Busy), []);
        assert_eq!(bench.gone(leg, Gone::HungUp), []);
        assert_eq!(bench.sound(SoundEvent::Failed { leg }), []);
        assert_eq!(bench.signal(SignalEvent::Rings { leg, early: None }), []);
        assert_eq!(bench.signal(SignalEvent::Confirmed { leg }), []);
        assert_eq!(
            bench.signal(SignalEvent::Offered { leg, id, sdp: None }),
            []
        );
    }
    assert_eq!(bench.handle(Input::Due), []);
    assert!(bench.is_empty());
}

#[test]
fn what_comes_twice_or_for_the_wrong_leg_changes_nothing() {
    let rings = |leg| SignalEvent::Rings { leg, early: None };
    let mut bench = Bench::talking();
    for (leg, id) in [(A, T0), (B, U0), (A, U0), (B, T0)] {
        assert_eq!(bench.ours(leg, id), []);
    }
    assert_eq!(bench.answer(B), []);
    assert_eq!(bench.answer(A), []);
    assert_eq!(bench.signal(rings(B)), []);
    assert_eq!(bench.call("102"), []);
    assert_eq!(bench.exchange.legs.len(), 2);

    let mut bench = Bench::ringing("102");
    assert_eq!(bench.ours(A, T0), [], "nobody has answered");
    assert_eq!(bench.answer(A), []);
    assert_eq!(bench.ours(B, U0), [], "it rings already");
    assert_eq!(bench.exchange.legs.len(), 2);

    // Sound that belongs to another round is not told to anyone.
    let mut bench = Bench::new();
    bench.call("102");
    assert_eq!(bench.ours(B, T0), []);
    assert_eq!(bench.ours(B, U0).len(), 1);
    bench.answer(B);
    assert_eq!(bench.ours(A, U0), []);
    assert_eq!(bench.ours(A, T0).len(), 2);
}

#[test]
fn calls_do_not_touch_each_other() {
    let mut bench = Bench::new();
    let caller = || Caller::Device(device("101", 1));
    bench.call_from(theirs(1), caller(), "102");
    bench.signal(rings(ours(1)));
    bench.now += Duration::from_secs(10);
    bench.call_from(theirs(2), caller(), "102");
    bench.signal(rings(ours(2)));
    assert_eq!(bench.exchange.legs.len(), 4);
    let first = bench.wait(20);
    assert_eq!(bench.record(&first), (None, 30, 0, Cause::NoAnswer));
    let left: Vec<_> = bench.exchange.legs.keys().copied().collect();
    assert_eq!(left, [theirs(2), ours(2)]);
    assert_ne!(bench.wait(10), []);
    assert!(bench.is_empty());
}

#[test]
fn several_calls_are_due_at_once() {
    let mut bench = Bench::new();
    for n in 1..=3 {
        bench.call_from(theirs(n), Caller::Device(device("101", 1)), "102");
    }
    bench.wait(100);
    assert!(bench.is_empty());
}

#[test]
fn the_journal_has_the_beginning_and_the_end() {
    let mut bench = Bench::new();
    let from = || Caller::Device(device("101", 1));
    for (place, number) in (1..).zip(["102", "104", "555"]) {
        let leg = theirs(place);
        let out = bench.call_from(leg, from(), number);
        let began = Entry::Began {
            record: record_of(leg),
            from: party("101", 1),
            dialled: Dialled::parse(number).unwrap(),
        };
        let began = Output::Journal(Store::Calls, began);
        assert!(out.contains(&began), "{number}: {out:?}");
        let ends = |output: &Output| {
            matches!(output, Output::Journal(_, Entry::Ended { record, .. })
                if *record == record_of(leg))
        };
        assert_eq!(out.iter().any(ends), number != "102");
    }
    bench.ours(B, U0);
    bench.answer(B);
    assert_eq!(bench.answered, BTreeMap::new());
    bench.ours(theirs(1), T0);
    let answered = BTreeMap::from([(record_of(theirs(1)), party("102", 1))]);
    assert_eq!(bench.answered, answered);
}

#[test]
fn the_journal_says_who_has_called() {
    let removed = device("999", 9);
    let trunk = TrunkId(1);
    let stranger = link::Party::Stranger(WayIn::LocalNetwork);
    let named = |extension, n| {
        let given = GivenName::new(device(extension, n));
        link::Party::Stranger(WayIn::Tls(given))
    };
    let home = place("101", 1).address;
    let (direct, front) = (Where::Direct(home), Where::Front(home));
    let shown = |number: Option<&str>| {
        let number = number.map(Into::into);
        Some(Shown { number, name: None })
    };
    let line = |number: Option<&str>| link::Party::Line {
        trunk,
        number: number.map(|number| Dialled::parse(number).unwrap()),
    };
    for (from, address, shown, party) in [
        (
            Caller::Device(device("101", 1)),
            direct,
            None,
            party("101", 1),
        ),
        (
            Caller::Device(device("101", 1)),
            front,
            None,
            party("101", 1),
        ),
        (
            Caller::Device(removed.clone()),
            direct,
            None,
            stranger.clone(),
        ),
        // Even then it is known whose name it gave.
        (Caller::Device(removed), front, None, named("999", 9)),
        (STRANGER, direct, None, stranger),
        // Not as a call of 101.
        (over_tls("101", 1), front, None, named("101", 1)),
        (
            Caller::Trunk(trunk),
            direct,
            shown(Some("+61733334444")),
            line(Some("+61733334444")),
        ),
        (Caller::Trunk(trunk), direct, shown(None), line(None)),
        (
            Caller::Trunk(trunk),
            direct,
            shown(Some("Anna")),
            line(None),
        ),
    ] {
        let (dialled, site) = match from {
            Caller::Trunk(_) => ("+61733334444", site_with_a_trunk()),
            Caller::Device(_) | Caller::Stranger(_) => ("555", site()),
        };
        let dialled = Dialled::parse(dialled).unwrap();
        let mut bench = Bench::new();
        assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
        let out = bench.signal(SignalEvent::Called {
            leg: A,
            record: record_of(A),
            address,
            from,
            is_at_home: true,
            dialled: dialled.clone(),
            unknown: None,
            shown,
            sdp: None,
        });
        let began = Entry::Began {
            record: record_of(A),
            from: party,
            dialled,
        };
        assert!(
            out.contains(&Output::Journal(Store::Calls, began)),
            "{out:?}"
        );
    }
}

/// It can be on hold, or the microphone is off. The call ends only if there is nobody any more.
#[test]
fn a_phone_that_is_quiet_is_asked() {
    let asked = |leg, phone| SignalEvent::Asked { leg, phone };
    for leg in [A, B] {
        let mut bench = Bench::talking();
        let since = bench.now;
        for _ in 0..2 {
            assert_eq!(bench.sound(SoundEvent::Quiet { leg, since }), []);
            assert_eq!(std::mem::take(&mut bench.asked), [leg]);
        }
        for phone in [Presence::Replied, Presence::Outside, Presence::Mute] {
            assert_eq!(bench.signal(asked(leg, phone)), []);
        }
        assert_eq!(bench.signal(SignalEvent::Trying { leg }), []);
        assert_eq!(bench.exchange.legs.len(), 2);
        let out = bench.signal(asked(leg, Presence::Gone));
        let why = Cause::Broken;
        assert_eq!(orders(out), [end(A, why), close(A), end(B, why), close(B)]);
        assert!(bench.is_empty());
    }

    // Before somebody answers, a phone has nothing to say.
    let mut bench = Bench::ringing("102");
    for leg in [A, B] {
        let since = bench.now;
        assert_eq!(bench.sound(SoundEvent::Quiet { leg, since }), []);
        assert_eq!(bench.signal(asked(leg, Presence::Gone)), []);
    }
    assert_eq!(bench.asked, []);
    assert_eq!(bench.exchange.legs.len(), 2);
}

/// Hands on each line of the log, as long as somebody wants them.
struct Log(mpsc::Sender<String>);

impl tracing::Subscriber for Log {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = String::new();
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                write!(line, "{field}={value:?} ").unwrap();
            },
        );
        let _ = self.0.send(line);
    }

    // Nobody here uses spans.

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// Runs this, and gives the lines that it has written into the log.
fn log_of(run: impl FnOnce()) -> Vec<String> {
    // While there is only one log, `tracing` asks the thread that comes to a line first whether
    // anybody reads it. In a test without a log that is a no, and it counts for good and for all.
    let _ = tracing::subscriber::set_global_default(Log(mpsc::channel().0));
    let (log, lines) = mpsc::channel();
    tracing::subscriber::with_default(Log(log), run);
    lines.try_iter().collect()
}

/// The engine has a line for each entry that it writes, and that is enough. A phone that dials 000
/// again and again must not push out what else is in the log.
#[test]
fn the_exchange_itself_says_nothing_about_calls_for_help() {
    let lines = log_of(|| {
        let mut bench = Bench::new();
        for n in 1..=1000 {
            let leg = emergency::urgent(n);
            let out = bench.call_from(leg, Caller::Device(device("101", 1)), "000");
            assert!(out.contains(&emergency::play(leg)), "{out:?}");
            bench.wait(1);
        }
    });
    assert_eq!(lines, [""; 0]);
}

/// The record only says that no line has taken such a call. What is wrong with the phone stands here.
#[test]
fn an_offer_that_is_of_no_use_is_in_the_log_and_does_not_fill_it() {
    let lines = log_of(|| {
        let mut bench = Bench::new();
        for n in 1..=101 {
            let leg = emergency::urgent(n);
            bench.call_from(leg, Caller::Device(device("101", 1)), "000");
            let (id, why) = (T0, Unusable::NoCommonCodec);
            bench.sound(SoundEvent::Unusable { leg, id, why });
            assert!(bench.is_empty());
            bench.now += Duration::from_millis(100);
        }
    });
    assert_eq!(lines.len(), 2, "{lines:?}");
    for (line, left_out) in lines.iter().zip(["left_out=0 ", "left_out=99 "]) {
        assert!(line.contains("why=NoCommonCodec "), "{line}");
        assert!(line.contains(left_out), "{line}");
        assert!(!line.contains(device("101", 1).as_str()), "{line}");
    }
}

/// Whoever dials can cause the same fault again and again. The log says it at once, and then every
/// 10 seconds how often it came. No line has the name of a phone.
#[test]
fn a_fault_that_comes_again_and_again_does_not_fill_the_log() {
    for (number, says) in [
        ("*994", "has no answer"),
        ("*990", "the call ends"),
        ("106", "begins anew"),
    ] {
        let lines = log_of(|| {
            let mut bench = Bench::new();
            for n in 1..=101 {
                // Only a call for help comes to this.
                bench.exchange.breaks_the_count = 1;
                bench.call(number);
                assert_eq!(bench.exchange.caught(), n, "{number}");
                bench.now += Duration::from_millis(100);
            }
        });
        assert_eq!(lines.len(), 2, "{number}: {lines:?}");
        for (line, left_out) in lines.iter().zip(["left_out=0 ", "left_out=99 "]) {
            assert!(line.contains(says) && line.contains(left_out), "{line}");
            assert!(!line.contains(device("101", 1).as_str()), "{line}");
        }
    }
}

/// Nor does a mistake of signalling, however often it comes.
#[test]
fn a_mistake_that_comes_again_and_again_does_not_fill_the_log() {
    type Mistake = fn(&mut Bench, usize);
    let same_leg: Mistake = |bench, _| {
        bench.call("102");
    };
    let one_more_phone: Mistake = |bench, n| {
        let now = bench.now;
        let device = device(&n.to_string(), 99);
        bench.exchange.registered(now, device, place("101", 1));
    };
    let places = limits::PHONES_SIGNED_IN - Bench::new().exchange.places.len();
    for (step, are_right, says) in [
        (same_leg, 1, "the ID of another one"),
        (one_more_phone, places, "more phones have signed in"),
    ] {
        let lines = log_of(|| {
            let mut bench = Bench::new();
            for n in 0..are_right {
                step(&mut bench, n);
            }
            for n in 0..101 {
                step(&mut bench, are_right + n);
                bench.now += Duration::from_millis(100);
            }
        });
        assert_eq!(lines.len(), 2, "{lines:?}");
        for (line, left_out) in lines.iter().zip(["left_out=0 ", "left_out=99 "]) {
            assert!(line.contains(says) && line.contains(left_out), "{line}");
        }
    }
}
