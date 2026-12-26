//! Apps that a push has to wake before they can ring.

use super::{
    passed_on::{ON_LINE_1, change, person, site_for, to_mobile},
    *,
};

/// 102 has only an app, and the second phone of 103 is one. A push can wake both.
fn with_apps(mut site: Site) -> Site {
    for (number, phone) in [("102", 0), ("103", 1)] {
        let app = &mut change(&mut site, number).devices[phone];
        (app.kind, app.can_wake) = (DeviceKind::App, true);
    }
    site
}

/// The server is there, and no phone has signed in.
fn bench() -> Bench {
    let mut bench = Bench::empty();
    let site = with_apps(site());
    assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
    assert_eq!(bench.handle(Input::ServerHere(true)), []);
    bench
}

fn signs_in(extension: &str, n: u8) -> SignalEvent {
    let place = place(extension, n);
    SignalEvent::Registered {
        device: device(extension, n),
        contact: place.contact,
        address: place.address,
    }
}

fn app(leg: LegId) -> Output {
    Output::Sound(SoundOrder::Open {
        leg,
        kind: SoundKind::App { browser_at: None },
        wait: false,
    })
}

fn make_offer(leg: LegId) -> Output {
    Output::Sound(SoundOrder::MakeOffer {
        leg,
        id: U0,
        like: Some(A),
    })
}

fn is_for_the_server(output: &Output) -> bool {
    matches!(output, Output::Tell(_))
}

/// The name under which the server and the apps of this person know the call. The server is told
/// once, and of nobody else.
#[track_caller]
fn woken(out: &[Output], extension: &str) -> CallId {
    let told: Vec<_> = out.iter().filter(|it| is_for_the_server(it)).collect();
    match told[..] {
        [
            Output::Tell(Event::Ring {
                call,
                extension: whose,
            }),
        ] if *whose == id_of(extension) => *call,
        _ => panic!("{out:?}"),
    }
}

fn over(call: CallId, answered: bool) -> Output {
    Output::Tell(Event::RingOver { call, answered })
}

/// Our offer for this leg is ready, so the phone is called. Where, and under which name.
#[track_caller]
fn called(bench: &mut Bench, leg: LegId) -> (Destination, Option<CallId>) {
    let out = bench.ours(leg, U0);
    let [Output::Signal(SignalOrder::Call { to, call, .. })] = &out[..] else {
        panic!("{out:?}");
    };
    (to.clone(), *call)
}

/// Nobody is there when the call begins. The app wakes up, signs in and rings. To wait for it has
/// taken no leg.
#[test]
fn an_app_is_woken_and_rings_once_it_has_signed_in() {
    let mut bench = bench();
    let out = bench.call("102");
    let call = woken(&out, "102");
    assert_eq!(bench.exchange.legs.len(), 1);
    assert_eq!(bench.wait(3), []);

    let out = bench.signal(signs_in("102", 1));
    assert_eq!(orders(out), [app(B), make_offer(B)]);
    assert_eq!(called(&mut bench, B), (to("102", 1), Some(call)));
    bench.signal(rings(B));
    // It rings once: not again when its time to wake up is over, and not when it says once more
    // that it is there while its answer is on the way to the caller.
    assert_eq!(bench.wait(7), []);
    bench.answer(B);
    assert_eq!(bench.signal(signs_in("102", 1)), []);
    let out = bench.ours(A, T0);
    assert!(out.contains(&over(call, true)), "{out:?}");

    // The server has heard all that it needs.
    let out = bench.gone(A, Gone::HungUp);
    assert!(!out.iter().any(is_for_the_server), "{out:?}");
    assert!(bench.is_empty() && bench.exchange.waking.is_empty());
}

/// A push has gone out, so the call waits as long as a phone may take to ring, and no longer.
#[test]
fn an_app_that_does_not_wake_up_has_not_answered() {
    let mut bench = bench();
    let call = woken(&bench.call("102"), "102");
    assert_eq!(bench.wait(14), []);
    let out = bench.wait(1);
    let expected = [over(call, false), end(A, Cause::NoAnswer), close(A)];
    assert_eq!(orders(out.clone()), expected);
    assert_eq!(bench.record(&out), (None, 15, 0, Cause::NoAnswer));
    assert!(bench.is_empty() && bench.exchange.waking.is_empty());

    // Without the server no push goes out, so nobody is waited for.
    let mut bench = self::bench();
    assert_eq!(bench.handle(Input::ServerHere(false)), []);
    let out = bench.call("102");
    assert_eq!(bench.record(&out).3, Cause::Offline);
    assert!(!out.iter().any(is_for_the_server), "{out:?}");
}

/// An app that sleeps can look as if it were there. The desk phones ring at once. The app rings
/// when it signs in, or where it was once it has had its time to wake up.
#[test]
fn an_app_that_has_signed_in_before_the_call_rings_later_than_the_desk_phones() {
    let mut bench = bench();
    for n in 1..=3 {
        bench.register("103", n);
    }
    let out = bench.call("103");
    let call = woken(&out, "103");
    let desks = [
        open(B, place("103", 1).address),
        open(C, place("103", 3).address),
    ];
    assert!(desks.iter().all(|desk| out.contains(desk)), "{out:?}");
    assert_eq!(bench.exchange.legs.len(), 3);
    for leg in [B, C] {
        assert_eq!(called(&mut bench, leg).1, Some(call));
        bench.signal(rings(leg));
    }
    assert_eq!(bench.wait(9), []);
    assert_eq!(bench.wait(1), [app(D), make_offer(D)]);
    assert_eq!(called(&mut bench, D), (to("103", 2), Some(call)));

    // It wakes up after all. Where it rang, nobody is any more, and it rings where it is now.
    let (moved, address) = (ContactId(9999), IpAddr::from([10, 0, 0, 1]));
    let anew = || SignalEvent::Registered {
        device: device("103", 2),
        contact: moved,
        address,
    };
    let again = ours(4);
    let expected = [
        end(D, Cause::Offline),
        close(D),
        app(again),
        make_offer(again),
    ];
    assert_eq!(bench.signal(anew()), expected);
    let there = Destination::Contact {
        device: device("103", 2),
        contact: moved,
    };
    assert_eq!(called(&mut bench, again), (there, Some(call)));
    // It only says again that it is there.
    assert_eq!(bench.signal(anew()), []);

    bench.answer(again);
    let out = bench.ours(A, T0);
    let stops = [B, C].map(|leg| end(leg, Cause::AnsweredElsewhere));
    assert!(stops.iter().all(|stop| out.contains(stop)), "{out:?}");
    assert!(out.contains(&over(call, true)), "{out:?}");
}

/// An app that says 503, or whose connection is gone, rings again where it signs in next. One that
/// is busy, or where somebody declines, does not.
#[test]
fn an_app_that_could_not_be_reached_rings_again_and_one_that_declines_does_not() {
    let mut bench = bench();
    let call = woken(&bench.call("102"), "102");
    bench.signal(signs_in("102", 1));
    called(&mut bench, B);
    assert_eq!(bench.refuse(B, Refusal::Unavailable), [close(B)]);
    assert_eq!(bench.exchange.legs.len(), 1);

    let out = bench.signal(signs_in("102", 1));
    assert_eq!(orders(out), [app(C), make_offer(C)]);
    assert_eq!(called(&mut bench, C).1, Some(call));
    let out = bench.refuse(C, Refusal::Declined);
    assert!(out.contains(&over(call, false)), "{out:?}");
    assert_eq!(bench.record(&out).3, Cause::Busy);
    assert!(bench.is_empty() && bench.exchange.waking.is_empty());

    // The call goes on to wait for the other phones of somebody who has declined on one. But that
    // one does not ring again.
    let mut bench = self::bench();
    bench.register("103", 1);
    let call = woken(&bench.call("103"), "103");
    called(&mut bench, B);
    assert_eq!(bench.refuse(B, Refusal::Declined), [close(B)]);
    assert_eq!(bench.signal(signs_in("103", 1)), []);
    let out = bench.signal(signs_in("103", 2));
    assert_eq!(orders(out), [app(C), make_offer(C)]);
    assert_eq!(called(&mut bench, C).1, Some(call));

    // Neither does an app where somebody has declined, while a desk phone still rings.
    let mut bench = self::bench();
    bench.register("103", 1);
    woken(&bench.call("103"), "103");
    called(&mut bench, B);
    bench.signal(signs_in("103", 2));
    called(&mut bench, C);
    assert_eq!(bench.refuse(C, Refusal::Declined), [close(C)]);
    assert_eq!(bench.signal(signs_in("103", 2)), []);
}

/// When the turn of somebody is over, the server hears that at once, also if nothing in the office
/// rings after that. And their app does not ring any more.
#[test]
fn an_app_is_not_woken_once_the_call_has_gone_on() {
    let mut site = with_apps(site_for(person("101"), 1));
    change(&mut site, "102").then = Some(to_mobile(None));
    let mut bench = Bench::offline(site.clone(), &["101"]);
    assert_eq!(bench.handle(Input::ServerHere(true)), []);
    let call = woken(&bench.call("102"), "102");
    bench.signal(signs_in("102", 1));
    called(&mut bench, B);
    let out = bench.refuse(B, Refusal::Unavailable);
    assert!(!out.iter().any(is_for_the_server), "{out:?}");
    // It could not be reached, so it is waited for until the time of 102 is over.
    assert_eq!(bench.wait(14), []);
    let out = bench.wait(1);
    assert!(out.contains(&over(call, false)), "{out:?}");
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
    assert_eq!(bench.signal(signs_in("102", 1)), []);

    // Somebody declines on the app, so the turn of 102 is over at once.
    let mut bench = Bench::offline(site, &["101"]);
    assert_eq!(bench.handle(Input::ServerHere(true)), []);
    let call = woken(&bench.call("102"), "102");
    bench.signal(signs_in("102", 1));
    called(&mut bench, B);
    let out = bench.refuse(B, Refusal::Declined);
    assert!(out.contains(&over(call, false)), "{out:?}");
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
}

/// An app that wakes up while there is no room rings when it signs in the next time.
#[test]
fn without_room_an_app_rings_when_it_signs_in_again() {
    let mut bench = bench();
    let call = woken(&bench.call("102"), "102");
    let most = bench.exchange.most_legs;
    bench.exchange.most_legs = 1;
    assert_eq!(bench.signal(signs_in("102", 1)), []);
    assert_eq!(bench.wait(10), []);
    bench.exchange.most_legs = most;
    let out = bench.signal(signs_in("102", 1));
    assert_eq!(orders(out), [app(B), make_offer(B)]);
    assert_eq!(called(&mut bench, B).1, Some(call));
}

/// The server is gone while a call waits. No push goes out any more, so the app rings where it has
/// signed in last.
#[test]
fn without_the_server_an_app_rings_where_it_is() {
    let mut bench = bench();
    bench.register("102", 1);
    let call = woken(&bench.call("102"), "102");
    assert_eq!(bench.exchange.legs.len(), 1);
    let out = bench.handle(Input::ServerHere(false));
    assert_eq!(out, [app(B), make_offer(B)]);
    assert_eq!(called(&mut bench, B).1, Some(call));

    // The server hears of the end all the same, for when it is back.
    let out = bench.gone(A, Gone::Cancelled);
    assert!(out.contains(&over(call, false)), "{out:?}");

    // A call that begins now waits for nobody.
    let out = bench.call_from(theirs(2), Caller::Device(device("101", 1)), "102");
    assert!(out.contains(&app(C)), "{out:?}");
    assert!(!out.iter().any(is_for_the_server), "{out:?}");
}

/// A number outside for when nobody can be reached is called at once only if no app can be woken
/// either. Otherwise the app has the time that a phone may take to ring.
#[test]
fn a_number_for_when_nobody_is_there_waits_for_an_app_that_is_woken() {
    let site = with_apps(site_for(person("102"), 2));
    let mut bench = Bench::offline(site, &["101"]);
    assert_eq!(bench.handle(Input::ServerHere(true)), []);
    let call = woken(&bench.comes(A), "102");
    assert!(bench.goes_to().is_empty());
    assert_eq!(bench.wait(14), []);
    bench.wait(1);
    assert_eq!(bench.goes_to(), [ON_LINE_1]);

    // The app can still wake up, and rings beside the number outside.
    let out = bench.signal(signs_in("102", 1));
    assert!(out.contains(&app(C)), "{out:?}");
    assert_eq!(called(&mut bench, C).1, Some(call));
}

/// The server hears that the ringing is over also if the call breaks, because the exchange keeps
/// what it has told.
#[test]
fn the_server_hears_of_the_end_if_the_call_breaks() {
    let mut bench = bench();
    let call = woken(&bench.call("102"), "102");
    bench.exchange.fuse = Some(0);
    let out = bench.signal(signs_in("102", 1));
    assert!(out.contains(&over(call, false)), "{out:?}");
    assert!(out.contains(&end(A, Cause::Broken)), "{out:?}");
    assert!(bench.is_empty() && bench.exchange.waking.is_empty());
}

/// Each person in a group has a name of their own for the call, and only those who have an app to
/// wake are named to the server.
#[test]
fn in_a_group_each_person_with_an_app_is_woken() {
    let mut site = with_apps(site());
    site.groups = vec![group("200", &["102", "103", "104"], None)];
    let mut bench = Bench::empty();
    assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
    assert_eq!(bench.handle(Input::ServerHere(true)), []);
    bench.register("103", 1);
    let out = bench.call("200");
    let told = out.iter().filter_map(|output| match output {
        Output::Tell(Event::Ring { call, extension }) => Some((*extension, *call)),
        _ => None,
    });
    let told: BTreeMap<_, _> = told.collect();
    let people: Vec<_> = told.keys().copied().collect();
    assert_eq!(people, [id_of("102"), id_of("103")]);
    assert_ne!(told[&id_of("102")], told[&id_of("103")]);
    // The desk phone of 103 has the name that its app will have.
    assert_eq!(called(&mut bench, B).1, Some(told[&id_of("103")]));

    let out = bench.gone(A, Gone::Cancelled);
    for call in told.values() {
        assert!(out.contains(&over(*call, false)), "{out:?}");
    }
    assert!(bench.is_empty() && bench.exchange.waking.is_empty());
}

/// Whoever is away has chosen that no phone of theirs rings. So no app of theirs is woken either,
/// alone or in a group.
#[test]
fn nobody_is_woken_for_somebody_who_is_away() {
    let mut site = with_apps(site());
    change(&mut site, "102").away = true;
    site.groups = vec![group("200", &["102", "103"], None)];
    let mut bench = Bench::empty();
    assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
    assert_eq!(bench.handle(Input::ServerHere(true)), []);
    let out = bench.call("102");
    assert_eq!(bench.record(&out).3, Cause::NoAnswer);
    assert!(!out.iter().any(is_for_the_server), "{out:?}");

    let out = bench.call_from(theirs(2), Caller::Device(device("101", 1)), "200");
    woken(&out, "103");
}

/// Emergency services may be calling back. An app is woken for that too, and it rings at once as
/// well where it has signed in last, because then nobody may wait for a push.
#[test]
fn when_help_may_be_calling_back_an_app_is_woken_and_rings_at_once() {
    let site = with_apps(site_for(person("104"), 1));
    let mut bench = Bench::for_calls_out(site);
    assert_eq!(bench.handle(Input::ServerHere(true)), []);
    bench.has_dialled(Caller::Device(device("102", 1)));
    woken(&bench.comes(A), "102");
    assert_eq!(bench.goes_to(), ["102", "101"]);
    // It rings once, also when its time to wake up is over.
    assert_eq!(bench.wait(10), []);
    bench.gone(A, Gone::Cancelled);

    // One that has not signed in is woken, and rings when it has.
    let device = device("102", 1);
    bench.signal(SignalEvent::Unregistered { device });
    let call = woken(&bench.comes(theirs(2)), "102");
    assert_eq!(bench.goes_to(), ["101"]);
    let out = bench.signal(signs_in("102", 1));
    let leg = out.iter().find_map(|output| match output {
        Output::Sound(SoundOrder::MakeOffer { leg, .. }) => Some(*leg),
        _ => None,
    });
    assert_eq!(called(&mut bench, leg.unwrap()), (to("102", 1), Some(call)));
}

/// Whatever happens, and in whatever order: the server hears of the end of each ringing that it
/// was told of, once, and of no other. What the exchange keeps of that is what the server knows.
mod random {
    use proptest::{prelude::*, sample::Index};

    use super::*;

    const NUMBERS: [&str; 3] = ["102", "103", "200"];
    /// The app of 102, and the desk phones and the app of 103.
    const PHONES: [(&str, u8); 4] = [("102", 1), ("103", 1), ("103", 2), ("103", 3)];
    /// Where each of them is when it has moved.
    const MOVED: [u64; 4] = [9001, 9002, 9003, 9004];

    #[derive(Debug, Clone)]
    enum Step {
        /// 101 dials one of `NUMBERS`.
        Call(usize),
        /// One of `PHONES` signs in, where it always is or somewhere else.
        SignsIn(usize, bool),
        SignsOut(usize),
        Wait(u64),
        Server(bool),
        /// A phone that was called. It may be out of the call by now.
        Phone(Index, Does),
        /// One of the calls of 101.
        HangsUp(Index),
        /// The next step of a call breaks.
        Breaks,
    }

    #[derive(Debug, Clone, Copy)]
    enum Does {
        Rings,
        Answers,
        Refuses(Refusal),
        Goes(Gone),
    }

    /// With each step, whether sound and the caller's phone say at once what they owe.
    fn step() -> impl Strategy<Value = (Step, bool)> {
        let does = prop_oneof![
            3 => Just(Does::Rings),
            3 => Just(Does::Answers),
            1 => Just(Does::Refuses(Refusal::Unavailable)),
            1 => Just(Does::Refuses(Refusal::Declined)),
            1 => Just(Does::Refuses(Refusal::Busy)),
            1 => Just(Does::Goes(Gone::Lost)),
            1 => Just(Does::Goes(Gone::HungUp)),
        ];
        let step = prop_oneof![
            3 => (0..NUMBERS.len()).prop_map(Step::Call),
            6 => (0..PHONES.len(), any::<bool>())
                .prop_map(|(phone, has_moved)| Step::SignsIn(phone, has_moved)),
            1 => (0..PHONES.len()).prop_map(Step::SignsOut),
            6 => (0..12_u64).prop_map(Step::Wait),
            1 => any::<bool>().prop_map(Step::Server),
            8 => (any::<Index>(), does).prop_map(|(phone, does)| Step::Phone(phone, does)),
            2 => any::<Index>().prop_map(Step::HangsUp),
            1 => Just(Step::Breaks),
        ];
        (step, prop::bool::weighted(0.8))
    }

    struct World {
        bench: Bench,
        /// The legs of the calls that 101 has begun, and how many those are.
        callers: Vec<LegId>,
        next: u64,
        /// The legs of the phones that were called.
        phones: Vec<LegId>,
        /// What sound and the phone of a caller still have to say.
        owed: Vec<Input>,
        /// Each ringing that the server was told of, and whether it has heard of its end.
        told: BTreeMap<CallId, bool>,
    }

    impl World {
        /// The server is there, nobody has signed in, and 102 leads to 103.
        fn new() -> Self {
            let mut site = with_apps(site());
            site.groups = vec![group("200", &["102", "103"], None)];
            change(&mut site, "102").then = Some(Target::Extension(id_of("103")));
            let mut bench = Bench::empty();
            assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
            assert_eq!(bench.handle(Input::ServerHere(true)), []);
            Self {
                bench,
                callers: Vec::new(),
                next: 0,
                phones: Vec::new(),
                owed: Vec::new(),
                told: BTreeMap::new(),
            }
        }

        fn handle(&mut self, input: Input) {
            for output in self.bench.handle(input) {
                match output {
                    Output::Sound(
                        SoundOrder::MakeOffer { leg, id, .. }
                        | SoundOrder::MakeAnswer { leg, id, .. },
                    ) => {
                        let sdp = sdp("ours");
                        let ours = SoundEvent::Ours { leg, id, sdp };
                        self.owed.push(Input::Sound(ours));
                    }
                    Output::Signal(SignalOrder::Call { leg, .. }) => self.phones.push(leg),
                    Output::Signal(SignalOrder::Answer { leg, .. }) => {
                        let confirmed = SignalEvent::Confirmed { leg };
                        self.owed.push(Input::Signal(confirmed));
                    }
                    Output::Tell(Event::Ring { call, .. }) => {
                        let before = self.told.insert(call, false);
                        assert_eq!(before, None, "the same ringing begins twice");
                    }
                    Output::Tell(Event::RingOver { call, .. }) => {
                        let before = self.told.insert(call, true);
                        assert_eq!(before, Some(false), "it is over twice, or never began");
                    }
                    _ => {}
                }
            }
            self.check();
        }

        /// The exchange keeps exactly what the server takes to be ringing, and only for calls
        /// that it still has.
        fn check(&self) {
            let exchange = &self.bench.exchange;
            let open = self.told.iter().filter(|(_, is_over)| !**is_over);
            let open: Vec<_> = open.map(|(call, _)| *call).collect();
            let kept = exchange.waking.values().flatten();
            let mut kept: Vec<_> = kept.map(|(call, _)| *call).collect();
            kept.sort_unstable();
            assert_eq!(open, kept);
            let mut calls = exchange.waking.keys();
            assert!(calls.all(|n| exchange.calls.contains_key(n)));
        }

        fn settle(&mut self) {
            while let Some(input) = self.owed.pop() {
                self.handle(input);
            }
        }

        fn take(&mut self, step: Step) {
            match step {
                Step::Call(number) => {
                    self.next += 1;
                    let leg = theirs(self.next);
                    self.callers.push(leg);
                    let from = Caller::Device(device("101", 1));
                    self.handle(Input::Signal(SignalEvent::Called {
                        leg,
                        record: record_of(leg),
                        address: whence(&from, place("101", 1).address),
                        from,
                        is_at_home: true,
                        dialled: Dialled::parse(NUMBERS[number]).unwrap(),
                        unknown: None,
                        shown: None,
                        sdp: Some(sdp("offer of the caller")),
                    }));
                }
                Step::SignsIn(phone, has_moved) => {
                    let (extension, n) = PHONES[phone];
                    let place = place(extension, n);
                    let (contact, address) = match has_moved {
                        true => (ContactId(MOVED[phone]), IpAddr::from([10, 0, 0, n])),
                        false => (place.contact, place.address),
                    };
                    let device = device(extension, n);
                    self.handle(Input::Signal(SignalEvent::Registered {
                        device,
                        contact,
                        address,
                    }));
                }
                Step::SignsOut(phone) => {
                    let (extension, n) = PHONES[phone];
                    let device = device(extension, n);
                    self.handle(Input::Signal(SignalEvent::Unregistered { device }));
                }
                Step::Wait(seconds) => {
                    self.bench.now += Duration::from_secs(seconds);
                    let due = self.bench.exchange.next_due();
                    if due.is_some_and(|due| due <= self.bench.now) {
                        self.handle(Input::Due);
                    }
                }
                Step::Server(is_here) => self.handle(Input::ServerHere(is_here)),
                Step::Phone(phone, does) => {
                    if self.phones.is_empty() {
                        return;
                    }
                    let leg = self.phones[phone.index(self.phones.len())];
                    let sdp = Some(sdp("their answer"));
                    let event = match does {
                        Does::Rings => rings(leg),
                        Does::Answers => SignalEvent::Answered { leg, sdp },
                        Does::Refuses(why) => SignalEvent::Refused { leg, code: 0, why },
                        Does::Goes(why) => SignalEvent::Gone { leg, why },
                    };
                    self.handle(Input::Signal(event));
                }
                Step::HangsUp(caller) => {
                    if self.callers.is_empty() {
                        return;
                    }
                    let leg = self.callers[caller.index(self.callers.len())];
                    let why = Gone::HungUp;
                    self.handle(Input::Signal(SignalEvent::Gone { leg, why }));
                }
                Step::Breaks => self.bench.exchange.fuse = Some(0),
            }
        }

        /// Every caller hangs up. After that nothing rings, so the server has heard of every
        /// end, and the exchange keeps nothing.
        fn ends(mut self) {
            self.settle();
            for leg in self.callers.clone() {
                let why = Gone::HungUp;
                self.handle(Input::Signal(SignalEvent::Gone { leg, why }));
            }
            self.settle();
            for _ in 0..30 {
                self.take(Step::Wait(10));
                self.settle();
            }
            assert!(self.told.values().all(|is_over| *is_over));
            assert!(self.bench.exchange.waking.is_empty());
            assert!(self.bench.is_empty());
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(ProptestConfig::default().cases.max(2000)))]

        #[test]
        fn the_server_hears_of_the_end_of_each_ringing_once(
            steps in prop::collection::vec(step(), 1..80),
        ) {
            let mut world = World::new();
            for (step, settles) in steps {
                world.take(step);
                if settles {
                    world.settle();
                }
            }
            world.ends();
        }
    }
}
