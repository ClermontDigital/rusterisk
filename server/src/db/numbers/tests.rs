use ::types::GroupId;

use super::*;
use crate::{
    db::{
        Change, LineRules, NewGroup, NumberTarget,
        lines::tests::{
            add_new, another, by_hand, called, dialled, fields, first, make, number, remove, site,
            stored, why, with_two,
        },
    },
    types::RingSeconds,
};

fn full(number: &str) -> FullNumber {
    FullNumber::parse(number).unwrap()
}

/// Calls to it go to the extension 101.
fn one(written: &str) -> NewNumber {
    NewNumber {
        number: dialled(written),
        name: None,
        target: NumberGoesTo::Extension(number("101")),
        when_closed: None,
    }
}

async fn add(db: &Db, line: TrunkId, numbers: Vec<NewNumber>) -> Result<Changed, DbError> {
    make(db, &Change::AddNumbers(NewNumbers { line, numbers })).await
}

/// Where these go from now on, and over which line they come.
async fn change(
    db: &Db,
    numbers: &[&str],
    line: Option<TrunkId>,
    target: Option<NumberGoesTo>,
) -> Result<Changed, DbError> {
    let numbers = numbers.iter().map(|number| full(number)).collect();
    let to = NumbersChange {
        numbers,
        line,
        target,
        when_closed: None,
    };
    make(db, &Change::ChangeNumbers(to)).await
}

async fn take_away(db: &Db, numbers: &[&str]) -> Result<Changed, DbError> {
    let numbers = numbers.iter().map(|number| full(number)).collect();
    make(db, &Change::RemoveNumbers(numbers)).await
}

/// Each number with its line, its name and its target.
async fn there(db: &Db) -> Vec<(String, TrunkId, String, NumberTarget)> {
    let numbers = stored(db).await.numbers.into_iter();
    let numbers = numbers.map(|it| {
        let name = it.name.map(|name| name.to_string()).unwrap_or_default();
        (it.number.to_string(), it.line, name, it.target)
    });
    numbers.collect()
}

async fn group(db: &Db, name: &str) -> GroupId {
    let group = NewGroup {
        name: called(name),
        number: None,
        members: vec![number("102")],
        seconds: RingSeconds::default(),
        then: None,
    };
    db.create_group(&Caller::admin(), &group).await.unwrap()
}

/// The numbers, the line and what is different, as a person reads it.
fn told(changed: &Changed) -> (Vec<&str>, Option<&str>) {
    let numbers = changed.numbers.iter().map(String::as_str).collect();
    (numbers, changed.line.as_ref().map(|line| &*line.name))
}

fn mains(refused: Result<Changed, DbError>) -> Vec<Use> {
    match refused {
        Err(DbError::InUse(uses)) => {
            assert_eq!(uses.more, 0);
            uses.by
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn several_come_at_once_and_each_goes_somewhere_else() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let sales = group(&db, "Sales").await;
    let new = vec![
        NewNumber {
            name: Some(called("Repairs")),
            target: NumberGoesTo::Messages(number("102")),
            ..one("5550 1236")
        },
        one("07 5550 1235"),
        NewNumber {
            target: NumberGoesTo::Group(sales),
            ..one("+61 2 5550 1235")
        },
        // Nobody can show it, but people can call it.
        NewNumber {
            target: NumberGoesTo::Closed,
            ..one("1300 975 707")
        },
        NewNumber {
            target: NumberGoesTo::NotInUse,
            ..one("0491 570 156")
        },
        one("0491 570 157"),
    ];
    let changed = add(&db, line, new).await.unwrap();
    let numbers = [
        "+61755501236",
        "+61755501235",
        "+61255501235",
        "+611300975707",
        "+61491570156",
        "+61491570157",
    ];
    assert_eq!(told(&changed), (numbers.to_vec(), Some("Reception")));
    let targets = "voicemail of extension 102, extension 101, group Sales, closed, not in use";
    assert_eq!(fields(&changed), [(What::Targets, None, Some(targets))]);
    let some = "+61755501236, +61755501235, +61255501235, +611300975707, +61491570156 and 1 more";
    assert_eq!(changed.some_numbers().as_deref(), Some(some));

    let people = stored(&db).await.extensions;
    let (one, two) = (people[0].id, people[1].id);
    let is = |number: &str, name: &str, target| (number.into(), line, name.into(), target);
    assert_eq!(
        there(&db).await,
        [
            is("+611300975707", "", NumberTarget::Closed),
            is("+61255501235", "", NumberTarget::Group(sales)),
            is("+61491570156", "", NumberTarget::NotInUse),
            is("+61491570157", "", NumberTarget::Extension(one)),
            is("+61755501234", "", NumberTarget::Extension(one)),
            is("+61755501235", "", NumberTarget::Extension(one)),
            is("+61755501236", "Repairs", NumberTarget::Messages(two)),
        ]
    );
    assert_eq!(site(&db).await.numbers.len(), 7);
}

#[tokio::test]
async fn all_of_them_come_or_none() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let before = there(&db).await;
    let place = |at| Place::at("numbers.number", at);
    let target = |at| Place::at("numbers.target", at);
    let to = |target| NewNumber {
        target,
        ..one("07 5550 1236")
    };
    for (last, expected) in [
        // The first one, as people write it in another country.
        (one("+61 7 5550 1235"), LineError::NumberTwice(place(1))),
        (one("5550 1234"), LineError::NumberExists(place(1))),
        (one("000"), LineError::NotANumber(place(1))),
        (one("112"), LineError::NotANumber(place(1))),
        (one("101"), LineError::NotANumber(place(1))),
        (
            to(NumberGoesTo::Extension(number("109"))),
            LineError::NoSuchTarget(target(1)),
        ),
        (
            to(NumberGoesTo::Messages(number("109"))),
            LineError::NoSuchTarget(target(1)),
        ),
        (
            to(NumberGoesTo::Group(GroupId(7))),
            LineError::NoSuchTarget(target(1)),
        ),
    ] {
        let refused = add(&db, line, vec![one("07 5550 1235"), last.clone()]).await;
        assert_eq!(why(refused), expected, "{last:?}");
        assert_eq!(there(&db).await, before);
    }
    let nowhere = add(&db, TrunkId(7), vec![one("07 5550 1235")]).await;
    assert_eq!(why(nowhere), LineError::NoSuchLine);
}

/// A number can bring calls that nobody expects, and new ones are what a provider charges for.
#[tokio::test]
async fn new_ones_need_the_settings_and_there_is_room_for_so_many() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let last = i64::try_from(NUMBERS - 2).unwrap();
    by_hand(
        &db,
        &format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {last}) \
             INSERT INTO numbers (number, line, goes_to) \
             SELECT printf('+6175551%04d', i), {line}, 'closed' FROM n"
        ),
    )
    .await;
    let two = vec![one("07 5550 0001"), one("07 5550 0002")];
    assert_eq!(why(add(&db, line, two).await), LineError::NumbersFull);
    add(&db, line, vec![one("07 5550 0001")]).await.unwrap();
    assert_eq!(stored(&db).await.numbers.len(), NUMBERS);

    let db = db.with_line_rules(LineRules::default());
    let refused = why(add(&db, line, vec![one("07 5550 0002")]).await);
    assert!(
        matches!(refused, LineError::SettingMissing(_)),
        "{refused:?}"
    );
    // What is there can go somewhere else, or away.
    let closed = Some(NumberGoesTo::NotInUse);
    change(&db, &["+61755500001"], None, closed).await.unwrap();
    take_away(&db, &["+61755500001"]).await.unwrap();
}

#[tokio::test]
async fn where_calls_go_changes_for_several_at_once() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let sales = group(&db, "Sales").await;
    let closed = NewNumber {
        name: Some(called("Repairs")),
        target: NumberGoesTo::Closed,
        ..one("07 5550 1236")
    };
    let new = vec![one("07 5550 1235"), closed];
    add(&db, line, new).await.unwrap();
    // The main number goes with the others here.
    let all = ["+61755501236", "+61755501234", "+61755501235"];
    let to = |target| change(&db, &all, None, Some(target));

    let changed = to(NumberGoesTo::Group(sales)).await.unwrap();
    assert_eq!(told(&changed), (all.to_vec(), Some("Reception")));
    let from = Some("closed, extension 101");
    assert_eq!(
        fields(&changed),
        [(What::Targets, from, Some("group Sales"))]
    );
    let numbers = stored(&db).await.numbers;
    let is_there = |it: &crate::db::Number| it.target == NumberTarget::Group(sales);
    assert!(numbers.iter().all(is_there), "{numbers:?}");
    assert_eq!(numbers[2].name, Some(called("Repairs")));
    // Nothing is left of the extension, and nothing of the group.
    let changed = to(NumberGoesTo::Closed).await.unwrap();
    let expected = [(What::Targets, Some("group Sales"), Some("closed"))];
    assert_eq!(fields(&changed), expected);
    db.delete_group(&Caller::admin(), sales).await.unwrap();

    // Nothing is new, so there is nothing to write down.
    let changed = to(NumberGoesTo::Closed).await.unwrap();
    assert!(changed.fields.is_empty());
    let changed = change(&db, &all, None, None).await.unwrap();
    assert!(changed.fields.is_empty());

    let nobody = to(NumberGoesTo::Messages(number("109"))).await;
    let expected = LineError::NoSuchTarget(Place::field("target"));
    assert_eq!(why(nobody), expected);
    for (numbers, expected) in [
        (
            ["+61755501235", "+61755501239"],
            LineError::NoSuchNumber(Place::at("numbers", 1)),
        ),
        (
            ["+61755501235", "+61755501235"],
            LineError::NumberTwice(Place::at("numbers", 1)),
        ),
    ] {
        let target = Some(NumberGoesTo::NotInUse);
        let refused = change(&db, &numbers, None, target).await;
        assert_eq!(why(refused), expected);
        assert_eq!(why(take_away(&db, &numbers).await), expected);
        assert_eq!(there(&db).await[1].3, NumberTarget::Closed);
    }
}

/// A provider can take over numbers of another one. The main number of a line is what people see
/// who are called, so somebody has to choose another one for that line first.
#[tokio::test]
async fn numbers_move_to_another_line_and_a_main_number_stays() {
    let (_dir, db) = with_two().await;
    let one_line = add_new(&db, first()).await.unwrap().id;
    let other = add_new(&db, another("Second", "07 5550 0002"));
    let other = other.await.unwrap().id;
    let new = vec![one("07 5550 1235"), one("07 5550 1236")];
    add(&db, one_line, new).await.unwrap();

    let moved = ["+61755501235", "+61755501236"];
    let changed = change(&db, &moved, Some(other), None).await.unwrap();
    assert_eq!(told(&changed), (moved.to_vec(), Some("Second")));
    let expected = [(What::Line, Some("Reception"), Some("Second"))];
    assert_eq!(fields(&changed), expected);
    let lines: Vec<_> = there(&db).await.into_iter().map(|it| it.1).collect();
    assert_eq!(lines, [other, one_line, other, other]);

    let main = |line: TrunkId, name: &str| Use {
        user: User::Line(line.0.into()),
        name: name.into(),
        why: Why::MainNumber,
    };
    let both = ["+61755501234", "+61755501235"];
    let refused = change(&db, &both, Some(other), None).await;
    assert_eq!(mains(refused), [main(one_line, "Reception")]);
    // Where its line is already, it does not move.
    let mixed = ["+61755500002", "+61755501235"];
    let to = Some(NumberGoesTo::Closed);
    let changed = change(&db, &mixed, Some(other), to).await.unwrap();
    let expected = [(What::Targets, Some("extension 101"), Some("closed"))];
    assert_eq!(fields(&changed), expected);

    let refused = take_away(&db, &["+61755501234", "+61755501235", "+61755500002"]).await;
    let expected = [main(one_line, "Reception"), main(other, "Second")];
    assert_eq!(mains(refused), expected);
    let nowhere = change(&db, &moved, Some(TrunkId(7)), None).await;
    assert_eq!(why(nowhere), LineError::NoSuchLine);
    assert_eq!(there(&db).await.len(), 4);
}

#[tokio::test]
async fn numbers_go_away_and_can_come_back() {
    let (_dir, db) = with_two().await;
    let one_line = add_new(&db, first()).await.unwrap().id;
    let other = add_new(&db, another("Second", "07 5550 0002"));
    let other = other.await.unwrap().id;
    add(&db, one_line, vec![one("07 5550 1235")]).await.unwrap();
    let closed = NewNumber {
        target: NumberGoesTo::Closed,
        ..one("07 5550 0003")
    };
    add(&db, other, vec![closed]).await.unwrap();

    // They were on two lines, so it is about none of the two.
    let both = ["+61755501235", "+61755500003"];
    let changed = take_away(&db, &both).await.unwrap();
    assert_eq!(told(&changed), (both.to_vec(), None));
    assert_eq!(
        fields(&changed),
        [
            (What::Line, Some("Reception, Second"), None),
            (What::Targets, Some("extension 101, closed"), None),
        ]
    );
    assert_eq!(there(&db).await.len(), 2);
    let gone = take_away(&db, &["+61755501235"]).await;
    let place = Place::at("numbers", 0);
    assert_eq!(why(gone), LineError::NoSuchNumber(place));
    add(&db, other, vec![one("07 5550 1235")]).await.unwrap();
    // And they go with their line, if somebody says so.
    assert!(remove(&db, other, false).await.is_err());
    remove(&db, other, true).await.unwrap();
    assert_eq!(there(&db).await.len(), 1);
}

#[tokio::test]
async fn a_number_has_a_name_that_nobody_has_to_confirm() {
    let (_dir, db) = with_two().await;
    add_new(&db, first()).await.unwrap();
    let by = Caller::admin();
    let main = full("+61755501234");
    let rename = |name: Option<DisplayName>| {
        let (db, by, main) = (&db, &by, &main);
        async move { db.rename_number(by, main, name.as_ref()).await }
    };
    for name in [Some("Front desk"), None] {
        rename(name.map(called)).await.unwrap();
        assert_eq!(stored(&db).await.numbers[0].name, name.map(called));
    }
    let nobody = db.rename_number(&by, &full("+61755501239"), None).await;
    assert!(matches!(nobody, Err(DbError::NotFound)), "{nobody:?}");
    let entry = "SELECT kind, action, numbers, changes FROM audit ORDER BY id DESC LIMIT 1";
    let entry = sqlx::query(entry).fetch_one(&db.pool).await.unwrap();
    let text = |name| entry.get::<Option<String>, _>(name).unwrap_or_default();
    assert_eq!(
        ["kind", "action", "numbers", "changes"].map(text),
        ["change", "rename_number", "+61755501234", ""]
    );
}

/// Somebody has changed the file by hand. What is wrong there keeps no number where it is.
#[tokio::test]
async fn one_that_leads_nowhere_can_be_changed() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    add(&db, line, vec![one("07 5550 1235")]).await.unwrap();
    by_hand(
        &db,
        "PRAGMA ignore_check_constraints = 1; \
         UPDATE numbers SET goes_to = 'x', name = '' WHERE number = '+61755501235'; \
         PRAGMA ignore_check_constraints = 0;",
    )
    .await;
    let to = Some(NumberGoesTo::Closed);
    let changed = change(&db, &["+61755501235"], None, to).await.unwrap();
    let expected = [(What::Targets, Some("not in use"), Some("closed"))];
    assert_eq!(fields(&changed), expected);
    take_away(&db, &["+61755501235"]).await.unwrap();
}
