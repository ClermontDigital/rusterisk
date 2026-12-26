//! Apps that a push has to wake before they can ring.

use super::{
    passed_on::{ON_LINE_1, change, person, site_for},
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
    bench.answer(B);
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
