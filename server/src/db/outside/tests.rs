use std::time::{Duration, SystemTime};

use ::types::{NumberKind, TrunkId};

use super::*;
use crate::{
    db::{
        Change, Db, Limits, LineChange, LineRules, NewNumber, NewNumbers, Newcomer, NumberGoesTo,
        NumbersChange,
        lines::tests::{
            add_new, another, by_hand, called, dialled, fields, first, make, number, remove,
            stored, why, with_two,
        },
        tests::new_code,
    },
    site::describe_any,
    types::SecretHash,
};

const MAIN: &str = "+61755501234";
const REPAIRS: &str = "+61755501235";

fn full(number: &str) -> FullNumber {
    FullNumber::parse(number).unwrap()
}

/// What the extension 101 shows, and for how many minutes it can call outside.
fn outside(shows: Option<&str>, minutes_a_day: Option<u32>) -> Change {
    Change::Outside {
        extension: number("101"),
        to: Outside {
            shows: shows.map(full),
            minutes_a_day,
        },
    }
}

async fn now(db: &Db) -> (Option<String>, Option<u32>) {
    let extension = stored(db).await.extensions.remove(0);
    let shows = extension.shows.map(|shown| shown.to_string());
    (shows, extension.minutes_a_day)
}

/// Lines with these main numbers. The first one also has the numbers `REPAIRS` and 1300 975 707.
async fn with_numbers() -> (tempfile::TempDir, Db, TrunkId, TrunkId) {
    let (dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let sales = another("Sales", "07 5550 0002");
    let sales = add_new(&db, sales).await.unwrap().id;
    let numbers = ["07 5550 1235", "1300 975 707"].map(|written| NewNumber {
        number: dialled(written),
        name: None,
        target: NumberGoesTo::Closed,
        when_closed: None,
    });
    let numbers = numbers.into();
    let new = Change::AddNumbers(NewNumbers { line, numbers });
    make(&db, &new).await.unwrap();
    (dir, db, line, sales)
}

/// Who still shows a number that a change would have hidden.
fn shown_by(refused: Result<Changed, DbError>) -> Vec<String> {
    let uses = match refused {
        Err(DbError::InUse(uses)) => uses,
        other => panic!("{other:?}"),
    };
    let by = uses.by.into_iter().map(|used| {
        assert_eq!((used.why, &*used.name), (Why::Shown, "Reception"));
        match used.user {
            User::Extension(number) => number,
            other => panic!("{other:?}"),
        }
    });
    by.collect()
}

#[tokio::test]
async fn an_extension_shows_a_number_and_calls_for_so_many_minutes() {
    let (_dir, db, ..) = with_numbers().await;
    assert_eq!(now(&db).await, (None, None));
    let changed = make(&db, &outside(Some(REPAIRS), Some(300))).await.unwrap();
    assert_eq!(changed.action, Action::ChangeOutside);
    assert_eq!(changed.extension, Some(("101".into(), "Reception".into())));
    assert_eq!(
        fields(&changed),
        [
            (What::Shows, None, Some(REPAIRS)),
            (What::OwnMinutesADay, None, Some("300")),
        ]
    );
    // Everybody has 200.
    assert!(changed.has_more_minutes);
    assert_eq!(changed.can_call_outside, None);
    assert_eq!(now(&db).await, (Some(REPAIRS.into()), Some(300)));
    let told = describe_any(stored(&db).await);
    assert_eq!((told.left_out, told.unusable), (vec![], vec![]));
    let extension = &told.site.extensions[0];
    let outside_of = |it: &link::Extension| (it.shows.clone(), it.minutes_a_day);
    assert_eq!(outside_of(extension), (Some(full(REPAIRS)), Some(300)));
    assert_eq!(outside_of(&told.site.extensions[1]), (None, None));

    // Whoever comes to this place later has the same.
    let person = Newcomer::Person {
        number: number("101"),
        name: called("Kitchen"),
    };
    make(&db, &Change::Newcomer(person)).await.unwrap();
    assert_eq!(now(&db).await, (Some(REPAIRS.into()), Some(300)));

    for (minutes, before, after, is_more) in [
        (Some(300), "300", Some("300"), false),
        (Some(0), "300", Some("0"), false),
        (Some(1), "0", Some("1"), true),
        (None, "1", None, true),
    ] {
        let changed = make(&db, &outside(Some(REPAIRS), minutes)).await.unwrap();
        let expected = (What::OwnMinutesADay, Some(before), after);
        let expected = (Some(before) != after).then_some(expected);
        assert_eq!(fields(&changed), Vec::from_iter(expected));
        assert_eq!(changed.has_more_minutes, is_more);
        // Until then, it could call nobody, and has one phone.
        let opens = (before == "0").then_some((1, 1));
        assert_eq!(changed.can_call_outside, opens);
        assert_eq!(now(&db).await.1, minutes);
    }
    let changed = make(&db, &outside(None, None)).await.unwrap();
    assert_eq!(fields(&changed), [(What::Shows, Some(REPAIRS), None)]);
    assert_eq!(now(&db).await, (None, None));

    let nobody = Change::Outside {
        extension: number("999"),
        to: Outside {
            shows: None,
            minutes_a_day: None,
        },
    };
    assert!(matches!(make(&db, &nobody).await, Err(DbError::NotFound)));
}

#[tokio::test]
async fn only_a_number_that_people_can_see_is_shown() {
    let (_dir, db, line, _) = with_numbers().await;
    let place = Place::field("shows");
    for (shown, expected) in [
        ("+61755501299", LineError::NoSuchNumber(place)),
        ("+611300975707", LineError::NotShowable(place)),
    ] {
        let refused = make(&db, &outside(Some(shown), None)).await;
        assert_eq!(why(refused), expected);
    }
    // Then the provider shows the main number, whatever it is told.
    change_line(&db, line, shown_in(ShownIn::Nowhere))
        .await
        .unwrap();
    let refused = make(&db, &outside(Some(REPAIRS), None)).await;
    assert_eq!(why(refused), LineError::NeverShown(place));
    make(&db, &outside(Some(MAIN), None)).await.unwrap();
    assert_eq!(now(&db).await, (Some(MAIN.into()), None));
}

fn shown_in(shown_in: ShownIn) -> LineChange {
    LineChange {
        shown_in: Some(shown_in),
        ..LineChange::default()
    }
}

async fn change_line(db: &Db, line: TrunkId, to: LineChange) -> Result<Changed, DbError> {
    let to = Box::new(to);
    let change = Change::ChangeLine {
        line,
        to,
        without_emergency: false,
    };
    make(db, &change).await
}

#[tokio::test]
async fn a_number_stays_visible_while_an_extension_shows_it() {
    let (_dir, db, line, sales) = with_numbers().await;
    make(&db, &outside(Some(REPAIRS), None)).await.unwrap();
    let gone = Change::RemoveNumbers(vec![full(REPAIRS)]);
    let to_sales = Change::ChangeNumbers(NumbersChange {
        numbers: vec![full(REPAIRS)],
        line: Some(sales),
        target: None,
        when_closed: None,
    });
    assert_eq!(shown_by(make(&db, &gone).await), ["101"]);
    assert_eq!(shown_by(remove(&db, line, true).await), ["101"]);
    let nowhere = change_line(&db, line, shown_in(ShownIn::Nowhere)).await;
    assert_eq!(shown_by(nowhere), ["101"]);
    // On the other line, people see it as well, unless its provider shows none but the main number.
    change_line(&db, sales, shown_in(ShownIn::Nowhere))
        .await
        .unwrap();
    assert_eq!(shown_by(make(&db, &to_sales).await), ["101"]);
    assert_eq!(stored(&db).await.numbers.len(), 4);
    change_line(&db, sales, shown_in(ShownIn::From))
        .await
        .unwrap();
    make(&db, &to_sales).await.unwrap();
    assert_eq!(now(&db).await.0.as_deref(), Some(REPAIRS));

    // Nor does it get another main number there, when that is all that people see.
    let main = |number: &str| LineChange {
        main_number: Some(dialled(number)),
        ..LineChange::default()
    };
    change_line(&db, sales, main("07 5550 1235")).await.unwrap();
    change_line(&db, sales, shown_in(ShownIn::Nowhere))
        .await
        .unwrap();
    let back = change_line(&db, sales, main("07 5550 0002")).await;
    assert_eq!(shown_by(back), ["101"]);

    make(&db, &outside(None, None)).await.unwrap();
    change_line(&db, sales, main("07 5550 0002")).await.unwrap();
    make(&db, &gone).await.unwrap();
    remove(&db, line, true).await.unwrap();
}

/// Otherwise somebody would have to repair it before anything else, such as removing a line.
#[tokio::test]
async fn what_is_wrong_already_stops_no_other_change() {
    let (_dir, db, line, sales) = with_numbers().await;
    make(&db, &outside(Some(REPAIRS), None)).await.unwrap();
    by_hand(
        &db,
        "UPDATE lines SET shown_in = 'nowhere' WHERE name = 'Reception'",
    )
    .await;
    let told = describe_any(stored(&db).await);
    assert_eq!(&*told.left_out[0].row, "shown by extension 101");
    remove(&db, sales, true).await.unwrap();
    let other = Change::Outside {
        extension: number("102"),
        to: Outside {
            shows: Some(full(MAIN)),
            minutes_a_day: None,
        },
    };
    make(&db, &other).await.unwrap();
    // This is one more.
    let hidden = LineChange {
        main_number: Some(dialled("07 5550 1235")),
        ..LineChange::default()
    };
    assert_eq!(shown_by(change_line(&db, line, hidden).await), ["102"]);
}

#[tokio::test]
async fn only_more_needs_the_settings() {
    const MAIL: &str = "RUSTERISK_WARNING_MAIL";
    let (_dir, db, ..) = with_numbers().await;
    let most = 5_000;
    let too_many = LineError::TooManyMinutes {
        field: "minutes_a_day",
        most,
    };
    let refused = make(&db, &outside(None, Some(most + 1))).await;
    assert_eq!(why(refused), too_many);
    make(&db, &outside(Some(REPAIRS), Some(most)))
        .await
        .unwrap();

    let nothing = LineRules {
        no_mail_without: vec![MAIL],
        most_minutes_a_day: Some(1_000),
    };
    let db = db.with_line_rules(nothing);
    let missing = LineError::SettingMissing(vec![MAIL]);
    // Somebody has lowered the setting since, and that is no reason to say no to less.
    let lower = outside(Some(REPAIRS), Some(most - 1));
    make(&db, &lower).await.unwrap();
    for more in [
        outside(Some(REPAIRS), Some(most)),
        outside(Some(MAIN), Some(0)),
    ] {
        assert_eq!(why(make(&db, &more).await), missing);
    }
    make(&db, &outside(None, None)).await.unwrap();
    make(&db, &outside(None, Some(200))).await.unwrap();
    // As many as everybody has is more than none.
    make(&db, &outside(None, Some(0))).await.unwrap();
    assert_eq!(why(make(&db, &outside(None, None)).await), missing);
}

/// Before the first line, somebody can already say who is not to call outside.
#[tokio::test]
async fn the_first_line_is_not_for_those_who_call_nobody() {
    let (_dir, db) = with_two().await;
    let changed = make(&db, &outside(None, Some(0))).await.unwrap();
    assert!(!changed.has_more_minutes);
    let line = Change::AddLine(Box::new(first()));
    let changed = make(&db, &line).await.unwrap();
    assert_eq!(changed.can_call_outside, Some((1, 1)));
    let changed = make(&db, &outside(None, None)).await.unwrap();
    assert_eq!(changed.can_call_outside, Some((1, 1)));

    // When nobody can call for a while, it is news again.
    let limits = |minutes_a_day, extension_minutes_a_day, allowed: &[NumberKind]| {
        Change::Limits(Limits {
            minutes_a_day,
            extension_minutes_a_day,
            allowed: allowed.to_vec(),
        })
    };
    let mobile = &[NumberKind::Mobile][..];
    for none in [
        limits(0, 0, mobile),
        limits(100, 0, mobile),
        limits(100, 50, &[]),
    ] {
        assert_eq!(make(&db, &none).await.unwrap().can_call_outside, None);
        let some = make(&db, &limits(100, 50, mobile)).await.unwrap();
        assert_eq!(some.can_call_outside, Some((2, 2)));
        let more = make(&db, &limits(200, 60, mobile)).await.unwrap();
        assert_eq!(more.can_call_outside, None);
    }
    // Only one of them has minutes of its own.
    make(&db, &outside(None, Some(10))).await.unwrap();
    make(&db, &limits(100, 0, mobile)).await.unwrap();
    let some = make(&db, &limits(100, 50, mobile)).await.unwrap();
    assert_eq!(some.can_call_outside, Some((1, 1)));
}

/// Nobody would see it among the phones that they look through.
#[tokio::test]
async fn a_pairing_code_from_before_ends_when_its_extension_can_call() {
    let (_dir, db) = with_two().await;
    let offer = async |extension| new_code(&db, extension, Duration::from_secs(600)).await;
    let codes = async || {
        let sql = "SELECT count(*) FROM pairing_codes";
        sqlx::query_scalar::<_, i64>(sql)
            .fetch_one(&db.pool)
            .await
            .unwrap()
    };
    make(&db, &outside(None, Some(0))).await.unwrap();
    offer("101").await;
    offer("102").await;
    make(&db, &Change::AddLine(Box::new(first())))
        .await
        .unwrap();
    // That of the extension that can still call nobody is good.
    assert_eq!(codes().await, 1);
    make(&db, &outside(None, Some(0))).await.unwrap();
    assert_eq!(codes().await, 1);
    make(&db, &outside(None, Some(5))).await.unwrap();
    assert_eq!(codes().await, 0);
    // With this one, somebody knew what it was for.
    let known = Newcomer::PairingCode {
        number: number("101"),
        code: SecretHash::of("a code"),
        expires_at: SystemTime::now() + Duration::from_secs(600),
    };
    make(&db, &Change::Newcomer(known)).await.unwrap();
    make(&db, &outside(None, Some(6))).await.unwrap();
    assert_eq!(codes().await, 1);
}

#[tokio::test]
async fn what_is_not_valid_lets_nobody_call() {
    let (_dir, db, ..) = with_numbers().await;
    by_hand(
        &db,
        "PRAGMA foreign_keys = OFF; \
         UPDATE extensions SET shows = 'x', minutes_a_day = -1 WHERE number = '101'; \
         PRAGMA foreign_keys = ON",
    )
    .await;
    assert_eq!(now(&db).await, (None, Some(0)));
    let told = describe_any(stored(&db).await);
    let rows: Vec<_> = told.left_out.iter().map(|it| &*it.row).collect();
    let expected = ["shown by extension 101", "minutes of extension 101"];
    assert_eq!(rows, expected);
    assert_eq!(told.site.extensions[0].devices.len(), 1);
    // Somebody can put it right.
    let changed = make(&db, &outside(None, Some(10))).await.unwrap();
    assert_eq!(changed.can_call_outside, Some((1, 1)));
    assert_eq!(now(&db).await, (None, Some(10)));
}
