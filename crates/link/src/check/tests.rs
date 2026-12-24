use std::{
    net::Ipv4Addr,
    time::{Duration, Instant},
};

use types::{
    CountryCode, DeviceId, DeviceKind, ExtensionNumber, FullNumber, KeyHash, MailboxId, Net,
    NumberKind, OfficeId, Origin, Repeatable, SipDigest, TrunkId, limits,
};

use super::*;
use crate::{
    Day, Open, Prompt, SpecialDay, Spending, TimeOfDay, TrunkSignIn,
    sample::{full_number, largest, long_target, random, small},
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

/// Still a good site after this change.
#[track_caller]
fn good(change: impl FnOnce(&mut Site)) {
    let mut site = small();
    change(&mut site);
    assert_eq!(check(&site), Ok(()));
}

fn number(text: &str) -> ExtensionNumber {
    ExtensionNumber::parse(text).unwrap()
}

fn full(text: &str) -> FullNumber {
    FullNumber::parse(text).unwrap()
}

fn net(text: &str) -> Net {
    text.parse().unwrap()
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

/// So many trunks, each with a number.
fn grow_trunks(site: &mut Site, count: usize) {
    for n in site.trunks.len()..count {
        let id = TrunkId(u32::try_from(100 + n).unwrap());
        site.numbers.push(OutsideNumber {
            number: full_number(n),
            trunk: id,
            ..site.numbers[1].clone()
        });
        site.trunks.push(Trunk {
            id,
            our_port: limits::TRUNK_PORTS.start() + u16::try_from(n).unwrap(),
            main_number: full_number(n),
            ..site.trunks[0].clone()
        });
    }
}

/// So many offices, each with a network.
fn grow_offices(site: &mut Site, count: usize) {
    for n in site.offices.len()..count {
        site.offices.push(Office {
            id: OfficeId(u32::try_from(100 + n).unwrap()),
            networks: vec![net(&format!("10.{n}.0.0/16"))],
            ..site.offices[0].clone()
        });
    }
}

fn by_hours(open: Target, closed: Target) -> Target {
    Target::ByHours {
        schedule: ScheduleId(1),
        open: Box::new(open),
        closed: Box::new(closed),
    }
}

/// Takes so many steps, all of them in this row.
fn steps(count: usize) -> Target {
    (1..count).fold(Target::Say(Prompt::Closed), |target, _| {
        by_hours(Target::Say(Prompt::NotInUse), target)
    })
}

#[test]
fn whole_sites() {
    for (text, change) in [
        (
            "The format has to be 1.",
            (|site| site.format = 2) as fn(&mut Site),
        ),
        ("The format has to be 1.", |site| site.format = 0),
        (
            "The revision is too high, so no later one could follow.",
            |site| site.revision = limits::LAST_REVISION + 1,
        ),
        ("There can be at most 500 extensions.", |site| {
            grow(site, 499, 0)
        }),
        ("There can be at most 1000 devices.", |site| {
            grow(site, 99, 10);
            grow_last(site, 8);
        }),
        ("There can be at most 10 offices.", |site| {
            grow_offices(site, 11)
        }),
        ("There can be at most 500 numbers.", |site| {
            let sample = site.numbers[1].clone();
            site.numbers.extend((0..499).map(|n| OutsideNumber {
                number: full_number(n),
                ..sample.clone()
            }));
        }),
        ("There can be at most 50 groups.", |site| {
            let sample = site.groups[0].clone();
            site.groups.extend((2..=51).map(|n| Group {
                id: GroupId(n),
                number: None,
                ..sample.clone()
            }));
        }),
        ("There can be at most 50 schedules.", |site| {
            let sample = site.schedules[0].clone();
            site.schedules.extend((2..=51).map(|n| Schedule {
                id: ScheduleId(n),
                ..sample.clone()
            }));
        }),
        ("There can be at most 10 origins.", |site| {
            let origin = |n| Origin::parse(&format!("https://office.example.com:{n}")).unwrap();
            site.origins.extend((1..=10).map(origin));
        }),
        ("Each origin can be there once.", |site| {
            site.origins.push(site.origins[0].clone());
        }),
        ("Each kind of number can be allowed once.", |site| {
            site.allowed.push(NumberKind::Mobile);
        }),
        ("Each country can be there once.", |site| {
            let country = CountryCode::parse("NZ").unwrap();
            site.spending.as_mut().unwrap().overseas.push(country);
        }),
        (
            "With a trunk, the site needs limits for the minutes of a day.",
            |site| site.spending = None,
        ),
    ] {
        one("site", text, change);
    }
    good(|site| site.revision = limits::LAST_REVISION);
    // One fewer of each is allowed. The largest site has the most of everything else.
    good(|site| grow(site, 498, 0));
    good(|site| {
        grow(site, 99, 10);
        grow_last(site, 7);
    });
    // Without a trunk, nobody has to think of limits.
    good(|site| {
        site.trunks.clear();
        site.numbers.clear();
        site.emergency.clear();
        site.extensions[0].shows = None;
        site.spending = None;
        site.allowed.clear();
        site.origins.clear();
    });
    // Whether this program knows a country is decided when somebody calls.
    good(|site| {
        let unknown = CountryCode::parse("XX").unwrap();
        let nothing = Spending {
            minutes_a_day: 0,
            extension_minutes_a_day: 5000,
            overseas_minutes_a_day: 0,
            overseas: vec![unknown],
        };
        site.spending = Some(nothing);
        site.extensions[1].minutes_a_day = Some(0);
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
        one("schedule 1", rule, |site| {
            site.schedules[0].zone = zone.into()
        });
    }
    for zone in ["UTC", "Australia/Lord_Howe"] {
        good(|site| {
            site.zone = zone.into();
            site.schedules[0].zone = zone.into();
        });
    }
}

#[test]
fn offices() {
    let row = "office 1";
    let rule = "The area code has to be 02, 03, 07 or 08.";
    for area_code in [
        "", "7", "77", "00", "01", "04", "05", "06", "09", "007", "0a", "+61",
    ] {
        one(row, rule, |site| {
            site.offices[0].area_code = area_code.into()
        });
    }
    for area_code in ["02", "03", "07", "08"] {
        good(|site| site.offices[0].area_code = area_code.into());
    }
    let many = |count| -> Vec<Net> { (0..count).map(|n| net(&format!("10.0.{n}.0/24"))).collect() };
    one(row, "An office can have at most 50 networks.", |site| {
        site.offices[0].networks = many(51);
    });
    good(|site| site.offices[0].networks = many(50));

    // The networks decide who is where, so one office needs none, and several need them all.
    good(|site| site.offices[0].networks.clear());
    let rule = "With several offices, each needs the networks of its phones.";
    one(row, rule, |site| {
        grow_offices(site, 2);
        site.offices[0].networks.clear();
    });
    one("office 101", rule, |site| {
        grow_offices(site, 2);
        site.offices[1].networks.clear();
    });
    good(|site| grow_offices(site, 10));

    let rule = "The networks of two offices cannot overlap.";
    for network in ["192.168.1.0/24", "192.168.0.0/16", "192.168.1.77/32"] {
        one("office 102", rule, |site| {
            grow_offices(site, 3);
            site.offices[2].networks.push(net(network));
        });
    }
    // Within one office it does no harm.
    good(|site| {
        grow_offices(site, 2);
        site.offices[0].networks.push(net("192.168.0.0/16"));
    });

    let broken = broken(|site| {
        grow_offices(site, 2);
        site.offices[1].id = OfficeId(1);
    });
    let rule = "Each office needs an ID of its own.";
    assert_eq!(broken, [(row.to_owned(), rule.to_owned())]);
    let broken = broken_without_offices();
    let rules: Vec<&str> = broken.iter().map(|(_, rule)| &**rule).collect();
    let expected = [
        "There has to be at least one office.",
        "The office has to exist.",
    ];
    assert_eq!(rules, expected);
}

fn broken_without_offices() -> Vec<(String, String)> {
    broken(|site| site.offices.clear())
}

#[test]
fn extensions() {
    let row = "extension 102";
    one(row, "Each extension needs a number of its own.", |site| {
        site.extensions.push(Extension {
            devices: Vec::new(),
            ..site.extensions[1].clone()
        });
    });
    one(row, "Each extension needs a mailbox of its own.", |site| {
        site.extensions[1].mailbox = Some(MailboxId(1));
    });
    let add = |site: &mut Site, count: usize| {
        let mut random = Repeatable::new(9);
        let phone = site.extensions[0].devices[0].clone();
        let phones = (0..count).map(|_| Device {
            id: DeviceId::generate(&mut random),
            ..phone.clone()
        });
        site.extensions[1].devices.extend(phones);
    };
    let rule = "An extension can have at most 10 devices.";
    one(row, rule, |site| add(site, 9));
    good(|site| add(site, 8));
}

/// Nobody may show a number that is not theirs.
#[test]
fn numbers_that_an_extension_shows() {
    let row = "extension 102";
    let shows = |number: &str| {
        let number = full(number);
        |site: &mut Site| site.extensions[1].shows = Some(number)
    };
    good(shows("+61733334444"));
    good(shows("+61733335555"));
    let rule = "The number that it shows has to be one of the site.";
    one(row, rule, shows("+61733336666"));
    let rule = "A 13, 1300, 1800 or 190 number only takes calls, so it cannot be shown.";
    for number in ["+61131234", "+611300975707", "+611800160401"] {
        let add = |site: &mut Site| {
            site.numbers[1].number = full(number);
        };
        // The site can have one, but nobody can show it.
        good(add);
        one(row, rule, |site| {
            add(site);
            shows(number)(site);
        });
    }
    // Whatever we say, this trunk shows its main number.
    let rule = "The trunk of the number that it shows always shows its main number.";
    one(row, rule, |site| {
        site.trunks[0].shown_in = ShownIn::Nowhere;
        shows("+61733335555")(site);
    });
    good(|site| {
        site.trunks[0].shown_in = ShownIn::Nowhere;
        shows("+61733334444")(site);
    });
}

#[test]
fn devices() {
    let (desk, app) = ("device d3f9c2a81b7e4d605", "device d0a1b2c3d4e5f6071");
    let browser = "device d9b8a7f6e5d4c3b2a";
    one(app, "Each device needs an ID of its own.", |site| {
        let extensions = &mut site.extensions;
        extensions[0].devices[0].id = extensions[1].devices[0].id.clone();
    });
    one(app, "An app needs a connection key.", |site| {
        site.extensions[1].devices[0].connection_key = None;
    });
    let rule = "Only an app can have a connection key.";
    one(desk, rule, |site| {
        site.extensions[0].devices[0].connection_key = Some(KeyHash::of("another"));
    });
    one(browser, rule, |site| {
        site.extensions[1].devices[1].connection_key = Some(KeyHash::of("another"));
    });
    let rule = "Only an app can be woken.";
    one(desk, rule, |site| {
        site.extensions[0].devices[0].can_wake = true;
    });
    one(browser, rule, |site| {
        site.extensions[1].devices[1].can_wake = true;
    });
    one(app, "Each app needs a connection key of its own.", |site| {
        let first = &mut site.extensions[0].devices[0];
        first.kind = DeviceKind::App;
        first.connection_key = Some(KeyHash::of("example-key"));
    });
    for (row, extension) in [(desk, 0), (app, 1)] {
        one(row, "A phone needs a password.", |site| {
            site.extensions[extension].devices[0].digest = None;
        });
    }
    one(browser, "A browser cannot have a password.", |site| {
        let digest = site.extensions[0].devices[0].digest.clone();
        site.extensions[1].devices[1].digest = digest;
    });
    let add_browser = |site: &mut Site, extension: usize| {
        let another = Device {
            id: DeviceId::parse("dffffffffffffffff").unwrap(),
            ..site.extensions[1].devices[1].clone()
        };
        site.extensions[extension].devices.push(another);
    };
    let rule = "An extension can have one browser.";
    one("device dffffffffffffffff", rule, |site| {
        add_browser(site, 1)
    });
    good(|site| add_browser(site, 0));
}

#[test]
fn trunks() {
    let row = "trunk 1";
    one("site", "There can be at most 20 trunks.", |site| {
        grow_trunks(site, 21)
    });
    good(|site| grow_trunks(site, 20));
    one(row, "Each trunk needs an ID of its own.", |site| {
        site.trunks.push(Trunk {
            our_port: 5063,
            ..site.trunks[0].clone()
        });
    });
    one(row, "The office has to exist.", |site| {
        site.trunks[0].office = OfficeId(2);
    });
    let longest = ["a"; 127].join(".");
    let too_long = format!("a{longest}");
    let longest_part = format!("{}.example.com", "a".repeat(63));
    let too_long_part = format!("a{longest_part}");
    for host in [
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
        &too_long_part,
    ] {
        let rule = "The server has to be a host name or an IPv4 address.";
        one(row, rule, |site| site.trunks[0].server = host.into());
        let rule = "The domain has to be a host name or an IPv4 address.";
        one(row, rule, |site| site.trunks[0].domain = Some(host.into()));
    }
    for host in [
        "trunk",
        "203.0.113.10",
        "3cx.example.com",
        "SIP.Example.com",
        &longest,
        &longest_part,
    ] {
        good(|site| {
            site.trunks[0].server = host.into();
            site.trunks[0].domain = Some(host.into());
        });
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
    for network in ["10.0.0.0/8", "203.0.113.10/32", "2001:db8::1/128"] {
        good(|site| site.trunks[0].networks.push(net(network)));
    }
    for calls in [0, 101, u16::MAX] {
        one(row, "A trunk takes 1 to 100 calls at once.", |site| {
            site.trunks[0].calls = calls;
        });
    }
    one(row, "A trunk needs at least one minute a day.", |site| {
        site.trunks[0].minutes_a_day = 0;
    });
    for (calls, minutes_a_day) in [(1, 1), (100, u32::MAX)] {
        good(|site| {
            site.trunks[0].calls = calls;
            site.trunks[0].minutes_a_day = minutes_a_day;
        });
    }
}

#[test]
fn ports_of_ours() {
    for port in [0, 5060, 5061, 5082, 10000] {
        let rule = "Our port has to be from 5062 to 5081.";
        one("trunk 1", rule, |site| site.trunks[0].our_port = port);
    }
    good(|site| site.trunks[0].our_port = 5081);
    one("trunk 101", "Each trunk needs a port of its own.", |site| {
        grow_trunks(site, 2);
        site.trunks[1].our_port = 5062;
    });
}

#[test]
fn main_numbers() {
    let rule = "The main number has to be one of the numbers on this trunk.";
    one("trunk 1", rule, |site| {
        site.trunks[0].main_number = full("+61733336666");
    });
    // On another trunk it is not enough.
    one("trunk 101", rule, |site| {
        grow_trunks(site, 2);
        site.trunks[1].main_number = full("+61733335555");
    });
    let rule = "A 13, 1300, 1800 or 190 number only takes calls, so it cannot be shown.";
    one("trunk 1", rule, |site| {
        site.numbers[1].number = full("+611300975707");
        site.trunks[0].main_number = full("+611300975707");
    });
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
    let from_user = |site: &mut Site, user: &str| site.trunks[0].from_user = Some(user.into());
    let too_long = "a".repeat(129);
    for user in ["", "a b", "a\"b", "a\\b", "<a>", "a\r\nb", "ä", &too_long] {
        for broken in [
            broken(|site| sign_in(site, user)),
            broken(|site| from_user(site, user)),
        ] {
            let [(row, rule)] = &broken[..] else {
                panic!("{user:?}");
            };
            assert_eq!(row, "trunk 1");
            assert!(rule.starts_with("A user name is 1 to 128 letters"));
        }
    }
    let longest = "a".repeat(128);
    for user in [
        "7",
        "0733334444",
        "anna@example.com",
        "+61733334444",
        "a;b=c",
        &longest,
    ] {
        good(|site| {
            sign_in(site, user);
            from_user(site, user);
        });
    }
}

#[test]
fn numbers() {
    let row = "number +61733335555";
    one(row, "Each number can be there once.", |site| {
        site.numbers.push(site.numbers[1].clone());
    });
    one(row, "The trunk has to exist.", |site| {
        site.numbers[1].trunk = TrunkId(2);
    });
    // The page warns of this, because the table of countries is not for `check`.
    for number in ["+61733334444", "+870123456789", "+61190012345"] {
        good(|site| site.numbers[1].if_unreachable = Some(full(number)));
    }
}

#[test]
fn targets() {
    let row = "number +61733335555";
    let to = |target: Target| |site: &mut Site| site.numbers[1].target = target;
    let nobody = || Target::Extension(number("103"));
    let hours = |schedule| Target::ByHours {
        schedule: ScheduleId(schedule),
        open: Box::new(Target::Say(Prompt::NotInUse)),
        closed: Box::new(Target::Messages(number("101"))),
    };
    let rule = "What a call goes to has to exist.";
    for target in [
        nobody(),
        Target::Group(GroupId(2)),
        Target::Messages(number("103")),
        hours(2),
        by_hours(nobody(), Target::Say(Prompt::Closed)),
        by_hours(Target::Say(Prompt::Closed), nobody()),
    ] {
        one(row, rule, to(target.clone()));
        one("group 1", rule, |site| site.groups[0].then = Some(target));
    }
    good(to(hours(1)));

    let rule = "An extension that takes messages needs a mailbox.";
    let messages = || Target::Messages(number("102"));
    one(row, rule, to(messages()));
    one(row, rule, to(by_hours(messages(), messages())));
    one("group 1", rule, |site| {
        site.groups[0].then = Some(messages())
    });
}

/// Five steps at most, and a group is one as well.
#[test]
fn how_far_a_call_can_go() {
    let row = "number +61733335555";
    let rule = "A call can take at most 5 steps, and cannot come back to where it was.";
    let to = |target: Target| |site: &mut Site| site.numbers[1].target = target;
    good(to(steps(5)));
    one(row, rule, to(steps(6)));
    // As deep as JSON can be. Each step has two ways, and nobody looks at all of them.
    one(row, rule, to(steps(100)));
    one(row, rule, to(long_with_a_known_schedule(8)));

    // The other number gets to the group in its second step.
    let through_group = |count: usize| {
        move |site: &mut Site| {
            site.groups[0].then = Some(steps(count));
            site.numbers[1].target = steps(1);
        }
    };
    good(through_group(3));
    // Too far for whoever calls the number, and not for whoever dials the group.
    one("number +61733334444", rule, through_group(4));
    let found = broken(through_group(5));
    let rows: Vec<&str> = found.iter().map(|(row, _)| &**row).collect();
    assert_eq!(rows, ["number +61733334444", "group 1"]);
}

/// `long_target` names a schedule of the largest site.
fn long_with_a_known_schedule(count: usize) -> Target {
    fn change(target: Target) -> Target {
        match target {
            Target::ByHours { open, closed, .. } => by_hours(change(*open), change(*closed)),
            _ => Target::Say(Prompt::Closed),
        }
    }
    change(long_target(count))
}

#[test]
fn circles() {
    let rule = "A call can take at most 5 steps, and cannot come back to where it was.";
    let circles: [fn(&mut Site); 3] = [
        |site| site.groups[0].then = Some(Target::Group(GroupId(1))),
        |site| {
            let back = by_hours(Target::Group(GroupId(1)), Target::Say(Prompt::Closed));
            site.groups[0].then = Some(back);
        },
        |site| {
            site.groups[0].then = Some(Target::Group(GroupId(2)));
            site.groups.push(Group {
                id: GroupId(2),
                number: None,
                then: Some(Target::Group(GroupId(1))),
                ..site.groups[0].clone()
            });
        },
    ];
    for change in circles {
        let broken = broken(change);
        assert!(broken.iter().all(|(_, found)| found == rule), "{broken:?}");
        assert_eq!(broken[0].0, "number +61733334444");
        assert_eq!(broken[1].0, "group 1");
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
    // A site can be without a route.
    good(|site| site.emergency.clear());

    // Once there are too many, nobody looks at each of them.
    let rule = "There can be at most 20 emergency routes.";
    one("site", rule, |site| {
        let route = site.emergency[0].clone();
        site.emergency.resize(limits::TRUNKS + 1, route);
    });
}

/// The engine runs `check` too, and must not stand still for a server that went wrong. This is
/// about as much as fits into a message.
#[test]
fn far_too_many_networks_are_refused_at_once() {
    let started = Instant::now();
    let found = broken(|site| {
        grow_offices(site, 2);
        for (first, office) in [0x0b00_0000_u32, 0x0c00_0000]
            .into_iter()
            .zip(&mut site.offices)
        {
            let network = |n| Net {
                address: Ipv4Addr::from(first + n).into(),
                bits: 32,
            };
            office.networks = (0..90_000).map(network).collect();
        }
    });
    let rules: Vec<_> = found.iter().map(|(_, rule)| &**rule).collect();
    assert_eq!(rules, ["An office can have at most 50 networks."; 2]);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn groups() {
    let row = "group 1";
    let add = |site: &mut Site, id, number| {
        site.groups.push(Group {
            id: GroupId(id),
            number,
            ..site.groups[0].clone()
        });
    };
    one(row, "Each group needs an ID of its own.", |site| {
        add(site, 1, None)
    });
    let rule = "The number of a group cannot be that of another group or of an extension.";
    one("group 2", rule, |site| add(site, 2, Some(number("600"))));
    one("group 2", rule, |site| add(site, 2, Some(number("102"))));
    good(|site| {
        add(site, 2, None);
        add(site, 3, None);
        add(site, 4, Some(number("601")));
    });

    let members = |site: &mut Site, count: usize| {
        grow(site, count, 0);
        let new = site.extensions.iter().skip(2);
        site.groups[0].members = new.map(|it| it.number.clone()).collect();
    };
    for count in [0, 33] {
        one(row, "A group has 1 to 32 members.", |site| {
            members(site, count)
        });
    }
    for count in [1, 32] {
        good(|site| members(site, count));
    }
    let rule = "Each member of a group has to be an extension.";
    // A group in a group is none either.
    for member in ["103", "600"] {
        one(row, rule, |site| {
            site.groups[0].members.push(number(member))
        });
    }
    one(row, "Each member can be in a group once.", |site| {
        site.groups[0].members.push(number("101"));
    });
    for seconds in [0, 4, 121, 255] {
        one(row, "A group rings for 5 to 120 seconds.", |site| {
            site.groups[0].seconds = seconds;
        });
    }
    for seconds in [5, 120] {
        good(|site| site.groups[0].seconds = seconds);
    }
    good(|site| site.groups[0].then = None);
}

#[test]
fn schedules() {
    let row = "schedule 1";
    let time = |text| TimeOfDay::parse(text).unwrap();
    let hours = |from, to| Hours {
        from: time(from),
        to: time(to),
    };
    one(row, "Each schedule needs an ID of its own.", |site| {
        site.schedules.push(site.schedules[0].clone());
    });
    let week = |count| {
        let hours = hours("08:00", "09:00");
        let day = Day::Sunday;
        move |site: &mut Site| site.schedules[0].week = vec![Open { day, hours }; count]
    };
    one(row, "A week can have at most 21 openings.", week(22));
    good(week(21));
    good(week(0));
    let special = |days: i8, openings: usize| {
        let open = vec![hours("08:00", "09:00"); openings];
        let days = (0..days).map(|n| SpecialDay {
            date: jiff::civil::date(2027, 1 + n / 28, 1 + n % 28),
            open: open.clone(),
        });
        let days: Vec<_> = days.collect();
        |site: &mut Site| site.schedules[0].special = days
    };
    one(row, "There can be at most 50 special days.", special(51, 0));
    good(special(50, 3));
    let rule = "A special day can have at most 3 openings.";
    one(row, rule, special(1, 4));
    one(row, "Each special day can be there once.", |site| {
        let day = SpecialDay {
            open: vec![hours("08:00", "09:00")],
            ..site.schedules[0].special[0].clone()
        };
        site.schedules[0].special.push(day);
    });
    let rule = "An opening has to begin before it ends. Past midnight, it needs two.";
    for (from, to) in [("17:00", "08:30"), ("08:30", "08:30"), ("24:00", "24:00")] {
        one(row, rule, |site| {
            site.schedules[0].week[0].hours = hours(from, to);
        });
        one(row, rule, |site| {
            site.schedules[0].special[0].open = vec![hours(from, to)];
        });
    }
    for (from, to) in [("00:00", "24:00"), ("08:30", "08:31")] {
        good(|site| {
            site.schedules[0].week[0].hours = hours(from, to);
            site.schedules[0].special[0].open = vec![hours(from, to)];
        });
    }
}

/// The server leaves out what is broken, so that a removed phone still reaches the engine.
#[test]
fn without_the_broken_rows_the_rest_is_good() {
    let mut site = small();
    grow(&mut site, 3, 2);
    site.extensions[2].devices[1].id = site.extensions[0].devices[0].id.clone();
    site.extensions[3].number = number("102");
    site.groups.push(Group {
        id: GroupId(2),
        number: Some(number("101")),
        ..site.groups[0].clone()
    });
    let broken = check(&site).unwrap_err();
    let rows: Vec<&str> = broken.iter().map(|broken| &*broken.row).collect();
    let expected = ["device d3f9c2a81b7e4d605", "extension 102", "group 2"];
    assert_eq!(rows, expected);
    site.extensions[2].devices.remove(1);
    site.extensions.remove(3);
    site.groups.remove(1);
    assert_eq!(check(&site), Ok(()));
}

#[test]
fn a_site_with_nothing_in_it_the_largest_one_and_many_others() {
    let empty = Site::empty(small().database);
    let broken = check(&empty).unwrap_err();
    assert_eq!(broken.len(), 1, "{broken:?}");
    let offices = small().offices;
    assert_eq!(check(&Site { offices, ..empty }), Ok(()));
    assert_eq!(check(&largest()), Ok(()));
    for seed in 0..500 {
        assert_eq!(check(&random(seed)), Ok(()), "{seed}");
    }
}

/// What a password would be made of never comes back in a rule.
#[test]
fn no_rule_quotes_a_secret() {
    let mut site = small();
    site.trunks[0].sign_in = None;
    site.extensions[1].devices[1].digest = SipDigest::parse(&"ab".repeat(16)).ok();
    let text = format!("{:?}", check(&site));
    assert!(!text.contains("abab"), "{text}");
}
