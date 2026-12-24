//! The rules that a whole site has to follow.
//!
//! They are about the site alone. Nothing here looks at the table of prefixes, or at anything else
//! that can differ between two releases: the server and the engine have to come to the same result.
//! For the same reason, a rule that gets looser needs a new `FORMAT`. Otherwise an engine that is
//! older than its server refuses the whole site, and a phone that was removed stays signed in.

use std::{
    collections::{HashMap, HashSet},
    fmt::Display,
    hash::Hash,
    net::Ipv4Addr,
};

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use types::{DeviceKind, ExtensionNumber, FullNumber, GroupId, ScheduleId, limits};

use crate::{
    Device, Extension, FORMAT, Group, Hours, Office, OutsideNumber, Schedule, ShownIn, Site,
    Target, Trunk,
};

/// Something in a site that breaks a rule.
///
/// `row` is `site`, or what is wrong and its name: `office 1`, `extension 101`,
/// `device d3f9c2a81b7e4d605`, `trunk 1`, `number +61733334444`, `group 1`, `schedule 1`. For the
/// route to emergency services it is `emergency route 1`, counted from 1. When two rows have the
/// same thing that only one can have, this is the later one. So a site without the named rows
/// follows the rules, unless another row needs one of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Broken {
    pub row: Box<str>,
    pub rule: Box<str>,
}

/// Names every row that breaks a rule, in the order of the site. If the site has too much of
/// something, it says only that.
pub fn check(site: &Site) -> Result<(), Vec<Broken>> {
    let mut check = Check {
        known: Known::new(site),
        broken: Vec::new(),
    };
    check.size(site);
    // The engine calls this as well, and to look at far too many rows would hold it up.
    if check.broken.is_empty() {
        check.site(site);
    }
    if check.broken.is_empty() {
        Ok(())
    } else {
        Err(check.broken)
    }
}

/// What one row can say of another one. Of two with the same name, it is the first.
struct Known<'a> {
    extensions: HashMap<&'a ExtensionNumber, &'a Extension>,
    numbers: HashMap<&'a FullNumber, &'a OutsideNumber>,
    groups: HashMap<GroupId, &'a Group>,
    schedules: HashSet<ScheduleId>,
}

impl<'a> Known<'a> {
    fn new(site: &'a Site) -> Self {
        // The last one of a name stays in a map, so they go in from the end.
        let extensions = site.extensions.iter().rev();
        let numbers = site.numbers.iter().rev();
        let groups = site.groups.iter().rev();
        Self {
            extensions: extensions.map(|it| (&it.number, it)).collect(),
            numbers: numbers.map(|it| (&it.number, it)).collect(),
            groups: groups.map(|it| (it.id, it)).collect(),
            schedules: site.schedules.iter().map(|it| it.id).collect(),
        }
    }

    /// Whether everything exists that this names itself. What a group names is for the row of that
    /// group.
    fn has(&self, target: &Target, steps: usize) -> bool {
        // More than that is refused anyway.
        let Some(steps) = steps.checked_sub(1) else {
            return true;
        };
        match target {
            Target::Extension(number) | Target::Messages(number) => {
                self.extensions.contains_key(number)
            }
            Target::Group(group) => self.groups.contains_key(group),
            Target::Say(_) => true,
            Target::ByHours {
                schedule,
                open,
                closed,
            } => {
                self.schedules.contains(schedule)
                    && self.has(open, steps)
                    && self.has(closed, steps)
            }
        }
    }

    fn has_mailboxes(&self, target: &Target, steps: usize) -> bool {
        let Some(steps) = steps.checked_sub(1) else {
            return true;
        };
        match target {
            Target::Messages(number) => {
                let extension = self.extensions.get(number);
                extension.is_none_or(|it| it.mailbox.is_some())
            }
            Target::ByHours { open, closed, .. } => {
                self.has_mailboxes(open, steps) && self.has_mailboxes(closed, steps)
            }
            Target::Extension(_) | Target::Group(_) | Target::Say(_) => true,
        }
    }

    /// Whether a call is through after this many steps, whatever way it takes. In a circle it never
    /// is.
    fn ends_within(&self, target: &Target, steps: usize) -> bool {
        let Some(steps) = steps.checked_sub(1) else {
            return false;
        };
        match target {
            Target::Group(group) => {
                let then = self.groups.get(group).and_then(|group| group.then.as_ref());
                then.is_none_or(|then| self.ends_within(then, steps))
            }
            Target::ByHours { open, closed, .. } => {
                self.ends_within(open, steps) && self.ends_within(closed, steps)
            }
            Target::Extension(_) | Target::Messages(_) | Target::Say(_) => true,
        }
    }
}

struct Check<'a> {
    known: Known<'a>,
    broken: Vec<Broken>,
}

impl Check<'_> {
    fn need(&mut self, is_kept: bool, row: impl Display, rule: impl Display) {
        if !is_kept {
            self.broken.push(Broken {
                row: row.to_string().into(),
                rule: rule.to_string().into(),
            });
        }
    }

    fn size(&mut self, site: &Site) {
        let devices = site.extensions.iter().map(|e| e.devices.len()).sum();
        for (count, most, what) in [
            (site.offices.len(), limits::OFFICES, "offices"),
            (site.extensions.len(), limits::EXTENSIONS, "extensions"),
            (devices, limits::DEVICES, "devices"),
            (site.trunks.len(), limits::TRUNKS, "trunks"),
            (site.numbers.len(), limits::NUMBERS, "numbers"),
            (site.emergency.len(), limits::TRUNKS, "emergency routes"),
            (site.groups.len(), limits::GROUPS, "groups"),
            (site.schedules.len(), limits::SCHEDULES, "schedules"),
            (site.origins.len(), limits::ORIGINS, "origins"),
        ] {
            let rule = format_args!("There can be at most {most} {what}.");
            self.need(count <= most, "site", rule);
        }
    }

    fn site(&mut self, site: &Site) {
        self.need(
            site.format == FORMAT,
            "site",
            format_args!("The format has to be {FORMAT}."),
        );
        self.need(
            site.revision <= limits::LAST_REVISION,
            "site",
            "The revision is too high, so no later one could follow.",
        );
        self.zone(&site.zone, "site");
        self.need(
            !site.offices.is_empty(),
            "site",
            "There has to be at least one office.",
        );
        self.outside(site);
        self.need(
            are_different(&site.origins),
            "site",
            "Each origin can be there once.",
        );
        self.offices(&site.offices);
        self.extensions(site);
        self.trunks(site);
        self.numbers(site);
        self.emergency(site);
        self.groups(site);
        self.schedules(&site.schedules);
    }

    /// Only names from the database of time zones. No path and no rule of its own.
    fn zone(&mut self, zone: &str, row: impl Display) {
        self.need(
            TimeZone::get(zone).is_ok(),
            row,
            "The time zone has to be a known one, such as Australia/Brisbane.",
        );
    }

    /// What can be called, and how much of it.
    fn outside(&mut self, site: &Site) {
        self.need(
            are_different(&site.allowed),
            "site",
            "Each kind of number can be allowed once.",
        );
        self.need(
            site.spending.is_some() || site.trunks.is_empty(),
            "site",
            "With a trunk, the site needs limits for the minutes of a day.",
        );
        let overseas = site.spending.as_ref().map(|it| &*it.overseas);
        self.need(
            are_different(overseas.unwrap_or_default()),
            "site",
            "Each country can be there once.",
        );
    }

    fn offices(&mut self, offices: &[Office]) {
        let mut ids = Once::default();
        let most = limits::NETWORKS_PER_OFFICE;
        let has_few = |office: &Office| office.networks.len() <= most;
        for (place, office) in offices.iter().enumerate() {
            let row = format_args!("office {}", office.id);
            self.need(
                ids.is_new(office.id),
                row,
                "Each office needs an ID of its own.",
            );
            self.need(
                // With 04, eight digits would ring somebody's mobile.
                matches!(&*office.area_code, "02" | "03" | "07" | "08"),
                row,
                "The area code has to be 02, 03, 07 or 08.",
            );
            self.need(
                has_few(office),
                row,
                format_args!("An office can have at most {most} networks."),
            );
            self.need(
                offices.len() <= 1 || !office.networks.is_empty(),
                row,
                "With several offices, each needs the networks of its phones.",
            );
            // Each is compared with each, so not when there are too many.
            let before = offices.iter().take(place).filter(|it| has_few(it));
            let mut before = before.flat_map(|it| &it.networks);
            let is_apart = |net| office.networks.iter().all(|own| !own.overlaps(net));
            self.need(
                !has_few(office) || before.all(is_apart),
                row,
                "The networks of two offices cannot overlap.",
            );
        }
    }

    fn extensions(&mut self, site: &Site) {
        let mut numbers = Once::default();
        let mut mailboxes = Once::default();
        let mut ids = Once::default();
        let mut keys = Once::default();
        for extension in &site.extensions {
            let row = format_args!("extension {}", extension.number);
            self.need(
                numbers.is_new(&extension.number),
                row,
                "Each extension needs a number of its own.",
            );
            let most = limits::DEVICES_PER_EXTENSION;
            self.need(
                extension.devices.len() <= most,
                row,
                format_args!("An extension can have at most {most} devices."),
            );
            self.need(
                extension.mailbox.is_none_or(|id| mailboxes.is_new(id)),
                row,
                "Each extension needs a mailbox of its own.",
            );
            if let Some(number) = &extension.shows {
                self.shows(site, number, row);
            }
            let mut has_browser = false;
            for device in &extension.devices {
                let row = format_args!("device {}", device.id);
                self.need(
                    ids.is_new(&device.id),
                    row,
                    "Each device needs an ID of its own.",
                );
                self.device(device);
                self.need(
                    device.connection_key.is_none_or(|key| keys.is_new(key)),
                    row,
                    "Each app needs a connection key of its own.",
                );
                let is_browser = device.kind == DeviceKind::Browser;
                self.need(
                    !(is_browser && has_browser),
                    row,
                    "An extension can have one browser.",
                );
                has_browser |= is_browser;
            }
        }
    }

    /// Nobody may show a number that is not theirs.
    fn shows(&mut self, site: &Site, number: &FullNumber, row: impl Display + Copy) {
        self.can_be_shown(number, row);
        let known = self.known.numbers.get(number).copied();
        self.need(
            known.is_some(),
            row,
            "The number that it shows has to be one of the site.",
        );
        let trunk = known.and_then(|known| site.trunks.iter().find(|it| it.id == known.trunk));
        self.need(
            trunk.is_none_or(|it| it.shown_in != ShownIn::Nowhere || it.main_number == *number),
            row,
            "The trunk of the number that it shows always shows its main number.",
        );
    }

    fn can_be_shown(&mut self, number: &FullNumber, row: impl Display) {
        self.need(
            number.can_be_shown(),
            row,
            "A 13, 1300, 1800 or 190 number only takes calls, so it cannot be shown.",
        );
    }

    fn device(&mut self, device: &Device) {
        let row = format_args!("device {}", device.id);
        let has_key = device.connection_key.is_some();
        let is_app = device.kind == DeviceKind::App;
        self.need(has_key || !is_app, row, "An app needs a connection key.");
        self.need(
            is_app || !has_key,
            row,
            "Only an app can have a connection key.",
        );
        self.need(is_app || !device.can_wake, row, "Only an app can be woken.");
        let is_browser = device.kind == DeviceKind::Browser;
        self.need(
            is_browser || device.digest.is_some(),
            row,
            "A phone needs a password.",
        );
        self.need(
            !is_browser || device.digest.is_none(),
            row,
            "A browser cannot have a password.",
        );
    }

    fn trunks(&mut self, site: &Site) {
        let offices: HashSet<_> = site.offices.iter().map(|office| office.id).collect();
        let mut ids = Once::default();
        let mut ports = Once::default();
        for trunk in &site.trunks {
            let row = format_args!("trunk {}", trunk.id);
            self.need(
                ids.is_new(trunk.id),
                row,
                "Each trunk needs an ID of its own.",
            );
            self.need(
                offices.contains(&trunk.office),
                row,
                "The office has to exist.",
            );
            self.provider(trunk);
            let (first, last) = limits::TRUNK_PORTS.into_inner();
            self.need(
                (first..=last).contains(&trunk.our_port),
                row,
                format_args!("Our port has to be from {first} to {last}."),
            );
            self.need(
                ports.is_new(trunk.our_port),
                row,
                "Each trunk needs a port of its own.",
            );
            self.can_be_shown(&trunk.main_number, row);
            let main_number = self.known.numbers.get(&trunk.main_number).copied();
            self.need(
                main_number.is_some_and(|number| number.trunk == trunk.id),
                row,
                "The main number has to be one of the numbers on this trunk.",
            );
            let most = limits::CALLS_PER_TRUNK;
            self.need(
                (1..=most).contains(&trunk.calls),
                row,
                format_args!("A trunk takes 1 to {most} calls at once."),
            );
            self.need(
                trunk.minutes_a_day != 0,
                row,
                "A trunk needs at least one minute a day.",
            );
        }
    }

    /// Where the provider is, and how we sign in there.
    fn provider(&mut self, trunk: &Trunk) {
        let row = format_args!("trunk {}", trunk.id);
        self.need(
            is_host(&trunk.server),
            row,
            "The server has to be a host name or an IPv4 address.",
        );
        self.need(
            trunk.domain.as_deref().is_none_or(is_host),
            row,
            "The domain has to be a host name or an IPv4 address.",
        );
        self.need(trunk.port != Some(0), row, "The port cannot be 0.");
        let most = limits::NETWORKS_PER_TRUNK;
        self.need(
            (1..=most).contains(&trunk.networks.len()),
            row,
            format_args!("A trunk needs 1 to {most} networks of its provider."),
        );
        let least = limits::TRUNK_NETWORK_BITS;
        self.need(
            trunk.networks.iter().all(|net| {
                let most = if net.address.is_ipv4() { 32 } else { 128 };
                (least..=most).contains(&net.bits)
            }),
            row,
            format_args!("A network of a provider needs a length of at least /{least}."),
        );
        let sign_in = trunk.sign_in.as_ref().map(|it| &*it.user);
        for user in [sign_in, trunk.from_user.as_deref()].into_iter().flatten() {
            self.need(
                is_user(user),
                row,
                "A user name is 1 to 128 letters, digits and signs, without spaces, quotes, \
                 backslashes or angle brackets.",
            );
        }
    }

    fn numbers(&mut self, site: &Site) {
        let trunks: HashSet<_> = site.trunks.iter().map(|trunk| trunk.id).collect();
        let mut numbers = Once::default();
        for number in &site.numbers {
            let row = format_args!("number {}", number.number);
            self.need(
                numbers.is_new(&number.number),
                row,
                "Each number can be there once.",
            );
            self.need(
                trunks.contains(&number.trunk),
                row,
                "The trunk has to exist.",
            );
            self.target(&number.target, limits::TARGET_STEPS, row);
        }
    }

    fn target(&mut self, target: &Target, steps: usize, row: impl Display + Copy) {
        self.need(
            self.known.has(target, steps),
            row,
            "What a call goes to has to exist.",
        );
        self.need(
            self.known.has_mailboxes(target, steps),
            row,
            "An extension that takes messages needs a mailbox.",
        );
        let most = limits::TARGET_STEPS;
        self.need(
            self.known.ends_within(target, steps),
            row,
            format_args!(
                "A call can take at most {most} steps, and cannot come back to where it was."
            ),
        );
    }

    fn emergency(&mut self, site: &Site) {
        let trunks: HashSet<_> = site.trunks.iter().map(|trunk| trunk.id).collect();
        let mut used = Once::default();
        for (place, route) in (1..).zip(&site.emergency) {
            let row = format_args!("emergency route {place}");
            self.need(
                trunks.contains(&route.trunk),
                row,
                "The trunk has to exist.",
            );
            self.need(
                used.is_new(route.trunk),
                row,
                "Each trunk can have one route.",
            );
            self.need(
                self.known.extensions.contains_key(&route.callback),
                row,
                "The extension for calls back has to exist.",
            );
        }
    }

    fn groups(&mut self, site: &Site) {
        let mut ids = Once::default();
        let mut numbers = Once::default();
        for group in &site.groups {
            let row = format_args!("group {}", group.id);
            self.need(
                ids.is_new(group.id),
                row,
                "Each group needs an ID of its own.",
            );
            self.need(
                group.number.as_ref().is_none_or(|number| {
                    numbers.is_new(number) && !self.known.extensions.contains_key(number)
                }),
                row,
                "The number of a group cannot be that of another group or of an extension.",
            );
            let most = limits::MEMBERS_PER_GROUP;
            self.need(
                (1..=most).contains(&group.members.len()),
                row,
                format_args!("A group has 1 to {most} members."),
            );
            let mut members = group.members.iter();
            self.need(
                members.all(|member| self.known.extensions.contains_key(member)),
                row,
                "Each member of a group has to be an extension.",
            );
            self.need(
                are_different(&group.members),
                row,
                "Each member can be in a group once.",
            );
            let (least, most) = limits::GROUP_SECONDS.into_inner();
            self.need(
                (least..=most).contains(&group.seconds),
                row,
                format_args!("A group rings for {least} to {most} seconds."),
            );
            if let Some(then) = &group.then {
                // The group is a step as well.
                self.target(then, limits::TARGET_STEPS - 1, row);
            }
        }
    }

    fn schedules(&mut self, schedules: &[Schedule]) {
        let mut ids = Once::default();
        for schedule in schedules {
            let row = format_args!("schedule {}", schedule.id);
            self.need(
                ids.is_new(schedule.id),
                row,
                "Each schedule needs an ID of its own.",
            );
            self.zone(&schedule.zone, row);
            let most = limits::OPENINGS_PER_WEEK;
            self.need(
                schedule.week.len() <= most,
                row,
                format_args!("A week can have at most {most} openings."),
            );
            let most = limits::SPECIAL_DAYS;
            self.need(
                schedule.special.len() <= most,
                row,
                format_args!("There can be at most {most} special days."),
            );
            let dates: Vec<_> = schedule.special.iter().map(|day| day.date).collect();
            self.need(
                are_different(&dates),
                row,
                "Each special day can be there once.",
            );
            let most = limits::OPENINGS_PER_DAY;
            self.need(
                schedule.special.iter().all(|day| day.open.len() <= most),
                row,
                format_args!("A special day can have at most {most} openings."),
            );
            let week = schedule.week.iter().map(|open| &open.hours);
            let special = schedule.special.iter().flat_map(|day| &day.open);
            self.need(
                week.chain(special).all(|Hours { from, to }| from < to),
                row,
                "An opening has to begin before it ends. Past midnight, it needs two.",
            );
        }
    }
}

/// Notices what comes a second time.
struct Once<T>(HashSet<T>);

impl<T> Default for Once<T> {
    fn default() -> Self {
        Self(HashSet::new())
    }
}

impl<T: Eq + Hash> Once<T> {
    fn is_new(&mut self, value: T) -> bool {
        self.0.insert(value)
    }
}

fn are_different<T: Eq + Hash>(values: &[T]) -> bool {
    let mut once = Once::default();
    values.iter().all(|value| once.is_new(value))
}

fn is_host(server: &str) -> bool {
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    // A name whose last part is a number is an address with a mistake in it, such as 203.0.113.
    let is_name = || {
        server.len() <= 253
            && server.split('.').all(is_label)
            && server
                .rsplit('.')
                .next()
                .is_some_and(|last| !last.bytes().all(|b| b.is_ascii_digit()))
    };
    server.parse::<Ipv4Addr>().is_ok() || is_name()
}

/// It is put between quotes and into addresses.
fn is_user(user: &str) -> bool {
    (1..=128).contains(&user.len())
        && user
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b'<' | b'>'))
}

#[cfg(test)]
mod tests;
