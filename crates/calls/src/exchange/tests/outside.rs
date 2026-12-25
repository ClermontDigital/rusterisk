//! A call that comes in on a line.

use super::{
    emergency::{HELP, urgent},
    lines::site_with_lines,
    *,
};

const ONE: TrunkId = TrunkId(1);
const TWO: TrunkId = TrunkId(2);
/// Who calls, and how people dial that.
const MOBILE: &str = "+61491570156";
const DIALLED: &str = "0491570156";
/// The only number of ours.
const OURS: &str = "+61733334444";

/// One line, and its number goes there.
pub fn site_to(target: Target) -> Site {
    let mut site = site_with_a_trunk();
    site.numbers[0].target = target;
    site
}

fn call_in(leg: LegId, trunk: TrunkId, number: Option<&str>) -> SignalEvent {
    SignalEvent::Called {
        leg,
        record: record_of(leg),
        from: Caller::Trunk(trunk),
        address: Where::Direct([203, 0, 113, 10].into()),
        is_at_home: false,
        dialled: Dialled::parse(OURS).unwrap(),
        unknown: None,
        shown: Some(Shown {
            number: number.map(Into::into),
            name: None,
        }),
        sdp: Some(sdp("offer of the caller")),
    }
}

pub fn anna() -> Target {
    Target::Extension(id_of("102"))
}

impl Bench {
    pub fn outside(site: Site) -> Self {
        let mut bench = Self::new();
        assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
        bench
    }

    /// Somebody calls our number on this line.
    pub fn comes_in(&mut self, leg: LegId, trunk: TrunkId, number: Option<&str>) -> Vec<Output> {
        self.signal(call_in(leg, trunk, number))
    }

    /// The provider says that somebody has called this number, and it is none of ours.
    fn comes_for(&mut self, n: u64, trunk: TrunkId, number: &str) {
        let mut event = call_in(theirs(n), trunk, None);
        if let SignalEvent::Called { unknown, .. } = &mut event {
            *unknown = Dialled::parse(number);
        }
        self.signal(event);
        assert!(!self.phones(theirs(n)).is_empty());
        self.gone(theirs(n), Gone::Cancelled);
    }

    fn unknown(&mut self, trunk: TrunkId) -> Vec<String> {
        let lines = self.exchange.on_lines(self.now).lines;
        let line = lines.into_iter().find(|line| line.trunk == trunk).unwrap();
        line.unknown.iter().map(|it| it.as_str().into()).collect()
    }

    /// The phones in the call of this leg, without whoever calls.
    fn phones(&self, caller: LegId) -> Vec<DeviceId> {
        let call = self.exchange.legs.get(&caller).map(|known| known.call);
        let call = call.and_then(|n| self.exchange.calls.get(&n));
        let phones = call.into_iter().flat_map(|call| call.parties().skip(1));
        phones.map(|it| it.end.device().unwrap().clone()).collect()
    }

    fn unconfirmed(&self) -> usize {
        let legs = self.exchange.legs.values();
        legs.filter(|known| !known.is_confirmed).count()
    }
}

/// An answer says what the provider lacks in the site. A call that nobody has proved does not,
/// because anybody could fill the list with that.
#[test]
fn addresses_that_the_site_lacks_are_named() {
    let last = |n: u8| IpAddr::from([198, 51, 100, n]);
    let mut bench = Bench::outside(site_to(anna()));
    let unlisted = |bench: &mut Bench| {
        let mut lines = bench.exchange.on_lines(bench.now).lines;
        lines.swap_remove(0).unlisted
    };
    let wants = |bench: &mut Bench, leg, n| {
        let (id, why) = (T0, Unusable::Unlisted(last(n)));
        bench.sound(SoundEvent::Unusable { leg, id, why });
    };
    for n in 1..=100 {
        bench.comes_in(theirs(n), ONE, None);
        wants(&mut bench, theirs(n), 7);
        bench.gone(theirs(n), Gone::Cancelled);
    }
    assert!(unlisted(&mut bench).is_empty());

    // In a call with somebody who is there.
    bench.comes_in(theirs(200), ONE, None);
    let phone = bench.exchange.legs.keys().copied();
    let phone = phone.filter(|leg| leg.maker == Maker::Exchange).max();
    let phone = phone.unwrap();
    bench.ours(phone, U0);
    bench.answer(phone);
    bench.ours(theirs(200), T0);
    bench.signal(SignalEvent::Confirmed { leg: theirs(200) });
    for n in [1, 2, 1, 1] {
        let (leg, address) = (theirs(200), last(n));
        bench.sound(SoundEvent::Unlisted { leg, address });
    }
    assert_eq!(unlisted(&mut bench), [last(2), last(1)]);
    // Somebody writes one of them down.
    let mut site = site_to(anna());
    site.trunks[0]
        .networks
        .push("198.51.100.2/32".parse().unwrap());
    bench.handle(Input::Site(Arc::new(site)));
    assert_eq!(unlisted(&mut bench), [last(1)]);

    // Emergency services have answered, wherever their sound is.
    bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
    let leg = bench.line_of(HELP);
    bench.ours(leg, U0);
    let address = last(9);
    bench.sound(SoundEvent::Unlisted { leg, address });
    assert_eq!(unlisted(&mut bench), [last(1), last(9)]);
}

/// From the first message to the last.
#[test]
fn somebody_outside_talks_to_a_phone() {
    let mut bench = Bench::outside(site_to(anna()));
    let out = bench.comes_in(A, ONE, Some(MOBILE));
    let began = Entry::Began {
        record: record_of(A),
        from: link::Party::Line {
            trunk: ONE,
            number: Dialled::parse(MOBILE),
        },
        dialled: Dialled::parse(OURS).unwrap(),
    };
    assert_eq!(out[0], Output::Journal(Store::Calls, began));
    let expected = [
        // It hears nothing before it has our answer.
        Output::Sound(SoundOrder::Open {
            leg: A,
            kind: SoundKind::Trunk {
                networks: site_with_a_trunk().trunks[0].networks.clone(),
                emergency: false,
                inside: false,
            },
            wait: true,
        }),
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
    assert_eq!(orders(out), expected);

    let out = bench.ours(B, U0);
    let [Output::Signal(SignalOrder::Call { to: called, .. })] = &out[..] else {
        panic!("{out:?}");
    };
    assert_eq!(*called, to("102", 1));
    let progress = SignalOrder::Progress {
        leg: A,
        early: None,
    };
    assert_eq!(bench.signal(rings(B)), [Output::Signal(progress)]);
    bench.answer(B);
    let answer = SignalOrder::Answer {
        leg: A,
        shown: None,
        sdp: sdp("ours"),
    };
    let join = SoundOrder::Join { a: A, b: B };
    let expected = [Output::Sound(join), Output::Signal(answer)];
    assert_eq!(bench.ours(A, T0), expected);

    let confirmed = || SignalEvent::Confirmed { leg: A };
    let start = Output::Sound(SoundOrder::Start { leg: A });
    assert_eq!(bench.signal(confirmed()), [start]);
    assert_eq!(bench.signal(confirmed()), []);

    let out = orders(bench.gone(A, Gone::HungUp));
    assert_eq!(out, [close(A), end(B, Cause::HungUp), close(B)]);
    assert!(bench.is_empty());
}

/// Nobody can take a message or say anything yet, and to ring without an end would be worse.
#[test]
fn it_goes_where_the_site_says_for_its_number() {
    let nobody = || Target::Extension(id_of("104"));
    let group = || Target::Group(GroupId(1));
    let of_103 = [("103", 1), ("103", 2), ("103", 3)];
    for (target, then, rings) in [
        (anna(), None, &[("102", 1)][..]),
        (Target::Extension(id_of("103")), None, &of_103),
        (group(), None, &[("101", 1), ("102", 1)]),
        // This one has no phone.
        (nobody(), Some(group()), &[("101", 1), ("102", 1)]),
        (nobody(), None, &[]),
        (nobody(), Some(Target::Messages(id_of("104"))), &[]),
        (Target::Messages(id_of("102")), None, &[]),
        (Target::Say(Prompt::Closed), None, &[]),
        (Target::Say(Prompt::NotInUse), None, &[]),
        // The site came apart.
        (Target::Group(GroupId(9)), None, &[]),
    ] {
        let context = format!("{target:?} {then:?}");
        let is_in_use = target != Target::Say(Prompt::NotInUse);
        let mut site = site_to(target);
        site.groups = vec![super::group("600", &["101", "102"], None)];
        site.extensions[3].then = then;
        let mut bench = Bench::outside(site);
        let out = bench.comes_in(A, ONE, None);
        let expected: Vec<_> = rings.iter().map(|(it, n)| device(it, *n)).collect();
        assert_eq!(bench.phones(A), expected, "{context}");
        if rings.is_empty() {
            let why = match is_in_use {
                true => Cause::Offline,
                false => Cause::NotFound,
            };
            assert_eq!(bench.record(&out), (None, 0, 0, why), "{context}");
            let out = orders(out);
            assert!(out.contains(&end(A, why)), "{context}: {out:?}");
            assert!(bench.is_empty(), "{context}");
        }
    }
}

/// The number as people dial it, so that they can call back, and which of our numbers was called.
#[test]
fn a_phone_shows_who_calls_and_which_number() {
    let overseas = "+442079460123";
    for (name, number, shows) in [
        (None, Some(MOBILE), (Some(DIALLED), None)),
        (
            Some("Orders"),
            Some(MOBILE),
            (Some(DIALLED), Some("Orders 0491570156")),
        ),
        (
            Some("Orders"),
            Some(overseas),
            (Some("0011442079460123"), Some("Orders 0011442079460123")),
        ),
        // Whoever calls hides it.
        (Some("Orders"), None, (None, Some("Orders"))),
        (None, None, (None, None)),
    ] {
        let mut site = site_to(anna());
        site.numbers[0].name = name.map(|name| DisplayName::parse(name).unwrap());
        let mut bench = Bench::outside(site);
        bench.comes_in(A, ONE, number);
        let out = bench.ours(B, U0);
        let [Output::Signal(SignalOrder::Call { shown, .. })] = &out[..] else {
            panic!("{out:?}");
        };
        let shown = (shown.number.as_deref(), shown.name.as_deref());
        assert_eq!(shown, shows, "{name:?} {number:?}");
    }
}

/// It has its place on the one where it comes, whatever the site says of the number.
/// A number that nobody has written down rings where the main number of the line does, and whoever
/// looks after the office sees it.
#[test]
fn numbers_that_nobody_knows_are_named() {
    let mut bench = Bench::outside(site_to(anna()));
    let numbers: Vec<_> = (0..12).map(|n| format!("61755501{n:03}")).collect();
    for (n, number) in (1..).zip(&numbers) {
        bench.comes_for(n, ONE, number);
    }
    assert_eq!(bench.unknown(ONE), numbers[2..]);
    // Each of them is there once.
    bench.comes_for(20, ONE, &numbers[5]);
    let expected = [&numbers[2..5], &numbers[6..], &numbers[5..6]].concat();
    assert_eq!(bench.unknown(ONE), expected);

    // Somebody writes it down now.
    let mut site = site_to(anna());
    let mut number = site.numbers[0].clone();
    number.number = FullNumber::parse(&format!("+{}", numbers[5])).unwrap();
    site.numbers.push(number);
    bench.handle(Input::Site(Arc::new(site.clone())));
    assert_eq!(bench.unknown(ONE), expected[..9]);
    // The line leaves and comes back.
    let line = site.trunks.remove(0);
    bench.handle(Input::Site(Arc::new(site.clone())));
    assert!(bench.exchange.on_lines(bench.now).lines.is_empty());
    site.trunks.insert(0, line);
    bench.handle(Input::Site(Arc::new(site)));
    assert!(bench.unknown(ONE).is_empty());
}

#[test]
fn a_number_can_come_in_on_each_line() {
    let mut site = site_with_lines(2);
    site.numbers = site_to(anna()).numbers;
    site.trunks[1].networks = vec!["198.51.100.0/24".parse().unwrap()];
    site.trunks[1].inside = true;
    let networks = site.trunks[1].networks.clone();
    let mut bench = Bench::outside(site);
    let out = bench.comes_in(A, TWO, None);
    let kind = SoundKind::Trunk {
        networks,
        emergency: false,
        inside: true,
    };
    let (leg, wait) = (A, true);
    let open = Output::Sound(SoundOrder::Open { leg, kind, wait });
    assert!(out.contains(&open), "{out:?}");
    let count = |trunk| bench.exchange.calls_on(trunk).count();
    assert_eq!((count(ONE), count(TWO)), (0, 1));
}

#[test]
fn a_line_that_is_full_is_busy() {
    let mut bench = Bench::outside(site_to(anna()));
    for n in 1..=4 {
        bench.comes_in(theirs(n), ONE, None);
        assert_eq!(bench.phones(theirs(n)).len(), 1);
    }
    let fifth = theirs(5);
    assert_eq!(bench.comes_in(fifth, ONE, None), [end(fifth, Cause::Busy)]);
    bench.gone(theirs(2), Gone::Cancelled);
    bench.comes_in(fifth, ONE, None);
    assert_eq!(bench.phones(fifth).len(), 1);
}

/// And the log does not say who that was, nor does it fill up.
#[test]
fn a_call_without_a_place_is_in_the_log_and_not_in_the_journal() {
    type Act = fn(&mut Bench) -> Vec<Output>;
    let cases: [(LegId, Cause, Act); 5] = [
        (A, Cause::NoTrunk, |bench| {
            bench.comes_in(A, TWO, Some(MOBILE))
        }),
        // It has nothing to do there.
        (HELP, Cause::NotAllowed, |bench| {
            bench.comes_in(HELP, ONE, Some(MOBILE))
        }),
        (A, Cause::NotFound, |bench| {
            // The site has changed while the call was on its way.
            let mut site = site_to(anna());
            site.numbers.clear();
            bench.handle(Input::Site(Arc::new(site)));
            bench.comes_in(A, ONE, Some(MOBILE))
        }),
        (A, Cause::Full, |bench| {
            bench.handle(Input::Stop);
            bench.comes_in(A, ONE, Some(MOBILE))
        }),
        (A, Cause::Broken, |bench| {
            bench.exchange.fuse = Some(0);
            bench.comes_in(A, ONE, Some(MOBILE))
        }),
    ];
    for (leg, why, act) in cases {
        let lines = log_of(|| {
            let mut bench = Bench::outside(site_to(anna()));
            for _ in 0..101 {
                assert_eq!(act(&mut bench), [end(leg, why)]);
                assert!(bench.is_empty());
                bench.now += Duration::from_millis(100);
            }
        });
        assert!(lines.iter().all(|line| !line.contains("491570156")));
        let lines = lines.iter().filter(|line| line.contains("gets no place"));
        let lines: Vec<_> = lines.collect();
        assert_eq!(lines.len(), 2, "{why:?}: {lines:?}");
        for (line, left_out) in lines.iter().zip(["left_out=0 ", "left_out=99 "]) {
            assert!(line.contains(&format!("why={why:?} ")), "{line}");
            assert!(line.contains(left_out), "{line}");
        }
    }
}

/// As long as nobody has our answer, all of them together have a share. A large group makes many
/// legs of a few calls.
#[test]
fn calls_on_lines_leave_room_for_colleagues_and_for_help() {
    let mut bench = Bench::in_a_large_office();
    let lines = site_to(Target::Group(GroupId(1)));
    let mut site = Site::clone(&bench.exchange.site);
    site.offices = lines.offices;
    site.numbers = lines.numbers;
    site.trunks = lines.trunks;
    site.trunks[0].calls = 10;
    // 32 phones.
    site.groups = vec![group("600", &CROWD[..8], None)];
    assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);

    let mut has_place = 0;
    for n in 1..=20 {
        let leg = theirs(n);
        if bench.comes_in(leg, ONE, None) == [end(leg, Cause::Full)] {
            assert_eq!(bench.unconfirmed(), limits::UNCONFIRMED_LEGS);
        } else {
            assert!(!bench.phones(leg).is_empty());
            has_place += 1;
        }
        assert!(bench.unconfirmed() <= limits::UNCONFIRMED_LEGS);
    }
    assert_eq!(has_place, 10);
    assert_eq!(bench.exchange.legs.len(), limits::UNCONFIRMED_LEGS);

    let colleague = theirs(101);
    bench.call_from(colleague, Caller::Device(device("101", 1)), "102");
    assert_eq!(bench.phones(colleague), [device("102", 1)]);
    // The line is full by now, so the newest call there ends.
    let out = bench.call_from(urgent(102), Caller::Device(device("102", 1)), "000");
    assert!(out.contains(&end(theirs(10), Cause::MadeRoom)), "{out:?}");
    assert!(bench.is_tried(urgent(102)));

    // Whoever has our answer counts with the others.
    let phone = bench.exchange.legs.iter().find_map(|(leg, known)| {
        let first = bench.exchange.legs[&A].call;
        (known.call == first && *leg != A).then_some(*leg)
    });
    let phone = phone.unwrap();
    bench.ours(phone, U0);
    bench.answer(phone);
    bench.ours(A, T0);
    let before = bench.unconfirmed();
    bench.signal(SignalEvent::Confirmed { leg: A });
    assert_eq!(bench.unconfirmed(), before - 2);
    assert_eq!(bench.phones(A).len(), 1);
}

/// Nobody hears any more what it says. A change that leaves it where it is ends no call.
#[test]
fn a_call_ends_when_its_line_gets_another_provider() {
    type Change = fn(&mut Trunk);
    let cases: [(Change, bool); 8] = [
        (|line| line.name = DisplayName::parse("New").unwrap(), true),
        (|line| line.calls = 1, true),
        (
            |line| line.networks = vec!["203.0.0.0/16".parse().unwrap()],
            true,
        ),
        (
            |line| line.networks = vec!["198.51.100.0/24".parse().unwrap()],
            false,
        ),
        (|line| line.server = "sip.example.org".into(), false),
        (|line| line.port = Some(5070), false),
        (|line| line.our_port = 5063, false),
        (|line| line.id = TWO, false),
    ];
    for talks in [false, true] {
        for (n, (change, goes_on)) in cases.into_iter().enumerate() {
            let mut bench = Bench::outside(site_to(anna()));
            bench.comes_in(A, ONE, None);
            bench.ours(B, U0);
            if talks {
                bench.answer(B);
                bench.ours(A, T0);
                bench.signal(SignalEvent::Confirmed { leg: A });
            }
            let mut site = site_to(anna());
            change(&mut site.trunks[0]);
            let out = orders(bench.handle(Input::Site(Arc::new(site))));
            if goes_on {
                assert_eq!(out, [], "{n}");
                assert_eq!(bench.phones(A).len(), 1);
            } else {
                let why = Cause::NoTrunk;
                let expected = [end(A, why), close(A), end(B, why), close(B)];
                assert_eq!(out, expected, "{n}");
                assert!(bench.is_empty());
            }
        }
    }
}

#[test]
fn whatever_breaks_no_other_call_ends() {
    for fuse in 0.. {
        let mut bench = Bench::outside(site_to(anna()));
        bench.call_from(theirs(2), Caller::Device(device("101", 1)), "103");
        let legs = bench.exchange.legs.len();
        bench.exchange.fuse = Some(fuse);
        let out = bench.comes_in(A, ONE, None);
        if bench.exchange.fuse.take().is_some() {
            assert_eq!(bench.phones(A), [device("102", 1)]);
            assert!(fuse > 5, "{fuse}");
            break;
        }
        assert!(out.contains(&end(A, Cause::Broken)), "{fuse}: {out:?}");
        assert_eq!(bench.exchange.legs.len(), legs, "{fuse}");
        assert_eq!(bench.unconfirmed(), 0, "{fuse}");
    }
}
