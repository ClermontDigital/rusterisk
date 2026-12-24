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
}

#[test]
fn a_field_that_is_missing_or_unknown_is_named() {
    let unknown = [
        "",
        "/offices/0",
        "/extensions/0",
        "/extensions/0/devices/0",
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
        ("/trunks/0", "main_number"),
        ("/trunks/0", "our_port"),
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

/// 000 works from it alone, whatever the site was.
#[test]
fn what_is_kept_for_emergency_calls_follows_the_rules() {
    let sites = (0..500).map(random).chain([small(), largest()]);
    for site in sites {
        let kept = site.for_emergency();
        assert_eq!(check(&kept), Ok(()), "{site:?}");
        assert_eq!(kept.emergency, site.emergency);
        assert_eq!(kept.offices, site.offices);
        // All that a trunk needs, with its password. Also those without a route, because a wrong
        // address is better than no call.
        assert_eq!(kept.trunks, site.trunks);
        for trunk in &kept.trunks {
            // A call back goes to whoever is rung, or else to the mobile that the number names.
            let number = |site: &Site| {
                let mut numbers = site.numbers.iter();
                numbers.find(|it| it.number == trunk.main_number).cloned()
            };
            // Never to a sentence, because that is an end.
            let kept_number = number(&kept).unwrap();
            let Target::Extension(rung) = &kept_number.target else {
                panic!("{kept_number:?}");
            };
            let mut routes = site.emergency.iter();
            if let Some(route) = routes.find(|route| route.trunk == trunk.id) {
                assert_eq!(*rung, route.callback);
            }
            assert!(kept.extensions.iter().any(|it| it.number == *rung));
            let before = number(&site).unwrap();
            assert_eq!(kept_number.if_unreachable, before.if_unreachable);
            assert_eq!(kept_number.trunk, trunk.id);
        }
        // Nothing else, and above all no password of a phone.
        assert_eq!(kept.numbers.len(), kept.trunks.len());
        assert!(kept.extensions.len() <= kept.emergency.len().max(1));
        assert!(kept.extensions.iter().all(|it| it.devices.is_empty()));
        assert!(kept.groups.is_empty() && kept.schedules.is_empty() && kept.origins.is_empty());
        // The server hears that its own site is not in use.
        assert_eq!((kept.revision, kept.database), (0, site.database));
        // Once more changes nothing.
        assert_eq!(kept.for_emergency(), kept);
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
    ] {
        assert!(has(what) > 20);
    }
}
