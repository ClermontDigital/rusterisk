use std::{collections::HashMap, time::UNIX_EPOCH};

use ::types::{Cause, Dialled, JournalId, OfficeId, RecordId, Timestamp, UseId};
use link::{NumberFormat, ShownIn, Store};

use super::*;
use crate::{
    db::{
        CallsNow, Change, Db, EndsCalls, EngineSays, JournalEntry, LineChange, NewSignIn,
        lines::tests::{add_new, another, by_hand, called, first, make_at, number, stored, why},
        lines::tests::{fields, with_two},
    },
    types::{Host, LineUser},
};

/// The line of these tests was made at 0.
fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds)
}

#[derive(Clone)]
struct Call {
    line: TrunkId,
    began: u64,
    way: Way,
    ours: &'static str,
    emergency: bool,
    is_answered: bool,
    heard: bool,
    is_over: bool,
}

/// One that proves that the first line works as it is.
fn right(line: TrunkId) -> Call {
    Call {
        line,
        began: 20,
        way: Way::Out,
        ours: "+61755501234",
        emergency: false,
        is_answered: true,
        heard: true,
        is_over: true,
    }
}

/// Saves what the engine writes down of the n-th call.
async fn save(db: &Db, n: u32, call: &Call) {
    let id = UseId::parse(&format!("{n:032x}")).unwrap();
    let time = |seconds| Timestamp::try_from(at(seconds)).unwrap();
    let began = Entry::LineBegan {
        id,
        record: RecordId::parse(&format!("{n:032x}")).unwrap(),
        trunk: call.line,
        way: call.way,
        outside: Dialled::parse("+61491570006"),
        ours: FullNumber::parse(call.ours).unwrap(),
        extension: None,
        emergency: call.emergency,
    };
    let ended = Entry::LineEnded {
        id,
        extension: None,
        answered: call.is_answered.then(|| time(call.began + 5)),
        seconds: 7,
        heard: call.heard,
        why: Cause::HungUp,
        code: None,
        unlisted: None,
    };
    let entry = |seq, seconds, entry| JournalEntry {
        store: Store::Lines,
        seq,
        at: time(seconds),
        entry: Ok(entry),
    };
    let seq = u64::from(n) * 2;
    let mut entries = vec![entry(seq, call.began, began)];
    if call.is_over {
        entries.push(entry(seq + 1, call.began + 12, ended));
    }
    let journal = JournalId::parse(&"a".repeat(32)).unwrap();
    db.save_journal(journal, &entries).await.unwrap();
}

async fn proven(db: &Db) -> Option<Proven> {
    stored(db).await.lines.remove(0).proven
}

/// As if somebody had tried all lines.
async fn all_are_tried(db: &Db) {
    by_hand(db, "UPDATE lines SET proven_at = 7, proven_by = 'anna'").await;
}

#[tokio::test]
async fn only_a_call_that_can_have_shown_it_proves_a_line() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let prove = async |now| make_at(&db, &Change::Prove(line), at(now)).await;
    assert_eq!(why(prove(100).await), LineError::NoTestCall);

    let call = right(line);
    let wrong = [
        // Before the engine can have had the line.
        Call {
            began: 0,
            ..call.clone()
        },
        Call {
            line: TrunkId(line.0 + 1),
            ..call.clone()
        },
        Call {
            way: Way::In,
            ..call.clone()
        },
        Call {
            ours: "+61755501235",
            ..call.clone()
        },
        Call {
            emergency: true,
            ..call.clone()
        },
        Call {
            is_answered: false,
            ..call.clone()
        },
        Call {
            heard: false,
            ..call.clone()
        },
        Call {
            is_over: false,
            ..call.clone()
        },
    ];
    let mut n = 0;
    for call in &wrong {
        n += 1;
        save(&db, n, call).await;
        let refused = why(prove(100).await);
        assert_eq!(refused, LineError::NoTestCall, "call {n}");
    }
    assert_eq!(proven(&db).await, None);

    save(&db, n + 1, &call).await;
    let day = 24 * 60 * 60;
    assert_eq!(why(prove(day + 21).await), LineError::NoTestCall, "too old");
    let changed = prove(day).await.unwrap();
    assert_eq!(changed.action, Action::ProveLine);
    assert_eq!(changed.line.as_ref().unwrap().name, "Reception");
    assert!(changed.is_anything() && changed.needs_confirmation);
    assert_eq!((changed.emergency, changed.ends_calls), (None, None));
    let name = String::new();
    let expected = Proven {
        at: at(day),
        by: name,
    };
    assert_eq!(proven(&db).await, Some(expected));
}

#[tokio::test]
async fn a_proof_can_be_taken_back_by_anybody_who_can_change_lines() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    all_are_tried(&db).await;
    let back = Change::TakeBackProof(line);
    let changed = make_at(&db, &back, at(9)).await.unwrap();
    assert!(changed.is_anything() && !changed.needs_confirmation);
    assert_eq!(proven(&db).await, None);
    // There is none any more, so nothing has happened.
    let changed = make_at(&db, &back, at(9)).await.unwrap();
    assert!(!changed.is_anything());
    for change in [Change::Prove, Change::TakeBackProof] {
        let gone = make_at(&db, &change(TrunkId(7)), at(9)).await;
        assert!(matches!(gone, Err(DbError::NotFound)), "{gone:?}");
    }
}

/// Whatever the provider sees of a call decides whether it gets through, and where help goes.
#[tokio::test]
async fn a_line_has_to_be_tried_again_once_calls_go_another_way() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let sales = add_new(&db, another("Sales", "07 5550 0002")).await;
    let sales = sales.unwrap().id;
    by_hand(
        &db,
        "INSERT INTO numbers (number, line, goes_to) \
         SELECT '+61755501239', id, 'closed' FROM lines WHERE name = 'Reception'; \
         INSERT INTO offices (id, name, area_code) VALUES (2, 'North', '07')",
    )
    .await;
    let host = |name: &str| Host::parse(name).unwrap();
    let user = |name: &str| LineUser::parse(name).unwrap();
    let none = LineChange::default;
    let new_ways = [
        LineChange {
            server: Some(host("sip.other.example")),
            ..none()
        },
        LineChange {
            port: Some(Some(5070)),
            ..none()
        },
        LineChange {
            networks: Some(vec!["203.0.113.9".parse().unwrap()]),
            ..none()
        },
        LineChange {
            domain: Some(Some(host("office.example"))),
            ..none()
        },
        LineChange {
            from_user: Some(Some(user("0755501234"))),
            ..none()
        },
        LineChange {
            sign_in: Some(Some(NewSignIn {
                user: user("reception"),
                password: ::types::Secret::parse("example").ok(),
                register: true,
            })),
            ..none()
        },
        LineChange {
            shown_in: Some(ShownIn::RemotePartyId),
            ..none()
        },
        LineChange {
            sends: Some(NumberFormat::InternationalWithPlus),
            ..none()
        },
        LineChange {
            main_number: Dialled::parse("07 5550 1239"),
            ..none()
        },
        LineChange {
            office: Some(OfficeId(2)),
            ..none()
        },
    ];
    let change = |to: &LineChange| Change::ChangeLine {
        line,
        to: Box::new(to.clone()),
        without_emergency: true,
    };
    let is_proven = async || {
        let lines = stored(&db).await.lines.into_iter();
        let lines = lines.map(|line| (line.name.to_string(), line.proven.is_some()));
        lines.collect::<HashMap<_, _>>()
    };
    for (n, to) in (1..).zip(&new_ways) {
        all_are_tried(&db).await;
        let changed = make_at(&db, &change(to), at(n * 100)).await.unwrap();
        assert!(!fields(&changed).is_empty(), "{to:?}");
        assert_eq!(changed.emergency.unwrap().proofs, ["Reception"], "{to:?}");
        let now = is_proven().await;
        assert_eq!((now["Reception"], now["Sales"]), (false, true), "{to:?}");
        // Until its main number is another one, which is the 9th of these.
        let ours = ["+61755501234", "+61755501239"][usize::from(n > 8)];
        let call = |began| Call {
            ours,
            began,
            ..right(line)
        };
        // A call from before counts for the line as it was then, and a later one for this.
        let prove = async || make_at(&db, &Change::Prove(line), at(n * 100 + 50)).await;
        let first = u32::try_from(n * 2).unwrap();
        save(&db, first, &call(n * 100)).await;
        assert_eq!(why(prove().await), LineError::NoTestCall, "{to:?}");
        save(&db, first + 1, &call(n * 100 + 10)).await;
        prove().await.unwrap();
        assert!(is_proven().await["Reception"], "{to:?}");
    }

    // None of these changes what the provider sees.
    all_are_tried(&db).await;
    let others = [
        change(&LineChange {
            calls: Some(9),
            ..none()
        }),
        change(&LineChange {
            minutes_a_day: Some(400),
            ..none()
        }),
        Change::OrderLines(vec![sales, line]),
        Change::RemoveRoute {
            line,
            without_emergency: true,
        },
        Change::SetRoute {
            line,
            callback: number("101"),
        },
    ];
    for other in &others {
        let changed = make_at(&db, other, at(5_000)).await.unwrap();
        assert!(!fields(&changed).is_empty(), "{other:?}");
        let proofs = changed.emergency.map(|it| it.proofs).unwrap_or_default();
        assert_eq!(proofs, Vec::<String>::new(), "{other:?}");
    }
    let by = crate::db::Caller::admin();
    db.rename_line(&by, line, &called("Front desk"))
        .await
        .unwrap();
    let now = is_proven().await;
    assert_eq!((now["Front desk"], now["Sales"]), (true, true));
}

/// The engine decides by the same function.
#[tokio::test]
async fn a_change_says_how_many_calls_end_with_it() {
    let (_dir, db) = with_two().await;
    let line = add_new(&db, first()).await.unwrap().id;
    let says = |calls: CallsNow| {
        db.clone().with_engine(move || EngineSays {
            calls: calls.clone(),
            ..EngineSays::default()
        })
    };
    let to = |to: LineChange| Change::ChangeLine {
        line,
        to: Box::new(to),
        without_emergency: true,
    };
    let other_provider = |n: u32| {
        let server = Host::parse(&format!("sip{n}.provider.example"));
        to(LineChange {
            server: server.ok(),
            ..LineChange::default()
        })
    };
    let ends =
        async |db: &Db, change: &Change| make_at(db, change, at(9)).await.unwrap().ends_calls;
    let three = says(CallsNow::On(HashMap::from([(line, 3)])));
    assert_eq!(
        ends(&three, &other_provider(1)).await,
        Some(EndsCalls::Now(3))
    );
    let harmless = to(LineChange {
        shown_in: Some(ShownIn::From),
        minutes_a_day: Some(400),
        ..LineChange::default()
    });
    assert_eq!(ends(&three, &harmless).await, None);

    let unknown = says(CallsNow::NotKnown);
    let not_known = Some(EndsCalls::NotKnown);
    assert_eq!(ends(&unknown, &other_provider(2)).await, not_known);
    // It has said nothing of this line, which is not the same as none.
    let of_none = says(CallsNow::On(HashMap::new()));
    assert_eq!(ends(&of_none, &other_provider(3)).await, not_known);
    let without = says(CallsNow::NoLines);
    assert_eq!(ends(&without, &other_provider(4)).await, None);

    let remove = Change::RemoveLine {
        line,
        with_numbers: true,
        without_emergency: true,
    };
    assert_eq!(ends(&three, &remove).await, Some(EndsCalls::Now(3)));
}
