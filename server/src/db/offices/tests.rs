use std::time::{Duration, UNIX_EPOCH};

use tempfile::TempDir;

use super::*;
use crate::{
    db::{
        Change, Emergency, EngineSays, LineChange, NewLine, PhonesAt,
        lines::tests::{
            add_new, another, called, fields, first, make, make_at, number, stored, why, with_two,
        },
    },
    site::describe_any,
};

const HOME: OfficeId = OfficeId(1);

fn code(code: &str) -> AreaCode {
    AreaCode::parse(code).unwrap()
}

fn nets(networks: &[&str]) -> Vec<Net> {
    networks.iter().map(|net| net.parse().unwrap()).collect()
}

fn new(name: &str, networks: &[&str]) -> Change {
    Change::AddOffice(NewOffice {
        name: called(name),
        area_code: code("03"),
        networks: nets(networks),
    })
}

fn has(office: OfficeId, networks: &[&str]) -> Change {
    Change::ChangeOffice {
        office,
        to: OfficeChange {
            area_code: None,
            networks: Some(nets(networks)),
        },
    }
}

fn dials_with(office: OfficeId, area_code: Option<&str>) -> Change {
    Change::ChangeOffice {
        office,
        to: OfficeChange {
            area_code: Some(area_code.map(code)),
            networks: None,
        },
    }
}

/// An office in Brisbane, where the extensions 101 and 102 have a desk phone each.
async fn in_brisbane() -> (TempDir, Db) {
    let (dir, db) = with_two().await;
    make(&db, &dials_with(HOME, Some("07"))).await.unwrap();
    (dir, db)
}

async fn add(db: &Db, name: &str, networks: &[&str]) -> OfficeId {
    let changed = make(db, &new(name, networks)).await.unwrap();
    match changed.made {
        Some(Made::Office(id)) => id,
        other => panic!("{other:?}"),
    }
}

fn wrong(result: Result<Changed, DbError>) -> OfficeError {
    match result {
        Err(DbError::Office(error)) => error,
        other => panic!("{other:?}"),
    }
}

/// The usernames of the desk phones of 101 and 102.
async fn phones(db: &Db) -> Vec<DeviceId> {
    let extensions = stored(db).await.extensions.into_iter();
    let phones = extensions.flat_map(|it| it.devices);
    phones.map(|phone| phone.username).collect()
}

fn place(phones: &[DeviceId], office: Option<OfficeId>) -> Change {
    Change::PlaceDeskPhones {
        phones: phones.to_vec(),
        office,
    }
}

/// How many phones show a number of another office after this.
fn moved(changed: &Changed) -> Vec<(&str, usize)> {
    let emergency = changed.emergency.iter();
    let phones = emergency.flat_map(|Emergency { phones, .. }| phones);
    phones
        .map(|(_, name, many)| (name.as_str(), *many))
        .collect()
}

#[tokio::test]
async fn an_office_comes_and_goes() {
    let (_dir, db) = with_two().await;
    let first = OfficeError::NoAreaCodeIn(HOME, "Office".into());
    assert_eq!(wrong(make(&db, &new("North", &[])).await), first);
    make(&db, &dials_with(HOME, Some("07"))).await.unwrap();

    let changed = make(&db, &new("North", &["192.168.7.0/24", "10.0.0.5"])).await;
    let changed = changed.unwrap();
    let north = OfficeId(1_800_000_000);
    assert_eq!(changed.action, Action::AddOffice);
    assert_eq!(changed.made, Some(Made::Office(north)));
    assert_eq!(changed.office, Some((north, "North".into())));
    assert_eq!(
        fields(&changed),
        [
            (What::AreaCode, None, Some("03")),
            (
                What::PhoneNetworks,
                None,
                Some("192.168.7.0/24, 10.0.0.5/32")
            ),
        ]
    );
    let told = describe_any(stored(&db).await);
    assert_eq!((told.left_out, told.unusable), (vec![], vec![]));
    let office = &told.site.offices[1];
    assert_eq!((office.id, office.name.as_str()), (north, "North"));
    assert_eq!(&*office.area_code, "03");
    assert_eq!(office.networks, nets(&["192.168.7.0/24", "10.0.0.5"]));

    let taken = make(&db, &new("North", &[])).await;
    assert!(matches!(taken, Err(DbError::Taken(Taken::OfficeName))));
    let changed = make(&db, &Change::RemoveOffice(north)).await.unwrap();
    assert_eq!(changed.office, Some((north, "North".into())));
    assert!(changed.is_anything());
    let gone = make(&db, &Change::RemoveOffice(north)).await;
    assert!(matches!(gone, Err(DbError::NotFound)), "{gone:?}");
    let last = make(&db, &Change::RemoveOffice(HOME)).await;
    assert_eq!(wrong(last), OfficeError::Last);
    assert_eq!(stored(&db).await.offices.len(), 1);
}

#[tokio::test]
async fn no_id_of_an_office_comes_twice() {
    let (_dir, db) = in_brisbane().await;
    let add_at = async |name, seconds: u64| {
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds);
        let changed = make_at(&db, &new(name, &[]), now).await.unwrap();
        changed.office.unwrap().0
    };
    let id = |after: u32| OfficeId(1_800_000_000 + after);
    assert_eq!(add_at("North", 0).await, id(0));
    // Two in the same second.
    assert_eq!(add_at("South", 0).await, id(1));
    make(&db, &Change::RemoveOffice(id(1))).await.unwrap();
    assert_eq!(add_at("South", 0).await, id(2));
    // The clock is wrong and goes back.
    assert_eq!(add_at("West", 90).await, id(90));
    assert_eq!(add_at("East", 5).await, id(91));
}

#[tokio::test]
async fn a_site_has_ten_offices_at_most() {
    let (_dir, db) = in_brisbane().await;
    for n in 2..=OFFICES {
        add(&db, &format!("Office {n}"), &[]).await;
    }
    let one_more = make(&db, &new("Too many", &[])).await;
    assert_eq!(wrong(one_more), OfficeError::Full);
    let told = describe_any(stored(&db).await);
    assert_eq!((told.site.offices.len(), told.unusable), (OFFICES, vec![]));
}

#[tokio::test]
async fn each_of_several_offices_has_an_area_code() {
    let (_dir, db) = in_brisbane().await;
    // The only one can do without as long as it has no line.
    make(&db, &dials_with(HOME, None)).await.unwrap();
    make(&db, &dials_with(HOME, Some("07"))).await.unwrap();
    let north = add(&db, "North", &[]).await;
    for office in [HOME, north] {
        let without = make(&db, &dials_with(office, None)).await;
        assert_eq!(why(without), LineError::NoAreaCode);
    }
    let changed = make(&db, &dials_with(north, Some("08"))).await.unwrap();
    assert_eq!(fields(&changed), [(What::AreaCode, Some("03"), Some("08"))]);
}

#[tokio::test]
async fn a_network_belongs_to_one_office_and_is_not_on_the_internet() {
    let (_dir, db) = in_brisbane().await;
    let changed = make(&db, &has(HOME, &["192.168.1.0/24", "100.64.0.0/10"])).await;
    assert_eq!(fields(&changed.unwrap()).len(), 1);
    let taken = |at| {
        let place = Place::at("networks", at);
        OfficeError::NetworkTaken(place, HOME, "Office".into())
    };
    let nobody = |at| OfficeError::Nobody(Place::at("networks", at));
    let public = |at| OfficeError::OnTheInternet(Place::at("networks", at));
    for (networks, why) in [
        (&["192.168.1.7"][..], taken(0)),
        (&["192.168.2.0/24", "192.168.0.0/16"], taken(1)),
        (&["127.0.0.1"], nobody(0)),
        (&["10.0.0.0/8", "0.0.0.0/0"], nobody(1)),
        (&["169.254.0.0/16"], nobody(0)),
        // The address that an office has on the internet.
        (&["203.0.113.7"], public(0)),
        (&["10.1.0.0/16", "8.8.8.0/24"], public(1)),
        // Only half of it is private.
        (&["172.16.0.0/11"], public(0)),
    ] {
        let refused = make(&db, &new("North", networks)).await;
        assert_eq!(wrong(refused), why, "{networks:?}");
    }
    let north = add(&db, "North", &["192.168.2.0/24"]).await;
    // Its own do not count, also if it gets a larger one around them.
    make(&db, &has(HOME, &["192.168.0.0/23"])).await.unwrap();
    let refused = make(&db, &has(north, &["192.168.0.0/16"])).await;
    assert_eq!(wrong(refused), taken(0));
    // Nothing has changed with those that were refused.
    let offices = stored(&db).await.offices;
    assert_eq!(offices[0].networks, nets(&["192.168.0.0/23"]));
    assert_eq!(offices[1].networks, nets(&["192.168.2.0/24"]));
}

/// The record names five of them.
#[tokio::test]
async fn no_network_changes_unseen() {
    let (_dir, db) = in_brisbane().await;
    let many = |last: &str| {
        let mut all: Vec<_> = (1..=6).map(|n| format!("10.0.{n}.0/24")).collect();
        all.push(last.to_owned());
        all
    };
    let has = |networks: &[String]| {
        let networks: Vec<_> = networks.iter().map(String::as_str).collect();
        has(HOME, &networks)
    };
    make(&db, &has(&many("10.0.7.0/24"))).await.unwrap();
    let changed = make(&db, &has(&many("10.0.8.0/24"))).await.unwrap();
    let four = "10.0.1.0/24, 10.0.2.0/24, 10.0.3.0/24, 10.0.4.0/24 and 2 more";
    let (from, to) = (
        format!("10.0.7.0/24, {four}"),
        format!("10.0.8.0/24, {four}"),
    );
    assert_eq!(
        fields(&changed),
        [(What::PhoneNetworks, Some(&*from), Some(&*to))]
    );
    let same = make(&db, &has(&many("10.0.8.0/24"))).await.unwrap();
    assert!(!same.is_anything());
    let none = make(&db, &has(&[])).await.unwrap();
    assert_eq!(fields(&none)[0].2, None);
}

#[tokio::test]
async fn desk_phones_say_in_which_office_they_stand() {
    let (_dir, db) = in_brisbane().await;
    let north = add(&db, "North", &[]).await;
    let phones = phones(&db).await;
    let offices = async || {
        let extensions = stored(&db).await.extensions.into_iter();
        let devices = extensions.flat_map(|it| it.devices);
        devices.map(|it| it.office).collect::<Vec<_>>()
    };
    let (one, two) = (&phones[0], &phones[1]);
    let changed = make(&db, &place(&phones[..1], Some(north))).await.unwrap();
    let who = format!("101 ({one})");
    assert_eq!(
        fields(&changed),
        [
            (What::DeskPhones, None, Some(&*who)),
            (What::OfficeOfPhones, None, Some("North")),
        ]
    );
    assert_eq!(changed.office, Some((north, "North".into())));
    assert_eq!(offices().await, [Some(north), None]);
    let told = describe_any(stored(&db).await).site;
    assert_eq!(told.extensions[0].devices[0].office, Some(north));

    // Only those that move are named, and where each has been.
    let changed = make(&db, &place(&phones, Some(HOME))).await.unwrap();
    let who = format!("101 ({one}), 102 ({two})");
    assert_eq!(
        fields(&changed),
        [
            (What::DeskPhones, None, Some(&*who)),
            (
                What::OfficeOfPhones,
                Some("North, not known"),
                Some("Office")
            ),
        ]
    );
    let same = make(&db, &place(&phones, Some(HOME))).await.unwrap();
    assert!(!same.is_anything());
    let changed = make(&db, &place(&phones[1..], None)).await.unwrap();
    assert_eq!(changed.office, None);
    assert_eq!(
        fields(&changed)[1],
        (What::OfficeOfPhones, Some("Office"), None)
    );
    assert_eq!(offices().await, [Some(HOME), None]);

    let twice = [one.clone(), two.clone(), one.clone()];
    let twice = make(&db, &place(&twice, None)).await;
    assert_eq!(
        wrong(twice),
        OfficeError::PhoneTwice(Place::at("phones", 2))
    );
    let nobody = [two.clone(), crate::types::new_device_id()];
    let nobody = make(&db, &place(&nobody, Some(north))).await;
    let expected = OfficeError::NoSuchDeskPhone(Place::at("phones", 1));
    assert_eq!(wrong(nobody), expected);
    let nowhere = make(&db, &place(&phones, Some(OfficeId(9)))).await;
    assert_eq!(why(nowhere), LineError::NoSuchOffice);
    assert_eq!(offices().await, [Some(HOME), None]);
}

/// It is wherever its person is.
#[tokio::test]
async fn an_app_stands_in_no_office() {
    let (_dir, db) = in_brisbane().await;
    let phones = phones(&db).await;
    let app = "UPDATE devices SET kind = 'mobile', token_hash = 't', connection_key = 'k' \
               WHERE username = ?";
    sqlx::query(app)
        .bind(phones[0].as_str())
        .execute(&db.pool)
        .await
        .unwrap();
    let refused = make(&db, &place(&phones, Some(HOME))).await;
    let expected = OfficeError::NoSuchDeskPhone(Place::at("phones", 0));
    assert_eq!(wrong(refused), expected);
    // Nor can the database have one.
    let by_hand = "UPDATE devices SET office = 1 WHERE kind = 'mobile'";
    assert!(sqlx::query(by_hand).execute(&db.pool).await.is_err());
}

#[tokio::test]
async fn an_office_with_a_line_or_a_desk_phone_stays() {
    let (_dir, db) = in_brisbane().await;
    add_new(&db, first()).await.unwrap();
    let north = add(&db, "North", &[]).await;
    let sales = NewLine {
        office: north,
        ..another("Sales", "03 5550 0002")
    };
    let sales = add_new(&db, sales).await.unwrap().id;
    let phones = phones(&db).await;
    make(&db, &place(&phones, Some(north))).await.unwrap();
    let used = async || match make(&db, &Change::RemoveOffice(north)).await {
        Err(DbError::InUse(uses)) => uses.by,
        other => panic!("{other:?}"),
    };
    let phone = |number: &str, name: &str| Use {
        user: User::Extension(number.into()),
        name: name.into(),
        why: Why::DeskPhone,
    };
    let line = Use {
        user: User::Line(sales.0.into()),
        name: "Sales".into(),
        why: Why::Office,
    };
    let names: Vec<_> = stored(&db)
        .await
        .extensions
        .into_iter()
        .map(|it| it.name)
        .collect();
    let [one, two] =
        [("101", &names[0]), ("102", &names[1])].map(|(n, name)| phone(n, name.as_str()));
    assert_eq!(used().await, [line, one, two]);
    let to = LineChange {
        office: Some(HOME),
        ..LineChange::default()
    };
    let to = Change::ChangeLine {
        line: sales,
        to: Box::new(to),
        without_emergency: true,
    };
    make(&db, &to).await.unwrap();
    make(&db, &place(&phones, None)).await.unwrap();
    make(&db, &Change::RemoveOffice(north)).await.unwrap();
}

/// It decides to which address they send an ambulance.
#[tokio::test]
async fn a_change_says_for_how_many_phones_emergency_services_see_another_office() {
    let (_dir, db) = in_brisbane().await;
    let ids = phones(&db).await;
    let reception = ids[0].to_string();
    // The first one calls from the network of the other office. The second is known by its name.
    let known = PhonesAt::from([(reception, "192.168.7.20".parse().unwrap())]);
    let db = db.with_engine(move || EngineSays {
        phones_at: known.clone(),
        ..EngineSays::default()
    });
    let north = add(&db, "North", &[]).await;
    // Without a line, emergency services see nothing at all.
    let changed = make(&db, &place(&ids, Some(north))).await.unwrap();
    assert_eq!(changed.emergency, None);
    make(&db, &place(&ids, None)).await.unwrap();

    // Both count to the first office, because nobody has said anything else.
    add_new(&db, first()).await.unwrap();
    let changed = make(&db, &has(north, &["192.168.7.0/24"])).await.unwrap();
    // The other one has no line of its own yet, so they see the same number as before.
    assert_eq!(changed.emergency, None);
    let sales = NewLine {
        office: north,
        callback: Some(number("102")),
        ..another("Sales", "03 5550 0002")
    };
    let changed = make(&db, &Change::AddLine(Box::new(sales))).await.unwrap();
    assert_eq!(moved(&changed), [("North", 1)]);

    // The network counts more than what the phone says.
    let changed = make(&db, &place(&ids, Some(HOME))).await.unwrap();
    assert_eq!(changed.emergency, None);
    let changed = make(&db, &place(&ids, Some(north))).await.unwrap();
    assert_eq!(moved(&changed), [("North", 1)]);
    let changed = make(&db, &has(north, &[])).await.unwrap();
    assert_eq!(moved(&changed), []);
    let changed = make(&db, &place(&ids[..1], None)).await.unwrap();
    assert_eq!(moved(&changed), [("Office", 1)]);
    let changed = make(&db, &has(north, &["192.168.7.0/24"])).await.unwrap();
    assert_eq!(moved(&changed), [("North", 1)]);
}

/// A phone without a word about its office counts to that of the number that it shows.
#[tokio::test]
async fn the_number_that_an_extension_shows_says_its_office() {
    let (_dir, db) = in_brisbane().await;
    add_new(&db, first()).await.unwrap();
    let north = add(&db, "North", &[]).await;
    let sales = NewLine {
        office: north,
        ..another("Sales", "03 5550 0002")
    };
    add_new(&db, sales).await.unwrap();
    let shows = |shows: Option<&str>| Change::Outside {
        extension: number("101"),
        to: crate::db::Outside {
            shows: shows.map(|it| ::types::FullNumber::parse(it).unwrap()),
            minutes_a_day: None,
        },
    };
    let changed = make(&db, &shows(Some("+61355500002"))).await.unwrap();
    assert_eq!(moved(&changed), [("North", 1)]);
    let changed = make(&db, &shows(None)).await.unwrap();
    assert_eq!(moved(&changed), [("Office", 1)]);
}

#[tokio::test]
async fn an_office_that_is_not_valid_stops_the_site_and_can_go() {
    let (_dir, db) = in_brisbane().await;
    let north = add(&db, "North", &[]).await;
    let break_it = "UPDATE offices SET networks = '10.0.0.0/24 nonsense' WHERE name = 'North'";
    sqlx::query(break_it).execute(&db.pool).await.unwrap();
    let told = describe_any(stored(&db).await);
    let row = format!("office {north}");
    let expected = [Broken {
        row: row.into(),
        rule: "Its list of networks is not valid.".into(),
    }];
    assert_eq!(told.unusable, expected);
    let changed = make(&db, &Change::RemoveOffice(north)).await.unwrap();
    assert_eq!(changed.office, Some((north, "North".into())));
    assert_eq!(describe_any(stored(&db).await).unusable, []);
}
