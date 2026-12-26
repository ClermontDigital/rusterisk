use std::time::{Duration, UNIX_EPOCH};

use ::types::limits::{GROUPS, TARGET_STEPS};
use tempfile::TempDir;

use super::*;
use crate::{
    db::{
        Db, Stored,
        tests::{add, open},
    },
    site::describe_any,
};

fn number(text: &str) -> ExtensionNumber {
    ExtensionNumber::parse(text).unwrap()
}

fn called(name: &str) -> DisplayName {
    DisplayName::parse(name).unwrap()
}

fn group(name: &str, members: &[&str]) -> NewGroup {
    NewGroup {
        name: called(name),
        number: None,
        members: members.iter().map(|member| number(member)).collect(),
        seconds: RingSeconds::parse(20).unwrap(),
        then: None,
    }
}

fn to(number_of: &str) -> Option<GoesTo> {
    Some(GoesTo::Extension(number(number_of)))
}

/// A database with these extensions.
async fn with(extensions: &[&str]) -> (TempDir, Db) {
    let (dir, db) = open().await;
    for number in extensions {
        add(&db, number).await.unwrap();
    }
    (dir, db)
}

async fn create(db: &Db, group: &NewGroup) -> Result<GroupId, DbError> {
    db.create_group(&Caller::admin(), group).await
}

async fn change(db: &Db, id: GroupId, to: GroupChange) -> Result<String, DbError> {
    db.change_group(&Caller::admin(), id, &to).await
}

async fn unanswered(db: &Db, of: &str, then: Option<GoesTo>) -> Result<(), DbError> {
    let seconds = RingSeconds::parse(15).unwrap();
    db.change_unanswered(&Caller::admin(), &number(of), seconds, then.as_ref())
        .await
}

async fn by_hand(db: &Db, sql: &str) {
    let changed = sqlx::raw_sql(sql).execute(&db.pool).await.unwrap();
    assert!(changed.rows_affected() > 0, "{sql}");
}

async fn stored(db: &Db) -> Stored {
    db.stored().await.unwrap()
}

/// Each group with the numbers of its members, and with where its calls go then.
async fn groups(db: &Db) -> Vec<(String, Vec<String>, Option<String>)> {
    let stored = stored(db).await;
    let known = |id: &ExtensionId| {
        let mut extensions = stored.extensions.iter();
        extensions
            .find(|it| it.id == *id)
            .unwrap()
            .number
            .to_string()
    };
    let groups = stored.groups.iter().map(|group| {
        let then = group.then.map(|then| match then {
            Then::Extension(id) => known(&id),
            Then::Group(id) => format!("group {id}"),
        });
        let members = group.members.iter().map(known).collect();
        (group.name.to_string(), members, then)
    });
    groups.collect()
}

async fn entries(db: &Db) -> Vec<(String, Option<String>, Option<i64>, Option<String>)> {
    let (entries, _) = db.audit(None, None, 100).await.unwrap();
    let entries = entries.into_iter().rev();
    entries
        .map(|it| (it.action, it.group, it.group_id, it.extension))
        .collect()
}

#[tokio::test]
async fn a_group_is_added_changed_and_removed() {
    let (_dir, db) = with(&["101", "102", "103"]).await;
    let sales = NewGroup {
        number: Some(number("200")),
        then: to("101"),
        ..group("Sales", &["103", "101"])
    };
    let id = create(&db, &sales).await.unwrap();
    let is = |name: &str, members: &[&str], then: Option<&str>| {
        let members = members.iter().map(ToString::to_string).collect::<Vec<_>>();
        vec![(name.to_owned(), members, then.map(Into::into))]
    };
    assert_eq!(groups(&db).await, is("Sales", &["103", "101"], Some("101")));
    let only = stored(&db).await.groups.remove(0);
    assert_eq!((only.id, only.seconds.get()), (id, 20));
    assert_eq!(only.number, sales.number);

    // What nobody has named stays as it is.
    let now = change(&db, id, GroupChange::default()).await.unwrap();
    assert_eq!(now, "Sales");
    assert_eq!(stored(&db).await.groups, [only]);

    let new = GroupChange {
        name: Some(called("Support")),
        number: Some(None),
        members: Some(vec![number("102"), number("103")]),
        seconds: Some(RingSeconds::parse(60).unwrap()),
        then: Some(None),
    };
    assert_eq!(change(&db, id, new).await.unwrap(), "Support");
    assert_eq!(groups(&db).await, is("Support", &["102", "103"], None));
    let only = stored(&db).await.groups.remove(0);
    assert_eq!((only.id, only.seconds.get(), only.number), (id, 60, None));

    let by = Caller::admin();
    db.delete_group(&by, id).await.unwrap();
    assert_eq!(groups(&db).await, []);
    let gone = db.delete_group(&by, id).await;
    assert!(matches!(gone, Err(DbError::NotFound)), "{gone:?}");
    let gone = change(&db, id, GroupChange::default()).await;
    assert!(matches!(gone, Err(DbError::NotFound)), "{gone:?}");

    // Each with the name that it had until then.
    let about = |action: &str, name: &str| {
        let id = Some(i64::from(id.0));
        (action.to_owned(), Some(name.to_owned()), id, None)
    };
    let expected = [
        about("add_group", "Sales"),
        about("change_group", "Sales"),
        about("change_group", "Sales"),
        about("remove_group", "Support"),
    ];
    assert_eq!(entries(&db).await[3..], expected);
}

/// The audit record names a group by it, and the engine keeps what it knows about one by it.
#[tokio::test]
async fn no_group_gets_the_id_of_another_one() {
    let (dir, db) = with(&["101"]).await;
    let by = Caller::admin();
    let noon = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let second = Duration::from_secs(1);
    let add = async |db: &Db, name: &str, now| {
        let id = db.create_group_at(&by, &group(name, &["101"]), now).await;
        id.unwrap().0
    };
    let first = add(&db, "A", noon).await;
    assert_eq!(first, 1_800_000_000);
    // Within the same second, and after somebody has put the clock back.
    assert_eq!(add(&db, "B", noon).await, first + 1);
    assert_eq!(add(&db, "C", noon - second * 600).await, first + 2);
    db.delete_group(&by, GroupId(first + 2)).await.unwrap();
    assert_eq!(add(&db, "C", noon).await, first + 3);

    // A copy that is put back does not know what was added after it was made.
    let copy = dir.path().join("copy.db");
    std::fs::write(&copy, "").unwrap();
    let file = dir.path().join("test.db");
    Db::copy(&file, &copy).await.unwrap();
    let later = noon + second * 60;
    let lost = add(&db, "D", later).await;
    let restored = Db::open(&copy).await.unwrap();
    assert!(add(&restored, "D", later + second).await > lost);
}

#[tokio::test]
async fn a_name_and_a_number_belong_to_one_only() {
    let (_dir, db) = with(&["101", "102"]).await;
    let sales = NewGroup {
        number: Some(number("200")),
        ..group("Sales", &["101"])
    };
    let id = create(&db, &sales).await.unwrap();
    let other = create(&db, &group("Support", &["102"])).await.unwrap();
    let taken = |result: Result<(), DbError>| match result {
        Err(DbError::Taken(taken)) => Some(taken),
        other => panic!("{other:?}"),
    };

    for (name, wanted, by) in [
        ("Sales", "201", Taken::Name),
        ("Kitchen", "200", Taken::ByGroup),
        ("Kitchen", "102", Taken::ByExtension),
    ] {
        let new = NewGroup {
            name: called(name),
            number: Some(number(wanted)),
            ..group(name, &["101"])
        };
        assert_eq!(taken(create(&db, &new).await.map(drop)), Some(by));
        let to = GroupChange {
            name: Some(called(name)),
            number: Some(Some(number(wanted))),
            ..GroupChange::default()
        };
        assert_eq!(taken(change(&db, other, to).await.map(drop)), Some(by));
    }
    // An extension cannot take the number of a group either.
    let extension = add(&db, "200").await.map(drop);
    assert_eq!(taken(extension), Some(Taken::ByGroup));

    // What it has already is not taken.
    let same = GroupChange {
        name: Some(called("Sales")),
        number: Some(Some(number("200"))),
        ..GroupChange::default()
    };
    change(&db, id, same).await.unwrap();
    assert_eq!(groups(&db).await.len(), 2);
}

#[tokio::test]
async fn whatever_somebody_names_has_to_be_there() {
    let (_dir, db) = with(&["101"]).await;
    let new = group("Sales", &["101", "109"]);
    let refused = create(&db, &new).await;
    assert!(
        matches!(refused, Err(DbError::NoSuchMember(1))),
        "{refused:?}"
    );
    for then in [to("109"), Some(GoesTo::Group(GroupId(7)))] {
        let new = NewGroup {
            then: then.clone(),
            ..group("Sales", &["101"])
        };
        let refused = create(&db, &new).await;
        assert!(matches!(refused, Err(DbError::NoSuchTarget)), "{refused:?}");
        let refused = unanswered(&db, "101", then).await;
        assert!(matches!(refused, Err(DbError::NoSuchTarget)), "{refused:?}");
    }
    let refused = unanswered(&db, "109", None).await;
    assert!(matches!(refused, Err(DbError::NotFound)), "{refused:?}");
    // Nothing is left of any of them.
    assert_eq!(groups(&db).await, []);
    assert_eq!(entries(&db).await.len(), 1);
    let left = sqlx::query("SELECT last_group FROM site").fetch_one(&db.pool);
    assert_eq!(left.await.unwrap().get::<i64, _>("last_group"), 0);
}

#[tokio::test]
async fn an_extension_says_where_its_calls_go() {
    let (_dir, db) = with(&["101", "102"]).await;
    let first = |stored: Stored| stored.extensions.into_iter().next().unwrap();
    let before = first(stored(&db).await);
    assert_eq!((before.seconds.get(), before.then), (30, None));
    let id = create(&db, &group("Sales", &["102"])).await.unwrap();
    let other = stored(&db).await.extensions.remove(1).id;
    for (then, expected) in [
        (to("102"), Some(Then::Extension(other))),
        (Some(GoesTo::Group(id)), Some(Then::Group(id))),
        (None, None),
    ] {
        unanswered(&db, "101", then).await.unwrap();
        let now = first(stored(&db).await);
        assert_eq!((now.seconds.get(), now.then), (15, expected));
    }
    let entries = entries(&db).await;
    let last = ("change_unanswered".into(), None, None, Some("101".into()));
    assert_eq!(entries.last(), Some(&last));
}

/// A call would never end, and nobody would hear why.
#[tokio::test]
async fn no_call_goes_round_in_a_circle() {
    let (_dir, db) = with(&["101", "102", "103", "104", "105", "106", "107"]).await;
    let refused = |result: Result<(), DbError>, row: &str| match result {
        Err(DbError::BreaksRule(broken)) => assert_eq!(&*broken.row, row),
        other => panic!("{other:?}"),
    };
    refused(
        unanswered(&db, "101", to("101")).await,
        "then of extension 101",
    );
    let sales = NewGroup {
        then: to("102"),
        ..group("Sales", &["101"])
    };
    let id = create(&db, &sales).await.unwrap();
    let to_sales = || Some(GoesTo::Group(id));
    let error = unanswered(&db, "102", to_sales()).await;
    assert!(matches!(error, Err(DbError::BreaksRule(_))), "{error:?}");
    let to_itself = GroupChange {
        then: Some(to_sales()),
        ..GroupChange::default()
    };
    refused(
        change(&db, id, to_itself).await.map(drop),
        "then of group Sales",
    );
    // Whoever is in a group can send calls there: only the group itself waits then.
    unanswered(&db, "101", to_sales()).await.unwrap();

    // Every one of these is a step.
    for (from, then) in (103..107).zip(104..) {
        let result = unanswered(&db, &from.to_string(), to(&then.to_string())).await;
        result.unwrap();
    }
    assert_eq!(TARGET_STEPS, 5);
    let error = unanswered(&db, "102", to("103")).await;
    assert!(matches!(error, Err(DbError::BreaksRule(_))), "{error:?}");
    assert_eq!(stored(&db).await.extensions[1].then, None);
}

#[tokio::test]
async fn whatever_is_still_needed_cannot_be_removed() {
    let (_dir, db) = with(&["101", "102", "103"]).await;
    let by = Caller::admin();
    let sales = NewGroup {
        then: to("102"),
        ..group("Sales", &["101", "103"])
    };
    let sales = create(&db, &sales).await.unwrap();
    let support = create(&db, &group("Support", &["103"])).await.unwrap();
    unanswered(&db, "101", to("102")).await.unwrap();
    unanswered(&db, "103", Some(GoesTo::Group(sales)))
        .await
        .unwrap();
    let to_sales = GroupChange {
        then: Some(Some(GoesTo::Group(sales))),
        ..GroupChange::default()
    };
    change(&db, support, to_sales).await.unwrap();

    let uses = |result: Result<(), DbError>| match result {
        Err(DbError::InUse(uses)) => uses,
        other => panic!("{other:?}"),
    };
    let group = |id: GroupId, name: &str, why| Use {
        user: User::Group(id.0.into()),
        name: name.into(),
        why,
    };
    let extension = |number: &str, why| Use {
        user: User::Extension(number.into()),
        name: "Reception".into(),
        why,
    };
    let all = |by| Uses { by, more: 0 };
    let expected = [
        ("101", vec![group(sales, "Sales", Why::Member)]),
        (
            "102",
            vec![
                extension("101", Why::Then),
                group(sales, "Sales", Why::Then),
            ],
        ),
        (
            "103",
            vec![
                group(sales, "Sales", Why::Member),
                group(support, "Support", Why::Member),
            ],
        ),
    ];
    for (of, by_whom) in expected {
        let refused = db.delete_extension(&by, &number(of)).await;
        assert_eq!(uses(refused), all(by_whom), "{of}");
    }
    let needs = vec![
        extension("103", Why::Then),
        group(support, "Support", Why::Then),
    ];
    assert_eq!(uses(db.delete_group(&by, sales).await), all(needs));

    // And once nothing needs it any more, it goes.
    unanswered(&db, "103", None).await.unwrap();
    db.delete_group(&by, support).await.unwrap();
    db.delete_group(&by, sales).await.unwrap();
    unanswered(&db, "101", None).await.unwrap();
    for of in ["102", "103", "101"] {
        db.delete_extension(&by, &number(of)).await.unwrap();
    }
}

#[tokio::test]
async fn only_the_first_that_need_it_are_named() {
    let (_dir, db) = with(&["101"]).await;
    for n in 1..=13 {
        create(&db, &group(&format!("Group {n}"), &["101"]))
            .await
            .unwrap();
    }
    let refused = db.delete_extension(&Caller::admin(), &number("101")).await;
    let Err(DbError::InUse(uses)) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!((uses.by.len(), uses.more), (USES_TOLD, 3));
    assert_eq!(uses.by[0].name, "Group 1");
}

/// The desk stays where it was, whoever sits there.
#[tokio::test]
async fn a_new_person_keeps_the_place_in_a_group() {
    let (_dir, db) = with(&["101", "102"]).await;
    let sales = NewGroup {
        then: to("101"),
        ..group("Sales", &["101", "102"])
    };
    create(&db, &sales).await.unwrap();
    unanswered(&db, "102", to("101")).await.unwrap();
    let before = groups(&db).await;
    let id = stored(&db).await.extensions[0].id;
    db.new_person(&Caller::admin(), &number("101"), &called("Kim"))
        .await
        .unwrap();
    let now = stored(&db).await;
    assert_ne!(now.extensions[0].id, id);
    assert_eq!(groups(&db).await, before);
    let then = Some(Then::Extension(now.extensions[0].id));
    assert_eq!(now.extensions[1].then, then);
}

#[tokio::test]
async fn there_are_only_so_many_groups() {
    let (_dir, db) = with(&["101"]).await;
    for n in 1..=GROUPS {
        create(&db, &group(&format!("Group {n}"), &["101"]))
            .await
            .unwrap();
    }
    let refused = create(&db, &group("One more", &["101"])).await;
    let Err(DbError::BreaksRule(broken)) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(&*broken.row, "site");
}

/// What is wrong with one group must not keep the others from ringing, or a phone from being
/// removed.
#[tokio::test]
async fn a_damaged_group_loses_only_what_is_damaged() {
    // The change, what is said, and then the name of the group, how many are in it, its number,
    // how long it rings and whether calls go on.
    let whole = ("Sales", 2, Some("200"), 20, true);
    for (sql, said, left) in [
        (
            "UPDATE groups SET name = CAST(x'ff' AS TEXT) WHERE number = '200'",
            "group 7",
            Some(("7", 2, Some("200"), 20, true)),
        ),
        (
            "UPDATE groups SET number = 'x' WHERE name = 'Sales'",
            "group Sales",
            Some((whole.0, 2, None, 20, true)),
        ),
        (
            "UPDATE groups SET seconds = 300 WHERE name = 'Sales'",
            "group Sales",
            Some((whole.0, 2, whole.2, 30, true)),
        ),
        (
            "PRAGMA foreign_keys = OFF; \
             UPDATE groups SET then_extension = 'x' WHERE name = 'Sales'",
            "then of group Sales",
            Some((whole.0, 2, whole.2, 20, false)),
        ),
        (
            "PRAGMA foreign_keys = OFF; PRAGMA ignore_check_constraints = ON; \
             UPDATE groups SET then_group = 8 WHERE name = 'Sales'",
            "then of group Sales",
            Some((whole.0, 2, whole.2, 20, false)),
        ),
        (
            "PRAGMA foreign_keys = OFF; \
             UPDATE group_members SET extension_id = 'x' WHERE group_id = 7 AND place = 0",
            "group Sales",
            Some((whole.0, 1, whole.2, 20, true)),
        ),
        (
            "PRAGMA foreign_keys = OFF; UPDATE groups SET id = -7 WHERE name = 'Sales'; \
             UPDATE group_members SET group_id = -7 WHERE group_id = 7",
            "group -7",
            None,
        ),
        // The site says what is wrong with these.
        (
            "DELETE FROM group_members WHERE group_id = 7",
            "group Sales",
            None,
        ),
        (
            "PRAGMA foreign_keys = OFF; UPDATE extensions SET number = 'x' WHERE number = '101'",
            "",
            Some((whole.0, 1, whole.2, 20, true)),
        ),
    ] {
        let (_dir, db) = with(&["101", "102", "103"]).await;
        let sales = NewGroup {
            number: Some(number("200")),
            then: to("103"),
            ..group("Sales", &["101", "102"])
        };
        let id = create(&db, &sales).await.unwrap();
        create(&db, &group("Other", &["103"])).await.unwrap();
        by_hand(
            &db,
            &format!(
                "PRAGMA foreign_keys = OFF; UPDATE groups SET id = 7 WHERE id = {id}; \
                 UPDATE group_members SET group_id = 7 WHERE group_id = {id}; \
                 PRAGMA foreign_keys = ON; {sql}"
            ),
        )
        .await;
        let described = describe_any(stored(&db).await);
        assert_eq!(described.unusable, [], "{sql}");
        let rows = described.left_out.iter().map(|broken| &*broken.row);
        assert!(
            said.is_empty() || rows.clone().any(|row| row == said),
            "{sql}: {:?}",
            described.left_out
        );
        let site = described.site;
        assert!(site.groups.iter().any(|it| it.name.as_str() == "Other"));
        let sales = site.groups.iter().find(|it| it.name.as_str() != "Other");
        let sales = sales.map(|it| {
            let number = it.number.as_ref().map(ExtensionNumber::as_str);
            let goes_on = it.then.is_some();
            (
                it.name.as_str(),
                it.members.len(),
                number,
                it.seconds,
                goes_on,
            )
        });
        assert_eq!(sales, left, "{sql}");
        // Nothing of this stops another change.
        add(&db, "110").await.unwrap();
    }
}

#[tokio::test]
async fn a_damaged_extension_still_rings() {
    for (sql, said, seconds) in [
        ("UPDATE extensions SET seconds = 0", "extension 101", 30),
        (
            "PRAGMA foreign_keys = OFF; UPDATE extensions SET then_extension = 'x'",
            "then of extension 101",
            15,
        ),
        (
            "PRAGMA foreign_keys = OFF; UPDATE extensions SET then_group = -1",
            "then of extension 101",
            15,
        ),
        // One that is no longer there.
        (
            "PRAGMA foreign_keys = OFF; UPDATE extensions SET then_group = 5",
            "then of extension 101",
            15,
        ),
    ] {
        let (_dir, db) = with(&["101"]).await;
        unanswered(&db, "101", None).await.unwrap();
        by_hand(&db, sql).await;
        let described = describe_any(stored(&db).await);
        let rows = described.left_out.iter().map(|broken| &*broken.row);
        assert_eq!(rows.collect::<Vec<_>>(), [said], "{sql}");
        let [extension] = &described.site.extensions[..] else {
            panic!("{sql}");
        };
        // Whoever calls there leaves a message, which is better than a call that ends.
        let messages = Some(link::Target::Messages(extension.id));
        assert_eq!((extension.seconds, &extension.then), (seconds, &messages));
        assert_eq!(extension.devices.len(), 1);
        add(&db, "110").await.unwrap();
    }
}

/// Even one that somebody has made to lead to itself by hand.
#[tokio::test]
async fn what_leads_to_itself_can_be_removed() {
    let (_dir, db) = with(&["101", "102"]).await;
    let id = create(&db, &group("Sales", &["102"])).await.unwrap();
    by_hand(
        &db,
        "UPDATE extensions SET then_extension = id WHERE number = '101'",
    )
    .await;
    by_hand(&db, "UPDATE groups SET then_group = id").await;
    let by = Caller::admin();
    db.delete_extension(&by, &number("101")).await.unwrap();
    db.delete_group(&by, id).await.unwrap();
}
