use std::slice;

use types::Repeatable;

use super::*;
use crate::{
    check,
    sample::{SMALL, largest, random, small},
};

/// Reads the small site after a change to its JSON.
fn read(change: impl FnOnce(&mut serde_json::Value)) -> Result<Site, String> {
    let mut json = serde_json::from_str(SMALL).unwrap();
    change(&mut json);
    let site = serde_json::from_str(&json.to_string());
    site.map_err(|error: serde_json::Error| error.to_string())
}

#[test]
fn times_of_day() {
    for (text, minutes) in [
        ("00:00", 0),
        ("08:30", 510),
        ("23:59", 1439),
        ("24:00", 1440),
    ] {
        let time = TimeOfDay::parse(text).unwrap();
        assert_eq!(time.minutes(), minutes);
        assert_eq!(time.to_string(), text);
        let json = serde_json::to_string(&time).unwrap();
        assert_eq!(json, format!("\"{text}\""));
        assert_eq!(serde_json::from_str::<TimeOfDay>(&json).unwrap(), time);
    }
    for bad in [
        "", ":", "8:30", "08.30", "0830", "08:60", "24:01", "25:00", "99:99", "+8:30", "08:3a",
        "08:300", " 08:30", "é8:30",
    ] {
        assert_eq!(TimeOfDay::parse(bad), None, "{bad}");
    }
}

#[test]
fn every_field_reads_back() {
    for site in [small(), largest()] {
        let json = serde_json::to_string(&site).unwrap();
        assert_eq!(serde_json::from_str::<Site>(&json).unwrap(), site);
    }
}

/// The server and the engine are from one release. If they are not, nothing is guessed: with a field
/// that one of them does not know, a call could go somewhere else.
#[test]
fn a_site_of_an_earlier_version_is_refused_with_the_reason() {
    const EARLIER: &str = r#"{
        "format": 1, "database": "5f0c6d1e2b3a49788796a5b4c3d2e1f0", "revision": 7,
        "zone": "Australia/Brisbane", "extensions": [], "trunks": [], "emergency": []
    }"#;
    let error = serde_json::from_str::<Site>(EARLIER).unwrap_err();
    let why = error.to_string();
    assert!(why.starts_with("missing field `offices`"), "{why}");

    // What the engine can have kept from the time when an extension was only a number.
    for (place, earlier, expected) in [
        (
            "/extensions/0",
            r#"{ "number": "101", "name": "Reception", "devices": [], "mailbox": 1,
                "shows": null, "minutes_a_day": null }"#,
            "unknown field `mailbox`",
        ),
        (
            "/extensions/0/devices/0",
            r#"{ "id": "d3f9c2a81b7e4d605", "kind": "Desk", "can_wake": false,
                "digest": "4448482b460c0d39e4aeb9cf9c69898a", "connection_key": null,
                "may_listen": true }"#,
            "unknown field `may_listen`",
        ),
        (
            "/numbers/0/target",
            r#"{ "Extension": "101" }"#,
            "This is not an ID",
        ),
        ("/groups/0/members/0", "\"101\"", "This is not an ID"),
        ("/emergency/0/callback", "\"101\"", "This is not an ID"),
    ] {
        let earlier: serde_json::Value = serde_json::from_str(earlier).unwrap();
        let why = read(|site| *site.pointer_mut(place).unwrap() = earlier).unwrap_err();
        assert!(why.starts_with(expected), "{place}: {why}");
    }
}

#[test]
fn a_field_that_is_missing_or_unknown_is_named() {
    let unknown = [
        "",
        "/offices/0",
        "/extensions/0",
        "/extensions/0/devices/0",
        "/extensions/1/then/Outside",
        "/trunks/0",
        "/trunks/0/sign_in",
        "/numbers/0",
        "/numbers/0/target/ByHours",
        "/emergency/0",
        "/spending",
        "/groups/0",
        "/schedules/0",
        "/schedules/0/week/0",
        "/schedules/0/week/0/hours",
        "/schedules/0/special/0",
    ];
    for place in unknown {
        let why = read(|site| site.pointer_mut(place).unwrap()["colour"] = "red".into());
        let why = why.unwrap_err();
        assert!(why.starts_with("unknown field `colour`"), "{place}: {why}");
    }
    for (place, field) in [
        ("", "origins"),
        ("/offices/0", "area_code"),
        ("/extensions/0", "id"),
        ("/extensions/0", "seconds"),
        ("/extensions/0", "away"),
        ("/trunks/0", "main_number"),
        ("/trunks/0", "our_port"),
        ("/trunks/0/sign_in", "password"),
        ("/numbers/0", "target"),
        ("/spending", "overseas"),
        ("/groups/0", "seconds"),
    ] {
        let remove = |site: &mut serde_json::Value| {
            let row = site.pointer_mut(place).unwrap().as_object_mut().unwrap();
            row.remove(field).unwrap();
        };
        let why = read(remove).unwrap_err();
        let expected = format!("missing field `{field}`");
        assert!(why.starts_with(&expected), "{place}: {why}");
    }
}

#[test]
fn values_that_make_no_sense() {
    for (place, value) in [
        ("/numbers/0/target", serde_json::json!({ "Dial": "000" })),
        (
            "/numbers/0/target",
            serde_json::json!({ "Extension": "000" }),
        ),
        (
            "/numbers/0/target",
            serde_json::json!({ "Outside": { "number": "000", "seconds": 20, "then": null } }),
        ),
        ("/extensions/0/id", "101".into()),
        ("/extensions/0/seconds", 256.into()),
        ("/extensions/0/away", "no".into()),
        ("/numbers/0/number", "0733334444".into()),
        ("/numbers/0/if_unreachable", "000".into()),
        ("/extensions/0/shows", "000".into()),
        ("/allowed/0", "Satellite".into()),
        ("/spending/overseas/0", "nz".into()),
        ("/spending/minutes_a_day", (-1).into()),
        ("/schedules/0/week/0/day", "Someday".into()),
        ("/schedules/0/week/0/hours/from", "8 am".into()),
        ("/schedules/0/special/0/date", "2026-02-30".into()),
        ("/origins/0", "http://office.example.com".into()),
        ("/trunks/0/shown_in", "Everywhere".into()),
        ("/trunks/0/our_port", 70_000.into()),
        ("/trunks/0/sign_in/password", serde_json::Value::Null),
        ("/trunks/0/sign_in/password", "example".into()),
        (
            "/trunks/0/sign_in/password",
            serde_json::json!({ "Kept": "example" }),
        ),
        (
            "/trunks/0/sign_in/password",
            serde_json::json!({ "This": "" }),
        ),
    ] {
        let found = read(|site| *site.pointer_mut(place).unwrap() = value.clone());
        assert!(found.is_err(), "{place} {value}");
    }
}

/// `check` allows far less, but a site has to be read first.
#[test]
fn a_very_deep_target_does_not_use_up_the_stack() {
    let deep = |steps: usize| {
        let end = r#"{"Say":"Closed"}"#;
        let step = format!(r#"{{"ByHours":{{"schedule":1,"closed":{end},"open":"#);
        let json = step.repeat(steps) + end + &"}}".repeat(steps);
        serde_json::from_str::<Target>(&json)
    };
    assert!(deep(50).is_ok());
    assert!(deep(10_000).is_err());
}

/// The server can have lost its key, and then says of each password that the engine has it.
fn without_passwords(site: &Site) -> Site {
    let mut site = site.clone();
    for sign_in in site.trunks.iter_mut().filter_map(|it| it.sign_in.as_mut()) {
        sign_in.password = TrunkPassword::Kept;
    }
    site
}

#[test]
fn how_a_password_of_a_trunk_looks() {
    let password = |site: &Site| {
        let sign_in = site.trunks[0].sign_in.as_ref().unwrap();
        serde_json::to_string(&sign_in.password).unwrap()
    };
    let (site, without) = (small(), without_passwords(&small()));
    assert_eq!(password(&site), r#"{"This":"example"}"#);
    assert_eq!(password(&without), r#""Kept""#);
    let json = serde_json::to_string(&without).unwrap();
    assert_eq!(serde_json::from_str::<Site>(&json).unwrap(), without);
    assert!(without.trunks[0].lacks_password() && !site.trunks[0].lacks_password());
    let printed = format!("{:?}", site.trunks[0].sign_in);
    assert!(!printed.contains("example"), "{printed}");
}

fn sign_in(site: &mut Site, n: usize) -> &mut TrunkSignIn {
    site.trunks[n].sign_in.as_mut().unwrap()
}

#[test]
fn the_engine_puts_in_the_passwords_that_it_has() {
    let password = |text: &str| TrunkPassword::This(Secret::parse(text).unwrap());
    let mut own = small();
    let mut second = own.trunks[0].clone();
    (second.id, second.our_port) = (TrunkId(2), 5063);
    own.trunks.push(second);
    sign_in(&mut own, 1).password = password("the second one");

    let mut new = without_passwords(&own);
    new.keep_passwords(&own);
    assert_eq!(new, own);
    // Whatever else is new. It goes by the ID, and not by the order.
    let mut changed = without_passwords(&own);
    changed.trunks.reverse();
    changed.extensions.clear();
    changed.database = DatabaseId::generate(&mut Repeatable::new(5));
    for trunk in &mut changed.trunks {
        (trunk.port, trunk.domain) = (Some(5070), Some("other.example".into()));
        trunk.sign_in.as_mut().unwrap().register = false;
    }
    changed.keep_passwords(&own);
    assert_eq!(
        sign_in(&mut changed, 0).password,
        password("the second one")
    );
    assert_eq!(sign_in(&mut changed, 1).password, password("example"));
    // One that the server knows counts.
    let mut new = own.clone();
    sign_in(&mut new, 0).password = password("a new one");
    let expected = new.clone();
    new.keep_passwords(&own);
    assert_eq!(new, expected);
    // Nobody gets one without asking for it.
    let mut new = own.clone();
    new.trunks[0].sign_in = None;
    new.keep_passwords(&own);
    assert_eq!(new.trunks[0].sign_in, None);
}

/// Whoever changes a trunk must not be sent the password of somebody else.
#[test]
fn a_password_goes_only_to_whom_it_went_before() {
    let own = small();
    for change in [
        (|it| it.id = TrunkId(2)) as fn(&mut Trunk),
        |it| it.server = "203.0.113.11".into(),
        |it| it.sign_in.as_mut().unwrap().user = "0733334445".into(),
    ] {
        let mut new = without_passwords(&own);
        change(&mut new.trunks[0]);
        let expected = new.clone();
        new.keep_passwords(&own);
        assert_eq!(new, expected);
        assert!(new.trunks[0].lacks_password());
    }
    // There is none to put in.
    for own in [without_passwords(&own), Site::empty(own.database)] {
        let mut new = without_passwords(&small());
        new.keep_passwords(&own);
        assert_eq!(new, without_passwords(&small()));
    }
    let mut own = own;
    own.trunks[0].sign_in = None;
    let mut new = without_passwords(&small());
    new.keep_passwords(&own);
    assert!(new.trunks[0].lacks_password());
}

/// The server says so before it saves such a change, and the engine ends the calls. Both ask here.
#[test]
fn a_trunk_with_another_provider_loses_its_calls() {
    let with = |networks: &[&str]| Trunk {
        server: "sip.example".into(),
        port: Some(5060),
        networks: networks.iter().map(|net| net.parse().unwrap()).collect(),
        ..small().trunks[0].clone()
    };
    let old = with(&["198.51.100.0/24", "203.0.113.0/26", "203.0.113.128/25"]);
    assert!(!old.loses_its_calls(&old));
    let ends: [fn(&mut Trunk); 5] = [
        |it| it.server = "sip.other.example".into(),
        |it| it.port = Some(5099),
        |it| it.port = None,
        |it| it.inside = !it.inside,
        |it| it.our_port += 1,
    ];
    let goes_on: [fn(&mut Trunk); 11] = [
        // The same machine.
        |it| it.server = "SIP.Example".into(),
        |it| it.name = DisplayName::parse("Another name").unwrap(),
        |it| it.office = OfficeId(99),
        |it| it.sign_in = None,
        |it| it.domain = Some("other.example".into()),
        |it| it.from_user = Some("other".into()),
        |it| it.shown_in = ShownIn::Nowhere,
        |it| it.main_number = FullNumber::parse("+61733339999").unwrap(),
        |it| it.sends = NumberFormat::International,
        |it| it.calls += 1,
        |it| it.minutes_a_day += 1,
    ];
    let ends = ends.map(|change| (change, true));
    for (change, ends) in ends.into_iter().chain(goes_on.map(|it| (it, false))) {
        let mut new = old.clone();
        change(&mut new);
        assert_ne!(new, old);
        assert_eq!(old.loses_its_calls(&new), ends, "{new:?}");
    }
    let networks: [(&[&str], bool); 9] = [
        (
            &["203.0.113.128/25", "203.0.113.0/26", "198.51.100.0/24"],
            false,
        ),
        // One more.
        (
            &[
                "198.51.100.0/24",
                "203.0.113.0/26",
                "203.0.113.128/25",
                "192.0.2.0/24",
            ],
            false,
        ),
        // One that has two of the old ones in it.
        (&["198.51.100.0/24", "203.0.113.0/24"], false),
        // The same ones in other words.
        (
            &["198.51.100.7/24", "203.0.113.1/26", "203.0.113.129/25"],
            false,
        ),
        (&["203.0.113.0/26", "203.0.113.128/25"], true),
        // Narrower, and in two halves.
        (
            &["198.51.100.0/24", "203.0.113.0/26", "203.0.113.128/26"],
            true,
        ),
        (
            &["198.51.100.0/25", "198.51.100.128/25", "203.0.113.0/24"],
            true,
        ),
        (&["192.0.2.0/24"], true),
        (&[], true),
    ];
    for (networks, ends) in networks {
        assert_eq!(old.loses_its_calls(&with(networks)), ends, "{networks:?}");
    }
    // The new ones are looked at one by one, so both halves together are not the old one.
    let (whole, halves) = (
        with(&["10.0.0.0/23"]),
        with(&["10.0.0.0/24", "10.0.1.0/24"]),
    );
    assert!(whole.loses_its_calls(&halves));
    assert!(!halves.loses_its_calls(&whole));
}

fn phone(device: &DeviceId, address: Where) -> PhoneStatus {
    PhoneStatus {
        device: device.clone(),
        address,
        also_at: None,
        since: types::Timestamp::UNIX_EPOCH,
        model: None,
        replies: None,
    }
}

/// A call to emergency services would tell them the address of another office.
#[test]
fn a_phone_whose_office_nobody_knows() {
    let mut site = small();
    let direct = |address: &str| Where::Direct(address.parse().unwrap());
    let (inside, elsewhere) = (direct("192.168.1.20"), direct("10.7.0.20"));
    // Anybody on the internet can be behind an address that looks like one of the office.
    let looks_inside = Where::Front(inside.ip());
    assert_eq!(site.office_at(inside), Some(site.offices[0].id));
    assert_eq!(site.office_at(elsewhere), None);
    assert_eq!(site.office_at(looks_inside), None);
    let desk = site.extensions[0].devices[0].id.clone();
    let app = site.extensions[1].devices[0].id.clone();
    let unsaid = |site: &Site, address: Where| {
        let phones = [phone(&desk, address), phone(&app, address)];
        let phones = site.without_office(&phones).into_iter().cloned();
        phones.collect::<Vec<DeviceId>>()
    };
    let nobody: Vec<DeviceId> = Vec::new();
    // There is only one.
    site.extensions[0].devices[0].office = None;
    assert_eq!(unsaid(&site, elsewhere), nobody);
    let second = Office {
        id: OfficeId(2),
        networks: vec!["10.2.0.0/16".parse().unwrap()],
        ..site.offices[0].clone()
    };
    site.offices.push(second);
    assert_eq!(check(&site), Ok(()));
    // An app is carried around, so nobody expects to know it.
    assert_eq!(unsaid(&site, elsewhere), slice::from_ref(&desk));
    assert_eq!(unsaid(&site, inside), nobody);
    assert_eq!(unsaid(&site, direct("10.2.0.9")), nobody);
    assert_eq!(unsaid(&site, looks_inside), slice::from_ref(&desk));
    site.extensions[0].devices[0].office = Some(OfficeId(2));
    for address in [elsewhere, looks_inside] {
        assert_eq!(unsaid(&site, address), nobody);
    }
}

#[test]
fn the_random_sites_are_not_all_alike() {
    let sites: Vec<Site> = (0..500).map(random).collect();
    let has = |what: fn(&Site) -> bool| sites.iter().filter(|site| what(site)).count();
    for what in [
        (|site| site.offices.len() > 1) as fn(&Site) -> bool,
        |site| site.emergency.len() > 1,
        |site| site.emergency.is_empty() && !site.trunks.is_empty(),
        |site| site.trunks.is_empty(),
        |site| site.groups.iter().any(|group| group.then.is_some()),
        |site| {
            let mut numbers = site.numbers.iter();
            numbers.any(|it| matches!(it.target, Target::ByHours { .. }))
        },
        |site| site.numbers.iter().any(|it| it.if_unreachable.is_some()),
        |site| site.extensions.iter().any(|it| it.away),
        |site| {
            let mut then = site.extensions.iter().map(|it| &it.then);
            then.any(|then| matches!(then, Some(Target::Outside { .. })))
        },
        |site| {
            let mut devices = site.extensions.iter().flat_map(|it| &it.devices);
            devices.any(|it| it.office.is_some())
        },
        |site| site.offices.len() > 1 && site.offices.iter().any(|it| it.networks.is_empty()),
    ] {
        assert!(has(what) > 20);
    }
}
