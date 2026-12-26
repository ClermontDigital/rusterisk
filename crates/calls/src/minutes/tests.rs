use link::{Extension, Spending, Trunk};
use proptest::{collection::vec, prelude::*};
use types::{
    DatabaseId, DisplayName, ExtensionId, ExtensionNumber, FullNumber, Lane, Maker, OfficeId,
    Repeatable, TrunkId,
};

use super::*;

const LINE: Budget = Budget::Line(TrunkId(1));

fn leg(n: u64) -> LegId {
    LegId {
        maker: Maker::Exchange,
        lane: Lane::Ordinary,
        n,
    }
}

fn extension(n: u8) -> ExtensionId {
    ExtensionId::parse(&format!("{n:032x}")).unwrap()
}

fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

/// 100 minutes for all, 50 for each extension but the second one, 20 overseas and 80 for the line.
fn site() -> Site {
    let person = |n: u8, minutes_a_day| Extension {
        id: extension(n),
        number: ExtensionNumber::parse(&format!("10{n}")).unwrap(),
        name: DisplayName::parse("Anna").unwrap(),
        devices: Vec::new(),
        takes_messages: false,
        shows: None,
        minutes_a_day,
        seconds: 30,
        then: None,
        away: false,
    };
    let line = Trunk {
        id: TrunkId(1),
        name: DisplayName::parse("Line").unwrap(),
        office: OfficeId(1),
        server: "192.0.2.1".into(),
        port: None,
        networks: Vec::new(),
        our_port: 5062,
        inside: false,
        sign_in: None,
        domain: None,
        from_user: None,
        shown_in: link::ShownIn::From,
        main_number: FullNumber::parse("+61733334444").unwrap(),
        sends: link::NumberFormat::National,
        calls: 10,
        minutes_a_day: 80,
    };
    Site {
        extensions: vec![person(1, None), person(2, Some(200))],
        trunks: vec![line],
        spending: Some(Spending {
            minutes_a_day: 100,
            extension_minutes_a_day: 50,
            overseas_minutes_a_day: 20,
            overseas: Vec::new(),
        }),
        ..Site::empty(DatabaseId::generate(&mut Repeatable::new(1)))
    }
}

fn settings(most_minutes: u32, most_overseas_minutes: u32) -> Settings {
    Settings {
        most_minutes,
        most_overseas_minutes,
        ..Settings::default()
    }
}

fn wide() -> Settings {
    settings(1000, 1000)
}

#[test]
fn whose_limit_is_which() {
    let site = site();
    let ours = FullNumber::parse("+61733334444").unwrap();
    for (budget, expected) in [
        (Budget::Site, 100),
        (Budget::Overseas, 20),
        (LINE, 80),
        (Budget::Line(TrunkId(2)), 0),
        (Budget::Extension(extension(1)), 50),
        // Its own one can be higher.
        (Budget::Extension(extension(2)), 200),
        (Budget::Extension(extension(3)), 0),
        (Budget::Diversion(ours), 50),
    ] {
        assert_eq!(limit(&site, &wide(), &budget), expected, "{budget:?}");
    }
    // Whoever can sign in to the machine has the last word about these two.
    let narrow = settings(30, 5);
    assert_eq!(limit(&site, &narrow, &Budget::Site), 30);
    assert_eq!(limit(&site, &narrow, &Budget::Overseas), 5);
    for budget in [Budget::Site, Budget::Overseas] {
        assert_eq!(limit(&site, &Settings::default(), &budget), 0);
    }
    let without = Site {
        spending: None,
        ..site
    };
    for budget in [
        Budget::Site,
        Budget::Overseas,
        Budget::Extension(extension(1)),
    ] {
        assert_eq!(limit(&without, &wide(), &budget), 0, "{budget:?}");
    }
}

#[test]
fn each_minute_counts_as_it_begins() {
    let mut minutes = Minutes::default();
    assert_eq!(minutes.next_due(), None);
    let budgets = [Budget::Site, LINE];
    minutes.begins(seconds(1000), leg(1), &budgets);
    for (now, used) in [
        (1000, 2),
        (1119, 2),
        (1120, 3),
        (1179, 3),
        (1180, 4),
        // Nobody has looked for a while.
        (1420, 8),
    ] {
        minutes.due(seconds(now));
        for budget in &budgets {
            assert_eq!(minutes.used(budget), used, "{now}");
        }
        assert_eq!(minutes.used(&Budget::Overseas), 0);
        assert!(minutes.next_due().unwrap() > seconds(now));
    }
    minutes.ends(leg(1));
    assert_eq!(minutes.next_due(), None);
    minutes.due(seconds(5000));
    assert_eq!(minutes.used(&LINE), 8);
}

#[test]
fn a_call_that_costs_nothing_does_not_count_and_no_call_counts_twice() {
    let mut minutes = Minutes::default();
    minutes.begins(seconds(0), leg(1), &[]);
    assert_eq!(minutes.next_due(), None);
    minutes.begins(seconds(0), leg(2), &[Budget::Site]);
    minutes.begins(seconds(30), leg(2), &[Budget::Site]);
    assert_eq!(minutes.used(&Budget::Site), 2);
    assert_eq!(minutes.next_due(), Some(seconds(120)));
    minutes.begins(seconds(30), leg(3), &[Budget::Site]);
    assert_eq!(minutes.used(&Budget::Site), 4);
}

#[test]
fn a_day_later_they_are_forgotten() {
    let day = MINUTES_COUNT_FOR.as_secs();
    let mut minutes = Minutes::default();
    for (n, now) in [(1, 0), (2, 899), (3, 900)] {
        minutes.begins(seconds(now), leg(n), &[Budget::Site]);
        minutes.ends(leg(n));
    }
    // The first two are kept as one, and go when both are old enough.
    for (now, used) in [(day, 6), (day + 899, 6), (day + 900, 2), (day + 1800, 0)] {
        minutes.forget(seconds(now));
        assert_eq!(minutes.used(&Budget::Site), used, "{now}");
    }
    assert!(minutes.parts.is_empty() && minutes.used.is_empty());
}

/// The next engine counts as if there had been no end.
#[test]
fn what_is_used_up_goes_on_after_a_start() {
    let mut first = Minutes::default();
    assert_eq!(first.for_the_disk(seconds(0)), None);
    first.begins(seconds(100), leg(1), &[Budget::Site, LINE]);
    first.ends(leg(1));
    first.begins(seconds(2000), leg(2), &[Budget::Site]);
    let part = |left, minutes| UsedUp {
        left: seconds(left),
        minutes,
    };
    let day = MINUTES_COUNT_FOR.as_secs() + 900;
    let expected = vec![
        part(day - 1960, vec![(Budget::Site, 2), (LINE, 2)]),
        part(day - 60, vec![(Budget::Site, 2)]),
    ];
    assert_eq!(first.for_the_disk(seconds(2060)), Some(expected.clone()));
    // Nothing is new until the next minute begins.
    assert_eq!(first.for_the_disk(seconds(2061)), None);
    first.due(seconds(2119));
    assert_eq!(first.for_the_disk(seconds(2119)), None);
    first.due(seconds(2120));
    assert!(first.for_the_disk(seconds(2120)).is_some());

    // It has already counted something before it hears of this.
    let mut second = Minutes::default();
    second.begins(seconds(5), leg(1), &[Budget::Site]);
    second.ends(leg(1));
    second.go_on(seconds(10), expected);
    for (now, site, line) in [
        (10, 6, 2),
        (day - 1951, 6, 2),
        (day - 1950, 4, 0),
        (day - 50, 2, 0),
        (day + 5, 0, 0),
    ] {
        second.forget(seconds(now));
        let used = [Budget::Site, LINE].map(|budget| second.used(&budget));
        assert_eq!(used, [site, line], "{now}");
    }
    assert!(second.for_the_disk(seconds(day + 5)).is_some());
}

/// Whatever is in the file, it is over after a day.
#[test]
fn nothing_from_before_counts_for_longer_than_what_is_new() {
    let mut minutes = Minutes::default();
    let forever = UsedUp {
        left: Duration::MAX,
        minutes: vec![(Budget::Site, u32::MAX), (Budget::Site, u32::MAX)],
    };
    let over = UsedUp {
        left: Duration::ZERO,
        minutes: vec![(LINE, 7)],
    };
    minutes.go_on(seconds(50), vec![forever.clone(), over, forever]);
    assert_eq!(minutes.used(&Budget::Site), u32::MAX);
    assert_eq!(minutes.used(&LINE), 0);
    minutes.forget(seconds(50 + 900) + MINUTES_COUNT_FOR);
    assert_eq!(minutes.used(&Budget::Site), 0);
    assert!(minutes.parts.is_empty());
}

#[test]
fn somebody_is_told_once_for_each_step() {
    let (site, settings) = (site(), wide());
    let mut minutes = Minutes::default();
    let overseas = [Budget::Overseas];
    minutes.begins(seconds(0), leg(1), &overseas);
    let mut told = Vec::new();
    for minute in 0..30 {
        minutes.due(seconds(60 * minute));
        let used = minutes.used(&Budget::Overseas);
        for (budget, percent) in minutes.news(&site, &settings) {
            assert_eq!(budget, Budget::Overseas);
            told.push((used, percent));
        }
        let ends = minutes.too_long(&site, &settings);
        assert_eq!(ends.is_empty(), used < 24, "{used}");
    }
    assert_eq!(told, [(16, 80), (20, 100), (24, 120)]);
    minutes.ends(leg(1));

    // Two steps at once are told as one.
    let day = MINUTES_COUNT_FOR.as_secs();
    minutes.forget(seconds(2 * day));
    assert_eq!(minutes.news(&site, &settings), []);
    for n in 2..12 {
        minutes.begins(seconds(2 * day), leg(n), &overseas);
    }
    let all = vec![(Budget::Overseas, 100)];
    assert_eq!(minutes.news(&site, &settings), all);
    assert_eq!(minutes.news(&site, &settings), []);
}

/// National ones go on, whatever is used up. One overseas ends as well if somebody else's minutes
/// are the ones that are used up.
#[test]
fn only_calls_overseas_end() {
    let site = site();
    let mut minutes = Minutes::default();
    let anna = Budget::Extension(extension(1));
    let own = |more: Option<Budget>| {
        let budgets = [Budget::Site, anna.clone(), LINE];
        budgets.into_iter().chain(more).collect::<Vec<_>>()
    };
    minutes.begins(seconds(0), leg(1), &own(None));
    minutes.begins(seconds(0), leg(2), &own(Some(Budget::Overseas)));
    minutes.begins(seconds(0), leg(3), &[Budget::Site, Budget::Overseas]);
    assert!(minutes.has_some(&site, &wide(), &anna));
    // Now somebody lowers the limit of this person.
    let mut less = site.clone();
    less.extensions[0].minutes_a_day = Some(3);
    assert!(!minutes.has_some(&less, &wide(), &anna));
    assert_eq!(minutes.too_long(&site, &wide()), []);
    assert_eq!(minutes.too_long(&less, &wide()), [leg(2)]);
    // Without any limit there is nothing left for anybody.
    assert_eq!(
        minutes.too_long(&site, &settings(1000, 0)),
        [leg(2), leg(3)]
    );
}

#[derive(Debug, Clone)]
enum Action {
    Wait(u64),
    Begins(u64, bool),
    Ends(u64),
}

proptest! {
    /// The sum is always the one of the minutes that have begun in the last day, or some more: a
    /// part goes only as a whole. And nothing is kept that nobody needs.
    #[test]
    fn the_sum_is_right(actions in vec(prop_oneof![
        3 => (0u64..40_000).prop_map(Action::Wait),
        3 => ((0u64..6), any::<bool>()).prop_map(|(n, both)| Action::Begins(n, both)),
        2 => (0u64..6).prop_map(Action::Ends),
    ], 0..60)) {
        let mut minutes = Minutes::default();
        let mut now = 0;
        // When each minute has begun, and for whom.
        let mut begun: Vec<(u64, bool)> = Vec::new();
        let mut talks: BTreeMap<u64, (u64, bool)> = BTreeMap::new();
        for action in actions {
            match action {
                Action::Wait(time) => {
                    let until = now + time;
                    while let Some(due) = minutes.next_due().filter(|due| *due <= seconds(until)) {
                        minutes.due(due);
                        for (next, both) in talks.values_mut() {
                            if seconds(*next) == due {
                                begun.push((*next, *both));
                                *next += 60;
                            }
                        }
                    }
                    now = until;
                }
                Action::Begins(n, both) => {
                    let budgets = [Budget::Site, Budget::Overseas];
                    let count = if both { 2 } else { 1 };
                    minutes.begins(seconds(now), leg(n), &budgets[..count]);
                    if let std::collections::btree_map::Entry::Vacant(talk) = talks.entry(n) {
                        talk.insert((now + 120, both));
                        begun.extend([(now, both); 2]);
                    }
                }
                Action::Ends(n) => {
                    minutes.ends(leg(n));
                    talks.remove(&n);
                }
            }
            minutes.forget(seconds(now));
            let day = MINUTES_COUNT_FOR.as_secs();
            let count = |time: u64, overseas: bool| {
                let new = begun.iter().filter(|(at, both)| at + time > now && (*both || !overseas));
                u32::try_from(new.count()).unwrap()
            };
            for (budget, overseas) in [(Budget::Site, false), (Budget::Overseas, true)] {
                let used = minutes.used(&budget);
                prop_assert!(used >= count(day, overseas), "{used}");
                prop_assert!(used <= count(day + 900, overseas), "{used}");
            }
            prop_assert!(minutes.parts.len() <= 24 * 4 + 2);
            prop_assert_eq!(minutes.next_due().is_some(), !talks.is_empty());
        }
    }
}
