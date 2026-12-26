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
            assert_eq!(extension.minutes_a_day, Some(0));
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

/// Of the site that the lists here belong to.
fn sum() -> FileSum {
    FileSum::of(b"this one")
}

/// The one from a server.
fn list_of(site: &Site) -> DeskPhones {
    DeskPhones::of(site, sum()).unwrap()
}

/// With these phones in place of its own.
fn list(phones: impl IntoIterator<Item = DeskPhone>) -> DeskPhones {
    DeskPhones {
        phones: phones.into_iter().collect(),
        ..list_of(&small())
    }
}

/// The only desk phone of `small`.
fn reception() -> DeskPhone {
    let phones = list_of(&small()).phones;
    let [phone] = <[DeskPhone; 1]>::try_from(phones).unwrap();
    phone
}

/// In the order of their IDs. Of any site, as if it came from the server.
fn desk_phones(site: &Site) -> Vec<DeskPhone> {
    let revision = 1;
    let site = Site {
        revision,
        ..site.clone()
    };
    let mut phones = list_of(&site).phones;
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

/// `devices.json`.
#[test]
fn the_list_has_all_that_a_phone_needs() {
    let site = small();
    let extension = &site.extensions[0];
    let phone = DeskPhone {
        id: extension.devices[0].id.clone(),
        digest: extension.devices[0].digest.clone().unwrap(),
        extension: extension.id,
        number: extension.number.clone(),
        name: extension.name.clone(),
        office: Some(OfficeId(1)),
    };
    let expected = DeskPhones {
        site: sum(),
        database: site.database,
        revision: 7,
        phones: vec![phone],
    };
    let list = list_of(&site);
    assert_eq!(list, expected);
    let json = serde_json::to_string(&list).unwrap();
    assert_eq!(serde_json::from_str::<DeskPhones>(&json).unwrap(), list);
    // One that says more is from a newer engine, and could mean something else.
    for place in ["{", "[{"] {
        let newer = json.replacen(place, &format!(r#"{place}"colour":"red","#), 1);
        let why = serde_json::from_str::<DeskPhones>(&newer).unwrap_err();
        assert!(why.to_string().starts_with("unknown field"), "{why}");
    }
    // One without a sum cannot be read, so it is not the list of any site.
    let nothing = json.replacen(&sum().to_string(), "", 1);
    assert!(serde_json::from_str::<DeskPhones>(&nothing).is_err());
}

/// What was left of a site can still have phones that were removed.
#[test]
fn only_a_whole_site_makes_a_list() {
    for site in (1..=100).map(random).chain([small(), all_on_a_desk()]) {
        let newest = list_of(&site);
        let (small, _) = site.with_desk_phones(&newest);
        for left in [site.for_emergency(), small, cut(&site, Some(&newest)).0] {
            assert_eq!(DeskPhones::of(&left, sum()), None);
        }
    }
}

/// They can call emergency services and be rung, and nothing else to the outside.
#[test]
fn the_small_site_with_its_desk_phones() {
    let sites = (1..=500).map(random).chain([small(), all_on_a_desk()]);
    for site in sites {
        let small = site.for_emergency();
        let newest = list_of(&site);
        let (kept, renumbered) = small.with_desk_phones(&newest);
        // The same comes of the whole site. Nothing else of it is left.
        assert_eq!(
            site.with_desk_phones(&newest),
            (kept.clone(), renumbered.clone())
        );
        assert_eq!(check(&kept), Ok(()), "{site:?}");
        assert_eq!(desk_phones(&kept), desk_phones(&site));
        assert!(renumbered.is_empty(), "{renumbered:?}");
        // Who is rung when they call back is still the same.
        assert_eq!(
            (&kept.numbers, &kept.emergency),
            (&small.numbers, &small.emergency)
        );
        assert!(kept.allowed.is_empty() && kept.groups.is_empty());
        for extension in &kept.extensions {
            assert_eq!((&extension.then, extension.away), (&None, false));
            assert_eq!(extension.minutes_a_day, Some(0));
        }
        assert_eq!(kept.revision, 0);
    }
}

/// The list can be newer than the small site, and then what it says counts.
#[test]
fn phones_of_a_newer_site() {
    let old = small().for_emergency();
    let before = small().extensions[0].clone();
    let newer = DeskPhone {
        number: ExtensionNumber::parse("205").unwrap(),
        name: DisplayName::parse("Front desk").unwrap(),
        // It was opened after the small site was kept.
        office: Some(OfficeId(2)),
        ..reception()
    };
    let (site, renumbered) = old.with_desk_phones(&list([newer]));
    assert_eq!(check(&site), Ok(()));
    assert!(renumbered.is_empty(), "{renumbered:?}");
    let [extension] = &site.extensions[..] else {
        panic!("{site:?}");
    };
    assert_eq!(extension.id, before.id);
    assert_eq!(extension.number.as_str(), "205");
    assert_eq!(extension.name.as_str(), "Front desk");
    assert_eq!(extension.devices[0].office, None);

    // Somebody else has the number by now. The one with a phone keeps it.
    let other = DeskPhone {
        extension: extension_id(9),
        ..reception()
    };
    let (site, renumbered) = old.with_desk_phones(&list([other]));
    assert_eq!(check(&site), Ok(()));
    assert_eq!(renumbered, [has_another_number(&before)]);
    let expected = [
        (before.id, "999999".to_owned(), 0),
        (extension_id(9), "101".to_owned(), 1),
    ];
    assert_eq!(numbers(&site), expected);
}

fn has_another_number(before: &Extension) -> Renumbered {
    Renumbered {
        extension: before.id,
        name: before.name.clone(),
        before: before.number.clone(),
        now: ExtensionNumber::parse("999999").unwrap(),
    }
}

/// Who has which number, and how many phones.
fn numbers(site: &Site) -> Vec<(ExtensionId, String, usize)> {
    let extensions = site.extensions.iter();
    let numbers = extensions.map(|it| (it.id, it.number.as_str().to_owned(), it.devices.len()));
    numbers.collect()
}

/// Nobody checks the list, so the site has to follow the rules whatever is in it.
#[test]
fn a_list_that_makes_no_sense() {
    let mut random = Repeatable::new(5);
    let mut another = |extension: usize, number: usize| DeskPhone {
        id: DeviceId::generate(&mut random),
        extension: extension_id(extension),
        number: ExtensionNumber::parse(&number.to_string()).unwrap(),
        ..reception()
    };
    let same_number: Vec<_> = (0..20).map(|n| another(n, 101)).collect();
    let same_extension: Vec<_> = (0..20).map(|n| another(1, 200 + n)).collect();
    let too_many: Vec<_> = (0..3_000).map(|n| another(n, 1_000 + n)).collect();
    let too_many_phones: Vec<_> = (0..1_500).map(|n| another(n / 5, 1_000 + n / 5)).collect();
    let the_highest: Vec<_> = (0..20).map(|n| another(n, 999_999 - n / 2)).collect();
    for (phones, kept, renumbered) in [
        (vec![reception(); 20], 1, 0),
        // The reception has the same number and no phone.
        (same_number, 20, 20),
        (same_extension, limits::DEVICES_PER_EXTENSION, 0),
        // The reception is one of the 500.
        (too_many, limits::EXTENSIONS - 1, 0),
        (too_many_phones, limits::DEVICES, 0),
        (the_highest, 20, 10),
    ] {
        let (site, changed) = small().with_desk_phones(&list(phones));
        assert_eq!(check(&site), Ok(()));
        assert_eq!(desk_phones(&site).len(), kept);
        assert_eq!(changed.len(), renumbered, "{changed:?}");
    }
}

/// What is left of a whole site that is not the one of the list.
fn cut(site: &Site, newest: Option<&DeskPhones>) -> (Site, Vec<Renumbered>) {
    let another = Some(FileSum::of(b"another"));
    match site.clone().without_removed_phones(another, newest) {
        KeptSite::Cut { site, renumbered } => {
            // The server hears that its own site is not in use.
            assert_eq!(site.revision, 0);
            (site, renumbered)
        }
        KeptSite::Newest(site) => panic!("nothing was cut: {site:?}"),
    }
}

/// This is every ordinary start.
#[test]
fn the_newest_site_is_used_whole() {
    for site in (1..=100).map(random).chain([small(), largest()]) {
        let newest = list_of(&site);
        let kept = site
            .clone()
            .without_removed_phones(Some(sum()), Some(&newest));
        assert_eq!(kept, KeptSite::Newest(site));
    }
}

/// After a restore of the database, revisions say nothing about which site is newer.
#[test]
fn only_the_sum_says_which_site_is_the_newest() {
    let site = small();
    let same = list_of(&site);
    let (site_after, _) = cut(&site, Some(&same));
    assert_eq!(desk_phones(&site_after), desk_phones(&site));
    assert!(site_after.extensions[1].devices.is_empty());

    let other = DeskPhones {
        database: DatabaseId::generate(&mut Repeatable::new(3)),
        revision: 1_000,
        ..same
    };
    let kept = site
        .clone()
        .without_removed_phones(Some(sum()), Some(&other));
    assert_eq!(kept, KeptSite::Newest(site));
}

/// The one before the current site, and one that was set aside, are never the newest.
#[test]
fn without_a_sum_a_site_is_never_the_newest() {
    let site = small();
    let list = list_of(&site);
    for newest in [None, Some(&list)] {
        let kept = site.clone().without_removed_phones(None, newest);
        let (site, renumbered) = cut(&site, newest);
        assert_eq!(kept, KeptSite::Cut { site, renumbered });
    }
}

/// Two sites that differ in all that can happen to a phone.
fn before_and_after() -> [Site; 2] {
    let mut random = Repeatable::new(6);
    let mut another = || Device {
        id: DeviceId::generate(&mut random),
        ..small().extensions[0].devices[0].clone()
    };
    let (removed, added, mut changed) = (another(), another(), another());
    let mut before = small();
    before.extensions[0]
        .devices
        .extend([removed, changed.clone()]);
    changed.digest = Some(SipDigest::parse(&"ab".repeat(16)).unwrap());
    let mut after = small();
    after.extensions[0].devices.extend([changed, added]);
    for site in [&before, &after] {
        assert_eq!(check(site), Ok(()));
    }
    [before, after]
}

fn only_phones_in_both(site: &Site, newest: &Site) {
    let (kept, renumbered) = cut(site, Some(&list_of(newest)));
    assert_eq!(check(&kept), Ok(()));
    assert!(renumbered.is_empty(), "{renumbered:?}");
    // Not the app and the browser, although both sites have them: they are not in the list.
    assert_eq!(desk_phones(&kept), [reception()]);
    // Everything else is as it was.
    let mut expected = site.clone();
    expected.revision = 0;
    expected.extensions[0].devices.truncate(1);
    expected.extensions[1].devices.clear();
    assert_eq!(kept, expected);
}

/// The engine has failed with the newest site, and goes back to the one before.
#[test]
fn a_list_that_is_newer_than_the_site() {
    let [before, after] = before_and_after();
    only_phones_in_both(&before, &after);
}

/// The disk took the site and not the list, or somebody has put an old list back.
#[test]
fn a_site_that_is_newer_than_the_list() {
    let [before, after] = before_and_after();
    only_phones_in_both(&after, &before);
}

#[test]
fn without_a_list_no_phone_counts() {
    let mut expected = small();
    let (kept, renumbered) = cut(&expected, None);
    assert!(renumbered.is_empty(), "{renumbered:?}");
    expected.revision = 0;
    for extension in &mut expected.extensions {
        extension.devices.clear();
    }
    assert_eq!(kept, expected);
}

/// The exchange and signalling both go by this.
#[test]
fn nobody_can_sign_in_while_no_phone_counts() {
    let whole = small();
    let mut without_phones = small();
    for extension in &mut without_phones.extensions {
        extension.devices.clear();
    }
    let [before, after] = before_and_after();
    let added = desk_phones(&after).into_iter().filter(|phone| {
        let mut before = before.extensions.iter().flat_map(|it| &it.devices);
        before.all(|device| device.id != phone.id || device.digest.as_ref() != Some(&phone.digest))
    });
    // One is new, and one has another password.
    let added: Vec<_> = added.collect();
    assert_eq!(added.len(), 2);
    let nobody = list([]);
    for site in [
        Site::empty(whole.database),
        whole.for_emergency(),
        whole.with_desk_phones(&nobody).0,
        cut(&whole, None).0,
        cut(&whole, Some(&nobody)).0,
        cut(&before, Some(&list(added))).0,
    ] {
        assert!(site.nobody_can_sign_in(), "{site:?}");
    }

    // The last extension of this one has a phone as well, and it is enough if only that one counts.
    let desks = all_on_a_desk();
    let last = desk_phones(&desks).into_iter().max_by_key(|phone| {
        let extensions = desks.extensions.iter();
        extensions.take_while(|it| it.id != phone.extension).count()
    });
    let last = list(last);
    for site in [
        // The newest one, from the server or from the disk.
        whole.clone(),
        without_phones,
        whole.with_desk_phones(&list([reception()])).0,
        cut(&whole, Some(&list([reception()]))).0,
        cut(&desks, Some(&last)).0,
    ] {
        assert!(!site.nobody_can_sign_in(), "{site:?}");
    }
}

/// The phone has moved to another office. Whoever answers a call to 000 must not see the old one.
#[test]
fn a_desk_phone_is_where_the_list_says() {
    let mut site = small();
    site.offices.push(Office {
        id: OfficeId(2),
        networks: Vec::new(),
        ..site.offices[0].clone()
    });
    assert_eq!(site.extensions[0].devices[0].office, Some(OfficeId(1)));
    // There is no third one here. The first one would be wrong, so the phone names none.
    for (now, expected) in [(1, Some(1)), (2, Some(2)), (3, None)] {
        let phone = DeskPhone {
            office: Some(OfficeId(now)),
            ..reception()
        };
        let (kept, _) = cut(&site, Some(&list([phone])));
        assert_eq!(check(&kept), Ok(()));
        let office = kept.extensions[0].devices[0].office;
        assert_eq!(office, expected.map(OfficeId), "{now}");
    }
}

/// Not even if somebody writes the app into the list.
#[test]
fn an_app_is_no_desk_phone() {
    let site = small();
    let app = &site.extensions[1].devices[0];
    let wrong = DeskPhone {
        id: app.id.clone(),
        digest: app.digest.clone().unwrap(),
        extension: site.extensions[1].id,
        ..reception()
    };
    let (kept, _) = cut(&site, Some(&list([wrong])));
    assert!(kept.extensions.iter().all(|it| it.devices.is_empty()));
}

/// The phone of the reception belongs to somebody else by now. In the older site it could still
/// call at the cost of the reception.
#[test]
fn a_desk_phone_that_has_moved() {
    let site = small();
    let [before, colleague] = &site.extensions[..] else {
        panic!("{site:?}");
    };
    let moved = |extension, number| DeskPhone {
        extension,
        number: ExtensionNumber::parse(number).unwrap(),
        ..reception()
    };

    // To somebody who was there already, with what the older site says of them.
    let (kept, renumbered) = cut(&site, Some(&list([moved(colleague.id, "300")])));
    assert_eq!(check(&kept), Ok(()));
    assert!(renumbered.is_empty(), "{renumbered:?}");
    let expected = [
        Extension {
            devices: Vec::new(),
            ..before.clone()
        },
        Extension {
            devices: before.devices.clone(),
            minutes_a_day: Some(0),
            ..colleague.clone()
        },
    ];
    assert_eq!(kept.extensions, expected);

    // To somebody new, who has the number as well.
    let (kept, renumbered) = cut(&site, Some(&list([moved(extension_id(9), "101")])));
    assert_eq!(check(&kept), Ok(()));
    assert_eq!(renumbered, [has_another_number(before)]);
    let expected = [
        (before.id, "999999".to_owned(), 0),
        (colleague.id, "102".to_owned(), 0),
        (extension_id(9), "101".to_owned(), 1),
    ];
    assert_eq!(numbers(&kept), expected);
    let new = &kept.extensions[2];
    assert_eq!((&new.shows, new.minutes_a_day), (&None, Some(0)));

    // The older site has a group with that number, or somebody who still has a phone.
    let mut two = site.clone();
    let mut other = reception();
    other.id = DeviceId::generate(&mut Repeatable::new(8));
    two.extensions[0].devices.push(Device {
        id: other.id.clone(),
        ..before.devices[0].clone()
    });
    for (number, phones) in [("600", vec![]), ("101", vec![other])] {
        let phones = phones.into_iter().chain([moved(extension_id(9), number)]);
        let (kept, renumbered) = cut(&two, Some(&list(phones)));
        assert_eq!(check(&kept), Ok(()));
        let [renumbered] = &renumbered[..] else {
            panic!("{renumbered:?}");
        };
        assert_eq!(renumbered.extension, extension_id(9));
        assert_eq!(kept.extensions[0].number, before.number);
        assert_eq!(kept.extensions[0].minutes_a_day, before.minutes_a_day);
    }

    // There is no room for one more extension.
    let full = all_on_a_desk();
    let mut phones = list_of(&full);
    phones.phones[0].extension = extension_id(limits::EXTENSIONS);
    let (kept, _) = cut(&full, Some(&phones));
    assert_eq!(check(&kept), Ok(()));
    assert_eq!(desk_phones(&kept).len(), limits::DEVICES - 1);
}

/// Any site with the list of any other one, in which phones have moved and numbers have changed.
#[test]
fn a_cut_site_follows_the_rules() {
    let (mut with_phones, mut has_moved) = (0, 0);
    for seed in 0..500 {
        let site = random(seed);
        let mut other = random(seed + 1_000);
        let places = other.extensions.len();
        let devices = std::mem::take(&mut other.extensions[0].devices);
        let place = usize::try_from(seed).unwrap() % places;
        let extension = &mut other.extensions[place];
        extension.devices.extend(devices);
        // The one of the first extension, or of the first group.
        let number = 900_000 + seed % 2 * 100;
        extension.number = ExtensionNumber::parse(&number.to_string()).unwrap();
        let newest = list_of(&other);
        let (kept, _) = cut(&site, Some(&newest));
        assert_eq!(check(&kept), Ok(()), "{site:?} {newest:?}");
        for extension in &kept.extensions {
            for device in &extension.devices {
                let mut phones = newest.phones.iter();
                let phone = phones.find(|phone| phone.id == device.id).unwrap();
                assert_eq!(phone.extension, extension.id);
                assert_eq!(device.digest.as_ref(), Some(&phone.digest));
                assert_eq!(device.office, phone.office_in(&site.offices));
                with_phones += 1;
                let mut before = site.extensions.iter();
                let before = before.find(|it| it.id == extension.id);
                let mut before = before.iter().flat_map(|it| &it.devices);
                if !before.any(|it| it.id == device.id) {
                    assert_eq!(extension.minutes_a_day, Some(0));
                    has_moved += 1;
                }
            }
        }
    }
    assert!(
        with_phones > has_moved && has_moved > 20,
        "{with_phones} {has_moved}"
    );
}
