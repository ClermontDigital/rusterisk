//! Sites for the tests.
#![allow(clippy::indexing_slicing, clippy::unwrap_used)]

use std::iter;

use types::{
    CountryCode, DatabaseId, DeviceId, DeviceKind, DisplayName, ExtensionId, ExtensionNumber,
    FullNumber, GroupId, KeyHash, Net, NumberKind, OfficeId, Origin, Random, Repeatable,
    ScheduleId, Secret, SipDigest, TrunkId, limits,
};

use crate::{
    Day, Device, EmergencyRoute, Extension, Group, Hours, NumberFormat, Office, Open,
    OutsideNumber, Prompt, Schedule, ShownIn, Site, SpecialDay, Spending, Target, TimeOfDay, Trunk,
    TrunkPassword, TrunkSignIn,
};

/// Two extensions, a trunk and a route for 000, and at least one of everything else. It follows
/// every rule. The passwords are `example-101` and `example-102`, and the connection key is
/// `example-key`.
pub const SMALL: &str = include_str!("../testdata/site.json");

pub fn small() -> Site {
    serde_json::from_str(SMALL).unwrap()
}

/// Large IDs are longer when they are written.
fn id(n: usize) -> u32 {
    u32::MAX - u32::try_from(n).unwrap()
}

fn extension(n: usize) -> ExtensionNumber {
    ExtensionNumber::parse(&(900_000 + n).to_string()).unwrap()
}

pub fn extension_id(n: usize) -> ExtensionId {
    ExtensionId::parse(&format!("{n:032x}")).unwrap()
}

/// 15 digits.
pub fn full_number(n: usize) -> FullNumber {
    FullNumber::parse(&format!("+670000000{n:06}")).unwrap()
}

/// The longest one that takes so many steps.
pub fn long_target(steps: usize) -> Target {
    if steps <= 1 {
        return Target::Outside {
            number: full_number(999_998),
            seconds: *limits::RING_SECONDS.end(),
            then: None,
        };
    }
    Target::ByHours {
        schedule: ScheduleId(id(0)),
        open: Box::new(long_target(steps - 1)),
        closed: Box::new(long_target(steps - 1)),
    }
}

/// As much of everything as the rules allow, and each text as long as it can be.
pub fn largest() -> Site {
    let mut random = Repeatable::new(1);
    let name = DisplayName::parse(&"é".repeat(39)).unwrap();
    // Nobody can have a name that ends like this. RFC 6761, section 6.4.
    let host = |n: usize| -> Box<str> {
        let label = "a".repeat(63);
        format!("{n:03}{}.{label}.{label}.{label}.invalid", &label[..50]).into()
    };
    let user: Box<str> = "u".repeat(128).into();
    let extensions = (0..limits::EXTENSIONS).map(|place| {
        let devices = (0..limits::DEVICES / limits::EXTENSIONS).map(|n| {
            let id = DeviceId::generate(&mut random);
            Device {
                digest: Some(SipDigest::new(&id, &Secret::parse("example").unwrap())),
                id,
                kind: DeviceKind::App,
                connection_key: Some(KeyHash::of(&format!("{place} {n}"))),
                can_wake: false,
                office: None,
            }
        });
        Extension {
            id: extension_id(place),
            number: extension(place),
            name: name.clone(),
            devices: devices.collect(),
            takes_messages: false,
            shows: Some(full_number(place)),
            minutes_a_day: Some(u32::MAX),
            seconds: *limits::RING_SECONDS.end(),
            then: Some(long_target(limits::TARGET_STEPS - 1)),
            away: false,
        }
    });
    let extensions = extensions.collect();
    let networks = |place: usize, count: usize| -> Vec<Net> {
        let (place, first) = (0xf000 + place, 0xf000);
        let network = |n| format!("2001:db8:ffff:ffff:ffff:ffff:{place:x}:{n:x}/128");
        let networks = (first..first + count).map(network);
        networks.map(|net| net.parse().unwrap()).collect()
    };
    let office = |n| Office {
        id: OfficeId(id(n)),
        name: name.clone(),
        networks: networks(n, limits::NETWORKS_PER_OFFICE),
        area_code: "07".into(),
    };
    let trunk = |n: usize| Trunk {
        id: TrunkId(id(n)),
        name: name.clone(),
        office: OfficeId(id(n / 2)),
        server: host(n),
        port: Some(u16::MAX),
        networks: networks(100 + n, limits::NETWORKS_PER_TRUNK),
        our_port: limits::TRUNK_PORTS.start() + u16::try_from(n).unwrap(),
        inside: false,
        sign_in: Some(TrunkSignIn {
            user: user.clone(),
            password: TrunkPassword::This(Secret::parse(&"\u{10ffff}".repeat(128)).unwrap()),
            register: false,
        }),
        domain: Some(host(n)),
        from_user: Some(user.clone()),
        shown_in: ShownIn::AssertedIdentity,
        main_number: full_number(n),
        sends: NumberFormat::InternationalWithPlus,
        calls: limits::CALLS_PER_TRUNK,
        minutes_a_day: u32::MAX,
    };
    let number = |n: usize| OutsideNumber {
        number: full_number(n),
        name: Some(name.clone()),
        trunk: TrunkId(id(n % limits::TRUNKS)),
        target: long_target(limits::TARGET_STEPS),
        if_unreachable: Some(full_number(999_999)),
    };
    let route = |n| EmergencyRoute {
        trunk: TrunkId(id(n)),
        callback: extension_id(n),
    };
    let group = |n: usize| Group {
        id: GroupId(id(n)),
        number: Some(extension(limits::EXTENSIONS + n)),
        name: name.clone(),
        members: (0..limits::MEMBERS_PER_GROUP).map(extension_id).collect(),
        seconds: *limits::RING_SECONDS.end(),
        then: Some(long_target(limits::TARGET_STEPS - 1)),
    };
    let time = |text| TimeOfDay::parse(text).unwrap();
    let hours = Hours {
        from: time("00:00"),
        to: time("24:00"),
    };
    let day = Day::Wednesday;
    let first = jiff::civil::date(2027, 1, 1);
    let special = |date| SpecialDay {
        date,
        open: vec![hours; limits::OPENINGS_PER_DAY],
    };
    let zone: Box<str> = "America/Argentina/ComodRivadavia".into();
    let schedule = |n| Schedule {
        id: ScheduleId(id(n)),
        name: name.clone(),
        zone: zone.clone(),
        week: vec![Open { day, hours }; limits::OPENINGS_PER_WEEK],
        special: iter::successors(Some(first), |date| date.tomorrow().ok())
            .take(limits::SPECIAL_DAYS)
            .map(special)
            .collect(),
    };
    let letters = b'A'..=b'Z';
    let countries = letters
        .clone()
        .flat_map(|a| letters.clone().map(move |b| [a, b]));
    let country = |letters: [u8; 2]| CountryCode::parse(str::from_utf8(&letters).unwrap()).unwrap();
    let spending = Spending {
        minutes_a_day: u32::MAX,
        extension_minutes_a_day: u32::MAX,
        overseas_minutes_a_day: u32::MAX,
        overseas: countries.map(country).collect(),
    };
    let origin = |n| Origin::parse(&format!("https://{}:65535", host(n))).unwrap();
    Site {
        revision: limits::LAST_REVISION,
        zone: zone.clone(),
        offices: (0..limits::OFFICES).map(office).collect(),
        extensions,
        trunks: (0..limits::TRUNKS).map(trunk).collect(),
        numbers: (0..limits::NUMBERS).map(number).collect(),
        emergency: (0..limits::TRUNKS).map(route).collect(),
        allowed: ALL_KINDS.to_vec(),
        spending: Some(spending),
        groups: (0..limits::GROUPS).map(group).collect(),
        schedules: (0..limits::SCHEDULES).map(schedule).collect(),
        origins: (0..limits::ORIGINS).map(origin).collect(),
        ..Site::empty(DatabaseId::generate(&mut Repeatable::new(2)))
    }
}

const ALL_KINDS: [NumberKind; 4] = [
    NumberKind::Landline,
    NumberKind::Mobile,
    NumberKind::Shared,
    NumberKind::Free,
];

/// Decides like a dice.
struct Dice(Repeatable);

impl Dice {
    /// Less than `most`, which is at least 1.
    fn roll(&mut self, most: usize) -> usize {
        let mut bytes = [0; 8];
        self.0.fill(&mut bytes);
        let most = u64::try_from(most).unwrap();
        usize::try_from(u64::from_le_bytes(bytes) % most).unwrap()
    }

    fn is_heads(&mut self) -> bool {
        self.roll(2) == 0
    }

    fn one_of<T: Clone>(&mut self, all: &[T]) -> T {
        all[self.roll(all.len())].clone()
    }

    /// Some of these, in another order.
    fn some_of<T: Clone>(&mut self, all: &[T]) -> Vec<T> {
        let mut rest = all.to_vec();
        let count = self.roll(all.len() + 1);
        let take = |_| rest.swap_remove(self.roll(rest.len()));
        (0..count).map(take).collect()
    }

    fn seconds(&mut self) -> u8 {
        let all: Vec<u8> = limits::RING_SECONDS.collect();
        self.one_of(&all)
    }

    fn target(&mut self, steps: usize, site: &Site) -> Target {
        match self.roll(8) {
            0 if site.extensions[0].takes_messages => Target::Messages(site.extensions[0].id),
            1 => Target::Say(self.one_of(&[Prompt::Closed, Prompt::NotInUse])),
            // An extension leads to one more step at most, and a group to two.
            2 | 3 if steps >= 2 => Target::Extension(self.one_of(&site.extensions).id),
            4 if steps >= 3 && !site.groups.is_empty() => {
                Target::Group(self.one_of(&site.groups).id)
            }
            5 | 6 if steps >= 2 && !site.schedules.is_empty() => Target::ByHours {
                schedule: self.one_of(&site.schedules).id,
                open: Box::new(self.target(steps - 1, site)),
                closed: Box::new(self.target(steps - 1, site)),
            },
            _ => Target::Outside {
                number: full_number(self.roll(1000)),
                seconds: self.seconds(),
                then: (steps >= 2 && self.is_heads())
                    .then(|| Box::new(self.target(steps - 1, site))),
            },
        }
    }
}

/// Some site that follows every rule.
pub fn random(seed: u64) -> Site {
    let model = small();
    let mut dice = Dice(Repeatable::new(seed));
    let mut site = Site {
        revision: seed,
        origins: dice.some_of(&model.origins),
        allowed: dice.some_of(&ALL_KINDS),
        spending: model.spending.clone(),
        ..Site::empty(model.database)
    };
    for n in 0..=dice.roll(3) {
        site.offices.push(Office {
            id: OfficeId(u32::try_from(n).unwrap()),
            networks: match dice.roll(3) {
                0 => Vec::new(),
                _ => vec![format!("10.{n}.0.0/16").parse().unwrap()],
            },
            ..model.offices[0].clone()
        });
    }
    for n in 0..=dice.roll(8) {
        let mut devices = match n {
            0 | 1 if dice.is_heads() => model.extensions[n].devices.clone(),
            _ => Vec::new(),
        };
        for device in &mut devices {
            let office = dice.one_of(&site.offices).id;
            let is_desk = device.kind == DeviceKind::Desk;
            device.office = (is_desk && dice.is_heads()).then_some(office);
        }
        site.extensions.push(Extension {
            id: extension_id(n),
            number: extension(n),
            devices,
            takes_messages: dice.is_heads(),
            shows: None,
            seconds: dice.seconds(),
            then: None,
            away: dice.roll(4) == 0,
            ..model.extensions[0].clone()
        });
    }
    for n in 0..site.extensions.len() {
        let then = dice.target(1, &site);
        site.extensions[n].then = dice.is_heads().then_some(then);
    }
    for n in 0..dice.roll(3) {
        site.schedules.push(Schedule {
            id: ScheduleId(id(n)),
            ..model.schedules[0].clone()
        });
    }
    for n in 0..dice.roll(4) {
        let then = dice.target(2, &site);
        let extensions: Vec<_> = site.extensions.iter().map(|it| it.id).collect();
        let mut members = dice.some_of(&extensions);
        if members.is_empty() {
            members.push(extension_id(0));
        }
        site.groups.push(Group {
            id: GroupId(id(n)),
            number: dice.is_heads().then(|| extension(100 + n)),
            members,
            then: dice.is_heads().then_some(then),
            ..model.groups[0].clone()
        });
    }
    for n in 0..dice.roll(5) {
        let shown_in = dice.one_of(&[ShownIn::Nowhere, ShownIn::From, ShownIn::RemotePartyId]);
        site.trunks.push(Trunk {
            id: TrunkId(id(n)),
            office: dice.one_of(&site.offices).id,
            our_port: limits::TRUNK_PORTS.start() + u16::try_from(n).unwrap(),
            main_number: full_number(n),
            shown_in,
            ..model.trunks[0].clone()
        });
    }
    for n in 0..site.trunks.len() * 3 {
        let target = dice.target(limits::TARGET_STEPS, &site);
        site.numbers.push(OutsideNumber {
            number: full_number(n),
            name: dice.is_heads().then(|| model.trunks[0].name.clone()),
            trunk: site.trunks[n % site.trunks.len()].id,
            target,
            if_unreachable: dice.is_heads().then(|| full_number(500 + n)),
        });
    }
    for trunk in dice.some_of(&site.trunks) {
        site.emergency.push(EmergencyRoute {
            trunk: trunk.id,
            callback: dice.one_of(&site.extensions).id,
        });
    }
    if let Some(trunk) = site.trunks.first() {
        let shows = Some(trunk.main_number.clone());
        for extension in &mut site.extensions {
            if dice.is_heads() {
                extension.shows.clone_from(&shows);
            }
        }
    } else if dice.is_heads() {
        site.spending = None;
    }
    site
}
