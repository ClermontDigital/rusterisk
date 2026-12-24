use types::Repeatable;

use super::*;
use crate::{
    check,
    sample::{extension_id, largest, random, small},
};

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
            assert!(kept.extensions.iter().any(|it| it.id == *rung));
            let before = number(&site).unwrap();
            assert_eq!(kept_number.if_unreachable, before.if_unreachable);
            assert_eq!(kept_number.trunk, trunk.id);
        }
        // Nothing else to the outside, whoever rings or is away.
        assert!(kept.allowed.is_empty());
        let spending = kept.spending.as_ref();
        assert!(spending.is_none_or(|it| it.overseas.is_empty()));
        for extension in &kept.extensions {
            assert_eq!((&extension.then, extension.away), (&None, false));
        }
        // Nothing else at all, and above all no password of a phone.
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

/// The newest desk phones, in the order of their IDs.
fn sorted(site: &Site) -> Vec<DeskPhone> {
    let mut phones = site.desk_phones();
    phones.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    phones
}

fn all_on_a_desk() -> Site {
    let mut site = largest();
    for device in site.extensions.iter_mut().flat_map(|it| &mut it.devices) {
        device.kind = DeviceKind::Desk;
        device.connection_key = None;
    }
    assert_eq!(check(&site), Ok(()));
    site
}

#[test]
fn a_phone_on_a_desk_with_all_that_it_needs() {
    let site = small();
    let phones = site.desk_phones();
    let [phone] = &phones[..] else {
        panic!("{phones:?}");
    };
    let reception = &site.extensions[0];
    let expected = DeskPhone {
        id: reception.devices[0].id.clone(),
        digest: reception.devices[0].digest.clone().unwrap(),
        extension: reception.id,
        number: reception.number.clone(),
        name: reception.name.clone(),
        office: Some(OfficeId(1)),
    };
    assert_eq!(*phone, expected);
    // The engine keeps them on the disk.
    let json = serde_json::to_string(phone).unwrap();
    assert_eq!(serde_json::from_str::<DeskPhone>(&json).unwrap(), expected);
    let newer = json.replacen('{', r#"{"colour":"red","#, 1);
    let why = serde_json::from_str::<DeskPhone>(&newer).unwrap_err();
    assert!(why.to_string().starts_with("unknown field"), "{why}");
}

/// They can call emergency services and be rung, and nothing else to the outside.
#[test]
fn the_small_site_with_its_desk_phones() {
    let sites = (0..500).map(random).chain([small(), all_on_a_desk()]);
    for site in sites {
        let phones = sorted(&site);
        let (kept, renumbered) = site.for_emergency().with_desk_phones(&phones);
        assert_eq!(check(&kept), Ok(()), "{site:?}");
        assert_eq!(sorted(&kept), phones);
        assert!(renumbered.is_empty(), "{renumbered:?}");
        // Who is rung when they call back is still the same.
        let small = site.for_emergency();
        assert_eq!(
            (&kept.numbers, &kept.emergency),
            (&small.numbers, &small.emergency)
        );
        assert!(kept.allowed.is_empty() && kept.groups.is_empty());
        for extension in &kept.extensions {
            assert_eq!((&extension.then, extension.away), (&None, false));
        }
        assert_eq!(kept.revision, 0);
    }
}

/// The list can be newer than the small site, and then what it says counts.
#[test]
fn phones_of_a_newer_site() {
    let old = small().for_emergency();
    let reception = small().extensions[0].clone();
    let [phone] = <[DeskPhone; 1]>::try_from(small().desk_phones()).unwrap();
    let newer = DeskPhone {
        number: ExtensionNumber::parse("205").unwrap(),
        name: DisplayName::parse("Front desk").unwrap(),
        // It was opened after the small site was kept.
        office: Some(OfficeId(2)),
        ..phone.clone()
    };
    let (site, renumbered) = old.clone().with_desk_phones(&[newer]);
    assert_eq!(check(&site), Ok(()));
    assert!(renumbered.is_empty(), "{renumbered:?}");
    let [extension] = &site.extensions[..] else {
        panic!("{site:?}");
    };
    assert_eq!(extension.id, reception.id);
    assert_eq!(extension.number.as_str(), "205");
    assert_eq!(extension.name.as_str(), "Front desk");
    assert_eq!(extension.devices[0].office, None);

    // Somebody else has the number by now. The one with a phone keeps it.
    let other = DeskPhone {
        extension: extension_id(9),
        ..phone.clone()
    };
    let (site, renumbered) = old.with_desk_phones(&[other]);
    assert_eq!(check(&site), Ok(()));
    let expected = Renumbered {
        extension: reception.id,
        name: reception.name,
        before: reception.number,
        now: ExtensionNumber::parse("999999").unwrap(),
    };
    assert_eq!(renumbered, [expected]);
    let numbers = site
        .extensions
        .iter()
        .map(|it| (it.id, it.number.as_str().to_owned(), it.devices.len()));
    let numbers: Vec<_> = numbers.collect();
    let expected = [
        (reception.id, "999999".to_owned(), 0),
        (extension_id(9), "101".to_owned(), 1),
    ];
    assert_eq!(numbers, expected);
}

/// Nobody checks the list, so the site has to follow the rules whatever is in it.
#[test]
fn a_list_that_makes_no_sense() {
    let mut random = Repeatable::new(5);
    let [phone] = <[DeskPhone; 1]>::try_from(small().desk_phones()).unwrap();
    let mut another = |extension: usize, number: usize| DeskPhone {
        id: DeviceId::generate(&mut random),
        extension: extension_id(extension),
        number: ExtensionNumber::parse(&number.to_string()).unwrap(),
        ..phone.clone()
    };
    let same_number: Vec<_> = (0..20).map(|n| another(n, 101)).collect();
    let same_extension: Vec<_> = (0..20).map(|n| another(1, 200 + n)).collect();
    let too_many: Vec<_> = (0..3_000).map(|n| another(n, 1_000 + n)).collect();
    let too_many_phones: Vec<_> = (0..1_500).map(|n| another(n / 5, 1_000 + n / 5)).collect();
    let the_highest: Vec<_> = (0..20).map(|n| another(n, 999_999 - n / 2)).collect();
    for (phones, kept, renumbered) in [
        (vec![phone.clone(); 20], 1, 0),
        // The reception has the same number and no phone.
        (same_number, 20, 20),
        (same_extension, limits::DEVICES_PER_EXTENSION, 0),
        // The reception is one of the 500.
        (too_many, limits::EXTENSIONS - 1, 0),
        (too_many_phones, limits::DEVICES, 0),
        (the_highest, 20, 10),
    ] {
        let (site, changed) = small().for_emergency().with_desk_phones(&phones);
        assert_eq!(check(&site), Ok(()));
        assert_eq!(site.desk_phones().len(), kept);
        assert_eq!(changed.len(), renumbered, "{changed:?}");
    }
}

/// A phone that was removed or got a new password stays out, also with an older site.
#[test]
fn only_phones_that_are_still_there() {
    let phones = small().desk_phones();
    let kept = |phones: &[DeskPhone]| {
        let mut site = small();
        site.keep_only_phones_in(phones);
        assert_eq!(check(&site), Ok(()));
        let ids = site.extensions.iter().flat_map(|it| &it.devices);
        ids.map(|it| it.id.as_str().to_owned()).collect::<Vec<_>>()
    };
    // The app and the browser are not in the list, so nobody knows whether they are still there.
    assert_eq!(kept(&phones), ["d3f9c2a81b7e4d605"]);
    assert!(kept(&[]).is_empty());
    let changed = DeskPhone {
        digest: SipDigest::parse(&"ab".repeat(16)).unwrap(),
        ..phones[0].clone()
    };
    assert!(kept(&[changed]).is_empty());
    // Not even if somebody writes the app into the list.
    let app = &small().extensions[1].devices[0];
    let wrong = DeskPhone {
        id: app.id.clone(),
        digest: app.digest.clone().unwrap(),
        ..phones[0].clone()
    };
    assert!(kept(&[wrong]).is_empty());
    // Everything else stays as it was.
    let (mut site, before) = (small(), small());
    site.keep_only_phones_in(&phones);
    assert_eq!(site.extensions[0], before.extensions[0]);
    site.extensions = before.extensions.clone();
    assert_eq!(site, before);
}
