use std::time::SystemTime;

use ::types::limits::{DEVICES, DEVICES_PER_EXTENSION, EXTENSIONS};

use super::*;
use crate::{
    db::Mailbox,
    types::{
        ConnectionKey, DeviceId, DisplayName, ExtensionNumber, SipDigest, new_device_id,
        new_password,
    },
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
        has_voicemail: true,
    }
}

fn device(kind: DeviceKind) -> Device {
    let username = new_device_id();
    Device {
        digest: SipDigest::new(&username, &new_password()),
        username,
        kind,
        name: None,
        platform: None,
        connection_key: match kind {
            DeviceKind::App => Some(ConnectionKey::generate().hash()),
            DeviceKind::Desk | DeviceKind::Browser => None,
        },
        woken_by: None,
        created_at: SystemTime::UNIX_EPOCH,
    }
}

fn extension(n: u32, devices: Vec<Device>) -> Extension {
    Extension {
        number: ExtensionNumber::parse(&n.to_string()).unwrap(),
        name: DisplayName::parse("Reception").unwrap(),
        devices,
        mailbox: Some(Mailbox {
            id: MailboxId(n),
            on: true,
            desk_listening: false,
        }),
        nearly_full: false,
    }
}

fn stored(extensions: Vec<Extension>) -> Stored {
    Stored {
        extensions,
        has_phones: true,
        problems: Vec::new(),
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
    assert_eq!(reception.mailbox, Some(MailboxId(101)));
    let expected = [
        // Anyone could pick up a desk phone, and here someone has forbidden it.
        (&desk, false, false),
        (&app, true, true),
        // There is no key for its pushes.
        (&other, false, true),
    ];
    assert_eq!(reception.devices.len(), expected.len());
    for (sent, (device, can_wake, may_listen)) in reception.devices.iter().zip(expected) {
        assert_eq!(sent.id, device.username);
        assert_eq!(sent.kind, device.kind);
        assert_eq!(sent.digest.as_ref(), Some(&device.digest));
        assert_eq!(sent.connection_key, device.connection_key);
        assert_eq!((sent.can_wake, sent.may_listen), (can_wake, may_listen));
    }
    assert!(!format!("{site:?}").contains("Sam"));
}

#[test]
fn voicemail_follows_its_settings() {
    let describe_with = |on, desk_listening, has_voicemail| {
        let devices = vec![device(DeviceKind::Desk), device(DeviceKind::App)];
        let mut extension = extension(101, devices);
        extension.mailbox = Some(Mailbox {
            id: MailboxId(5),
            on,
            desk_listening,
        });
        let facts = Facts {
            has_voicemail,
            ..facts()
        };
        let mut site = describe(database(), stored(vec![extension]), &facts).site;
        let extension = site.extensions.remove(0);
        let may_listen = extension.devices.iter().map(|device| device.may_listen);
        (extension.mailbox, may_listen.collect::<Vec<_>>())
    };
    let five = Some(MailboxId(5));
    assert_eq!(describe_with(true, true, true), (five, vec![true, true]));
    assert_eq!(describe_with(true, false, true), (five, vec![false, true]));
    // Older messages can be heard even so.
    assert_eq!(describe_with(false, true, true), (None, vec![true, true]));
    // The engine takes no messages yet.
    assert_eq!(describe_with(true, true, false), (None, vec![false; 2]));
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
    let mut same_mailbox = extension(103, vec![device(DeviceKind::Desk)]);
    same_mailbox.mailbox = extension(101, Vec::new()).mailbox;
    let extensions = vec![
        extension(101, vec![good.clone(), no_key.clone(), first.clone()]),
        extension(102, vec![same_key.clone()]),
        same_mailbox,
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
    let broken = |row: &str| Broken {
        row: row.into(),
        rule: "Not like this.".into(),
    };
    let phone = device(DeviceKind::Desk);
    let row = format!("device {}", phone.username);
    let mut from_database = stored(vec![
        extension(101, vec![phone]),
        extension(102, Vec::new()),
        extension(103, Vec::new()),
    ]);
    from_database.problems = vec![broken("extension 5")];
    let refused = [
        broken("extension 102"),
        broken(&row),
        // Gone since, or nothing that could be left out.
        broken("extension 104"),
        broken("site"),
        broken("trunk t0123456789abcdef"),
    ];
    let mut described = describe(database(), from_database, &facts());
    described.leave_out(&refused);
    assert_eq!(numbers(&described.site), ["101", "103"]);
    assert_eq!(described.site.extensions[0].devices, []);
    let left_out = rows(&described.left_out);
    assert_eq!(left_out, ["extension 5", "extension 102", row.as_str()]);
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
    assert_eq!(broken(fine), []);
    let phone = device(DeviceKind::Desk);
    let twice = stored(vec![
        extension(101, vec![phone.clone()]),
        extension(102, vec![phone.clone()]),
    ]);
    assert_eq!(rows(&broken(twice)), [format!("device {}", phone.username)]);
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
