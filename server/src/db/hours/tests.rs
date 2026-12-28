use std::time::{Duration, UNIX_EPOCH};

use jiff::Timestamp;
use serde_json::{Value, json};

use super::*;
use crate::db::{
    Change, NewNumber, NewNumbers, NumberGoesTo, NumberTarget, NumbersChange, WhenClosedGoesTo,
    changes::What,
    lines::{
        LineError,
        tests::{add_new, by_hand, called, dialled, fields, first, make, number, stored, with_two},
    },
};

fn week(openings: Value) -> Vec<WeekOpening> {
    serde_json::from_value(openings).unwrap()
}

fn days(days: Value) -> Vec<NamedDay> {
    serde_json::from_value(days).unwrap()
}

/// From Monday to Tuesday with a break at noon, and closed at Christmas.
fn plan(name: &str) -> HoursPlan {
    HoursPlan {
        name: called(name),
        zone: None,
        week: week(json!([
            {"day": "monday", "from": "08:30", "to": "12:00"},
            {"day": "monday", "from": "13:00", "to": "17:00"},
            {"day": "tuesday", "from": "00:00", "to": "24:00"},
        ])),
        special: days(json!([
            {"date": "2026-12-25", "name": "Christmas Day", "open": []},
            {"date": "2026-12-28", "name": null, "open": [{"from": "09:00", "to": "12:00"}]},
        ])),
    }
}

async fn create(db: &Db, plan: &HoursPlan) -> Result<ScheduleId, DbError> {
    db.create_hours(&Caller::admin(), plan).await
}

fn wrong(refused: Result<ScheduleId, DbError>) -> HoursError {
    match refused {
        Err(DbError::Hours(error)) => error,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn hours_are_kept_as_somebody_has_entered_them() {
    let (_dir, db) = with_two().await;
    let office = create(&db, &plan("Office")).await.unwrap();
    let mut sydney = plan("Sales");
    sydney.zone = Some("Australia/Sydney".into());
    let sales = create(&db, &sydney).await.unwrap();
    assert_ne!(office, sales);
    let is = |id, plan| Hours { id, plan };
    let expected = [is(office, plan("Office")), is(sales, sydney)];
    assert_eq!(stored(&db).await.hours, expected);

    let mut other = plan("Shop");
    other.week.truncate(1);
    other.special.clear();
    let by = Caller::admin();
    let read = plan("Office").version();
    db.change_hours(&by, office, (&other, &read)).await.unwrap();
    // Whoever read them before that change puts nothing back, and changes nothing.
    let old = plan("Office");
    let late = db.change_hours(&by, office, (&old, &read)).await;
    let late = late.map(|()| office);
    assert_eq!(wrong(late), HoursError::ChangedElsewhere);
    assert_eq!(stored(&db).await.hours[1], is(office, other.clone()));
    // They keep their name now, which nobody else has.
    let read = other.version();
    db.change_hours(&by, office, (&other, &read)).await.unwrap();
    assert_eq!(stored(&db).await.hours[1], is(office, other));

    db.delete_hours(&by, sales).await.unwrap();
    assert_eq!(stored(&db).await.hours.len(), 1);
    for gone in [
        db.delete_hours(&by, sales).await,
        db.change_hours(&by, sales, (&plan("Sales"), "")).await,
    ] {
        assert!(matches!(gone, Err(DbError::NotFound)), "{gone:?}");
    }
    let record = db.audit(None, None, 10).await.unwrap().0;
    let record: Vec<_> = record
        .iter()
        .filter_map(|it| Some((&*it.action, it.hours.as_deref()?, it.hours_id?)))
        .collect();
    let (office, sales) = (office.0.into(), sales.0.into());
    assert_eq!(
        record,
        [
            ("remove_hours", "Sales", sales),
            ("change_hours", "Shop", office),
            ("change_hours", "Office", office),
            ("add_hours", "Sales", sales),
            ("add_hours", "Office", office),
        ]
    );
}

/// What is known about old hours must never be true of new ones.
#[tokio::test]
async fn no_id_comes_twice() {
    let (_dir, db) = with_two().await;
    let by = Caller::admin();
    let at = |seconds| UNIX_EPOCH + Duration::from_secs(seconds);
    let mut ids = Vec::new();
    for (name, seconds) in [("One", 1_000), ("Two", 1_000), ("Three", 10)] {
        let id = db.create_hours_at(&by, &plan(name), at(seconds)).await;
        ids.push(id.unwrap().0);
        db.delete_hours(&by, ScheduleId(ids[ids.len() - 1]))
            .await
            .unwrap();
    }
    assert_eq!(ids, [1_000, 1_001, 1_002]);
}

#[tokio::test]
async fn whatever_is_wrong_with_hours_is_named() {
    let (_dir, db) = with_two().await;
    let opening = |day: &str, from: &str, to: &str| json!({"day": day, "from": from, "to": to});
    let at = |at| HoursError::Opening(Place::at("week", at));
    for (openings, expected) in [
        (json!([opening("monday", "12:00", "08:00")]), at(0)),
        (json!([opening("monday", "12:00", "12:00")]), at(0)),
        (
            json!([
                opening("monday", "08:00", "12:00"),
                opening("tuesday", "11:00", "13:00"),
                opening("monday", "11:59", "13:00"),
            ]),
            at(2),
        ),
        (
            json!([
                opening("friday", "01:00", "02:00"),
                opening("friday", "03:00", "04:00"),
                opening("friday", "05:00", "06:00"),
                opening("friday", "07:00", "08:00"),
            ]),
            HoursError::TooManyOpenings(Place::at("week", 3)),
        ),
    ] {
        let mut plan = plan("Office");
        plan.week = week(openings.clone());
        assert_eq!(wrong(create(&db, &plan).await), expected, "{openings}");
    }

    let day = |date: &str, open: Value| json!({"date": date, "name": null, "open": open});
    let place = |at| Place::at("special", at);
    let hours = |from: &str, to: &str| json!({"from": from, "to": to});
    for (all, expected) in [
        (
            json!([day("2027-01-01", json!([])), day("2027-01-01", json!([]))]),
            HoursError::DayTwice(place(1)),
        ),
        (
            json!([
                day("2027-01-01", json!([])),
                day("2027-01-26", json!([hours("09:00", "08:00")])),
            ]),
            HoursError::Opening(place(1)),
        ),
    ] {
        let mut plan = plan("Office");
        plan.special = days(all.clone());
        assert_eq!(wrong(create(&db, &plan).await), expected, "{all}");
    }
    let date: Date = "2027-01-01".parse().unwrap();
    let mut many = plan("Office");
    let mut date = Some(date);
    many.special = std::iter::from_fn(|| {
        let day = date?;
        date = day.tomorrow().ok();
        Some(NamedDay {
            date: day,
            name: None,
            open: Vec::new(),
        })
    })
    .take(SPECIAL_DAYS + 1)
    .collect();
    assert_eq!(wrong(create(&db, &many).await), HoursError::TooManyDays);
    many.special.pop();
    create(&db, &many).await.unwrap();

    let mut nowhere = plan("Another");
    for zone in ["Melbourne", "", "../../etc/passwd"] {
        nowhere.zone = Some(zone.into());
        assert_eq!(wrong(create(&db, &nowhere).await), HoursError::NoSuchZone);
    }
    let twice = create(&db, &plan("Office")).await;
    assert!(
        matches!(twice, Err(DbError::Taken(Taken::HoursName))),
        "{twice:?}"
    );
    assert_eq!(stored(&db).await.hours.len(), 1);
}

/// One that touches the other is no overlap.
#[tokio::test]
async fn an_opening_can_begin_when_the_last_one_ends() {
    let mut plan = plan("Office");
    plan.week = week(json!([
        {"day": "monday", "from": "12:00", "to": "24:00"},
        {"day": "monday", "from": "00:00", "to": "12:00"},
    ]));
    assert_eq!(plan.check(), Ok(()));
}

/// The engine and the pages ask the same function, so only what it is given is looked at here.
#[test]
fn a_day_that_differs_counts_in_place_of_the_week() {
    let office = plan("Office");
    let mut sydney = office.clone();
    sydney.zone = Some("Australia/Sydney".into());
    let is_open = |plan: &HoursPlan, at: &str| {
        let schedule = plan.schedule(ScheduleId(1), "Australia/Brisbane");
        schedule.is_open(at.parse::<Timestamp>().unwrap())
    };
    for (at, expected) in [
        // Monday, 21 December, at 8:30 in Brisbane.
        ("2026-12-20T22:29:59Z", false),
        ("2026-12-20T22:30:00Z", true),
        ("2026-12-21T02:30:00Z", false),
        ("2026-12-21T03:00:00Z", true),
        ("2026-12-21T07:00:00Z", false),
        // All of Tuesday, and nothing on Wednesday.
        ("2026-12-21T14:00:00Z", true),
        ("2026-12-22T14:00:00Z", false),
        // The Monday after Christmas is shorter.
        ("2026-12-27T22:30:00Z", false),
        ("2026-12-27T23:00:00Z", true),
        ("2026-12-28T03:30:00Z", false),
    ] {
        assert_eq!(is_open(&office, at), expected, "{at}");
    }
    // In summer it is an hour later there.
    assert!(is_open(&sydney, "2026-12-20T21:30:00Z"));
    assert!(!is_open(&office, "2026-12-20T21:30:00Z"));
}

fn change(numbers: &[&str], when_closed: Option<WhenClosedGoesTo>) -> Change {
    let numbers = numbers.iter();
    Change::ChangeNumbers(NumbersChange {
        numbers: numbers
            .map(|it| ::types::FullNumber::parse(it).unwrap())
            .collect(),
        line: None,
        target: None,
        when_closed: Some(when_closed),
    })
}

#[tokio::test]
async fn a_number_goes_somewhere_else_while_its_hours_are_closed() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let hours = create(&db, &plan("Office")).await.unwrap();
    let to = |target| WhenClosedGoesTo { hours, target };
    let messages = to(NumberGoesTo::Messages(number("102")));
    let new = NewNumber {
        number: dialled("07 5550 1235"),
        name: Some(called("Repairs")),
        target: NumberGoesTo::Extension(number("101")),
        when_closed: Some(messages.clone()),
    };
    let numbers = vec![new];
    let changed = make(&db, &Change::AddNumbers(NewNumbers { line, numbers })).await;
    let voicemail = "voicemail of extension 102, by the hours Office";
    assert_eq!(
        fields(&changed.unwrap()),
        [
            (What::Targets, None, Some("extension 101")),
            (What::WhenClosed, None, Some(voicemail)),
        ]
    );
    let after_hours = |stored: &crate::db::Stored| {
        let numbers = stored.numbers.iter();
        numbers
            .map(|it| it.when_closed.map(|closed| (closed.hours, closed.target)))
            .collect::<Vec<_>>()
    };
    let there = stored(&db).await;
    let two = there.extensions[1].id;
    let messages_of_two = Some((hours, NumberTarget::Messages(two)));
    assert_eq!(after_hours(&there), [None, messages_of_two]);

    // Both now, and the way they go otherwise stays.
    let all = ["+61755501235", "+61755501234"];
    let closed = to(NumberGoesTo::Closed);
    let changed = make(&db, &change(&all, Some(closed))).await.unwrap();
    let is_closed = "closed, by the hours Office";
    assert_eq!(
        fields(&changed),
        [(What::WhenClosed, Some(voicemail), Some(is_closed))]
    );
    let there = stored(&db).await;
    assert_eq!(
        after_hours(&there),
        [Some((hours, NumberTarget::Closed)); 2]
    );
    assert!(
        there
            .numbers
            .iter()
            .all(|it| it.target != NumberTarget::Closed)
    );

    // Whoever looks after the numbers has to change them first.
    let refused = db.delete_hours(&Caller::admin(), hours).await;
    let Err(DbError::InUse(uses)) = refused else {
        panic!("{refused:?}");
    };
    let uses: Vec<_> = uses
        .by
        .iter()
        .map(|it| (&it.user, &*it.name, it.why))
        .collect();
    let [one, two] = [
        User::Number("+61755501234".into()),
        User::Number("+61755501235".into()),
    ];
    assert_eq!(
        uses,
        [
            (&one, "+61755501234", Why::Hours),
            (&two, "Repairs", Why::Hours)
        ]
    );

    let changed = make(&db, &change(&all, None)).await.unwrap();
    assert_eq!(
        fields(&changed),
        [(What::WhenClosed, Some(is_closed), None)]
    );
    assert_eq!(after_hours(&stored(&db).await), [None, None]);
    db.delete_hours(&Caller::admin(), hours).await.unwrap();
}

/// Somebody who is rung only after hours is still needed.
#[tokio::test]
async fn an_extension_that_is_rung_after_hours_stays() {
    let (_dir, db) = with_two().await;
    add_new(&db, first()).await.unwrap();
    let hours = create(&db, &plan("Office")).await.unwrap();
    let target = NumberGoesTo::Extension(number("102"));
    let to = Some(WhenClosedGoesTo { hours, target });
    make(&db, &change(&["+61755501234"], to)).await.unwrap();
    let by = Caller::admin();
    let refused = db.delete_extension(&by, &number("102")).await;
    let Err(DbError::InUse(uses)) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(uses.by.len(), 1);
    assert_eq!(uses.by[0].why, Why::Target);
}

#[tokio::test]
async fn hours_and_targets_have_to_be_there() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let hours = create(&db, &plan("Office")).await.unwrap();
    let nobody = NumberGoesTo::Extension(number("109"));
    let closed = NumberGoesTo::Closed;
    let unknown = ScheduleId(7);
    let new = |when_closed| {
        let numbers = vec![NewNumber {
            number: dialled("07 5550 1235"),
            name: None,
            target: NumberGoesTo::Closed,
            when_closed: Some(when_closed),
        }];
        Change::AddNumbers(NewNumbers { line, numbers })
    };
    let to = |hours, target: &NumberGoesTo| WhenClosedGoesTo {
        hours,
        target: target.clone(),
    };
    for (change, field, at) in [
        (
            new(to(unknown, &closed)),
            "numbers.when_closed.hours",
            Some(0),
        ),
        (
            new(to(hours, &nobody)),
            "numbers.when_closed.target",
            Some(0),
        ),
        (
            change(&["+61755501234"], Some(to(unknown, &closed))),
            "when_closed.hours",
            None,
        ),
        (
            change(&["+61755501234"], Some(to(hours, &nobody))),
            "when_closed.target",
            None,
        ),
    ] {
        let place = match make(&db, &change).await {
            Err(DbError::Hours(HoursError::NotThere(place))) if field.ends_with("hours") => place,
            Err(DbError::Line(LineError::NoSuchTarget(place))) if field.ends_with("target") => {
                place
            }
            other => panic!("{field}: {other:?}"),
        };
        assert_eq!((place.field, place.at), (field, at));
    }
    let numbers = stored(&db).await.numbers;
    assert!(numbers.len() == 1 && numbers[0].when_closed.is_none());
}

/// An update can have other rules, and somebody can have changed the database by hand.
#[tokio::test]
async fn hours_that_are_not_valid_are_left_out() {
    let (_dir, db) = with_two().await;
    create(&db, &plan("Office")).await.unwrap();
    let sales = create(&db, &plan("Sales")).await.unwrap();
    for (what, problem) in [
        ("week = 'often'", "hours Sales"),
        ("week = '[]', special = '[{}]'", "hours Sales"),
        ("special = '[]', zone = 'Melbourne'", "hours Sales"),
    ] {
        by_hand(&db, &format!("UPDATE hours SET {what} WHERE id = {sales}")).await;
        let stored = stored(&db).await;
        let rows: Vec<_> = stored.problems.iter().map(|it| &*it.row).collect();
        assert_eq!(
            (stored.hours.len(), &rows[..]),
            (1, &[problem][..]),
            "{what}"
        );
    }
    by_hand(
        &db,
        &format!("UPDATE hours SET name = '' WHERE id = {sales}"),
    )
    .await;
    let rows = stored(&db).await.problems;
    assert_eq!(&*rows[0].row, format!("hours {sales}"));
    // It can still be repaired, or removed.
    let by = Caller::admin();
    db.change_hours(&by, sales, (&plan("Sales"), ""))
        .await
        .unwrap();
    assert_eq!(stored(&db).await.problems, []);
}

/// Otherwise two that differ could count as read when only one was.
#[test]
fn each_plan_has_a_version_of_its_own() {
    let office = plan("Office");
    assert_eq!(office.version(), plan("Office").version());
    assert_eq!(office.version().len(), 16);
    let mut others = vec![plan("Shop")];
    let mut other = plan("Office");
    other.zone = Some("Australia/Sydney".into());
    others.push(other);
    let mut other = plan("Office");
    other.zone = Some("".into());
    others.push(other);
    let mut other = plan("Office");
    other.week.truncate(1);
    others.push(other);
    let mut other = plan("Office");
    other.special.clear();
    others.push(other);
    let mut versions: Vec<String> = others.iter().map(HoursPlan::version).collect();
    versions.push(office.version());
    let all = versions.len();
    versions.sort();
    versions.dedup();
    assert_eq!(versions.len(), all);
}
