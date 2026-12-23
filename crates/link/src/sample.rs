//! Sites for the tests.

use types::{
    DatabaseId, DeviceId, DeviceKind, DisplayName, ExtensionNumber, KeyHash, MailboxId, Repeatable,
    Secret, SipDigest, TrunkId, limits,
};

use crate::{Device, EmergencyRoute, Extension, FORMAT, NumberFormat, Site, Trunk, TrunkSignIn};

/// Two extensions, a trunk and a route for 000. It follows every rule. The passwords are
/// `example-101` and `example-102`, and the connection key is `example-key`.
pub const SMALL: &str = include_str!("../testdata/site.json");

pub fn small() -> Site {
    serde_json::from_str(SMALL).unwrap()
}

/// As much of everything as the rules allow, and each text as long as it can be.
pub fn largest() -> Site {
    let mut random = Repeatable::new(1);
    let name = DisplayName::parse(&"é".repeat(39)).unwrap();
    let extension = |place: usize| {
        let devices = (0..limits::DEVICES / limits::EXTENSIONS).map(|n| {
            let id = DeviceId::generate(&mut random);
            Device {
                digest: SipDigest::new(&id, &Secret::parse("example").unwrap()),
                id,
                kind: DeviceKind::App,
                connection_key: Some(KeyHash::of(&format!("{place} {n}"))),
                can_wake: false,
                may_listen: false,
            }
        });
        Extension {
            number: ExtensionNumber::parse(&(900_000 + place).to_string()).unwrap(),
            name: name.clone(),
            devices: devices.collect(),
            mailbox: Some(MailboxId(u32::MAX - u32::try_from(place).unwrap())),
        }
    };
    let extensions = (0..limits::EXTENSIONS).map(extension).collect();
    let ids = (0..limits::TRUNKS).map(|n| TrunkId(u32::MAX - u32::try_from(n).unwrap()));
    let networks = |n: usize| format!("2001:db8:ffff:ffff:ffff:ffff:ffff:{:x}/128", 0xf000 + n);
    let trunk = |id| Trunk {
        id,
        name: name.clone(),
        server: [&*"a".repeat(63); 4].join(".")[3..].into(),
        port: Some(u16::MAX),
        networks: (0..limits::NETWORKS_PER_TRUNK)
            .map(|n| networks(n).parse().unwrap())
            .collect(),
        sign_in: Some(TrunkSignIn {
            user: "u".repeat(128).into(),
            password: Secret::parse(&"\u{10ffff}".repeat(128)).unwrap(),
            register: false,
        }),
        calls: limits::CALLS_PER_TRUNK,
        area_code: "07".into(),
        sends: NumberFormat::InternationalWithPlus,
    };
    let route = |trunk| EmergencyRoute {
        trunk,
        shows: "+123456789012345".into(),
        callback: ExtensionNumber::parse("900000").unwrap(),
    };
    Site {
        format: FORMAT,
        database: DatabaseId::generate(&mut Repeatable::new(2)),
        revision: u64::MAX,
        zone: "America/Argentina/ComodRivadavia".into(),
        extensions,
        trunks: ids.clone().map(trunk).collect(),
        emergency: ids.map(route).collect(),
    }
}
