//! A call that the site passes on to a number outside: because nobody in the office can be reached,
//! or because somebody has such a number in their `then`.

use link::Budget;
use types::{Clip, ToSend};

use super::{calls_out::open_site, lines::main_number, *};

const MOBILE: &str = "+61491570156";
pub const ON_LINE_1: &str = "+61491570156 on 1 as +61733334401";
const ON_LINE_2: &str = "+61491570156 on 2 as +61733334402";

fn mobile() -> FullNumber {
    FullNumber::parse(MOBILE).unwrap()
}

pub fn person(number: &str) -> Target {
    Target::Extension(id_of(number))
}

pub fn to_mobile(then: Option<Target>) -> Target {
    Target::Outside {
        number: mobile(),
        seconds: 20,
        then: then.map(Box::new),
    }
}

/// So many lines, and the number of the first one goes there.
pub fn site_for(target: Target, lines: u32) -> Site {
    let number = OutsideNumber {
        number: main_number(1),
        name: None,
        trunk: TrunkId(1),
        target,
        if_unreachable: Some(mobile()),
    };
    Site {
        numbers: vec![number],
        ..open_site(lines)
    }
}

pub fn change<'a>(site: &'a mut Site, number: &str) -> &'a mut Extension {
    let mut extensions = site.extensions.iter_mut();
    extensions.find(|it| it.number.as_str() == number).unwrap()
}

fn diverted() -> Budget {
    Budget::Diversion(main_number(1))
}

impl Bench {
    /// The office has no internet, and only these phones are somewhere else.
    pub fn offline(site: Site, but: &[&str]) -> Self {
        let mut bench = Self::for_calls_out(site);
        bench.exchange.places.clear();
        for extension in but {
            bench.register(extension, 1);
        }
        bench
    }

    /// Somebody outside calls the number of the first line.
    pub fn comes(&mut self, leg: LegId) -> Vec<Output> {
        self.signal(SignalEvent::Called {
            leg,
            record: record_of(leg),
            from: Caller::Trunk(TrunkId(1)),
            address: Where::Direct([203, 0, 113, 10].into()),
            is_at_home: false,
            dialled: Dialled::parse(main_number(1).as_str()).unwrap(),
            unknown: None,
            shown: None,
            sdp: Some(sdp("offer of the caller")),
        })
    }

    /// Whoever is called now. Of a phone its extension, and of a number outside also the line and
    /// what it shows there.
    pub fn goes_to(&mut self) -> Vec<String> {
        let known = self.exchange.legs.values().map(|known| &known.leg);
        let new = known.filter(|leg| leg.id.maker == Maker::Exchange && !leg.in_signalling);
        let new: Vec<_> = new.map(|leg| leg.id).collect();
        let mut called = Vec::new();
        for leg in new {
            let out = self.ours(leg, U0);
            let [
                Output::Signal(SignalOrder::Call {
                    to,
                    shown,
                    may_be_help,
                    ..
                }),
            ] = &out[..]
            else {
                panic!("{out:?}");
            };
            called.push(match to {
                Destination::Contact { device, .. } => {
                    assert_eq!(*may_be_help, self.expects_help);
                    device.as_str()[12..15].to_owned()
                }
                Destination::Trunk {
                    trunk,
                    number: ToSend::Number(number),
                } => {
                    let shown = shown.number.as_deref().unwrap();
                    format!("{} on {} as {shown}", number.as_str(), trunk.0)
                }
                Destination::Trunk { .. } => panic!("{to:?}"),
            });
        }
        called
    }

    fn refuses_line(&mut self, leg: LegId, code: u16, why: Refusal) -> Vec<Output> {
        self.signal(SignalEvent::Refused { leg, code, why })
    }
}

/// Whether anybody can be reached is asked of those to whom the hours lead now.
#[test]
fn the_hours_say_who_could_be_reached() {
    let by_hours = |open: &str, closed: &str| Target::ByHours {
        schedule: ScheduleId(1),
        open: Box::new(person(open)),
        closed: Box::new(person(closed)),
    };
    // Of the two, only 101 is there.
    for (open, closed, is_closed, is_reached) in [
        ("101", "102", false, true),
        ("101", "102", true, false),
        ("102", "101", false, false),
        ("102", "101", true, true),
    ] {
        let mut bench = Bench::offline(site_for(by_hours(open, closed), 2), &["101"]);
        let now_closed = Vec::from_iter(is_closed.then_some(ScheduleId(1)));
        assert_eq!(bench.handle(Input::Closed(now_closed)), []);
        bench.comes(A);
        let expected = if is_reached { "101" } else { ON_LINE_1 };
        assert_eq!(bench.goes_to(), [expected], "{open} {closed} {is_closed}");
    }
}

/// It shows the number that was called, and pays for itself.
#[test]
fn if_nobody_is_there_the_mobile_is_called_at_once() {
    let mut bench = Bench::offline(site_for(person("102"), 2), &["101"]);
    bench.comes(A);
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
    assert_eq!(bench.signal(rings(B)).len(), 1);

    // There is one such call at a time, because the mobile may send it back to us.
    let out = bench.comes(theirs(2));
    assert!(bench.goes_to().is_empty());
    let ends = Output::Signal(SignalOrder::End {
        leg: theirs(2),
        why: Cause::Offline,
    });
    assert!(out.contains(&ends), "{out:?}");

    bench.answer(B);
    assert_eq!(bench.ours(A, T0).len(), 2);
    assert_eq!(bench.used(&diverted()), 2);
    assert_eq!(bench.used(&Budget::Site), 2);
    assert_eq!(bench.used(&Budget::Line(TrunkId(1))), 2);
    let began = bench.uses.iter().filter_map(|entry| match entry {
        Entry::LineBegan { way, extension, .. } => Some((*way, *extension)),
        _ => None,
    });
    let began: Vec<_> = began.collect();
    assert_eq!(began[..2], [(link::Way::In, None), (link::Way::Out, None)]);
    let out = bench.gone(B, Gone::HungUp);
    assert_eq!(bench.record(&out).3, Cause::HungUp);

    bench.comes(theirs(3));
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
}

/// They have signed in and are gone since, as when the internet of the office fails. They go on
/// ringing beside the mobile, and whoever answers first has the call.
#[test]
fn if_no_phone_replies_the_mobile_is_called_as_well() {
    let begun = || {
        let mut bench = Bench::for_calls_out(site_for(person("102"), 2));
        bench.comes(A);
        assert_eq!(bench.goes_to(), ["102"]);
        assert_eq!(bench.wait(3), []);
        bench.wait(1);
        assert_eq!(bench.goes_to(), [ON_LINE_1]);
        bench
    };
    let mut bench = begun();
    bench.signal(rings(C));
    bench.answer(C);
    let out = bench.ours(A, T0);
    assert!(out.contains(&end(B, Cause::AnsweredElsewhere)), "{out:?}");

    // The phone was only slow.
    let mut bench = begun();
    bench.signal(rings(B));
    bench.answer(B);
    let out = bench.ours(A, T0);
    assert!(out.contains(&end(C, Cause::AnsweredElsewhere)), "{out:?}");
    assert_eq!(bench.used(&Budget::Site), 0);
    // With that the way to the mobile is over. They give the call to somebody else, and whoever
    // rings from now on is busy, also their own phone when it comes back: no line is tried.
    bench.signal(SignalEvent::Confirmed { leg: A });
    let (leg, to) = (B, Dialled::parse("103").unwrap());
    let joining = None;
    let out = bench.signal(SignalEvent::Transfer { leg, to, joining });
    let result = Ok(());
    let agreed = Output::Signal(SignalOrder::TransferResult { leg, result });
    assert!(out.contains(&agreed), "{out:?}");
    for _ in 0..8 {
        let called = bench.goes_to();
        assert!(called.iter().all(|who| who.len() == 3), "{called:?}");
        let known = bench.exchange.legs.values().map(|known| known.leg.id);
        let ringing: Vec<_> = known.filter(|leg| leg.maker == Maker::Exchange).collect();
        for leg in ringing {
            bench.refuse(leg, Refusal::Busy);
        }
    }
    assert!(bench.exchange.calls.is_empty());
    assert_eq!(bench.used(&Budget::Site), 0);

    // Nobody can be reached there. Another line is tried, and the phone still has its time.
    let mut bench = begun();
    bench.refuses_line(C, 503, Refusal::Full);
    assert_eq!(bench.goes_to(), [ON_LINE_2]);
    assert_eq!(bench.refuses_line(D, 486, Refusal::Busy), [close(D)]);
    assert_eq!(bench.wait(14), []);
    let out = bench.wait(1);
    assert_eq!(bench.record(&out).3, Cause::NoAnswer);
    assert!(bench.is_empty());

    // The line itself has not replied.
    let mut bench = begun();
    assert_eq!(bench.wait(3), []);
    let out = bench.wait(1);
    assert!(out.contains(&end(C, Cause::NoTrunk)), "{out:?}");
    assert_eq!(bench.goes_to(), [ON_LINE_2]);
}

/// Then somebody can come to it, or has decided not to.
#[test]
fn a_phone_that_replies_keeps_the_call_in_the_office() {
    type Act = fn(&mut Bench);
    let replies: [Act; 3] = [
        |bench| assert_eq!(bench.signal(SignalEvent::Trying { leg: B }), []),
        |bench| assert_eq!(bench.signal(rings(B)).len(), 1),
        |bench| {
            bench.refuses_line(B, 486, Refusal::Busy);
        },
    ];
    for reply in replies {
        let mut bench = Bench::for_calls_out(site_for(person("102"), 2));
        bench.comes(A);
        assert_eq!(bench.goes_to(), ["102"]);
        bench.wait(3);
        reply(&mut bench);
        for _ in 0..60 {
            bench.wait(1);
            assert!(bench.goes_to().is_empty());
        }
        assert!(bench.is_empty());
    }
}

/// The mobile comes before every `then`, but not before phones that are further on the way and are
/// there.
#[test]
fn the_whole_way_counts() {
    let site = || {
        let mut site = site_for(person("102"), 1);
        change(&mut site, "102").then = Some(person("911"));
        site
    };
    // Nobody at all.
    let mut bench = Bench::offline(site(), &["101"]);
    bench.comes(A);
    assert_eq!(bench.goes_to(), [ON_LINE_1]);

    // Only the second one, and that one does not reply.
    let mut bench = Bench::offline(site(), &["911"]);
    bench.comes(A);
    assert_eq!(bench.goes_to(), ["911"]);
    bench.wait(4);
    assert_eq!(bench.goes_to(), [ON_LINE_1]);

    // Both, and only the first one is asked so far.
    let mut bench = Bench::offline(site(), &["102", "911"]);
    bench.comes(A);
    assert_eq!(bench.goes_to(), ["102"]);
    assert_eq!(bench.wait(4), []);
    bench.wait(11);
    assert_eq!(bench.goes_to(), ["911"]);
    assert_eq!(bench.wait(3), []);
    bench.wait(1);
    assert_eq!(bench.goes_to(), [ON_LINE_1]);

    // It is known of the second one that it does not reply.
    let mut bench = Bench::offline(site(), &["102", "911"]);
    bench.replies("911", 1, ContactState::Failed);
    bench.comes(A);
    assert_eq!(bench.goes_to(), ["102"]);
    bench.wait(4);
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
}

/// Whoever is away has chosen that. In a group, the others count.
#[test]
fn who_is_away_is_no_reason_to_leave_the_office() {
    let mut site = site_for(person("102"), 1);
    change(&mut site, "102").away = true;
    let mut bench = Bench::offline(site.clone(), &["101"]);
    let out = bench.comes(A);
    assert_eq!(bench.record(&out).3, Cause::NoAnswer);

    for (members, then, leaves) in [
        (&["102"][..], None, true),
        (&["102"], Some(Target::Say(Prompt::Closed)), false),
        (&["102", "911"], None, true),
        (&["102", "101"], None, false),
        (&["104"], None, false),
        (&[], None, false),
    ] {
        site.groups = vec![group("600", members, then)];
        site.numbers[0].target = Target::Group(GroupId(1));
        let mut bench = Bench::offline(site.clone(), &["101"]);
        bench.comes(A);
        let has_left = bench.goes_to() == [ON_LINE_1];
        assert_eq!(has_left, leaves, "{members:?}");
    }
}

/// Nobody was to be reached there in the first place.
#[test]
fn a_way_without_phones_does_not_leave_the_office() {
    for target in [Target::Say(Prompt::Closed), Target::Messages(id_of("102"))] {
        let mut bench = Bench::offline(site_for(target, 1), &[]);
        bench.comes(A);
        assert!(bench.is_empty());
    }
}

/// Whoever has set it up could not dial it either.
#[test]
fn a_number_that_nobody_may_call_is_not_called_for_anybody() {
    type Change = fn(&mut Site);
    let changes: [Change; 3] = [
        |site| site.allowed.clear(),
        |site| site.numbers[0].if_unreachable = Some(main_number(1)),
        |site| site.numbers[0].if_unreachable = FullNumber::parse("+12125550123").ok(),
    ];
    for change in changes {
        let mut site = site_for(person("102"), 1);
        change(&mut site);
        let mut bench = Bench::offline(site, &["101"]);
        let out = bench.comes(A);
        assert_eq!(bench.record(&out).3, Cause::Offline);
        assert!(bench.is_empty());
    }
}

#[test]
fn its_minutes_have_an_end_as_well() {
    let mut site = site_for(person("102"), 1);
    if let Some(spending) = &mut site.spending {
        spending.extension_minutes_a_day = 2;
    }
    let mut bench = Bench::offline(site, &["101"]);
    bench.comes(theirs(2));
    bench.goes_to();
    bench.answer(B);
    bench.ours(theirs(2), T0);
    bench.gone(B, Gone::HungUp);
    let out = bench.comes(A);
    let reached = Entry::LimitReached {
        limit: "diversion_minutes".into(),
        device: None,
    };
    assert!(out.contains(&Output::Journal(Store::Calls, reached)));
    assert_eq!(bench.record(&out).3, Cause::Offline);
}

/// A colleague calls. So it is as if 102 had dialled, with their number and their minutes.
#[test]
fn whoever_has_a_mobile_in_their_then_passes_calls_on() {
    let mut site = site_for(person("101"), 2);
    change(&mut site, "102").then = Some(to_mobile(Some(person("103"))));
    change(&mut site, "102").shows = Some(main_number(1));
    let mut bench = Bench::for_calls_out(site);
    bench.call("102");
    assert_eq!(bench.goes_to(), ["102"]);
    bench.signal(rings(B));
    assert_eq!(bench.wait(29), []);
    bench.wait(1);
    assert_eq!(bench.goes_to(), [ON_LINE_1]);

    // Another one at the same time goes on to the next step.
    let from = Caller::Device(device("911", 1));
    bench.call_from(theirs(2), from, "102");
    assert_eq!(bench.goes_to(), ["102"]);
    bench.refuse(D, Refusal::Unavailable);
    assert_eq!(bench.goes_to(), ["103", "103", "103"]);
    bench.gone(theirs(2), Gone::HungUp);

    // It rings there for 20 seconds, and then somebody else has a turn.
    bench.signal(rings(C));
    assert_eq!(bench.wait(19), []);
    bench.wait(1);
    assert_eq!(bench.goes_to(), ["103", "103", "103"]);
    assert_eq!(bench.used(&Budget::Extension(id_of("102"))), 0);

    let mut bench = Bench::offline(bench.exchange.site.as_ref().clone(), &["101"]);
    bench.call("102");
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
    bench.answer(B);
    assert_eq!(bench.ours(A, T0).len(), 2);
    for (whose, used) in [("101", 0), ("102", 2)] {
        assert_eq!(bench.used(&Budget::Extension(id_of(whose))), used);
    }
}

/// A group is nobody, so whoever calls it pays.
#[test]
fn whoever_calls_a_group_pays_for_what_it_passes_on() {
    let mut site = site_for(person("101"), 1);
    site.groups = vec![group("600", &["102"], Some(to_mobile(None)))];
    let mut bench = Bench::offline(site.clone(), &["101"]);
    bench.call("600");
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
    bench.answer(B);
    assert_eq!(bench.used(&Budget::Extension(id_of("101"))), 2);

    change(&mut site, "101").minutes_a_day = Some(0);
    let mut bench = Bench::offline(site, &["101"]);
    let out = bench.call("600");
    assert_eq!(bench.record(&out).3, Cause::Offline);
}

/// After sound from a line, a phone makes no tone itself. So the next one comes from us.
#[test]
fn after_an_announcement_the_caller_hears_a_tone() {
    let mut site = site_for(person("101"), 1);
    change(&mut site, "102").then = Some(to_mobile(Some(person("103"))));
    let mut bench = Bench::offline(site, &["101", "103"]);
    bench.call("102");
    assert_eq!(bench.goes_to(), [ON_LINE_1]);
    let (leg, early) = (B, Some(sdp("this phone is switched off")));
    bench.signal(SignalEvent::Rings { leg, early });
    bench.sound(SoundEvent::Agreed { leg, id: U0 });
    assert_eq!(bench.ours(A, T0).len(), 2);
    bench.refuses_line(B, 480, Refusal::Unavailable);
    assert_eq!(bench.goes_to(), ["103"]);
    let tone = Output::Sound(SoundOrder::Play {
        leg: A,
        clips: vec![Clip::Ringing],
        repeat: true,
    });
    assert_eq!(bench.signal(rings(C)), [tone]);
    bench.answer(C);
    assert_eq!(bench.ours(A, T0).len(), 2);
}
