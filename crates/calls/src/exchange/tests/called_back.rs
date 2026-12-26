//! A call that comes in after somebody has called for help. Emergency services may be calling back.

use link::Budget;

use super::{
    emergency::urgent,
    lines::{called, main_number},
    passed_on::{ON_LINE_1, change, person, site_for},
    room::ends,
    *,
};

const ONE: TrunkId = TrunkId(1);
const HOUR: u64 = 60 * 60;

fn phone(extension: &str, n: u8) -> Caller {
    Caller::Device(device(extension, n))
}

/// The number of the first line goes to 104, who has no phone, and 101 is the one whom the site
/// names for calls back.
fn quiet_site() -> Site {
    site_for(person("104"), 1)
}

impl Bench {
    /// So many phones of a new extension have signed in.
    fn with_phones(&mut self, extension: &str, count: u8) {
        let mut site = Site::clone(&self.exchange.site);
        site.extensions.push(super::extension(extension, count));
        assert_eq!(self.handle(Input::Site(Arc::new(site))), []);
        for n in 1..=count {
            self.register(extension, n);
        }
    }

    /// Somebody dials 000, a line gets the call, and they hang up.
    pub fn has_dialled(&mut self, from: Caller) {
        self.expects_help = true;
        let leg = urgent(self.exchange.last_call + 1000);
        self.call_from(leg, from, "000");
        let line = self.line_of(leg);
        assert_eq!(called(&self.ours(line, U0)).len(), 1);
        self.gone(leg, Gone::HungUp);
        assert!(!self.exchange.legs.contains_key(&leg));
    }

    /// Two talk after a call has come in.
    fn takes_up(&mut self, caller: LegId, phone: LegId) {
        self.answer(phone);
        self.ours(caller, T0);
        self.signal(SignalEvent::Confirmed { leg: caller });
        assert!(self.exchange.legs[&caller].is_confirmed);
    }

    /// Whoever rings in the call of this leg.
    fn phones_of(&self, caller: LegId) -> Vec<DeviceId> {
        let call = &self.exchange.calls[&self.exchange.legs[&caller].call];
        let phones = call.parties().skip(1);
        phones.map(|it| it.end.device().unwrap().clone()).collect()
    }

    fn calls_help(&mut self, from: Caller) -> Vec<(u64, Cause)> {
        let leg = urgent(self.exchange.last_call + 1000);
        ends(&self.call_from(leg, from, "000"))
    }
}

/// First the one that has dialled last, then whom the site names, and then the others.
#[test]
fn whoever_has_dialled_rings_when_they_call_back() {
    let mut site = site_for(person("102"), 1);
    site.emergency[0].callback = id_of("911");
    let mut bench = Bench::for_calls_out(site);
    bench.comes(A);
    assert_eq!(bench.goes_to(), ["102"]);
    bench.gone(A, Gone::Cancelled);

    bench.has_dialled(phone("101", 1));
    bench.has_dialled(phone("103", 2));
    let out = bench.comes(theirs(2));
    let Some(Output::Sound(SoundOrder::Open { kind, .. })) = out.get(1) else {
        panic!("{out:?}");
    };
    // Sound from somewhere else is heard as well.
    assert!(matches!(
        kind,
        SoundKind::Trunk {
            emergency: true,
            ..
        }
    ));
    let rings = Entry::Rings {
        record: record_of(theirs(2)),
        extensions: ["103", "911", "101", "102"].map(id_of).into(),
    };
    assert!(out.contains(&Output::Journal(Store::Calls, rings)));
    let expected = [("103", 2), ("911", 1), ("101", 1), ("102", 1)];
    let expected = expected.map(|(extension, n)| device(extension, n));
    assert_eq!(bench.phones_of(theirs(2)), expected);
    assert_eq!(bench.goes_to(), ["103", "911", "101", "102"]);
    bench.gone(theirs(2), Gone::Cancelled);

    // One that is not signed in takes no place. One that is silent does.
    bench.exchange.places.remove(&device("103", 2));
    bench.replies("101", 1, ContactState::Failed);
    bench.comes(theirs(3));
    assert_eq!(bench.goes_to(), ["911", "101", "102"]);
    bench.gone(theirs(3), Gone::Cancelled);

    // Whoever is not signed in at all has no phone that we could ring, and changes no order.
    bench.has_dialled(STRANGER);
    bench.comes(theirs(4));
    assert_eq!(bench.goes_to(), ["911", "101", "102"]);
    bench.gone(theirs(4), Gone::Cancelled);

    // A colleague who dials this number is nobody who calls back.
    bench.expects_help = false;
    bench.call_from(theirs(5), phone("103", 1), "0733334401");
    assert_eq!(bench.goes_to(), ["102"]);
}

#[test]
fn no_more_ring_than_there_is_room_for() {
    let mut site = quiet_site();
    let crowd = CROWD.map(|number| extension(number, PHONES_OF_EACH));
    site.extensions.extend(crowd);
    site.emergency[0].callback = id_of("150");
    site.extensions.push(extension("150", 10));
    let mut bench = Bench::with_a_crowd();
    assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
    bench.with_phones("151", 1);
    for n in 1..=10 {
        bench.register("150", n);
    }
    let crowd = CROWD.map(|number| (1..=PHONES_OF_EACH).map(move |n| device(number, n)));
    let crowd: Vec<_> = crowd.into_iter().flatten().take(32).collect();
    for device in &crowd {
        bench.has_dialled(Caller::Device(device.clone()));
    }
    let named: Vec<_> = (1..=10).map(|n| device("150", n)).collect();
    let others = crowd.iter().rev().skip(1).take(21);
    let last = crowd.last().unwrap();
    let expected: Vec<_> = [last].into_iter().chain(&named).chain(others).collect();
    bench.comes(A);
    assert_eq!(bench.phones_of(A).iter().collect::<Vec<_>>(), expected);
    bench.gone(A, Gone::Cancelled);

    // One for the caller, and five for phones.
    bench.exchange.most_legs = 6;
    bench.comes(theirs(2));
    let first: Vec<_> = bench.phones_of(theirs(2));
    assert_eq!(first.iter().collect::<Vec<_>>(), expected[..5]);
    bench.gone(theirs(2), Gone::Cancelled);

    // One that is named as well has one place.
    bench.has_dialled(phone("150", 3));
    bench.comes(theirs(3));
    let expected = [3, 1, 2, 4, 5].map(|n| device("150", n));
    assert_eq!(bench.phones_of(theirs(3)), expected);
}

/// Somebody may need help at night as well.
#[test]
fn neither_hours_nor_somebody_who_is_away_keep_them_out() {
    let night = ScheduleId(1);
    let by_hours = |open: &str, closed: Target| Target::ByHours {
        schedule: night,
        open: Box::new(person(open)),
        closed: Box::new(closed),
    };
    let group = Target::Group(GroupId(1));
    let mut site = site_for(by_hours("102", group.clone()), 1);
    site.groups = vec![super::group("600", &["103", "911"], Some(person("102")))];
    change(&mut site, "103").away = true;
    let mut bench = Bench::for_calls_out(site);
    bench.has_dialled(phone("101", 1));
    bench.comes(A);
    assert_eq!(bench.goes_to(), ["101", "102", "103", "103", "103", "911"]);
    bench.gone(A, Gone::Cancelled);
    bench.handle(Input::Closed(vec![night]));
    bench.comes(theirs(2));
    assert_eq!(bench.goes_to(), ["101", "103", "103", "103", "911", "102"]);
}

/// After they have rung for two minutes, somebody outside is called, and then the number goes where
/// it always goes.
#[test]
fn if_nobody_answers_they_reach_somebody_outside() {
    let mut site = quiet_site();
    change(&mut site, "104").then = Some(person("102"));
    // None of this counts for them.
    site.allowed.clear();
    site.spending = None;
    site.trunks[0].minutes_a_day = 0;
    let begun = |count: usize| {
        let mut bench = Bench::for_calls_out(site.clone());
        bench.has_dialled(phone("911", 1));
        bench.comes(A);
        assert_eq!(bench.goes_to(), ["911", "101"]);
        let first = bench.line_of(A).n - 1;
        for n in 0..count {
            bench.signal(rings(ours(first + n as u64)));
        }
        (bench, ours(first), ours(first + 1), ours(first + 2))
    };

    // They ring, and nobody comes.
    let (mut bench, .., line) = begun(2);
    assert_eq!(bench.wait(119), []);
    bench.wait(1);
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
    bench.signal(rings(line));
    bench.wait(120);
    assert_eq!(bench.goes_to(), ["102"]);

    // Everybody declines, and the line has no place.
    let (mut bench, first, second, line) = begun(2);
    bench.refuse(first, Refusal::Declined);
    assert_eq!(bench.goes_to(), [""; 0]);
    bench.refuse(second, Refusal::Busy);
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
    bench.refuse(line, Refusal::Full);
    assert_eq!(bench.goes_to(), ["102"]);

    // Nothing replies. Then all of them ring together.
    let (mut bench, first, second, line) = begun(0);
    assert_eq!(bench.wait(3), []);
    bench.wait(1);
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
    assert!(bench.exchange.legs.contains_key(&first));
    bench.answer(line);
    let out = bench.ours(A, T0);
    assert!(out.contains(&end(second, Cause::AnsweredElsewhere)));
    bench.signal(SignalEvent::Confirmed { leg: A });

    // The minutes count, but they end nothing, and neither does the time.
    assert_eq!(bench.wait(6 * HOUR), []);
    let used = 6 * 60 + 1;
    assert_eq!(bench.used(&Budget::Site), used);
    assert_eq!(bench.used(&Budget::Line(ONE)), used);
    assert_eq!(bench.used(&Budget::Diversion(main_number(1))), 0);
    let out = bench.gone(line, Gone::HungUp);
    assert_eq!(bench.record(&out).3, Cause::HungUp);

    // And if nobody has a phone there, that is so at once.
    bench.exchange.places.clear();
    bench.comes(theirs(2));
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
    // Somebody else at the same time does not go there.
    bench.register("102", 1);
    bench.comes(theirs(3));
    assert_eq!(bench.goes_to(), ["102"]);
}

#[test]
fn after_a_day_it_is_a_call_like_any_other() {
    let mut bench = Bench::for_calls_out(site_for(person("102"), 1));
    // No line gets this one.
    bench.call_from(urgent(1), phone("101", 1), "000");
    bench.gone(urgent(1), Gone::HungUp);
    bench.comes(A);
    assert_eq!(bench.goes_to(), ["102"]);
    bench.gone(A, Gone::Cancelled);

    bench.has_dialled(phone("101", 1));
    bench.wait(24 * HOUR - 1);
    bench.comes(theirs(2));
    assert_eq!(bench.goes_to(), ["101", "102"]);
    bench.gone(theirs(2), Gone::Cancelled);
    bench.wait(1);
    bench.expects_help = false;
    bench.comes(theirs(3));
    assert_eq!(bench.goes_to(), ["102"]);
}

/// Signalling takes them although memory is short, and is told so again and again.
#[test]
fn for_an_hour_they_come_in_whatever_happens() {
    let mut bench = Bench::for_calls_out(site_for(person("102"), 2));
    assert_eq!(bench.let_through, [[]; 0]);
    bench.has_dialled(phone("101", 1));
    assert_eq!(bench.let_through, [[main_number(1)]]);
    bench.has_dialled(phone("101", 1));
    bench.wait(HOUR - 1);
    assert_eq!(bench.let_through, vec![[main_number(1)]; 2]);
    bench.wait(10);
    assert_eq!(bench.let_through.len(), 3);
    assert_eq!(bench.let_through[2], []);
    bench.wait(10);
    assert_eq!(bench.let_through.len(), 3);

    // A line that is gone gives nobody a way in.
    bench.has_dialled(phone("101", 1));
    let mut site = Site::clone(&bench.exchange.site);
    site.trunks.remove(0);
    site.emergency.remove(0);
    bench.handle(Input::Site(Arc::new(site)));
    assert_eq!(bench.let_through.len(), 5);
    assert_eq!(bench.let_through[4], []);
}

/// The disk knows who has dialled.
#[test]
fn a_new_start_forgets_nobody() {
    let earlier = |extension: &str, n: u64, tried: Option<link::Tried>, waited: u32| {
        let entry = Entry::Emergency {
            record: record_of(theirs(100 + n)),
            by: phone(extension, 1),
            address: Where::Direct([192, 168, 1, 1].into()),
            dialled: Dialled::parse("000").unwrap(),
            office: None,
            tried,
            connected: false,
            more: 0,
            more_tried: 0,
            more_connected: 0,
            waited,
        };
        Earlier {
            at: Timestamp::UNIX_EPOCH,
            entry,
            is_at_home: true,
        }
    };
    let on = |trunk: u32| {
        Some(link::Tried {
            trunk: TrunkId(trunk),
            shown: main_number(trunk),
        })
    };
    let day = 24 * 60 * 60;
    let entries = vec![
        earlier("103", 1, on(1), day),
        earlier("911", 2, on(1), day - 1),
        earlier("101", 3, None, 0),
        earlier("101", 4, on(2), 0),
    ];
    let mut site = site_for(person("102"), 2);
    site.emergency[0].callback = id_of("104");
    let mut bench = Bench::for_calls_out(site);
    assert_eq!(bench.handle(Input::Attempts(entries)), []);
    bench.expects_help = true;
    bench.comes(A);
    assert_eq!(bench.goes_to(), ["911", "102"]);
}

/// But it does end, because somebody else needs help now.
#[test]
fn it_gives_way_to_the_next_call_for_help_only_after_all_others() {
    let site = |calls: u16| {
        let mut site = quiet_site();
        site.trunks[0].calls = calls;
        let crowd = CROWD.map(|number| extension(number, PHONES_OF_EACH));
        site.extensions.extend(crowd);
        site
    };
    let begun = |calls: u16| {
        let mut bench = Bench::with_a_crowd();
        assert_eq!(bench.handle(Input::Site(Arc::new(site(calls)))), []);
        bench.has_dialled(phone("911", 1));
        bench.wait(5 * 60);
        bench
    };
    let help = || phone("103", 1);

    // The other one is older, and ends all the same.
    let mut bench = begun(2);
    bench.ordinary(1001);
    bench.comes(A);
    assert_eq!(bench.calls_help(help()), [(1001, Cause::MadeRoom)]);
    // After the first hour, it is one like any other.
    let mut bench = begun(2);
    bench.ordinary(1001);
    bench.comes(A);
    let phone_of_a = bench.line_of(A);
    bench.goes_to();
    bench.takes_up(A, phone_of_a);
    bench.wait(HOUR - 5 * 60);
    assert_eq!(bench.calls_help(help()), [(1, Cause::MadeRoom)]);

    // Of two, the one that nobody has answered. Of two that are answered, the newest.
    for both in [false, true] {
        let mut bench = begun(2);
        for (caller, talks) in [(A, both), (theirs(2), true)] {
            bench.comes(caller);
            let phone = bench.line_of(caller);
            bench.goes_to();
            if talks {
                bench.takes_up(caller, phone);
            }
        }
        let ends = if both { 2 } else { 1 };
        assert_eq!(bench.calls_help(help()), [(ends, Cause::MadeRoom)]);
    }

    // A third one is not kept, so nobody can take a line for good.
    let mut bench = begun(4);
    bench.ordinary(1001);
    for n in 1..=3 {
        bench.comes(theirs(n));
    }
    assert_eq!(bench.calls_help(help()), [(3, Cause::MadeRoom)]);
}

/// Room was made there, and no ordinary call can have it.
#[test]
fn it_can_have_the_place_that_is_kept_for_calls_for_help() {
    let mut site = quiet_site();
    site.trunks[0].calls = 2;
    let crowd = CROWD.map(|number| extension(number, PHONES_OF_EACH));
    site.extensions.extend(crowd);
    let mut bench = Bench::with_a_crowd();
    assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
    bench.ordinary(1001);
    bench.ordinary(1002);
    bench.has_dialled(phone("911", 1));
    assert!(!bench.exchange.has_room(bench.now, ONE));
    bench.comes(A);
    assert_eq!(bench.goes_to(), ["911", "101"]);
    // Now it is full.
    let busy = [end(theirs(2), Cause::Busy)];
    assert_eq!(bench.comes(theirs(2)), busy);
}

#[test]
fn whatever_breaks_while_they_call_back_no_other_call_ends() {
    for fuse in 0.. {
        let mut bench = Bench::for_calls_out(quiet_site());
        bench.has_dialled(phone("911", 1));
        bench.call_from(theirs(2), phone("101", 1), "103");
        let legs = bench.exchange.legs.len();
        bench.exchange.fuse = Some(fuse);
        let out = bench.comes(A);
        if bench.exchange.fuse.take().is_some() {
            assert_eq!(bench.phones_of(A).len(), 2);
            assert!(fuse > 5, "{fuse}");
            break;
        }
        assert!(out.contains(&end(A, Cause::Broken)), "{fuse}: {out:?}");
        assert_eq!(bench.exchange.legs.len(), legs, "{fuse}");
    }
}

/// Whoever they have reached gives them to somebody else. The call has an end from then on, and is
/// still the last one that gives way.
#[test]
fn a_call_back_is_given_to_somebody_else() {
    let mut bench = Bench::for_calls_out(site_for(person("101"), 1));
    bench.has_dialled(phone("102", 1));
    bench.comes(A);
    assert_eq!(bench.goes_to(), ["102", "101"]);
    let legs = bench.exchange.legs.keys().copied();
    let mut phones = legs.filter(|leg| leg.maker == Maker::Exchange);
    let first = phones.next().unwrap();
    bench.takes_up(A, first);
    // Only a person ends it, whatever a phone says or does not say.
    let phone = Presence::Gone;
    assert_eq!(bench.signal(SignalEvent::Asked { leg: first, phone }), []);
    let is_kept = |bench: &Bench| {
        let mut calls = bench.exchange.calls.values();
        calls.next().unwrap().is_kept(bench.now)
    };
    assert!(is_kept(&bench));

    bench.expects_help = false;
    let to = Dialled::parse("911").unwrap();
    let leg = first;
    let joining = None;
    let out = bench.signal(SignalEvent::Transfer { leg, to, joining });
    let (leg, result) = (first, Err(Cause::NotAllowed));
    let refused = Output::Signal(SignalOrder::TransferResult { leg, result });
    assert_eq!(
        out,
        [refused],
        "nobody gives emergency services to emergency services"
    );

    let to = Dialled::parse("101").unwrap();
    let leg = first;
    bench.signal(SignalEvent::Transfer { leg, to, joining });
    assert!(is_kept(&bench));
    assert_eq!(bench.goes_to(), ["101"]);
    let legs = bench.exchange.legs.keys().copied();
    let next = legs
        .filter(|leg| leg.maker == Maker::Exchange)
        .max()
        .unwrap();
    bench.answer(next);
    bench.no_news(next, OfferId { by: Side::Us, n: 1 });
    assert!(bench.exchange.calls.values().all(Call::is_joined));
    let longest = limits::LONGEST_CALL.as_secs();
    let out = bench.wait(longest);
    assert!(out.contains(&end(A, Cause::TooLong)), "{out:?}");
}
