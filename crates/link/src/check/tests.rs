use types::{
    DeviceId, DeviceKind, ExtensionNumber, KeyHash, MailboxId, Net, Repeatable, TrunkId, limits,
};

use super::*;
use crate::{
    TrunkSignIn,
    sample::{largest, small},
};

/// What is wrong after one change to a site that follows every rule.
fn broken(change: impl FnOnce(&mut Site)) -> Vec<(String, String)> {
    let mut site = small();
    assert_eq!(check(&site), Ok(()));
    change(&mut site);
    let broken = check(&site).unwrap_err().into_iter();
    broken
        .map(|broken| (broken.row.into(), broken.rule.into()))
        .collect()
}

/// Exactly one rule is broken, by this row.
#[track_caller]
fn one(row: &str, rule: &str, change: impl FnOnce(&mut Site)) {
    assert_eq!(broken(change), [(row.to_owned(), rule.to_owned())]);
}

fn number(text: &str) -> ExtensionNumber {
    ExtensionNumber::parse(text).unwrap()
}

/// More extensions, each with so many desk phones.
fn grow(site: &mut Site, extensions: usize, devices: usize) {
    let mut random = Repeatable::new(9);
    let sample = site.extensions[0].clone();
    for n in 0..extensions {
        let phone = |_| Device {
            id: DeviceId::generate(&mut random),
            ..sample.devices[0].clone()
        };
        site.extensions.push(Extension {
            number: number(&(200_000 + n).to_string()),
            mailbox: None,
            devices: (0..devices).map(phone).collect(),
            ..sample.clone()
        });
    }
}

#[test]
fn whole_sites() {
    for (text, change) in [
        (
            "The format has to be 1.",
            (|site| site.format = 2) as fn(&mut Site),
        ),
        ("The format has to be 1.", |site| site.format = 0),
        ("There can be at most 500 extensions.", |site| {
            grow(site, 499, 0)
        }),
        ("There can be at most 1000 devices.", |site| {
            grow(site, 99, 10);
            grow_last(site, 9);
        }),
    ] {
        one("site", text, change);
    }
    // One fewer of each is allowed.
    let mut site = small();
    grow(&mut site, 498, 0);
    assert_eq!(check(&site), Ok(()));
    let mut site = small();
    grow(&mut site, 99, 10);
    grow_last(&mut site, 8);
    assert_eq!(check(&site), Ok(()));
}

/// One more extension, with a number that `grow` does not use.
fn grow_last(site: &mut Site, devices: usize) {
    let mut random = Repeatable::new(10);
    let sample = site.extensions[0].clone();
    let phone = |_| Device {
        id: DeviceId::generate(&mut random),
        ..sample.devices[0].clone()
    };
    site.extensions.push(Extension {
        number: number("300000"),
        mailbox: None,
        devices: (0..devices).map(phone).collect(),
        ..sample.clone()
    });
}

#[test]
fn time_zones() {
    let rule = "The time zone has to be a known one, such as Australia/Brisbane.";
    for zone in [
        "",
        "Brisbane",
        "../../etc/passwd",
        "/etc/localtime",
        "AEST-10",
        "+10:00",
    ] {
        one("site", rule, |site| site.zone = zone.into());
    }
    for zone in ["UTC", "Australia/Lord_Howe"] {
        let mut site = small();
        site.zone = zone.into();
        assert_eq!(check(&site), Ok(()), "{zone}");
    }
}

#[test]
fn extensions() {
    let row = "extension 102";
    one(row, "Each extension needs a number of its own.", |site| {
        site.extensions[0].number = number("102");
        site.emergency[0].callback = number("102");
    });
    one(row, "Each extension needs a mailbox of its own.", |site| {
        site.extensions[1].mailbox = Some(MailboxId(1));
    });
    one(row, "An extension can have at most 10 devices.", |site| {
        let mut random = Repeatable::new(9);
        let phone = site.extensions[0].devices[0].clone();
        site.extensions[1].devices.extend((0..10).map(|_| Device {
            id: DeviceId::generate(&mut random),
            ..phone.clone()
        }));
    });
}

#[test]
fn devices() {
    let (desk, app) = ("device d3f9c2a81b7e4d605", "device d0a1b2c3d4e5f6071");
    one(desk, "Each device needs an ID of its own.", |site| {
        site.extensions[1].devices[0].id = site.extensions[0].devices[0].id.clone();
    });
    one(app, "An app needs a connection key.", |site| {
        site.extensions[1].devices[0].connection_key = None;
    });
    one(desk, "Only an app can have a connection key.", |site| {
        site.extensions[0].devices[0].connection_key = Some(KeyHash::of("another"));
    });
    one(desk, "Only an app can be woken.", |site| {
        site.extensions[0].devices[0].can_wake = true;
    });
    one(app, "Each app needs a connection key of its own.", |site| {
        let first = &mut site.extensions[0].devices[0];
        first.kind = DeviceKind::App;
        first.connection_key = Some(KeyHash::of("example-key"));
    });
}

#[test]
fn trunks() {
    let row = "trunk 1";
    one("site", "There can be at most 10 trunks.", |site| {
        let trunk = site.trunks[0].clone();
        site.trunks.extend((2..=11).map(|n| Trunk {
            id: TrunkId(n),
            ..trunk.clone()
        }));
    });
    one(row, "Each trunk needs an ID of its own.", |site| {
        site.trunks.push(site.trunks[0].clone());
    });
    let too_long = ["a"; 128].join(".");
    let long_part = format!("{}.example.com", "a".repeat(64));
    for server in [
        "",
        "sip.example.com:5060",
        "sip.example.com.",
        "sip..example.com",
        "-sip.example.com",
        "sip example.com",
        "sip.example.com\r\nRoute: x",
        "sip_1.example.com",
        "bücher.example",
        "203.0.113",
        "203.0.113.256",
        "[2001:db8::1]",
        "2001:db8::1",
        &too_long,
        &long_part,
    ] {
        let rule = "The server has to be a host name or an IPv4 address.";
        one(row, rule, |site| site.trunks[0].server = server.into());
    }
    for server in [
        "trunk",
        "203.0.113.10",
        "3cx.example.com",
        "SIP.Example.com",
    ] {
        let mut site = small();
        site.trunks[0].server = server.into();
        assert_eq!(check(&site), Ok(()), "{server}");
    }
    one(row, "The port cannot be 0.", |site| {
        site.trunks[0].port = Some(0);
    });
    for count in [0, limits::NETWORKS_PER_TRUNK + 1] {
        let rule = "A trunk needs 1 to 50 networks of its provider.";
        one(row, rule, |site| {
            site.trunks[0].networks = vec![net("203.0.113.0/24"); count];
        });
    }
    let impossible = Net {
        bits: 33,
        ..net("203.0.113.0/24")
    };
    for network in [
        net("0.0.0.0/0"),
        net("128.0.0.0/7"),
        net("::/0"),
        impossible,
    ] {
        let rule = "A network of a provider needs a length of at least /8.";
        one(row, rule, |site| site.trunks[0].networks.push(network));
    }
    for calls in [0, 101, u16::MAX] {
        one(row, "A trunk takes 1 to 100 calls at once.", |site| {
            site.trunks[0].calls = calls;
        });
    }
    for area_code in ["", "7", "77", "00", "007", "0a", "+61"] {
        let rule = "The area code is a 0 and one more digit, such as 07.";
        one(row, rule, |site| {
            site.trunks[0].area_code = area_code.into()
        });
    }
}

fn net(text: &str) -> Net {
    text.parse().unwrap()
}

#[test]
fn users_of_trunks() {
    let sign_in = |site: &mut Site, user: &str| {
        let old = site.trunks[0].sign_in.take().unwrap();
        site.trunks[0].sign_in = Some(TrunkSignIn {
            user: user.into(),
            ..old
        });
    };
    let too_long = "a".repeat(129);
    for user in ["", "a b", "a\"b", "a\\b", "<a>", "a\r\nb", "ä", &too_long] {
        let [(row, rule)] = &broken(|site| sign_in(site, user))[..] else {
            panic!("{user:?}");
        };
        assert_eq!(row, "trunk 1");
        assert!(rule.starts_with("The user name is 1 to 128 letters"));
    }
    for user in ["0733334444", "anna@example.com", "+61733334444", "a;b=c"] {
        let mut site = small();
        sign_in(&mut site, user);
        assert_eq!(check(&site), Ok(()), "{user}");
    }
}

#[test]
fn emergency_routes() {
    let row = "emergency route 1";
    one(row, "The trunk has to exist.", |site| {
        site.emergency[0].trunk = TrunkId(2);
    });
    one(
        "emergency route 2",
        "Each trunk can have one route.",
        |site| {
            site.emergency.push(site.emergency[0].clone());
        },
    );
    one(row, "The extension for calls back has to exist.", |site| {
        site.emergency[0].callback = number("103");
    });
    for shows in [
        "",
        "101",
        "+1234567",
        "1234567890123456",
        "07 3333 4444",
        "07333344\n4",
        "++6173333444",
    ] {
        let rule = "The caller number is 8 to 15 digits, with or without a + in front.";
        one(row, rule, |site| site.emergency[0].shows = shows.into());
    }
    let mut site = small();
    site.emergency.clear();
    assert_eq!(check(&site), Ok(()), "a site can be without a route");

    // Eleven routes need eleven trunks or use one twice, so this never comes alone.
    let broken = broken(|site| {
        let route = site.emergency[0].clone();
        site.emergency.resize(11, route);
    });
    let rule = "There can be at most 10 emergency routes.";
    assert_eq!(broken[0], ("site".into(), rule.into()));
}

/// The server leaves out what is broken, so that a removed phone still reaches the engine.
#[test]
fn without_the_broken_rows_the_rest_is_good() {
    let mut site = small();
    grow(&mut site, 3, 2);
    site.extensions[2].devices[1].id = site.extensions[0].devices[0].id.clone();
    site.extensions[3].number = number("102");
    let broken = check(&site).unwrap_err();
    let rows: Vec<&str> = broken.iter().map(|broken| &*broken.row).collect();
    assert_eq!(rows, ["device d3f9c2a81b7e4d605", "extension 102"]);
    site.extensions[2].devices.remove(1);
    site.extensions.remove(3);
    assert_eq!(check(&site), Ok(()));
}

#[test]
fn an_empty_site_and_the_largest_one() {
    let empty = Site {
        extensions: Vec::new(),
        trunks: Vec::new(),
        emergency: Vec::new(),
        ..small()
    };
    assert_eq!(check(&empty), Ok(()));
    assert_eq!(check(&largest()), Ok(()));
}
