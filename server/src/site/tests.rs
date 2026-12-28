use std::time::SystemTime;

use ::types::{
    DeviceKind, NumberKind, Secret,
    limits::{DEVICES, DEVICES_PER_EXTENSION, EXTENSIONS, GROUPS, MEMBERS_PER_GROUP},
};
use link::{Group as Told, NumberFormat, ShownIn};

use super::*;
use crate::{
    db::{Hours, HoursPlan, LineSignIn, WhenClosed},
    types::{
        ConnectionKey, DeviceId, Host, LineUser, RingSeconds, SipDigest, new_device_id,
        new_password,
    },
    voicemail::office::extension_id,
};

fn database() -> DatabaseId {
    DatabaseId::parse("0123456789abcdef0123456789abcdef").unwrap()
}

fn facts() -> Facts {
    Facts {
        zone: "Australia/Brisbane".into(),
        reach: Reach {
            apns: true,
            fcm: false,
        },
        uses_lines: true,
        most_minutes_a_day: Some(500),
    }
}

fn device(kind: DeviceKind) -> Device {
    let username = new_device_id();
    Device {
        // A page in a browser has no password.
        digest: (kind != DeviceKind::Browser).then(|| SipDigest::new(&username, &new_password())),
        username,
        kind,
        name: None,
        platform: None,
        connection_key: match kind {
            DeviceKind::App => Some(ConnectionKey::generate().hash()),
            DeviceKind::Desk | DeviceKind::Browser => None,
        },
        woken_by: None,
        office: None,
        created_at: SystemTime::UNIX_EPOCH,
    }
}

fn extension(n: u32, devices: Vec<Device>) -> Extension {
    Extension {
        id: extension_id(n),
        number: ExtensionNumber::parse(&n.to_string()).unwrap(),
        name: DisplayName::parse("Reception").unwrap(),
        devices,
        takes_messages: true,
        shows: None,
        minutes_a_day: None,
        new_messages: 0,
        nearly_full: false,
        seconds: RingSeconds::default(),
        then: None,
        owner: None,
    }
}

/// With 20 seconds, no number, and these extensions.
fn group(id: u32, name: &str, members: &[u32]) -> Group {
    Group {
        id: GroupId(id),
        name: DisplayName::parse(name).unwrap(),
        number: None,
        members: members.iter().copied().map(extension_id).collect(),
        seconds: RingSeconds::parse(20).unwrap(),
        then: None,
    }
}

fn office(id: u32, name: &str, area_code: Option<&str>) -> Office {
    Office {
        id: OfficeId(id),
        name: DisplayName::parse(name).unwrap(),
        area_code: area_code.map(|code| AreaCode::parse(code).unwrap()),
        networks: Vec::new(),
    }
}

fn stored(extensions: Vec<Extension>) -> Stored {
    Stored {
        offices: vec![office(1, "Office", None)],
        extensions,
        has_phones: true,
        ..Stored::default()
    }
}

fn numbers(site: &Site) -> Vec<&str> {
    let extensions = site.extensions.iter();
    extensions
        .map(|extension| extension.number.as_str())
        .collect()
}

fn rows(broken: &[Broken]) -> Vec<&str> {
    broken.iter().map(|broken| &*broken.row).collect()
}

fn refusal(row: &str) -> Broken {
    Broken {
        row: row.into(),
        rule: "Not like this.".into(),
    }
}

#[test]
fn the_newest_format_that_both_sides_know() {
    assert_eq!(format_for(&[FORMAT]), Some(FORMAT));
    assert_eq!(format_for(&[FORMAT + 1, FORMAT]), Some(FORMAT));
    assert_eq!(format_for(&[FORMAT + 1]), None);
    assert_eq!(format_for(&[]), None);
}

#[test]
fn the_engine_gets_what_it_needs_and_no_names_of_phones() {
    let desk = device(DeviceKind::Desk);
    let app = Device {
        name: Some(crate::types::DeviceName::parse("Sam’s phone").unwrap()),
        woken_by: Some("apns"),
        ..device(DeviceKind::App)
    };
    let other = Device {
        woken_by: Some("fcm"),
        ..device(DeviceKind::App)
    };
    let devices = vec![desk.clone(), app.clone(), other.clone()];
    let described = describe(database(), stored(vec![extension(101, devices)]), &facts());
    assert_eq!(described.left_out, []);
    let site = described.site;
    assert_eq!(site.format, FORMAT);
    assert_eq!(site.database, database());
    assert_eq!(&*site.zone, "Australia/Brisbane");
    let [reception] = &site.extensions[..] else {
        panic!("{site:?}");
    };
    assert_eq!(reception.id, extension_id(101));
    assert!(reception.takes_messages);
    assert_eq!((reception.seconds, reception.away), (30, false));
    assert_eq!(reception.then, Some(Target::Messages(reception.id)));
    // There is no key for the pushes of the last one.
    let expected = [(&desk, false), (&app, true), (&other, false)];
    assert_eq!(reception.devices.len(), expected.len());
    for (sent, (device, can_wake)) in reception.devices.iter().zip(expected) {
        assert_eq!(sent.id, device.username);
        assert_eq!(sent.kind, device.kind);
        assert_eq!(sent.digest, device.digest);
        assert_eq!(sent.connection_key, device.connection_key);
        assert_eq!((sent.can_wake, sent.office), (can_wake, None));
    }
    assert!(!format!("{site:?}").contains("Sam"));
}

#[test]
fn voicemail_follows_its_settings() {
    for takes_messages in [true, false] {
        let mut extension = extension(101, Vec::new());
        extension.takes_messages = takes_messages;
        let site = describe(database(), stored(vec![extension]), &facts()).site;
        assert_eq!(site.extensions[0].takes_messages, takes_messages);
    }
}

/// Whoever is sent on to somebody else leaves no message here.
#[test]
fn a_call_that_nobody_takes_comes_to_the_messages_of_its_extension() {
    let first = extension_id(101);
    let mut sends_on = extension(102, Vec::new());
    sends_on.then = Some(Then::Extension(first));
    let mut takes_none = extension(103, Vec::new());
    takes_none.takes_messages = false;
    let office = stored(vec![extension(101, Vec::new()), sends_on, takes_none]);
    let described = describe(database(), office, &facts());
    assert_eq!((described.left_out, described.unusable), (vec![], vec![]));
    assert_eq!(check(&described.site), Ok(()));
    let then = described.site.extensions.iter().map(|it| it.then.clone());
    let expected = [
        Some(Target::Messages(first)),
        Some(Target::Extension(first)),
        None,
    ];
    assert_eq!(then.collect::<Vec<_>>(), expected);
}

/// So many people in a row, each of whom sends callers on to the next one.
fn in_a_row(length: u32) -> Vec<Extension> {
    let people = (0..length).map(|n| {
        let mut extension = extension(101 + n, Vec::new());
        let next = Then::Extension(extension_id(102 + n));
        extension.then = (n + 1 < length).then_some(next);
        extension
    });
    people.collect()
}

/// Five in a row are as far as a call goes. Whoever has asked for that way keeps it, and the last
/// one gets no messages: not from that call, and so from no other, because an extension has one
/// way.
#[test]
fn messages_give_way_where_a_call_has_no_step_left() {
    let fits = describe(database(), stored(in_a_row(4)), &facts());
    assert_eq!((fits.left_out, fits.unusable), (vec![], vec![]));
    let last = fits.site.extensions.last().unwrap();
    assert_eq!(last.then, Some(Target::Messages(last.id)));

    let full = describe(database(), stored(in_a_row(5)), &facts());
    assert_eq!(check(&full.site), Ok(()));
    assert_eq!(rows(&full.left_out), ["messages of extension 105"]);
    assert!(full.left_out[0].rule.contains("one step more than the 5"));
    assert_eq!(full.unusable, vec![]);
    let then = full.site.extensions.iter().map(|it| it.then.clone());
    let sent_on = [102, 103, 104, 105].map(|n| Some(Target::Extension(extension_id(n))));
    assert_eq!(then.collect::<Vec<_>>(), [&sent_on[..], &[None]].concat());

    // Without anybody who takes messages, nothing is said.
    let mut nobody = in_a_row(5);
    nobody[4].takes_messages = false;
    let none = describe(database(), stored(nobody), &facts());
    assert_eq!((none.left_out, none.unusable), (vec![], vec![]));

    // Whoever is on no such way keeps their messages.
    let mut office = in_a_row(5);
    office.push(extension(109, Vec::new()));
    let beside = describe(database(), stored(office), &facts());
    assert_eq!(rows(&beside.left_out), ["messages of extension 105"]);
    let alone = beside.site.extensions.last().unwrap();
    assert_eq!(alone.then, Some(Target::Messages(alone.id)));
}

/// A number that asks for its hours first is a step as well, and so is a group.
#[test]
fn messages_give_way_to_the_steps_of_a_number_and_of_a_group() {
    let office_with_four = || Stored {
        extensions: in_a_row(4),
        ..with_lines()
    };
    let fits = describe(database(), office_with_four(), &facts());
    assert_eq!((fits.left_out, fits.unusable), (vec![], vec![]));

    let mut office = office_with_four();
    office.hours = vec![hours(3, "Office")];
    after_hours(&mut office, 1, 3, NumberTarget::Closed);
    let behind_hours = describe(database(), office, &facts());
    assert_eq!(check(&behind_hours.site), Ok(()));
    assert_eq!(rows(&behind_hours.left_out), ["messages of extension 104"]);
    assert_eq!(behind_hours.site.extensions[3].then, None);

    let sales = Group {
        then: Some(Then::Extension(extension_id(101))),
        ..group(5, "Sales", &[101])
    };
    let office = Stored {
        groups: vec![sales],
        ..stored(in_a_row(4))
    };
    let behind_a_group = describe(database(), office, &facts());
    assert_eq!(check(&behind_a_group.site), Ok(()));
    assert_eq!(
        rows(&behind_a_group.left_out),
        ["messages of extension 104"]
    );

    // The way of the group alone has a step left, and the one that comes to the group has none.
    let sales = Group {
        then: Some(Then::Extension(extension_id(101))),
        ..group(5, "Sales", &[101])
    };
    let mut people = in_a_row(3);
    people.push(Extension {
        then: Some(Then::Group(GroupId(5))),
        ..extension(109, Vec::new())
    });
    let office = Stored {
        groups: vec![sales],
        ..stored(people)
    };
    let through_a_group = describe(database(), office, &facts());
    assert_eq!(check(&through_a_group.site), Ok(()));
    assert_eq!(
        rows(&through_a_group.left_out),
        ["messages of extension 103"]
    );

    // The hours of a number count on the way that it goes when they are closed as well.
    let mut office = office_with_four();
    office.hours = vec![hours(3, "Office")];
    let to_the_row = NumberTarget::Extension(extension_id(101));
    after_hours(&mut office, 0, 3, to_the_row);
    let when_closed = describe(database(), office, &facts());
    assert_eq!(check(&when_closed.site), Ok(()));
    assert_eq!(rows(&when_closed.left_out), ["messages of extension 104"]);
}

/// The server sends no call outside from a `then` yet. Once it does, that is a step like the others.
#[test]
fn a_number_outside_on_the_way_is_a_step_as_well() {
    let mut site = describe(database(), stored(in_a_row(4)), &facts()).site;
    assert!(one_step_too_far(&site).is_empty());
    let on = site.extensions[0].then.take().map(Box::new);
    site.extensions[0].then = Some(Target::Outside {
        number: FullNumber::parse(MAIN).unwrap(),
        seconds: 20,
        then: on,
    });
    let too_far: Vec<_> = one_step_too_far(&site).into_iter().collect();
    assert_eq!(too_far, [extension_id(104)]);
}

/// The second one of two that clash goes, whichever kind of thing they are.
#[test]
fn what_breaks_a_rule_is_left_out_and_named() {
    let good = device(DeviceKind::Desk);
    let no_key = Device {
        connection_key: None,
        ..device(DeviceKind::App)
    };
    let first = device(DeviceKind::App);
    let same_key = Device {
        connection_key: first.connection_key,
        ..device(DeviceKind::App)
    };
    let same_id = Extension {
        id: extension_id(101),
        ..extension(103, vec![device(DeviceKind::Desk)])
    };
    let extensions = vec![
        extension(101, vec![good.clone(), no_key.clone(), first.clone()]),
        extension(102, vec![same_key.clone()]),
        same_id,
        extension(104, Vec::new()),
    ];
    let described = describe(database(), stored(extensions), &facts());
    assert_eq!(check(&described.site), Ok(()));
    assert_eq!(numbers(&described.site), ["101", "102", "104"]);
    let devices = described.site.extensions.iter().flat_map(|e| &e.devices);
    let devices: Vec<&DeviceId> = devices.map(|device| &device.id).collect();
    assert_eq!(devices, [&good.username, &first.username]);
    let mut left_out = rows(&described.left_out);
    left_out.sort_unstable();
    let mut expected = [
        format!("device {}", no_key.username),
        format!("device {}", same_key.username),
        "extension 103".into(),
    ];
    expected.sort_unstable();
    assert_eq!(left_out, expected);
}

#[test]
fn what_the_database_and_the_engine_did_not_like_is_named_too() {
    let phone = device(DeviceKind::Desk);
    let row = format!("device {}", phone.username);
    let mut from_database = stored(vec![
        extension(101, vec![phone]),
        extension(102, Vec::new()),
        extension(103, Vec::new()),
    ]);
    from_database.problems = vec![refusal("extension 5")];
    let refused = [
        refusal(&format!("extension {}", extension_id(102))),
        refusal(&row),
        // Gone since, or nothing that could be left out.
        refusal(&format!("extension {}", extension_id(104))),
        refusal("extension 103"),
        refusal("site"),
        refusal("trunk 1"),
    ];
    let mut described = describe(database(), from_database, &facts());
    described.leave_out(&refused);
    assert_eq!(numbers(&described.site), ["101", "103"]);
    assert_eq!(described.site.extensions[0].devices, []);
    let left_out = rows(&described.left_out);
    assert_eq!(left_out, ["extension 5", "extension 102", row.as_str()]);
}

/// Nobody loses a phone because of where calls go that nobody takes.
#[test]
fn where_calls_go_that_nobody_takes_is_left_out_alone() {
    let phones = |n| extension(n, vec![device(DeviceKind::Desk)]);
    let office = stored(vec![phones(101), phones(102), phones(103)]);
    let mut described = describe(database(), office, &facts());
    let [first, second, third] = [101, 102, 103].map(extension_id);
    let group = |n, then| Told {
        id: GroupId(n),
        number: None,
        name: DisplayName::parse("Sales").unwrap(),
        members: vec![first],
        seconds: 20,
        then: Some(Target::Extension(then)),
    };
    let nobody = extension_id(9);
    let site = &mut described.site;
    site.extensions[0].then = Some(Target::Messages(nobody));
    site.extensions[1].then = Some(Target::Messages(first));
    site.extensions[2].then = Some(Target::Messages(first));
    site.groups = vec![group(1, second), group(2, nobody), group(3, third)];
    let refused = [
        refusal(&format!("then of extension {third}")),
        refusal("then of group 3"),
        // These have none, or do not exist.
        refusal(&format!("then of extension {nobody}")),
        refusal("then of group 4"),
        refusal("then of site"),
        refusal("then of "),
    ];
    described.leave_out(&refused);

    let site = &described.site;
    assert_eq!(check(site), Ok(()));
    let then = site.extensions.iter().map(|it| it.then.clone());
    let messages = Some(Target::Messages(first));
    assert_eq!(then.collect::<Vec<_>>(), [None, messages, None]);
    let then = site.groups.iter().map(|it| it.then.clone());
    let to_second = Some(Target::Extension(second));
    assert_eq!(then.collect::<Vec<_>>(), [to_second, None, None]);
    assert!(site.extensions.iter().all(|it| it.devices.len() == 1));
    let left_out = rows(&described.left_out);
    let expected = [
        "then of extension 103",
        "then of group 3",
        "then of extension 101",
        "then of group 2",
    ];
    assert_eq!(left_out, expected);
}

#[test]
fn people_see_numbers_in_place_of_ids() {
    let office = Stored {
        groups: vec![group(5, "Sales", &[101])],
        ..stored(vec![extension(101, Vec::new())])
    };
    let names = describe(database(), office, &facts()).names;
    let name = |row: String| names.name(refusal(&row)).row;
    let (known, unknown) = (extension_id(101), extension_id(102));
    let expected = "extension 101";
    assert_eq!(*name(format!("extension {known}")), *expected);
    let expected = "then of extension 101";
    assert_eq!(*name(format!("then of extension {known}")), *expected);
    assert_eq!(*name("office 1".into()), *"office Office");
    assert_eq!(*name("group 5".into()), *"group Sales");
    assert_eq!(*name("then of group 5".into()), *"then of group Sales");
    for same in [
        format!("extension {unknown}"),
        format!("office {known}"),
        "office 2".into(),
        "office 5".into(),
        "group 1".into(),
        format!("group {known}"),
        "trunk 1".into(),
        "device d3f9c2a81b7e4d605".into(),
        "then of group 101".into(),
        "site".into(),
        String::new(),
    ] {
        assert_eq!(*name(same.clone()), *same);
    }
    assert_eq!(names.name(refusal("site")), refusal("site"));
}

#[test]
fn the_engine_is_told_of_every_office() {
    let offices = vec![
        office(1, "Head office", Some("02")),
        office(7, "Brisbane", None),
    ];
    let stored = Stored {
        offices,
        ..stored(Vec::new())
    };
    let described = describe(database(), stored, &facts());
    assert_eq!((described.left_out, described.unusable), (vec![], vec![]));
    let offices = described.site.offices.iter();
    let offices = offices.map(|it| (it.id.0, it.name.as_str(), &*it.area_code));
    let expected = [(1, "Head office", "02"), (7, "Brisbane", "07")];
    assert_eq!(offices.collect::<Vec<_>>(), expected);
}

/// Calls to emergency services depend on them, so nobody decides that without a person.
#[test]
fn an_office_is_never_left_out() {
    let twice = vec![office(1, "Head office", None), office(1, "Brisbane", None)];
    let stored = Stored {
        offices: twice,
        ..stored(vec![extension(101, Vec::new())])
    };
    let mut described = describe(database(), stored, &facts());
    assert_eq!(rows(&described.unusable), ["office Brisbane"]);
    described.leave_out(&[refusal("office 1")]);
    assert_eq!(described.site.offices.len(), 2);
    assert_eq!(described.left_out, []);
}

#[test]
fn a_problem_with_the_whole_site_leaves_nothing_out() {
    let facts = Facts {
        zone: "Atlantis/Centre".into(),
        ..facts()
    };
    let described = describe(database(), stored(vec![extension(101, Vec::new())]), &facts);
    assert_eq!(numbers(&described.site), ["101"]);
    assert_eq!(described.left_out, []);
}

#[test]
fn what_is_too_much_is_left_out() {
    let first = 1_000;
    let mut extensions: Vec<Extension> = (first..first + 1 + u32::try_from(EXTENSIONS).unwrap())
        .map(|n| extension(n, Vec::new()))
        .collect();
    let full = DEVICES / DEVICES_PER_EXTENSION;
    for extension in &mut extensions[..=full] {
        extension.devices = (0..DEVICES_PER_EXTENSION)
            .map(|_| device(DeviceKind::Desk))
            .collect();
    }
    let too_much = extensions[full].devices.clone();
    let last = format!("extension {}", extensions[EXTENSIONS].number);
    let described = describe(database(), stored(extensions), &facts());
    assert_eq!(described.site.extensions.len(), EXTENSIONS);
    let devices = described.site.extensions.iter().map(|e| e.devices.len());
    assert_eq!(devices.sum::<usize>(), DEVICES);
    assert_eq!(check(&described.site), Ok(()));
    let mut expected = vec![last];
    expected.extend(too_much.iter().map(|d| format!("device {}", d.username)));
    assert_eq!(rows(&described.left_out), expected);
}

#[test]
fn a_change_is_checked_as_the_engine_would() {
    let fine = stored(vec![extension(101, vec![device(DeviceKind::App)])]);
    let broken = |stored| {
        let (broken, names) = broken(stored);
        let broken = broken.into_iter().map(|row| names.name(row));
        broken.collect::<Vec<_>>()
    };
    assert_eq!(broken(fine), []);
    let phone = device(DeviceKind::Desk);
    let twice = stored(vec![
        extension(101, vec![phone.clone()]),
        extension(102, vec![phone.clone()]),
    ]);
    assert_eq!(rows(&broken(twice)), [format!("device {}", phone.username)]);
    let same_number = Extension {
        id: extension_id(5),
        ..extension(101, Vec::new())
    };
    let twice = stored(vec![extension(101, Vec::new()), same_number]);
    assert_eq!(rows(&broken(twice)), ["extension 101"]);
    let same_number = Group {
        number: ExtensionNumber::parse("101").ok(),
        ..group(5, "Sales", &[101])
    };
    let twice = Stored {
        groups: vec![same_number],
        ..stored(vec![extension(101, Vec::new())])
    };
    assert_eq!(rows(&broken(twice)), ["group Sales"]);
}

#[test]
fn the_engine_is_told_who_rings_together_and_where_calls_go() {
    let mut first = extension(101, Vec::new());
    first.seconds = RingSeconds::parse(15).unwrap();
    first.then = Some(Then::Group(GroupId(5)));
    let sales = Group {
        number: ExtensionNumber::parse("200").ok(),
        then: Some(Then::Extension(extension_id(103))),
        ..group(5, "Sales", &[103, 102])
    };
    let office = Stored {
        groups: vec![sales, group(9, "Support", &[102])],
        ..stored(vec![
            first,
            extension(102, Vec::new()),
            extension(103, Vec::new()),
        ])
    };
    let described = describe(database(), office, &facts());
    assert_eq!((described.left_out, described.unusable), (vec![], vec![]));
    let site = described.site;
    let then = Some(Target::Group(GroupId(5)));
    assert_eq!(
        (site.extensions[0].seconds, &site.extensions[0].then),
        (15, &then)
    );
    let [second, third] = [102, 103].map(extension_id);
    let told = |id, number, name, members, then| Told {
        id: GroupId(id),
        number,
        name: DisplayName::parse(name).unwrap(),
        members,
        seconds: 20,
        then,
    };
    let expected = [
        told(
            5,
            ExtensionNumber::parse("200").ok(),
            "Sales",
            vec![third, second],
            Some(Target::Extension(third)),
        ),
        told(9, None, "Support", vec![second], None),
    ];
    assert_eq!(site.groups, expected);
}

/// The calls to a number go to a group. They must still ring somewhere when one phone in it cannot
/// be used.
#[test]
fn a_group_goes_only_with_its_last_member() {
    let groups = vec![
        group(1, "Both", &[101, 102]),
        group(2, "Only the first", &[101]),
        group(3, "Only the second", &[102]),
        group(4, "Another one", &[102]),
    ];
    let mut second = extension(102, Vec::new());
    second.then = Some(Then::Group(GroupId(2)));
    let office = Stored {
        groups,
        ..stored(vec![extension(101, Vec::new()), second])
    };
    let mut described = describe(database(), office, &facts());
    assert_eq!(described.left_out, []);
    let refused = [
        refusal(&format!("extension {}", extension_id(101))),
        // Nothing is wrong with who is in it, so there is only the group itself to leave out.
        refusal("group 4"),
        // There is no such one.
        refusal("group 6"),
        refusal("group Both"),
    ];
    described.leave_out(&refused);
    let site = &described.site;
    assert_eq!(check(site), Ok(()));
    let left = site.groups.iter();
    let left = left.map(|it| (it.name.as_str(), &*it.members));
    let second = [extension_id(102)];
    let expected = [("Both", &second[..]), ("Only the second", &second[..])];
    assert_eq!(left.collect::<Vec<_>>(), expected);
    assert_eq!(site.extensions[0].then, None);
    let expected = [
        "extension 101",
        "group Another one",
        "group Both",
        "group Only the first",
        "then of extension 102",
    ];
    let mut left_out = rows(&described.left_out);
    left_out.sort_unstable();
    assert_eq!(left_out, expected);
}

/// Only an older release can have stored more.
#[test]
fn groups_that_are_too_many_or_too_large_are_shortened() {
    let members: Vec<u32> = (100..101 + u32::try_from(MEMBERS_PER_GROUP).unwrap()).collect();
    let extensions = members.iter().map(|n| extension(*n, Vec::new()));
    let mut groups = vec![group(1, "Everybody", &members)];
    let many = u32::try_from(GROUPS).unwrap();
    groups.extend((2..=many + 1).map(|id| group(id, &format!("Group {id}"), &[100])));
    let office = Stored {
        groups,
        ..stored(extensions.collect())
    };
    let described = describe(database(), office, &facts());
    let site = &described.site;
    assert_eq!(check(site), Ok(()));
    assert_eq!(site.groups.len(), GROUPS);
    assert_eq!(site.groups[0].members.len(), MEMBERS_PER_GROUP);
    assert_eq!(site.groups[0].members[0], extension_id(100));
    let last = format!("group Group {}", many + 1);
    assert_eq!(rows(&described.left_out), [&*last, "group Everybody"]);
}

#[test]
fn the_content_of_a_site_does_not_depend_on_its_revision() {
    let phones = vec![device(DeviceKind::Desk)];
    let describe_with = |devices: &[Device], facts: &Facts| {
        let site = stored(vec![extension(101, devices.to_vec())]);
        describe(database(), site, facts)
    };
    let first = describe_with(&phones, &facts());
    let content = first.content().unwrap();
    let mut again = describe_with(&phones, &facts());
    again.site.revision = 7;
    assert_eq!(again.content().unwrap(), content);
    let elsewhere = Facts {
        zone: "Australia/Perth".into(),
        ..facts()
    };
    assert_ne!(
        describe_with(&phones, &elsewhere).content().unwrap(),
        content
    );
    assert_ne!(describe_with(&[], &facts()).content().unwrap(), content);
}

/// One without a sign-in, whose calls back from emergency services go to this extension.
fn line(id: u32, name: &str, main_number: &str, callback: Option<u32>) -> Line {
    Line {
        id: TrunkId(id),
        name: DisplayName::parse(name).unwrap(),
        office: OfficeId(1),
        our_port: 5061 + u16::try_from(id).unwrap(),
        main_number: FullNumber::parse(main_number).unwrap(),
        provider: Provider {
            server: Host::parse("sip.provider.example").unwrap(),
            port: Some(5070),
            networks: vec!["203.0.113.0/24".parse().unwrap()],
            inside: false,
            domain: Host::parse("office.example").ok(),
            from_user: LineUser::parse("0755501234").ok(),
            shown_in: ShownIn::From,
            sends: NumberFormat::International,
        },
        sign_in: None,
        calls: 4,
        minutes_a_day: 300,
        callback: callback.map(extension_id),
        proven: None,
    }
}

/// The same with this password, as it is sealed for it.
fn signs_in(line: Line, vault: &Vault, password: &str) -> Line {
    let password = Secret::parse(password).unwrap();
    let sealed = vault.seal_password(line.id, &line.provider.server, &password);
    Line {
        sign_in: Some(LineSignIn {
            user: LineUser::parse("0755501234").unwrap(),
            password: sealed,
            password_since: SystemTime::UNIX_EPOCH,
            register: true,
        }),
        ..line
    }
}

fn number(number: &str, line: u32, target: NumberTarget) -> Number {
    Number {
        number: FullNumber::parse(number).unwrap(),
        name: None,
        line: TrunkId(line),
        target,
        when_closed: None,
    }
}

const MAIN: &str = "+61755501234";
const OTHER: &str = "+61755500002";

/// Two lines, each with its main number, and the first one with a second number.
fn with_lines() -> Stored {
    let at = |n| NumberTarget::Extension(extension_id(n));
    Stored {
        lines: vec![
            line(1, "Reception", MAIN, Some(101)),
            line(2, "Sales", OTHER, None),
        ],
        numbers: vec![
            number(OTHER, 2, NumberTarget::Closed),
            number(MAIN, 1, at(101)),
            number("+61755501235", 1, NumberTarget::Messages(extension_id(102))),
        ],
        limits: Some(Limits {
            minutes_a_day: 400,
            extension_minutes_a_day: 100,
            allowed: vec![NumberKind::Mobile],
        }),
        ..stored(vec![extension(101, Vec::new()), extension(102, Vec::new())])
    }
}

#[test]
fn an_engine_that_uses_lines_gets_them() {
    let described = describe(database(), with_lines(), &facts());
    assert_eq!(
        (&described.left_out[..], &described.unusable[..]),
        (&[][..], &[][..])
    );
    let site = described.site;
    assert_eq!(
        site.trunks[0],
        link::Trunk {
            id: TrunkId(1),
            name: DisplayName::parse("Reception").unwrap(),
            office: OfficeId(1),
            server: "sip.provider.example".into(),
            port: Some(5070),
            networks: vec!["203.0.113.0/24".parse().unwrap()],
            our_port: 5062,
            inside: false,
            sign_in: None,
            domain: Some("office.example".into()),
            from_user: Some("0755501234".into()),
            shown_in: ShownIn::From,
            main_number: FullNumber::parse(MAIN).unwrap(),
            sends: NumberFormat::International,
            calls: 4,
            minutes_a_day: 300,
        }
    );
    // Calls to emergency services go first over a line that somebody can be called back on.
    let route = EmergencyRoute {
        trunk: TrunkId(1),
        callback: extension_id(101),
    };
    assert_eq!(site.emergency, [route]);
    let targets: Vec<_> = site
        .numbers
        .iter()
        .map(|it| (it.number.as_str(), &it.target))
        .collect();
    assert_eq!(
        targets,
        [
            (OTHER, &Target::Say(Prompt::Closed)),
            (MAIN, &Target::Extension(extension_id(101))),
            ("+61755501235", &Target::Messages(extension_id(102))),
        ]
    );
    assert_eq!(site.allowed, [NumberKind::Mobile]);
    let spending = site.spending.unwrap();
    let minutes = (spending.minutes_a_day, spending.extension_minutes_a_day);
    assert_eq!((minutes, spending.overseas_minutes_a_day), ((400, 100), 0));
    assert_eq!(spending.overseas, []);
}

/// Each line has its own, and one that cannot be read keeps nothing else out.
#[test]
fn passwords_are_put_in_when_the_site_is_sent() {
    let vault = Vault::new([1; 32]);
    let mut stored = with_lines();
    let mut lines = stored.lines.into_iter();
    let first = signs_in(lines.next().unwrap(), &vault, "example");
    let second = signs_in(lines.next().unwrap(), &Vault::new([2; 32]), "another");
    stored.lines = vec![first, second, line(3, "Third", "+61755500003", None)];
    let target = NumberTarget::Closed;
    stored.numbers.push(number("+61755500003", 3, target));
    let described = describe(database(), stored, &facts());
    assert_eq!(described.unusable, []);
    let passwords = |described: &Described| {
        let lines = described.site.trunks.iter();
        let sign_ins = lines.map(|line| Some(line.sign_in.as_ref()?.password.clone()));
        sign_ins.collect::<Vec<_>>()
    };
    let this = |password| Some(TrunkPassword::This(Secret::parse(password).unwrap()));
    let kept = Some(TrunkPassword::Kept);
    assert_eq!(passwords(&described), [kept.clone(), kept.clone(), None]);
    let sign_in = described.site.trunks[0].sign_in.as_ref().unwrap();
    assert_eq!((&*sign_in.user, sign_in.register), ("0755501234", true));

    let mut opened = described.clone();
    assert!(!opened.open_passwords(Some(&vault)));
    assert_eq!(passwords(&opened), [this("example"), kept.clone(), None]);
    // Nothing is new only because somebody has the key or has it not.
    assert_eq!(opened.content().unwrap(), described.content().unwrap());
    let mut without = described.clone();
    assert!(!without.open_passwords(None));
    assert_eq!(without, described);

    // Two that can be read go each to its own line.
    let mut stored = with_lines();
    let mut lines = stored.lines.into_iter();
    let first = signs_in(lines.next().unwrap(), &vault, "example");
    let second = signs_in(lines.next().unwrap(), &vault, "another");
    stored.lines = vec![first, second];
    let mut both = describe(database(), stored, &facts());
    assert!(both.open_passwords(Some(&vault)));
    assert_eq!(passwords(&both), [this("example"), this("another")]);
}

/// Another password makes another site, although nobody can see it there.
#[test]
fn the_content_of_a_site_has_a_password_only_as_it_is_stored() {
    let vault = Vault::new([1; 32]);
    let with = |password: &str| {
        let mut stored = with_lines();
        stored.lines[0] = signs_in(stored.lines[0].clone(), &vault, password);
        describe(database(), stored, &facts())
    };
    let mut one = with("example");
    assert!(one.open_passwords(Some(&vault)));
    let json = serde_json::to_string(&one.site).unwrap();
    assert!(json.contains("example\""), "{json}");
    // Whoever knows everything else in the database could try passwords, if it were only their
    // hash. It is new each time that one is saved.
    assert_ne!(one.content().unwrap(), with("example").content().unwrap());
    assert_ne!(
        one.content().unwrap(),
        describe(database(), with_lines(), &facts())
            .content()
            .unwrap()
    );
    // Without a line that signs in, there is nothing to read.
    let mut none = describe(database(), with_lines(), &facts());
    assert!(none.open_passwords(None));
}

/// It would try them for each call to emergency services, and none of them works there.
#[test]
fn any_other_engine_gets_none() {
    let facts = Facts {
        uses_lines: false,
        ..facts()
    };
    let without = Stored {
        lines: Vec::new(),
        numbers: Vec::new(),
        limits: None,
        ..with_lines()
    };
    let broken = refusal("line Sales");
    let damaged = Stored {
        unusable_lines: vec![broken.clone()],
        ..with_lines()
    };
    let told = describe(database(), with_lines(), &facts);
    assert_eq!(told.site, describe(database(), without, &facts).site);
    assert_eq!((told.left_out, told.site.spending), (Vec::new(), None));
    // One that is damaged holds nothing up there, and somebody reads of it all the same.
    let told = describe(database(), damaged, &facts);
    assert_eq!((told.left_out, told.unusable), (vec![broken], Vec::new()));
}

#[test]
fn a_line_is_never_left_out() {
    let broken = refusal("line Sales");
    let damaged = Stored {
        unusable_lines: vec![broken.clone()],
        ..with_lines()
    };
    let described = describe(database(), damaged, &facts());
    assert_eq!(described.unusable, [broken]);

    let mut two_ports = with_lines();
    two_ports.lines[1].our_port = 5062;
    let described = describe(database(), two_ports, &facts());
    assert_eq!(rows(&described.unusable), ["line Sales"]);
    assert_eq!(described.site.trunks.len(), 2);

    // Nor is the way back from emergency services.
    let mut nobody = with_lines();
    nobody.lines[1].callback = Some(extension_id(109));
    let described = describe(database(), nobody, &facts());
    assert_eq!(rows(&described.unusable), ["emergency route Sales"]);
    assert_eq!(described.site.emergency.len(), 2);

    let mut described = describe(database(), with_lines(), &facts());
    let refused = ["trunk 1", "emergency route 1", "number +61755501234"].map(refusal);
    described.leave_out(&refused);
    assert_eq!(described.site.trunks.len(), 2);
    assert_eq!(described.site.emergency.len(), 1);
    assert_eq!(described.site.numbers.len(), 3);
}

#[test]
fn a_number_that_leads_nowhere_is_not_in_use() {
    let mut gone = with_lines();
    gone.numbers[1].target = NumberTarget::Group(GroupId(9));
    gone.numbers[2].target = NumberTarget::Extension(extension_id(109));
    let mut described = describe(database(), gone, &facts());
    let names = [format!("number {MAIN}"), "number +61755501235".into()];
    assert_eq!(rows(&described.left_out), names);
    let nobody = Target::Say(Prompt::NotInUse);
    let targets: Vec<_> = described.site.numbers.iter().map(|it| &it.target).collect();
    assert_eq!(targets, [&Target::Say(Prompt::Closed), &nobody, &nobody]);
    // An engine that does not like even that gets it no more, but its line needs a main number.
    described.leave_out(&["+61755501235", MAIN].map(|it| refusal(&format!("number {it}"))));
    let numbers: Vec<_> = described
        .site
        .numbers
        .iter()
        .map(|it| it.number.as_str())
        .collect();
    assert_eq!(numbers, [OTHER, MAIN]);

    let mut nowhere = with_lines();
    nowhere.numbers[2].line = TrunkId(9);
    let described = describe(database(), nowhere, &facts());
    assert_eq!(described.site.numbers.len(), 2);
}

/// Voicemail is switched off for the extension.
#[test]
fn a_number_for_messages_rings_where_nobody_takes_them() {
    let row = "number +61755501235";
    let targets = |described: &Described| {
        let numbers = described.site.numbers.iter();
        numbers.map(|it| it.target.clone()).collect::<Vec<_>>()
    };
    let rings = Target::Extension(extension_id(102));
    let expected = [
        Target::Say(Prompt::Closed),
        Target::Extension(extension_id(101)),
        rings,
    ];
    let mut off = with_lines();
    off.extensions[1].takes_messages = false;
    let described = describe(database(), off, &facts());
    assert_eq!(rows(&described.left_out), [row]);
    assert_eq!(
        (targets(&described), described.unusable),
        (expected.to_vec(), vec![])
    );

    // Nobody can save it like that. They would read of it only afterwards.
    let mut off = with_lines();
    off.extensions[1].takes_messages = false;
    assert_eq!(rows(&broken(off).0), [row]);
    let mut off = with_lines();
    off.extensions[1].takes_messages = false;
    // Without a line, it is no number at all, and there is nothing to say about it.
    let no_lines = Facts {
        uses_lines: false,
        ..facts()
    };
    let described = describe(database(), off, &no_lines);
    assert_eq!(
        (described.left_out, described.site.numbers),
        (vec![], vec![])
    );
}

/// Somebody has lowered the setting since.
#[test]
fn nobody_gets_more_minutes_than_the_setting_allows() {
    let facts = Facts {
        most_minutes_a_day: Some(150),
        ..facts()
    };
    let mut office = with_lines();
    office.extensions[0].minutes_a_day = Some(151);
    office.extensions[1].minutes_a_day = Some(0);
    let described = describe(database(), office, &facts);
    let minutes = described.site.extensions.iter().map(|it| it.minutes_a_day);
    assert_eq!(minutes.collect::<Vec<_>>(), [Some(150), Some(0)]);
    let minutes = described.site.trunks.iter().map(|it| it.minutes_a_day);
    assert_eq!(minutes.collect::<Vec<_>>(), [150, 150]);
    let spending = described.site.spending.unwrap();
    let minutes = (spending.minutes_a_day, spending.extension_minutes_a_day);
    assert_eq!(minutes, (150, 100));
    assert_eq!(
        rows(&described.left_out),
        [
            "line Reception",
            "line Sales",
            "limits",
            "minutes of extension 101"
        ]
    );
    let rule = "Has 150 minutes a day and not 300: RUSTERISK_MOST_MINUTES_A_DAY allows no more.";
    assert_eq!(&*described.left_out[0].rule, rule);

    // Nobody can call outside before somebody has said for how long.
    let without = Stored {
        limits: None,
        ..with_lines()
    };
    let site = describe(database(), without, &facts).site;
    let spending = site.spending.unwrap();
    let minutes = (spending.minutes_a_day, spending.extension_minutes_a_day);
    assert_eq!((minutes, site.allowed), ((0, 0), Vec::new()));
}

/// Whatever is wrong with the number that an extension shows, its phones stay.
#[test]
fn a_number_that_nobody_can_see_is_left_out_alone() {
    let shows = |numbers: [Option<&str>; 2]| {
        let mut office = with_lines();
        for (extension, number) in office.extensions.iter_mut().zip(numbers) {
            extension.devices = vec![device(DeviceKind::Desk)];
            extension.shows = number.map(|number| FullNumber::parse(number).unwrap());
            extension.minutes_a_day = Some(60);
        }
        office
    };
    let shown = |described: &Described| {
        let extensions = described.site.extensions.iter();
        assert!(extensions.clone().all(|it| it.devices.len() == 1));
        assert!(extensions.clone().all(|it| it.minutes_a_day == Some(60)));
        let shown = extensions.map(|it| it.shows.as_ref().map(FullNumber::to_string));
        shown.collect::<Vec<_>>()
    };
    let second = "+61755501235";
    let both = || shows([Some(second), Some(OTHER)]);
    let described = describe(database(), both(), &facts());
    assert_eq!(described.left_out, []);
    assert_eq!(shown(&described), [Some(second.into()), Some(OTHER.into())]);

    // It is on no line, or its provider shows only the main number.
    let gone = shows([Some("+61755501299"), Some(OTHER)]);
    let mut nowhere = both();
    nowhere.lines[0].provider.shown_in = ShownIn::Nowhere;
    let mut no_line = both();
    no_line.numbers[2].line = TrunkId(9);
    let row = "shown by extension 101";
    // A number without a line is left out as well, in two steps.
    let number = "number +61755501235";
    for (office, expected) in [
        (gone, vec![row]),
        (nowhere, vec![row]),
        (no_line, vec![number, number, row]),
    ] {
        let described = describe(database(), office, &facts());
        assert_eq!(rows(&described.left_out), expected);
        assert_eq!(described.unusable, []);
        assert_eq!(shown(&described), [None, Some(OTHER.into())]);
    }

    // An engine that does not like it says the same.
    let mut described = describe(database(), both(), &facts());
    let row = |n| refusal(&format!("shown by extension {}", extension_id(n)));
    described.leave_out(&[row(102), row(109), refusal("shown by extension 102")]);
    assert_eq!(rows(&described.left_out), ["shown by extension 102"]);
    assert_eq!(shown(&described), [Some(second.into()), None]);

    // Without lines there is nobody to show it to, and nothing to say about it.
    let no_lines = Facts {
        uses_lines: false,
        ..facts()
    };
    let described = describe(database(), both(), &no_lines);
    assert_eq!(described.left_out, []);
    let extensions = described.site.extensions.iter();
    let own: Vec<_> = extensions
        .map(|it| (it.shows.clone(), it.minutes_a_day))
        .collect();
    assert_eq!(own, [(None, None), (None, None)]);
}

/// The rules count the routes. Without the first one, what is wrong with the second would look like
/// something new, and the first line could not be removed.
#[test]
fn a_route_is_known_by_its_line() {
    let mut both = with_lines();
    both.lines[1].callback = Some(extension_id(109));
    let mut one = with_lines();
    one.lines = vec![Line {
        callback: Some(extension_id(109)),
        ..one.lines.remove(1)
    }];
    one.numbers.truncate(1);
    let (before, _) = broken(both);
    let (after, names) = broken(one);
    assert_eq!(before, after);
    let row = names.name(after[0].clone()).row;
    assert_eq!(&*row, "emergency route Sales");
}

/// Open on Monday.
fn hours(id: u32, name: &str) -> Hours {
    Hours {
        id: ScheduleId(id),
        plan: HoursPlan {
            name: DisplayName::parse(name).unwrap(),
            zone: None,
            week: serde_json::from_value(serde_json::json!([
                {"day": "monday", "from": "08:30", "to": "17:00"},
            ]))
            .unwrap(),
            special: Vec::new(),
        },
    }
}

fn after_hours(stored: &mut Stored, at: usize, hours: u32, target: NumberTarget) {
    stored.numbers[at].when_closed = Some(WhenClosed {
        hours: ScheduleId(hours),
        target,
    });
}

#[test]
fn a_number_with_hours_leads_to_one_of_two_places() {
    let mut stored = with_lines();
    stored.hours = vec![hours(3, "Office")];
    after_hours(&mut stored, 1, 3, NumberTarget::Closed);
    let described = describe(database(), stored, &facts());
    assert_eq!((described.left_out, described.unusable), (vec![], vec![]));
    let site = described.site;
    let schedule = &site.schedules[..];
    assert_eq!(schedule.len(), 1);
    assert_eq!(
        (schedule[0].id, &*schedule[0].zone),
        (ScheduleId(3), "Australia/Brisbane")
    );
    let by_hours = Target::ByHours {
        schedule: ScheduleId(3),
        open: Box::new(Target::Extension(extension_id(101))),
        closed: Box::new(Target::Say(Prompt::Closed)),
    };
    assert_eq!(site.numbers[1].target, by_hours);

    // Without lines nothing comes of them.
    let mut stored = with_lines();
    stored.hours = vec![hours(3, "Office")];
    let no_lines = Facts {
        uses_lines: false,
        ..facts()
    };
    assert_eq!(describe(database(), stored, &no_lines).site.schedules, []);
}

/// A phone that rings is better than a call that reaches nobody.
#[test]
fn without_its_hours_a_number_goes_the_way_that_it_goes_when_they_are_open() {
    let rings = Target::Extension(extension_id(101));
    let mut stored = with_lines();
    after_hours(&mut stored, 1, 9, NumberTarget::Closed);
    let described = describe(database(), stored, &facts());
    assert_eq!(described.site.numbers[1].target, rings);

    // The engine does not take them.
    let mut stored = with_lines();
    stored.hours = vec![hours(3, "Office"), hours(4, "Shop")];
    after_hours(&mut stored, 1, 3, NumberTarget::Closed);
    after_hours(&mut stored, 2, 4, NumberTarget::NotInUse);
    let mut described = describe(database(), stored, &facts());
    described.leave_out(&[refusal("schedule 3")]);
    assert_eq!(rows(&described.left_out), ["hours Office"]);
    assert_eq!(described.site.schedules.len(), 1);
    assert_eq!(described.site.numbers[1].target, rings);
    let other = &described.site.numbers[2].target;
    assert!(matches!(other, Target::ByHours { .. }), "{other:?}");
}

#[test]
fn messages_after_hours_ring_where_nobody_takes_them() {
    let mut stored = with_lines();
    stored.hours = vec![hours(3, "Office")];
    after_hours(&mut stored, 1, 3, NumberTarget::Messages(extension_id(102)));
    stored.extensions[1].takes_messages = false;
    let described = describe(database(), stored, &facts());
    let Target::ByHours { open, closed, .. } = &described.site.numbers[1].target else {
        panic!("{:?}", described.site.numbers);
    };
    let at = |n| Target::Extension(extension_id(n));
    assert_eq!((&**open, &**closed), (&at(101), &at(102)));
    let named = [format!("number {MAIN}"), "number +61755501235".into()];
    assert_eq!(rows(&described.left_out), named);
}

#[test]
fn a_page_in_a_browser_goes_to_the_engine_and_where_pages_are_from() {
    use ::types::{Origin, limits::ORIGINS};

    use crate::db::PageAddress;

    let (desk, page) = (device(DeviceKind::Desk), device(DeviceKind::Browser));
    let address = |n: usize| PageAddress {
        origin: Origin::parse(&format!("https://office{n}.example.com")).unwrap(),
        created_at: SystemTime::UNIX_EPOCH,
    };
    let office = Stored {
        origins: (0..=ORIGINS).map(address).collect(),
        ..stored(vec![extension(101, vec![desk, page.clone()])])
    };
    let described = describe(database(), office, &facts());
    assert_eq!(described.unusable, []);
    let told = &described.site.extensions[0].devices[1];
    assert_eq!((&told.id, told.kind), (&page.username, DeviceKind::Browser));
    // It has no password, and nothing else that only a phone has.
    assert_eq!((&told.digest, told.connection_key), (&None, None));
    assert_eq!((told.can_wake, told.office), (false, None));
    // One more than there can be is left out, and the engine takes the rest.
    assert_eq!(described.site.origins.len(), ORIGINS);
    assert_eq!(described.site.origins[0], address(0).origin);
    let last = format!("address of pages {}", address(ORIGINS).origin);
    assert_eq!(rows(&described.left_out), [last.as_str()]);
    assert_eq!(check(&described.site), Ok(()));
}
