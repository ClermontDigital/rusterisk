use ::types::Dialled;

use super::*;
use crate::{
    db::{
        Change, Db, LineChange, LineError, NewLine, NobodyRings, NumberGoesTo, Restored,
        RouteRemoved,
        lines::tests::{
            add_new, another, by_hand, fields, first, make, number, remove, stored, why, with_two,
        },
    },
    types::AreaCode,
};

const HOME: OfficeId = OfficeId(1);
const NORTH: OfficeId = OfficeId(2);

fn no_route(name: &str) -> NewLine {
    NewLine {
        callback: None,
        ..another(name, "07 5550 0009")
    }
}

/// The offices Office and North, each with a line that has a route: Reception and Sales.
async fn two_offices() -> (tempfile::TempDir, Db, TrunkId, TrunkId) {
    let (dir, db) = with_two().await;
    by_hand(&db, "INSERT INTO offices (id, name) VALUES (2, 'North')").await;
    let reception = add_new(&db, first()).await.unwrap().id;
    let sales = NewLine {
        office: NORTH,
        area_code: Some(AreaCode::parse("07").unwrap()),
        callback: Some(number("102")),
        ..another("Sales", "07 5550 0002")
    };
    let sales = add_new(&db, sales).await.unwrap().id;
    (dir, db, reception, sales)
}

fn without(line: TrunkId, without_emergency: bool) -> Change {
    Change::RemoveRoute {
        line,
        without_emergency,
    }
}

fn change(line: TrunkId, to: LineChange, without_emergency: bool) -> Change {
    Change::ChangeLine {
        line,
        to: Box::new(to),
        without_emergency,
    }
}

fn moved(line: TrunkId, to: OfficeId, without_emergency: bool) -> Change {
    let to = LineChange {
        office: Some(to),
        ..LineChange::default()
    };
    change(line, to, without_emergency)
}

fn lost(id: OfficeId, name: &str, shown: Option<(OfficeId, &str)>) -> NoRoute {
    NoRoute {
        id,
        name: name.into(),
        shown: shown.map(|(id, name)| (id, name.into())),
    }
}

fn refused(result: Result<Changed, DbError>) -> (WhyNoRoute, Vec<NoRoute>) {
    match result {
        Err(DbError::LastRoute { why, offices }) => (why, offices),
        other => panic!("{other:?}"),
    }
}

/// The names of the lines that a change touches, and the offices without a route after it.
fn touched(changed: &Changed) -> (Vec<&str>, Vec<NoRoute>) {
    let Some(Emergency { lines, offices }) = &changed.emergency else {
        return (Vec::new(), Vec::new());
    };
    (lines.iter().map(String::as_str).collect(), offices.clone())
}

#[tokio::test]
async fn somebody_says_who_is_rung_when_emergency_services_call_back() {
    let (_dir, db) = with_two().await;
    let line = NewLine {
        callback: None,
        ..first()
    };
    let line = add_new(&db, line).await.unwrap().id;
    let to = |callback: &str| Change::SetRoute {
        line,
        callback: number(callback),
    };
    let now = async || {
        let stored = stored(&db).await;
        let callback = stored.lines[0].callback;
        let extensions = stored.extensions.into_iter();
        let mut named = extensions.filter(|it| Some(it.id) == callback);
        named.next().map(|it| it.number.to_string())
    };
    assert_eq!(now().await, None);
    for (callback, before) in [("102", None), ("101", Some("102"))] {
        let changed = make(&db, &to(callback)).await.unwrap();
        assert_eq!(changed.action, Action::SetEmergencyRoute);
        assert_eq!(fields(&changed), [(What::Callback, before, Some(callback))]);
        let line = changed.line.as_ref().unwrap();
        let office = changed.office.as_ref().unwrap();
        assert_eq!((&*line.name, &*office.1), ("Reception", "Office"));
        // Only the first time is it new that such calls go over it.
        let lines = if before.is_none() {
            vec!["Reception"]
        } else {
            vec![]
        };
        assert_eq!(touched(&changed), (lines, vec![]));
        assert_eq!(now().await.as_deref(), Some(callback));
    }
    assert!(make(&db, &to("101")).await.unwrap().fields.is_empty());
    assert_eq!(why(make(&db, &to("999")).await), LineError::NoSuchCallback);
    let nowhere = Change::SetRoute {
        line: TrunkId(7),
        callback: number("101"),
    };
    for gone in [nowhere, without(TrunkId(7), true)] {
        let gone = make(&db, &gone).await;
        assert!(matches!(gone, Err(DbError::NotFound)), "{gone:?}");
    }
    assert_eq!(now().await.as_deref(), Some("101"));

    let changed = make(&db, &without(line, true)).await.unwrap();
    assert_eq!(changed.action, Action::RemoveEmergencyRoute);
    assert_eq!(
        fields(&changed),
        [
            (What::Callback, Some("101"), None),
            (What::EmergencyOffices, Some("Office"), None),
        ]
    );
    assert_eq!(now().await, None);
    // There is nothing left that somebody would have to mean.
    let again = make(&db, &without(line, false)).await.unwrap();
    assert!(again.fields.is_empty() && again.emergency.is_none());
}

#[tokio::test]
async fn an_office_loses_its_last_route_only_if_somebody_means_it() {
    let (_dir, db, reception, sales) = two_offices().await;
    let before = (stored(&db).await.lines, RouteRemoved::Never);
    let gone = |line, without_emergency| Change::RemoveLine {
        line,
        with_numbers: false,
        without_emergency,
    };
    let to_home = [lost(NORTH, "North", Some((HOME, "Office")))];
    let to_itself = [lost(NORTH, "North", Some((NORTH, "North")))];
    for (change, why, offices) in [
        (without(sales, false), WhyNoRoute::RouteRemoved, &to_itself),
        (gone(sales, false), WhyNoRoute::LineRemoved, &to_home),
        (moved(sales, HOME, false), WhyNoRoute::LineMoved, &to_home),
    ] {
        let result = refused(make(&db, &change).await);
        assert_eq!(result, (why, offices.to_vec()));
        let stored = stored(&db).await;
        assert_eq!((stored.lines, stored.route_removed), before);
    }

    // With another route in the same office, there is nothing to say.
    let second = NewLine {
        office: NORTH,
        ..another("Second", "07 5550 0003")
    };
    let second = add_new(&db, second).await.unwrap().id;
    let changed = make(&db, &without(second, false)).await.unwrap();
    assert_eq!(touched(&changed), (vec!["Second"], vec![]));
    assert_eq!(stored(&db).await.route_removed, RouteRemoved::Never);

    // Without a route, but with a line of its own.
    let changed = make(&db, &without(sales, true)).await.unwrap();
    assert_eq!(touched(&changed), (vec!["Sales"], to_itself.to_vec()));
    assert_eq!(
        fields(&changed),
        [
            (What::Callback, Some("102"), None),
            (
                What::EmergencyOffices,
                Some("Office, North"),
                Some("Office")
            ),
        ]
    );
    // It has lost it already, so nobody has to say it again.
    remove_without(&db, sales).await;
    remove_without(&db, second).await;

    let last = make(&db, &gone(reception, true)).await.unwrap();
    let expected = lost(HOME, "Office", None);
    assert_eq!(touched(&last), (vec!["Reception"], vec![expected]));
}

async fn remove_without(db: &Db, line: TrunkId) {
    let change = Change::RemoveLine {
        line,
        with_numbers: false,
        without_emergency: false,
    };
    let changed = make(db, &change).await.unwrap();
    assert_eq!(touched(&changed), (vec![], vec![]));
}

/// The engine tries the lines of the same office first, and those with a route before the others.
#[tokio::test]
async fn it_is_said_whose_number_emergency_services_see_then() {
    let (_dir, db, _, sales) = two_offices().await;
    by_hand(&db, "INSERT INTO offices (id, name) VALUES (3, 'East')").await;
    let east = NewLine {
        office: OfficeId(3),
        area_code: Some(AreaCode::parse("07").unwrap()),
        ..no_route("East")
    };
    let east = add_new(&db, east).await.unwrap().id;
    let reception = stored(&db).await.lines[0].id;
    for (order, shown) in [
        // East is first, and has no route.
        (vec![east, reception, sales], (HOME, "Office")),
        (vec![sales, east, reception], (HOME, "Office")),
    ] {
        make(&db, &Change::OrderLines(order)).await.unwrap();
        let (_, offices) = refused(
            make(
                &db,
                &Change::RemoveLine {
                    line: sales,
                    with_numbers: false,
                    without_emergency: false,
                },
            )
            .await,
        );
        assert_eq!(offices, [lost(NORTH, "North", Some(shown))]);
    }
    make(&db, &without(reception, true)).await.unwrap();
    let changed = remove(&db, sales, false).await.unwrap();
    // None has a route any more, so the first one counts.
    let expected = lost(NORTH, "North", Some((OfficeId(3), "East")));
    assert_eq!(touched(&changed).1, [expected]);
}

/// Whoever has tried a line has to know when that counts no more.
#[tokio::test]
async fn what_changes_the_way_of_such_a_call_is_told() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let other = add_new(&db, no_route("Other")).await.unwrap().id;
    let main = |number: &str| Some(Dialled::parse(number).unwrap());
    by_hand(
        &db,
        &format!(
            "INSERT INTO numbers (number, line, goes_to) VALUES ('+61755501235', {line}, \
             'closed'), ('+61755501236', {other}, 'closed')"
        ),
    )
    .await;
    let nothing = LineChange::default;
    let host = |name: &str| Host::parse(name).unwrap();
    let user = |name: &str| LineUser::parse(name).unwrap();
    let sign_in = |password: Option<&str>| {
        Some(Some(crate::db::NewSignIn {
            user: user("0755501234"),
            password: password.map(|it| ::types::Secret::parse(it).unwrap()),
            register: true,
        }))
    };
    let changes = |number: &str| {
        [
            (
                "server",
                LineChange {
                    server: Some(host("sip.second.example")),
                    ..nothing()
                },
                true,
            ),
            (
                "port",
                LineChange {
                    port: Some(Some(5080)),
                    ..nothing()
                },
                true,
            ),
            (
                "networks",
                LineChange {
                    networks: Some(vec!["203.0.113.7/32".parse().unwrap()]),
                    ..nothing()
                },
                true,
            ),
            (
                "domain",
                LineChange {
                    domain: Some(Some(host("office.example"))),
                    ..nothing()
                },
                true,
            ),
            (
                "from_user",
                LineChange {
                    from_user: Some(Some(user("reception"))),
                    ..nothing()
                },
                true,
            ),
            (
                "shown_in",
                LineChange {
                    shown_in: Some(ShownIn::From),
                    ..nothing()
                },
                true,
            ),
            (
                "sends",
                LineChange {
                    sends: Some(NumberFormat::International),
                    ..nothing()
                },
                true,
            ),
            (
                "sign_in",
                LineChange {
                    sign_in: sign_in(Some("example")),
                    ..nothing()
                },
                true,
            ),
            // Nobody knows whether it is the same one.
            (
                "password",
                LineChange {
                    sign_in: sign_in(Some("example")),
                    ..nothing()
                },
                true,
            ),
            (
                "nothing new",
                LineChange {
                    sign_in: sign_in(None),
                    ..nothing()
                },
                false,
            ),
            (
                "main_number",
                LineChange {
                    main_number: main(number),
                    ..nothing()
                },
                true,
            ),
            (
                "calls",
                LineChange {
                    calls: Some(20),
                    ..nothing()
                },
                false,
            ),
            (
                "minutes",
                LineChange {
                    minutes_a_day: Some(300),
                    ..nothing()
                },
                false,
            ),
        ]
    };
    for (what, to, is_told) in changes("5550 1235") {
        let changed = make(&db, &change(line, to, false)).await.unwrap();
        let expected = if is_told { vec!["Reception"] } else { vec![] };
        assert_eq!(touched(&changed), (expected, vec![]), "{what}");
    }
    // Calls to emergency services try one without a route only after the others.
    for (what, to, _) in changes("5550 1236") {
        let changed = make(&db, &change(other, to, false)).await.unwrap();
        assert_eq!(touched(&changed), (vec![], vec![]), "{what}");
    }
    let order = |lines: &[TrunkId]| Change::OrderLines(lines.to_vec());
    let changed = make(&db, &order(&[other, line])).await.unwrap();
    assert_eq!(touched(&changed), (vec![], vec![]));
    let changed = make(
        &db,
        &Change::SetRoute {
            line: other,
            callback: number("101"),
        },
    );
    assert_eq!(touched(&changed.await.unwrap()), (vec!["Other"], vec![]));
    let changed = make(&db, &order(&[line, other])).await.unwrap();
    let both = vec!["Reception", "Other"];
    assert_eq!(touched(&changed), (both, vec![]));
}

/// One that is not valid can be the last one too.
#[tokio::test]
async fn a_line_that_is_not_valid_goes_with_a_warning_as_well() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    by_hand(&db, "UPDATE lines SET server = 'a b'").await;
    let gone = |without_emergency| Change::RemoveLine {
        line,
        with_numbers: false,
        without_emergency,
    };
    let (why, offices) = refused(make(&db, &gone(false)).await);
    assert_eq!(why, WhyNoRoute::LineRemoved);
    assert_eq!(offices, [lost(HOME, "Office", None)]);
    make(&db, &gone(true)).await.unwrap();
}

/// It can happen again before the engine has heard of the first time, and in the moment between
/// reading the site and giving it a number.
#[tokio::test]
async fn it_is_known_until_the_engine_has_a_site_without_the_route() {
    let (dir, db, reception, sales) = two_offices().await;
    let known = async |db: &Db| stored(db).await.route_removed;
    let number = async |db: &Db, content: &str, removed| {
        db.revision_of(content, removed, 0, None).await.unwrap()
    };
    let first = number(&db, "both", known(&db).await).await;
    assert_eq!(known(&db).await, RouteRemoved::Never);

    make(&db, &without(sales, true)).await.unwrap();
    let north_asked = known(&db).await;
    assert!(matches!(north_asked, RouteRemoved::AskedFor(_)));
    assert!(north_asked.is_new_for(first) && north_asked.is_new_for(u64::MAX));
    // The site was read, and here comes the second one.
    make(&db, &without(reception, true)).await.unwrap();
    let both_asked = known(&db).await;
    let second = number(&db, "without North", north_asked).await;
    assert_eq!(known(&db).await, both_asked, "that site has a route of it");
    let third = number(&db, "without any", both_asked).await;
    assert_eq!(known(&db).await, RouteRemoved::With(third));
    db.close().await;

    let db = Db::open(&dir.path().join("test.db")).await.unwrap();
    let removed = known(&db).await;
    let is_new = [first, second, third, third + 1].map(|it| removed.is_new_for(it));
    assert_eq!(is_new, [true, true, false, false]);
    // Later sites do not say it again.
    let fourth = number(&db, "something else", removed).await;
    assert!(fourth > third);
    assert_eq!(known(&db).await, RouteRemoved::With(third));

    // After an older copy, the engine can have routes that the copy has not.
    let nothing = Restored {
        phones: &[],
        mail: &[],
        account: None,
        letter: None,
    };
    db.restore(&nothing).await.unwrap();
    assert!(known(&db).await.is_new_for(u64::MAX));
}

/// The last phone of an extension may be stolen, so it can go all the same.
#[tokio::test]
async fn it_is_told_when_there_is_no_phone_to_ring() {
    let (_dir, db, reception, sales) = two_offices().await;
    let closed = NewLine {
        target: NumberGoesTo::Closed,
        ..no_route("Third")
    };
    add_new(&db, closed).await.unwrap();
    assert_eq!(db.callbacks_without_phone().await.unwrap(), []);
    let one = |line, name: &str, extension: &str| NobodyRings {
        line,
        name: name.into(),
        extension: extension.into(),
    };
    let phones = |number: &str| {
        format!(
            "DELETE FROM devices WHERE extension_id = (SELECT id FROM extensions WHERE number = \
             '{number}')"
        )
    };
    by_hand(&db, &phones("102")).await;
    let north = one(sales, "Sales", "102");
    assert_eq!(db.callbacks_without_phone().await.unwrap(), [north.clone()]);
    by_hand(&db, &phones("101")).await;
    let both = [one(reception, "Reception", "101"), north];
    assert_eq!(db.callbacks_without_phone().await.unwrap(), both);
}
