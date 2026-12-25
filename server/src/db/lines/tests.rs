use std::{
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

use link::Site;
use tempfile::TempDir;

use super::*;
use crate::{
    db::{
        Change, NewGroup, OfficeChange, Stored,
        tests::{add, open},
    },
    site::describe_any,
    types::RingSeconds,
};

const HOME: OfficeId = OfficeId(1);
const MOST: u32 = 5_000;

/// The second one was in January 2027.
fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds)
}

pub fn number(text: &str) -> ExtensionNumber {
    ExtensionNumber::parse(text).unwrap()
}

pub fn called(name: &str) -> DisplayName {
    DisplayName::parse(name).unwrap()
}

pub fn dialled(number: &str) -> Dialled {
    Dialled::parse(number).unwrap()
}

fn net(network: &str) -> Net {
    network.parse().unwrap()
}

fn rules() -> LineRules {
    LineRules {
        no_mail_without: Vec::new(),
        most_minutes_a_day: Some(MOST),
    }
}

fn limits() -> Limits {
    Limits {
        minutes_a_day: 1_000,
        extension_minutes_a_day: 200,
        allowed: vec![NumberKind::Landline, NumberKind::Mobile],
    }
}

/// The first line of an office in Brisbane.
pub fn first() -> NewLine {
    NewLine {
        name: called("Reception"),
        office: HOME,
        area_code: None,
        provider: Provider {
            server: Host::parse("sip.provider.example").unwrap(),
            port: None,
            networks: vec![net("203.0.113.0/24")],
            inside: false,
            domain: None,
            from_user: None,
            shown_in: ShownIn::AssertedIdentity,
            sends: NumberFormat::National,
        },
        sign_in: None,
        calls: 10,
        minutes_a_day: 600,
        main_number: dialled("07 5550 1234"),
        target: NumberGoesTo::Extension(number("101")),
        callback: Some(number("101")),
        limits: Some(limits()),
    }
}

/// One that comes after it, with a number of its own.
pub fn another(name: &str, main_number: &str) -> NewLine {
    NewLine {
        name: called(name),
        main_number: dialled(main_number),
        limits: None,
        ..first()
    }
}

fn secret(password: &str) -> Secret {
    Secret::parse(password).unwrap()
}

fn sign_in(user: &str, password: Option<&str>) -> NewSignIn {
    NewSignIn {
        user: LineUser::parse(user).unwrap(),
        password: password.map(secret),
        register: true,
    }
}

/// The first line, for a provider that asks for a password.
fn signs_in() -> NewLine {
    NewLine {
        sign_in: Some(sign_in("0755501234", Some("example"))),
        ..first()
    }
}

/// What the first line would sign in with now.
async fn password(db: &Db) -> Option<Secret> {
    let line = stored(db).await.lines.remove(0);
    let sealed = &line.sign_in.as_ref()?.password;
    let vault = db.vault()?;
    vault.open_password(line.id, &line.provider.server, sealed)
}

/// A database with the extensions 101 and 102, on a machine where lines can be added.
pub async fn with_two() -> (TempDir, Db) {
    let (dir, db) = open().await;
    (dir, two_in(db).await)
}

/// The same with this empty database.
pub async fn two_in(db: Db) -> Db {
    for number in ["101", "102"] {
        add(&db, number).await.unwrap();
    }
    let vault = Arc::new(Vault::new([1; 32]));
    db.with_line_rules(rules()).with_vault(Some(vault))
}

/// Makes this change as if somebody had confirmed it.
pub async fn make_at(db: &Db, change: &Change, now: SystemTime) -> Result<Changed, DbError> {
    let by = Caller::admin();
    let mut site = db.begin_site_change(&by).await?;
    let changed = change.make(&mut site.tx, &db.given(&by, now)).await?;
    site.commit().await?;
    Ok(changed)
}

pub async fn make(db: &Db, change: &Change) -> Result<Changed, DbError> {
    make_at(db, change, at(0)).await
}

pub async fn add_new(db: &Db, line: NewLine) -> Result<NewPort, DbError> {
    let changed = make(db, &Change::AddLine(Box::new(line))).await?;
    Ok(made(&changed))
}

fn made(changed: &Changed) -> NewPort {
    match changed.made {
        Some(Made::Line(made)) => made,
        other => panic!("{other:?}"),
    }
}

async fn change_to(db: &Db, line: TrunkId, to: LineChange) -> Result<Changed, DbError> {
    let change = Change::ChangeLine {
        line,
        to: Box::new(to),
        without_emergency: false,
    };
    make(db, &change).await
}

pub async fn remove(db: &Db, line: TrunkId, with_numbers: bool) -> Result<Changed, DbError> {
    let change = Change::RemoveLine {
        line,
        with_numbers,
        without_emergency: true,
    };
    make(db, &change).await
}

pub fn why<T: std::fmt::Debug>(refused: Result<T, DbError>) -> LineError {
    match refused {
        Err(DbError::Line(error)) => error,
        other => panic!("{other:?}"),
    }
}

pub async fn by_hand(db: &Db, sql: &str) {
    let changed = sqlx::raw_sql(sql).execute(&db.pool).await.unwrap();
    assert!(changed.rows_affected() > 0, "{sql}");
}

pub async fn stored(db: &Db) -> Stored {
    db.stored().await.unwrap()
}

/// What an engine that uses lines gets. Nothing is wrong with it.
pub async fn site(db: &Db) -> Site {
    let described = describe_any(stored(db).await);
    let wrong = (&described.left_out, &described.unusable);
    assert!(wrong.0.is_empty() && wrong.1.is_empty(), "{wrong:?}");
    described.site
}

/// What it has changed, as the record has it.
pub fn fields(changed: &Changed) -> Vec<(What, Option<&str>, Option<&str>)> {
    let fields = changed.fields.iter();
    let fields = fields.map(|it| (it.what, it.from.as_deref(), it.to.as_deref()));
    fields.collect()
}

#[tokio::test]
async fn the_first_line_brings_everything_that_it_needs() {
    let (_dir, db) = with_two().await;
    let changed = make(&db, &Change::AddLine(Box::new(first())))
        .await
        .unwrap();
    let id = TrunkId(1_800_000_000);
    assert_eq!(made(&changed), NewPort { id, our_port: 5062 });
    // Whoever was added until now can call outside from now on.
    assert_eq!(changed.can_call_outside, Some((2, 2)));
    let line = changed.line.as_ref().unwrap();
    let is = (line.id, &*line.name, &*line.server, &*line.main_number);
    assert_eq!(
        is,
        (id, "Reception", "sip.provider.example", "+61755501234")
    );
    assert_eq!(changed.office, Some((HOME, "Office".into())));
    let new = |what, to| (what, None, Some(to));
    assert_eq!(
        fields(&changed),
        [
            new(What::AreaCode, "07"),
            new(What::SiteMinutesADay, "1000"),
            new(What::ExtensionMinutesADay, "200"),
            new(What::Allowed, "landline, mobile"),
            new(What::Office, "Office"),
            new(What::Server, "sip.provider.example"),
            new(What::Networks, "203.0.113.0/24"),
            new(What::Inside, "no"),
            new(What::SignIn, "no"),
            new(What::ShownIn, "asserted_identity"),
            new(What::Sends, "national"),
            new(What::MainNumber, "+61755501234"),
            new(What::Calls, "10"),
            new(What::MinutesADay, "600"),
            new(What::Callback, "101"),
            new(What::Target, "extension 101"),
        ]
    );

    let stored = stored(&db).await;
    assert_eq!(stored.limits, Some(limits()));
    assert_eq!(stored.offices[0].area_code, AreaCode::parse("07").ok());
    let person = stored.extensions[0].id;
    let main_number = FullNumber::parse("+61755501234").unwrap();
    assert_eq!(
        stored.lines,
        [Line {
            id,
            name: called("Reception"),
            office: HOME,
            our_port: 5062,
            main_number: main_number.clone(),
            provider: first().provider,
            sign_in: None,
            calls: 10,
            minutes_a_day: 600,
            callback: Some(person),
            proven: None,
        }]
    );
    assert_eq!(
        stored.numbers,
        [Number {
            number: main_number,
            name: None,
            line: id,
            target: NumberTarget::Extension(person),
            when_closed: None,
        }]
    );
    let site = site(&db).await;
    let told = (site.trunks.len(), site.numbers.len(), site.emergency.len());
    assert_eq!(told, (1, 1, 1));
    assert_eq!(site.emergency[0].callback, person);
    assert_eq!(site.spending.unwrap().minutes_a_day, 1_000);
}

#[tokio::test]
async fn every_field_comes_back_as_it_was_given() {
    let (_dir, db) = with_two().await;
    add_new(&db, first()).await.unwrap();
    let provider = Provider {
        server: Host::parse("192.168.1.20").unwrap(),
        port: Some(5070),
        networks: vec![net("192.168.1.20/32"), net("2001:db9::/48")],
        inside: true,
        domain: Host::parse("office.example").ok(),
        from_user: LineUser::parse("0755501234").ok(),
        shown_in: ShownIn::RemotePartyId,
        sends: NumberFormat::InternationalWithPlus,
    };
    let new = NewLine {
        provider: provider.clone(),
        callback: None,
        ..another("Box in the office", "0491 570 156")
    };
    let made = add_new(&db, new).await.unwrap();
    let lines = stored(&db).await.lines;
    assert_eq!((&lines[1].provider, lines[1].callback), (&provider, None));
    assert_eq!(made.our_port, 5063);

    // Then all of it is changed at once, and back.
    let whole = |line: &Line| LineChange {
        office: Some(line.office),
        server: Some(line.provider.server.clone()),
        port: Some(line.provider.port),
        networks: Some(line.provider.networks.clone()),
        inside: Some(line.provider.inside),
        domain: Some(line.provider.domain.clone()),
        from_user: Some(line.provider.from_user.clone()),
        sign_in: Some(None),
        shown_in: Some(line.provider.shown_in),
        sends: Some(line.provider.sends),
        calls: Some(line.calls),
        minutes_a_day: Some(line.minutes_a_day),
        main_number: None,
    };
    let changed = change_to(&db, made.id, whole(&lines[0])).await.unwrap();
    assert_eq!(changed.fields.len(), 8, "{:?}", changed.fields);
    let now = stored(&db).await.lines;
    assert_eq!(now[1].provider, first().provider);
    assert_eq!(now[0], lines[0]);
    change_to(&db, made.id, whole(&lines[1])).await.unwrap();
    assert_eq!(stored(&db).await.lines, lines);
    let same = change_to(&db, made.id, whole(&lines[1])).await.unwrap();
    assert!(same.fields.is_empty(), "{:?}", same.fields);
}

#[tokio::test]
async fn no_id_comes_twice_and_no_port_moves() {
    let (_dir, db) = with_two().await;
    let add_at = async |line, seconds| {
        let change = Change::AddLine(Box::new(line));
        let changed = make_at(&db, &change, at(seconds)).await.unwrap();
        let made = made(&changed);
        (made.id.0 - 1_800_000_000, made.our_port)
    };
    let id = |after: u32| TrunkId(1_800_000_000 + after);
    assert_eq!(add_at(first(), 0).await, (0, 5062));
    // Two in one second, and one after the clock was put back.
    assert_eq!(add_at(another("Two", "07 5550 0002"), 0).await, (1, 5063));
    assert_eq!(add_at(another("Three", "07 5550 0003"), 0).await, (2, 5064));
    remove(&db, id(1), false).await.unwrap();
    remove(&db, id(2), false).await.unwrap();
    assert_eq!(add_at(another("Four", "07 5550 0004"), 0).await, (3, 5063));
    let ports: Vec<_> = stored(&db)
        .await
        .lines
        .iter()
        .map(|it| it.our_port)
        .collect();
    assert_eq!(ports, [5062, 5063]);
    // A copy of the database that was put back has never heard of the ID that came after it.
    assert_eq!(
        add_at(another("Five", "07 5550 0005"), 900).await,
        (900, 5064)
    );
    assert_eq!(db.next_port().await.unwrap(), Some(5065));
}

#[tokio::test]
async fn a_line_that_cannot_be_like_this_says_what_is_wrong() {
    let (_dir, db) = with_two().await;
    add_new(&db, first()).await.unwrap();
    let field = Place::field;
    let with = |change: &dyn Fn(&mut NewLine)| {
        let mut line = another("Second", "07 5550 0002");
        change(&mut line);
        line
    };
    let server = |server| with(&|it| it.provider.server = Host::parse(server).unwrap());
    let networks = |inside, networks: &[&str]| {
        with(&|it| {
            it.provider.inside = inside;
            let server = if inside {
                "192.168.1.20"
            } else {
                "203.0.113.7"
            };
            it.provider.server = Host::parse(server).unwrap();
            it.provider.networks = networks.iter().map(|it| net(it)).collect();
        })
    };
    let main_number = |number| with(&|it| it.main_number = dialled(number));
    let target = |to: NumberGoesTo| with(&|it| it.target = to.clone());
    let area_code = |code| with(&|it| it.area_code = AreaCode::parse(code).ok());
    let nobody = |at| LineError::Nobody(Place::at("networks", at));
    for (line, expected) in [
        (
            with(&|it| it.name = called("Reception")),
            LineError::NameExists,
        ),
        (with(&|it| it.office = OfficeId(2)), LineError::NoSuchOffice),
        (area_code("03"), LineError::OtherAreaCode),
        (
            server("sip.provider.invalid"),
            LineError::Nobody(field("server")),
        ),
        (server("127.0.0.1"), LineError::Nobody(field("server"))),
        (
            server("169.254.169.254"),
            LineError::Nobody(field("server")),
        ),
        (server("100.64.0.9"), LineError::Nobody(field("server"))),
        (server("10.0.0.1"), LineError::Private(field("server"))),
        (
            with(&|it| it.provider.inside = true),
            LineError::NeedsAddress,
        ),
        (server("LOCALHOST"), LineError::Nobody(field("server"))),
        (networks(false, &["203.0.113.7", "127.0.0.1"]), nobody(1)),
        (networks(true, &["169.0.0.0/8"]), nobody(0)),
        (
            networks(false, &["203.0.113.7", "192.168.1.20"]),
            LineError::Private(Place::at("networks", 1)),
        ),
        // The network of the office. Whoever is in there would count as the provider.
        (
            networks(true, &["192.168.1.0/24"]),
            LineError::TooManyPrivate,
        ),
        (
            networks(true, &["192.168.1.4/31", "192.168.1.8/31", "10.0.0.1"]),
            LineError::TooManyPrivate,
        ),
        (
            with(&|it| it.minutes_a_day = MOST + 1),
            LineError::TooManyMinutes {
                field: "minutes_a_day",
                most: MOST,
            },
        ),
        // The same number, however it is written.
        (
            main_number("+61 7 5550 1234"),
            LineError::NumberExists(field("main_number")),
        ),
        (
            main_number("5550 1234"),
            LineError::NumberExists(field("main_number")),
        ),
        (
            main_number("101"),
            LineError::NotANumber(field("main_number")),
        ),
        (
            main_number("+61000"),
            LineError::NotANumber(field("main_number")),
        ),
        (
            main_number("000"),
            LineError::NotANumber(field("main_number")),
        ),
        (
            main_number("1300 555 012"),
            LineError::NotShowable(MAIN_NUMBER),
        ),
        (
            target(NumberGoesTo::Extension(number("109"))),
            LineError::NoSuchTarget(field("target")),
        ),
        (
            target(NumberGoesTo::Messages(number("109"))),
            LineError::NoSuchTarget(field("target")),
        ),
        (
            target(NumberGoesTo::Group(GroupId(7))),
            LineError::NoSuchTarget(field("target")),
        ),
        (
            with(&|it| it.callback = Some(number("109"))),
            LineError::NoSuchCallback,
        ),
        (with(&|it| it.limits = Some(limits())), LineError::Limits),
    ] {
        assert_eq!(why(add_new(&db, line).await), expected);
    }
    assert_eq!(stored(&db).await.lines.len(), 1);
    for right in [
        networks(true, &["192.168.1.4/30"]),
        target(NumberGoesTo::Closed),
        target(NumberGoesTo::NotInUse),
        target(NumberGoesTo::Messages(number("102"))),
        area_code("07"),
        with(&|it| it.minutes_a_day = MOST),
        main_number("+64 3 555 0123"),
    ] {
        let id = add_new(&db, right).await.unwrap().id;
        site(&db).await;
        remove(&db, id, false).await.unwrap();
    }
}

#[tokio::test]
async fn the_first_line_needs_limits_and_an_area_code() {
    let (_dir, db) = with_two().await;
    let without = NewLine {
        limits: None,
        ..first()
    };
    assert_eq!(why(add_new(&db, without).await), LineError::Limits);
    let too_many = |limits| NewLine {
        limits: Some(limits),
        ..first()
    };
    for (field, wrong) in [
        (
            "limits.minutes_a_day",
            Limits {
                minutes_a_day: MOST + 1,
                ..limits()
            },
        ),
        (
            "limits.extension_minutes_a_day",
            Limits {
                extension_minutes_a_day: MOST + 1,
                ..limits()
            },
        ),
    ] {
        let expected = LineError::TooManyMinutes { field, most: MOST };
        assert_eq!(why(add_new(&db, too_many(wrong)).await), expected);
    }

    // A mobile does not say where the office is.
    let mobile = NewLine {
        main_number: dialled("0491 570 156"),
        ..first()
    };
    assert_eq!(
        why(add_new(&db, mobile.clone()).await),
        LineError::NoAreaCode
    );
    // Nor do eight digits.
    let short = NewLine {
        main_number: dialled("5550 1234"),
        ..first()
    };
    let not_a_number = LineError::NotANumber(Place::field("main_number"));
    assert_eq!(why(add_new(&db, short.clone()).await), not_a_number);
    assert_eq!(stored(&db).await.offices[0].area_code, None);
    assert_eq!(stored(&db).await.limits, None);

    let nowhere = NewLine {
        area_code: AreaCode::parse("03").ok(),
        ..short
    };
    let id = add_new(&db, nowhere).await.unwrap().id;
    let now = stored(&db).await;
    assert_eq!(now.numbers[0].number.as_str(), "+61355501234");
    assert_eq!(now.offices[0].area_code, AreaCode::parse("03").ok());

    // The limits stay when the last line goes, and the next one does not bring any.
    remove(&db, id, false).await.unwrap();
    assert_eq!(why(add_new(&db, mobile.clone()).await), LineError::Limits);
    let mobile = NewLine {
        limits: None,
        ..mobile
    };
    let changed = make(&db, &Change::AddLine(Box::new(mobile))).await.unwrap();
    assert_eq!(changed.can_call_outside, None);
    let gone = Change::ChangeOffice {
        office: HOME,
        to: OfficeChange {
            area_code: Some(None),
            networks: None,
        },
    };
    assert_eq!(why(make(&db, &gone).await), LineError::NoAreaCode);
}

/// Whoever is in there counts as the provider. The record names five networks.
#[tokio::test]
async fn no_network_of_a_provider_changes_unseen() {
    let (_dir, db) = with_two().await;
    let many = |last: u8| {
        let all = [1, 2, 3, 4, 5, 6, last];
        let all = all.map(|n| net(&format!("203.0.113.{n}")));
        all.to_vec()
    };
    let mut line = first();
    line.provider.networks = many(7);
    let id = add_new(&db, line).await.unwrap().id;
    let to = |networks| LineChange {
        networks: Some(networks),
        ..LineChange::default()
    };
    let changed = change_to(&db, id, to(many(8))).await.unwrap();
    let others = "203.0.113.1/32, 203.0.113.2/32, 203.0.113.3/32, 203.0.113.4/32 and 2 more";
    let (from, to_these) = (
        format!("203.0.113.7/32, {others}"),
        format!("203.0.113.8/32, {others}"),
    );
    assert_eq!(
        fields(&changed),
        [(What::Networks, Some(&*from), Some(&*to_these))]
    );
    let same = change_to(&db, id, to(many(8))).await.unwrap();
    assert!(!same.is_anything());
}

#[tokio::test]
async fn nothing_that_costs_money_is_opened_without_the_settings() {
    let (_dir, db) = with_two().await;
    let id = add_new(&db, first()).await.unwrap().id;
    let second = add_new(&db, another("Second", "07 5550 0002"))
        .await
        .unwrap()
        .id;
    let mail = "RUSTERISK_WARNING_MAIL";
    for (missing, rules) in [
        (
            vec![mail],
            LineRules {
                no_mail_without: vec![mail],
                ..rules()
            },
        ),
        (
            vec![MOST_MINUTES],
            LineRules {
                most_minutes_a_day: None,
                ..rules()
            },
        ),
        (
            vec![mail, MOST_MINUTES],
            LineRules {
                no_mail_without: vec![mail],
                most_minutes_a_day: None,
            },
        ),
    ] {
        let db = db.clone().with_line_rules(rules);
        assert_eq!(db.line_rules().missing(), missing);
        let expected = LineError::SettingMissing(missing);
        let new = another("Third", "07 5550 0003");
        assert_eq!(why(add_new(&db, new).await), expected);
        let to = LineChange::default;
        for opens in [
            LineChange {
                server: Host::parse("sip.another.example").ok(),
                ..to()
            },
            LineChange {
                networks: Some(vec![net("203.0.112.0/23")]),
                ..to()
            },
            LineChange {
                networks: Some(vec![net("203.0.113.0/24"), net("8.8.8.8")]),
                ..to()
            },
            LineChange {
                minutes_a_day: Some(601),
                ..to()
            },
        ] {
            assert_eq!(why(change_to(&db, id, opens).await), expected);
        }
        for more in [
            Limits {
                minutes_a_day: 1_001,
                ..limits()
            },
            Limits {
                extension_minutes_a_day: 201,
                ..limits()
            },
            Limits {
                allowed: vec![NumberKind::Shared],
                ..limits()
            },
        ] {
            assert_eq!(why(make(&db, &Change::Limits(more)).await), expected);
        }

        // Whatever makes less possible than before never needs them.
        let less = LineChange {
            server: Host::parse("SIP.Provider.example").ok(),
            networks: Some(vec![net("203.0.113.7")]),
            minutes_a_day: Some(500),
            calls: Some(2),
            sends: Some(NumberFormat::International),
            ..to()
        };
        let changed = change_to(&db, id, less).await.unwrap();
        assert_eq!(changed.fields.len(), 5, "{:?}", changed.fields);
        let less = Limits {
            minutes_a_day: 0,
            extension_minutes_a_day: 0,
            allowed: Vec::new(),
        };
        make(&db, &Change::Limits(less)).await.unwrap();
        make(&db, &Change::OrderLines(vec![second, id]))
            .await
            .unwrap();
        // As it was, for the next turn.
        let db = db.with_line_rules(self::rules());
        let provider = first().provider;
        let before = LineChange {
            server: Some(provider.server),
            networks: Some(provider.networks),
            sends: Some(provider.sends),
            calls: Some(10),
            minutes_a_day: Some(600),
            ..to()
        };
        change_to(&db, id, before).await.unwrap();
        make(&db, &Change::Limits(limits())).await.unwrap();
    }
    let db = db.with_line_rules(LineRules::default());
    remove(&db, second, false).await.unwrap();
}

#[tokio::test]
async fn a_line_that_changes_keeps_to_the_same_rules() {
    let (_dir, db) = with_two().await;
    let id = add_new(&db, first()).await.unwrap().id;
    add_new(&db, another("Second", "07 5550 0002"))
        .await
        .unwrap();
    let to = LineChange::default;
    let main_number = |number| LineChange {
        main_number: Some(dialled(number)),
        ..to()
    };
    for (change, expected) in [
        (
            LineChange {
                office: Some(OfficeId(2)),
                ..to()
            },
            LineError::NoSuchOffice,
        ),
        (
            LineChange {
                server: Host::parse("sip.localhost").ok(),
                ..to()
            },
            LineError::Nobody(Place::field("server")),
        ),
        (
            LineChange {
                networks: Some(vec![net("10.0.0.1")]),
                ..to()
            },
            LineError::Private(Place::at("networks", 0)),
        ),
        (
            LineChange {
                minutes_a_day: Some(MOST + 1),
                ..to()
            },
            LineError::TooManyMinutes {
                field: "minutes_a_day",
                most: MOST,
            },
        ),
        // It is on the other line, and on none.
        (main_number("07 5550 0002"), LineError::NotOnThisLine),
        (main_number("07 5550 0009"), LineError::NotOnThisLine),
        (
            main_number("000"),
            LineError::NotANumber(Place::field("main_number")),
        ),
    ] {
        assert_eq!(why(change_to(&db, id, change).await), expected);
    }
    let gone = change_to(&db, TrunkId(1), to()).await;
    assert!(matches!(gone, Err(DbError::NotFound)), "{gone:?}");

    // A box in the office is not that any more once nobody says so.
    let inside = LineChange {
        inside: Some(true),
        server: Host::parse("10.0.0.1").ok(),
        networks: Some(vec![net("10.0.0.1")]),
        ..to()
    };
    change_to(&db, id, inside).await.unwrap();
    let outside = LineChange {
        inside: Some(false),
        ..to()
    };
    let expected = LineError::Private(Place::field("server"));
    assert_eq!(why(change_to(&db, id, outside).await), expected);

    by_hand(
        &db,
        &format!(
            "INSERT INTO numbers (number, line, goes_to) VALUES ('+61755501235', {id}, 'closed'), \
             ('+611300555012', {id}, 'closed')"
        ),
    )
    .await;
    assert_eq!(
        why(change_to(&db, id, main_number("1300 555 012")).await),
        LineError::NotShowable(MAIN_NUMBER)
    );
    let changed = change_to(&db, id, main_number("5550 1235")).await.unwrap();
    assert_eq!(
        fields(&changed),
        [(What::MainNumber, Some("+61755501234"), Some("+61755501235"))]
    );
    assert_eq!(changed.line.unwrap().main_number, "+61755501235");
    site(&db).await;
}

#[tokio::test]
async fn a_password_stays_until_there_is_another_one() {
    let (_dir, db) = with_two().await;
    let missing = NewLine {
        sign_in: Some(sign_in("0755501234", None)),
        ..first()
    };
    assert_eq!(why(add_new(&db, missing).await), LineError::PasswordNeeded);
    let changed = make(&db, &Change::AddLine(Box::new(signs_in())))
        .await
        .unwrap();
    let new = |what, to| (what, None, Some(to));
    let noted = fields(&changed);
    assert!(noted.contains(&new(What::SignIn, "yes")), "{noted:?}");
    assert!(noted.contains(&new(What::Register, "yes")), "{noted:?}");
    let shown = format!("{changed:?} {:?}", signs_in());
    assert!(!shown.contains("\"example\""), "{shown}");
    let id = made(&changed).id;
    assert_eq!(password(&db).await, Some(secret("example")));

    // What else there is can change without it.
    let to = |sign_in| LineChange {
        sign_in: Some(sign_in),
        ..LineChange::default()
    };
    let user = to(Some(NewSignIn {
        register: false,
        ..sign_in("0755501235", None)
    }));
    let later = Change::ChangeLine {
        line: id,
        to: Box::new(user.clone()),
        without_emergency: false,
    };
    let changed = make_at(&db, &later, at(60)).await.unwrap();
    assert_eq!(
        fields(&changed),
        [
            (What::Register, Some("yes"), Some("no")),
            (What::User, None, None),
        ]
    );
    let now = stored(&db).await.lines.remove(0).sign_in.unwrap();
    assert_eq!((now.user.as_str(), now.register), ("0755501235", false));
    assert_eq!(now.password_since, at(0));
    assert_eq!(password(&db).await, Some(secret("example")));
    let same = change_to(&db, id, user).await.unwrap();
    assert!(same.fields.is_empty(), "{:?}", same.fields);

    // The same one again says no more than a new one.
    for new in ["example", "another"] {
        let to = to(Some(NewSignIn {
            register: false,
            ..sign_in("0755501235", Some(new))
        }));
        let change = Change::ChangeLine {
            line: id,
            to: Box::new(to),
            without_emergency: false,
        };
        let changed = make_at(&db, &change, at(90)).await;
        let changed = changed.unwrap();
        assert_eq!(fields(&changed), [(What::Password, None, None)], "{new}");
        assert_eq!(password(&db).await, Some(secret(new)));
        let now = stored(&db).await.lines.remove(0).sign_in.unwrap();
        assert_eq!(now.password_since, at(90));
    }

    let changed = change_to(&db, id, to(None)).await.unwrap();
    assert_eq!(
        fields(&changed),
        [
            (What::SignIn, Some("yes"), Some("no")),
            (What::Register, Some("no"), None),
        ]
    );
    assert_eq!(stored(&db).await.lines[0].sign_in, None);
    let without = to(Some(sign_in("0755501234", None)));
    let refused = why(change_to(&db, id, without).await);
    assert_eq!(refused, LineError::PasswordNeeded);
}

/// Otherwise whoever can change a line could have its password sent to a server of their own.
#[tokio::test]
async fn a_password_never_goes_to_another_server() {
    let (_dir, db) = with_two().await;
    let id = add_new(&db, signs_in()).await.unwrap().id;
    let before = stored(&db).await.lines;
    let to = |server: &str, sign_in: Option<Option<NewSignIn>>| LineChange {
        server: Host::parse(server).ok(),
        sign_in,
        ..LineChange::default()
    };
    let another = "sip.another.example";
    for sign_in in [None, Some(Some(sign_in("0755501234", None)))] {
        let refused = change_to(&db, id, to(another, sign_in)).await;
        assert_eq!(why(refused), LineError::PasswordNeeded);
    }
    assert_eq!(stored(&db).await.lines, before);
    // Everything else about the provider can change, and so can capitals.
    let port = LineChange {
        port: Some(Some(5080)),
        domain: Some(Host::parse("office.example").ok()),
        ..to("SIP.provider.example", None)
    };
    change_to(&db, id, port).await.unwrap();
    assert_eq!(password(&db).await, Some(secret("example")));

    let new = Some(Some(sign_in("0755501234", Some("another"))));
    change_to(&db, id, to(another, new)).await.unwrap();
    assert_eq!(password(&db).await, Some(secret("another")));
    // Without a sign-in, there is nothing that could go there.
    change_to(&db, id, to("sip.third.example", Some(None)))
        .await
        .unwrap();
    change_to(&db, id, to(another, None)).await.unwrap();

    // Nor by hand.
    let new = Some(Some(sign_in("0755501234", Some("example"))));
    change_to(&db, id, to(another, new)).await.unwrap();
    by_hand(&db, "UPDATE lines SET server = 'sip.mine.example'").await;
    assert_eq!(password(&db).await, None);
    let lines = db.lines_without_password().await.unwrap();
    assert_eq!(lines, stored(&db).await.lines);
}

/// The key of this machine is gone, or is another one.
#[tokio::test]
async fn a_password_that_nobody_can_read_stops_only_what_needs_it() {
    let (_dir, db) = with_two().await;
    let id = add_new(&db, signs_in()).await.unwrap().id;
    assert_eq!(db.lines_without_password().await.unwrap(), []);
    let vaults = [None, Some(Arc::new(Vault::new([2; 32])))];
    for vault in vaults {
        let has_key = vault.is_some();
        let db = db.clone().with_vault(vault);
        let lines = db.lines_without_password().await.unwrap();
        assert_eq!(lines, stored(&db).await.lines);
        // Its row is right, so the site is.
        site(&db).await;
        let to = |sign_in| LineChange {
            sign_in: Some(Some(sign_in)),
            ..LineChange::default()
        };
        let calls = LineChange {
            calls: Some(if has_key { 11 } else { 12 }),
            ..to(sign_in("0755501234", None))
        };
        change_to(&db, id, calls).await.unwrap();
        // The engine goes on with the one that it has only for the same name.
        let other = change_to(&db, id, to(sign_in("0755501235", None))).await;
        assert_eq!(why(other), LineError::PasswordNeeded);
        let new = change_to(&db, id, to(sign_in("0755501235", Some("another")))).await;
        if has_key {
            new.unwrap();
            assert_eq!(db.lines_without_password().await.unwrap(), []);
        } else {
            assert_eq!(why(new), LineError::NoKey);
        }
    }
    remove(&db.with_vault(None), id, false).await.unwrap();
}

#[tokio::test]
async fn a_line_goes_with_its_main_number_and_with_others_only_if_somebody_says_so() {
    let (_dir, db) = with_two().await;
    let id = add_new(&db, first()).await.unwrap().id;
    let other = add_new(&db, another("Second", "07 5550 0002"))
        .await
        .unwrap()
        .id;
    let numbers: Vec<_> = (10..22)
        .map(|n| format!("('+617555012{n}', {id}, 'Number {n}', 'closed')"))
        .collect();
    let numbers = numbers.join(", ");
    let sql = format!("INSERT INTO numbers (number, line, name, goes_to) VALUES {numbers}");
    by_hand(&db, &sql).await;
    let refused = remove(&db, id, false).await;
    let Err(DbError::InUse(uses)) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!((uses.by.len(), uses.more), (10, 2));
    let first = Use {
        user: User::Number("+61755501210".into()),
        name: "Number 10".into(),
        why: Why::Line,
    };
    assert_eq!(uses.by[0], first);

    let changed = remove(&db, id, true).await.unwrap();
    let numbers = "+61755501210, +61755501211, +61755501212, +61755501213, +61755501214 and 7 more";
    assert_eq!(
        fields(&changed),
        [
            (What::Server, Some("sip.provider.example"), None),
            (What::MainNumber, Some("+61755501234"), None),
            (What::Numbers, Some(numbers), None),
        ]
    );
    let now = stored(&db).await;
    assert_eq!((now.lines.len(), now.lines[0].id), (1, other));
    assert_eq!(now.numbers.len(), 1);
    let gone = remove(&db, id, true).await;
    assert!(matches!(gone, Err(DbError::NotFound)), "{gone:?}");
}

#[tokio::test]
async fn the_order_names_each_line_once() {
    let (_dir, db) = with_two().await;
    let a = add_new(&db, first()).await.unwrap().id;
    let b = add_new(&db, another("Second", "07 5550 0002"))
        .await
        .unwrap()
        .id;
    let c = add_new(&db, another("Third", "07 5550 0003"))
        .await
        .unwrap()
        .id;
    for wrong in [
        vec![],
        vec![a, b],
        vec![a, b, b],
        vec![a, b, c, c],
        vec![a, b, TrunkId(7)],
    ] {
        let refused = make(&db, &Change::OrderLines(wrong)).await;
        assert_eq!(why(refused), LineError::Order);
    }
    let changed = make(&db, &Change::OrderLines(vec![c, a, b])).await.unwrap();
    let (from, to) = ("Reception, Second, Third", "Third, Reception, Second");
    assert_eq!(fields(&changed), [(What::Order, Some(from), Some(to))]);
    let order = async || {
        let lines = stored(&db).await.lines;
        lines.iter().map(|line| line.id).collect::<Vec<_>>()
    };
    assert_eq!(order().await, [c, a, b]);
    // One that comes later is the last one, also after one in the middle has gone.
    remove(&db, a, false).await.unwrap();
    let d = add_new(&db, another("Fourth", "07 5550 0004"))
        .await
        .unwrap()
        .id;
    assert_eq!(order().await, [c, b, d]);
    let told: Vec<_> = site(&db).await.trunks.iter().map(|it| it.id).collect();
    assert_eq!(told, [c, b, d]);
}

#[tokio::test]
async fn limits_change_once_there_are_some() {
    let (_dir, db) = with_two().await;
    let refused = make(&db, &Change::Limits(limits())).await;
    assert_eq!(why(refused), LineError::Limits);
    add_new(&db, first()).await.unwrap();
    let to = Limits {
        minutes_a_day: MOST,
        extension_minutes_a_day: 100,
        allowed: vec![NumberKind::Free],
    };
    let changed = make(&db, &Change::Limits(to.clone())).await.unwrap();
    assert_eq!(
        fields(&changed),
        [
            (What::SiteMinutesADay, Some("1000"), Some("5000")),
            (What::ExtensionMinutesADay, Some("200"), Some("100")),
            (What::Allowed, Some("landline, mobile"), Some("free")),
        ]
    );
    assert_eq!(stored(&db).await.limits, Some(to.clone()));
    for (field, wrong) in [
        (
            "minutes_a_day",
            Limits {
                minutes_a_day: MOST + 1,
                ..to.clone()
            },
        ),
        (
            "extension_minutes_a_day",
            Limits {
                extension_minutes_a_day: MOST + 1,
                ..to.clone()
            },
        ),
    ] {
        let expected = LineError::TooManyMinutes { field, most: MOST };
        assert_eq!(why(make(&db, &Change::Limits(wrong)).await), expected);
    }
}

/// The setting can be lower than when somebody has chosen the minutes.
#[tokio::test]
async fn minutes_above_the_setting_can_stay_and_go_down() {
    let (_dir, db) = with_two().await;
    let id = add_new(&db, first()).await.unwrap().id;
    let db = db.with_line_rules(LineRules {
        most_minutes_a_day: Some(100),
        ..rules()
    });
    let minutes = |minutes| LineChange {
        calls: Some(3),
        minutes_a_day: Some(minutes),
        ..LineChange::default()
    };
    change_to(&db, id, minutes(600)).await.unwrap();
    change_to(&db, id, minutes(300)).await.unwrap();
    let too_many = LineError::TooManyMinutes {
        field: "minutes_a_day",
        most: 100,
    };
    assert_eq!(why(change_to(&db, id, minutes(301)).await), too_many);
}

#[tokio::test]
async fn whoever_a_line_needs_cannot_go() {
    let (_dir, db) = with_two().await;
    let by = Caller::admin();
    let group = NewGroup {
        name: called("Sales"),
        number: None,
        members: vec![number("102")],
        seconds: RingSeconds::default(),
        then: None,
    };
    let group = db.create_group(&by, &group).await.unwrap();
    let id = add_new(&db, first()).await.unwrap().id;
    let to_group = NewLine {
        target: NumberGoesTo::Group(group),
        callback: None,
        ..another("Second", "07 5550 0002")
    };
    let second = add_new(&db, to_group).await.unwrap().id;
    let to_messages = NewLine {
        target: NumberGoesTo::Messages(number("101")),
        callback: None,
        ..another("Third", "07 5550 0003")
    };
    let third = add_new(&db, to_messages).await.unwrap().id;

    let used = |result: Result<(), DbError>| match result {
        Err(DbError::InUse(uses)) => {
            assert_eq!(uses.more, 0);
            uses.by
        }
        other => panic!("{other:?}"),
    };
    let one = |user, name: &str, why| Use {
        user,
        name: name.into(),
        why,
    };
    let of_number = |number: &str| one(User::Number(number.into()), number, Why::Target);
    let expected = [
        one(User::Line(id.0.into()), "Reception", Why::Callback),
        of_number("+61755500003"),
        of_number("+61755501234"),
    ];
    assert_eq!(
        used(db.delete_extension(&by, &number("101")).await),
        expected
    );
    let group_used = used(db.delete_group(&by, group).await);
    assert_eq!(group_used, [of_number("+61755500002")]);
    for line in [second, third, id] {
        remove(&db, line, false).await.unwrap();
    }
    db.delete_group(&by, group).await.unwrap();
    db.delete_extension(&by, &number("101")).await.unwrap();
}

#[tokio::test]
async fn a_name_changes_without_a_confirmation() {
    let (_dir, db) = with_two().await;
    let by = Caller::admin();
    let id = add_new(&db, first()).await.unwrap().id;
    add_new(&db, another("Second", "07 5550 0002"))
        .await
        .unwrap();
    let taken = db.rename_line(&by, id, &called("Second")).await;
    assert_eq!(why(taken), LineError::NameExists);
    let gone = db.rename_line(&by, TrunkId(7), &called("Third")).await;
    assert!(matches!(gone, Err(DbError::NotFound)), "{gone:?}");
    // Its own name is not taken.
    db.rename_line(&by, id, &called("Reception")).await.unwrap();
    db.rename_line(&by, id, &called("Front desk"))
        .await
        .unwrap();
    assert_eq!(stored(&db).await.lines[0].name.as_str(), "Front desk");
    let entry = sqlx::query("SELECT * FROM audit ORDER BY id DESC LIMIT 1");
    let entry = entry.fetch_one(&db.pool).await.unwrap();
    let text = |name| entry.get::<Option<String>, _>(name).unwrap_or_default();
    // As people knew it then. A stolen session can write many of these, so they are not kept with
    // what somebody has confirmed.
    assert_eq!(
        ["kind", "action", "line", "changes"].map(text),
        ["change", "rename_line", "Reception", ""]
    );
    assert_eq!(entry.get::<i64, _>("line_id"), i64::from(id.0));
}

/// Somebody has changed the file by hand, or it is damaged.
#[tokio::test]
async fn what_is_not_valid_never_goes_without_a_word() {
    let (_dir, db) = with_two().await;
    let id = add_new(&db, signs_in()).await.unwrap().id;
    let second = add_new(&db, another("Second", "07 5550 0002"))
        .await
        .unwrap()
        .id;
    let lost =
        |column: &str, value: &str| format!("UPDATE lines SET {column} = {value} WHERE id = {id}");
    for (column, wrong, right, what) in [
        ("server", "'a b'", "'sip.provider.example'", "server"),
        ("port", "70000", "NULL", "port"),
        (
            "networks",
            "'203.0.113.0/33'",
            "'203.0.113.0/24'",
            "list of networks",
        ),
        ("domain", "'a@b'", "NULL", "domain"),
        ("from_user", "'\"'", "NULL", "name in front of the @"),
        ("user", "'\"'", "'0755501234'", "name for signing in"),
        ("our_port", "-1", "5062", "port of this machine"),
        ("calls", "-1", "10", "number of calls"),
        ("minutes_a_day", "-1", "600", "minutes"),
    ] {
        by_hand(&db, &lost(column, wrong)).await;
        let stored = stored(&db).await;
        assert_eq!(stored.lines.len(), 1, "{column}");
        let told = &stored.unusable_lines;
        let expected = format!("Its {what} is not valid.");
        assert_eq!(
            (&*told[0].row, &*told[0].rule),
            ("line Reception", &*expected)
        );
        // Nothing is sent, because it could be the only way to emergency services.
        assert!(!describe_any(stored).unusable.is_empty(), "{column}");
        by_hand(&db, &lost(column, right)).await;
        site(&db).await;
    }

    // It can be removed all the same.
    by_hand(&db, &lost("server", "'a b'")).await;
    remove(&db, id, false).await.unwrap();
    site(&db).await;

    let numbers = format!(
        "INSERT INTO numbers (number, line, name, goes_to) VALUES \
         ('+61755500007', {second}, char(7), 'closed'), ('5550', {second}, NULL, 'closed')"
    );
    by_hand(&db, &numbers).await;
    by_hand(
        &db,
        "UPDATE limits SET minutes_a_day = -5, allowed = 'landline satellite'",
    )
    .await;
    let stored = stored(&db).await;
    let told: Vec<_> = stored
        .problems
        .iter()
        .map(|it| (&*it.row, &*it.rule))
        .collect();
    assert_eq!(
        told,
        [
            ("number +61755500007", "Has no name: that is not valid."),
            ("number 5550", "Left out: it is not valid."),
            (
                "limits",
                "Counts as 0: the minutes of a day for the site are not valid."
            ),
            ("limits", "Without a kind of number that is not known."),
        ]
    );
    assert_eq!(
        stored.limits,
        Some(Limits {
            minutes_a_day: 0,
            extension_minutes_a_day: 200,
            allowed: vec![NumberKind::Landline],
        })
    );
    assert_eq!(stored.numbers.len(), 2);
}

#[tokio::test]
async fn there_is_room_for_so_many() {
    let (_dir, db) = with_two().await;
    add_new(&db, first()).await.unwrap();
    for n in 1..TRUNKS {
        let line = another(&format!("Line {n}"), &format!("07 5550 {n:04}"));
        add_new(&db, line).await.unwrap();
    }
    assert_eq!(db.next_port().await.unwrap(), None);
    let one_more = another("One more", "07 5550 9999");
    assert_eq!(
        why(add_new(&db, one_more.clone()).await),
        LineError::LinesFull
    );
    let lines = stored(&db).await.lines;
    assert_eq!(lines.len(), TRUNKS);
    let last = lines.last().unwrap().id;
    assert_eq!(lines.last().unwrap().our_port, *TRUNK_PORTS.end());
    remove(&db, last, false).await.unwrap();
    let missing = i64::try_from(NUMBERS - (TRUNKS - 1)).unwrap();
    by_hand(
        &db,
        &format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {missing}) \
             INSERT INTO numbers (number, line, goes_to) \
             SELECT printf('+6175551%04d', i), {}, 'closed' FROM n",
            lines[0].id
        ),
    )
    .await;
    assert_eq!(why(add_new(&db, one_more).await), LineError::NumbersFull);
    assert_eq!(site(&db).await.numbers.len(), NUMBERS);
}

#[test]
fn every_word_leads_back_to_what_it_stands_for() {
    fn check<T: Word + PartialEq + std::fmt::Debug>(count: usize) {
        assert_eq!(T::ALL.len(), count);
        for it in T::ALL {
            assert_eq!(T::named(it.word()), Some(*it));
        }
        assert_eq!(T::named(""), None);
    }
    check::<ShownIn>(4);
    check::<NumberFormat>(4);
    check::<NumberKind>(4);
}

#[test]
fn a_mail_names_the_first_five() {
    let some = |many: u32| some_of((1..=many).map(|n| n.to_string()).collect());
    assert_eq!(some(1), "1");
    assert_eq!(some(5), "1, 2, 3, 4, 5");
    assert_eq!(some(7), "1, 2, 3, 4, 5 and 2 more");
}
