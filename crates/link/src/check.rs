//! The rules that a whole site has to follow.
//!
//! They are about the site alone. Nothing here looks at the table of prefixes, or at anything else
//! that can differ between two releases: the server and the engine have to come to the same result.
//! For the same reason, a rule that gets looser needs a new `FORMAT`. Otherwise an engine that is
//! older than its server refuses the whole site, and a phone that was removed stays signed in.
//!
//! The one exception is the list of time zones, which is a part of each program. An engine that is
//! older than its server can refuse a zone that has only just been added.

use std::{
    collections::{HashMap, HashSet},
    fmt::Display,
    hash::Hash,
    net::Ipv4Addr,
};

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use types::{
    DeviceKind, ExtensionId, ExtensionNumber, FullNumber, GroupId, OfficeId, Private, ScheduleId,
    limits, may_be_named,
};

use crate::{
    Device, Extension, FORMAT, Group, Hours, Office, OutsideNumber, Schedule, ShownIn, Site,
    Target, Trunk,
};

/// Something in a site that breaks a rule.
///
/// `row` is `site`, or what is wrong and its name: `office 1`,
/// `extension 4f1d7c0a92be4e35a8d6b3097c21e5f8`, `device d3f9c2a81b7e4d605`, `trunk 1`,
/// `number +61733334444`, `group 1`, `schedule 1`. For the route to emergency services it is
/// `emergency route 1`, counted from 1. `then of extension ...` and `then of group 1` are only the
/// `then` of that row, and `shown by extension ...` is only the number that it shows: without it,
/// the phones stay. When two rows have the same thing that only one can have, this is the later
/// one. So a site without the named rows follows the rules, unless another row needs one of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Broken {
    pub row: Box<str>,
    pub rule: Box<str>,
}

/// Names every row that breaks a rule, in the order of the site. If the site has too much of
/// something, it says only that.
pub fn check(site: &Site) -> Result<(), Vec<Broken>> {
    // The engine calls this as well, and to look at far too many rows would hold it up.
    let mut broken = too_much(site);
    if broken.is_empty() {
        let known = Known::new(site);
        let mut check = Check { known, broken };
        check.site(site);
        broken = check.broken;
    }
    if broken.is_empty() {
        Ok(())
    } else {
        Err(broken)
    }
}

fn too_much(site: &Site) -> Vec<Broken> {
    let devices = site.extensions.iter().map(|e| e.devices.len()).sum();
    let counts = [
        (site.offices.len(), limits::OFFICES, "offices"),
        (site.extensions.len(), limits::EXTENSIONS, "extensions"),
        (devices, limits::DEVICES, "devices"),
        (site.trunks.len(), limits::TRUNKS, "trunks"),
        (site.numbers.len(), limits::NUMBERS, "numbers"),
        (site.emergency.len(), limits::TRUNKS, "emergency routes"),
        (site.groups.len(), limits::GROUPS, "groups"),
        (site.schedules.len(), limits::SCHEDULES, "schedules"),
        (site.origins.len(), limits::ORIGINS, "origins"),
    ];
    let too_many = counts.into_iter().filter(|(count, most, _)| count > most);
    let broken = too_many.map(|(_, most, what)| Broken {
        row: "site".into(),
        rule: format!("There can be at most {most} {what}.").into(),
    });
    broken.collect()
}

/// What has a `then`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Ringing {
    Extension(ExtensionId),
    Group(GroupId),
}

impl Ringing {
    fn of(target: &Target) -> Option<Self> {
        match target {
            Target::Extension(id) => Some(Self::Extension(*id)),
            Target::Group(id) => Some(Self::Group(*id)),
            _ => None,
        }
    }
}

/// Whoever rings is a step as well.
const STEPS_AFTER_RINGING: usize = limits::TARGET_STEPS - 1;

/// What one row can say of another one. Of two with the same name, it is the first.
struct Known<'a> {
    extensions: HashMap<ExtensionId, &'a Extension>,
    /// What colleagues dial for an extension.
    inside: HashSet<&'a ExtensionNumber>,
    numbers: HashMap<&'a FullNumber, &'a OutsideNumber>,
    groups: HashMap<GroupId, &'a Group>,
    schedules: HashSet<ScheduleId>,
    offices: HashSet<OfficeId>,
    /// Those whose `then` comes back to them, or goes too far.
    endless: HashSet<Ringing>,
}

impl<'a> Known<'a> {
    fn new(site: &'a Site) -> Self {
        // The last one of a name stays in a map, so they go in from the end.
        let extensions = site.extensions.iter().rev();
        let numbers = site.numbers.iter().rev();
        let groups = site.groups.iter().rev();
        let mut known = Self {
            extensions: extensions.map(|it| (it.id, it)).collect(),
            inside: site.extensions.iter().map(|it| &it.number).collect(),
            numbers: numbers.map(|it| (&it.number, it)).collect(),
            groups: groups.map(|it| (it.id, it)).collect(),
            schedules: site.schedules.iter().map(|it| it.id).collect(),
            offices: site.offices.iter().map(|it| it.id).collect(),
            endless: HashSet::new(),
        };
        let extensions = known.extensions.keys().copied().map(Ringing::Extension);
        let groups = known.groups.keys().copied().map(Ringing::Group);
        let rows: Vec<_> = extensions.chain(groups).collect();
        // The circles first, so that whoever only leads to one is not named with it.
        let is_circle = |it: &Ringing| {
            let then = known.then(*it);
            then.is_some_and(|then| known.leads_to(then, *it, limits::TARGET_STEPS))
        };
        known.endless = rows.iter().copied().filter(is_circle).collect();
        let is_too_long = |it: &Ringing| {
            let then = known.then(*it);
            then.is_some_and(|then| !known.ends_within(then, STEPS_AFTER_RINGING))
        };
        let too_long: Vec<_> = rows.into_iter().filter(is_too_long).collect();
        known.endless.extend(too_long);
        known
    }

    fn then(&self, of: Ringing) -> Option<&'a Target> {
        let then = match of {
            Ringing::Extension(id) => self.extensions.get(&id)?.then.as_ref(),
            Ringing::Group(id) => self.groups.get(&id)?.then.as_ref(),
        };
        // It has a row of its own for that, and whatever leads to it is not wrong.
        then.filter(|_| !self.endless.contains(&of))
    }

    /// Whether everything exists that this names itself. What a group or an extension names is for
    /// its own row.
    fn has(&self, target: &Target) -> bool {
        match target {
            Target::Extension(id) | Target::Messages(id) => self.extensions.contains_key(id),
            Target::Group(group) => self.groups.contains_key(group),
            Target::ByHours { schedule, .. } => self.schedules.contains(schedule),
            Target::Outside { .. } | Target::Say(_) => true,
        }
    }

    fn takes_messages(&self, target: &Target) -> bool {
        let Target::Messages(id) = target else {
            return true;
        };
        let extension = self.extensions.get(id);
        extension.is_none_or(|extension| extension.takes_messages)
    }

    /// Where a call can go after this step.
    fn after<'b>(&'b self, target: &'b Target) -> [Option<&'b Target>; 2] {
        match target {
            Target::Extension(id) => [self.then(Ringing::Extension(*id)), None],
            Target::Group(id) => [self.then(Ringing::Group(*id)), None],
            Target::Outside { then, .. } => [then.as_deref(), None],
            Target::ByHours { open, closed, .. } => [Some(open), Some(closed)],
            Target::Messages(_) | Target::Say(_) => [None, None],
        }
    }

    /// Whether a call is through after this many steps, whatever way it takes.
    fn ends_within(&self, target: &Target, steps: usize) -> bool {
        let Some(steps) = steps.checked_sub(1) else {
            return false;
        };
        let mut after = self.after(target).into_iter().flatten();
        after.all(|next| self.ends_within(next, steps))
    }

    fn leads_to(&self, target: &Target, row: Ringing, steps: usize) -> bool {
        let Some(steps) = steps.checked_sub(1) else {
            return false;
        };
        let mut after = self.after(target).into_iter().flatten();
        Ringing::of(target) == Some(row) || after.any(|next| self.leads_to(next, row, steps))
    }
}

/// Whether this holds for a target and for each one inside it.
fn all(target: &Target, holds: &dyn Fn(&Target) -> bool) -> bool {
    fn within(target: &Target, steps: usize, holds: &dyn Fn(&Target) -> bool) -> bool {
        // Whatever is further away is refused for that alone, and there can be a lot of it.
        let Some(steps) = steps.checked_sub(1) else {
            return true;
        };
        let rest = match target {
            Target::ByHours { open, closed, .. } => {
                within(open, steps, holds) && within(closed, steps, holds)
            }
            Target::Outside { then, .. } => {
                then.as_ref().is_none_or(|then| within(then, steps, holds))
            }
            _ => true,
        };
        rest && holds(target)
    }
    within(target, limits::TARGET_STEPS, holds)
}

fn is_time_to_ring(target: &Target) -> bool {
    match target {
        Target::Outside { seconds, .. } => limits::RING_SECONDS.contains(seconds),
        _ => true,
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
        let mut ids = Once::default();
        let mut devices = Once::default();
        let mut keys = Once::default();
        for extension in &site.extensions {
            let row = format_args!("extension {}", extension.id);
            let is_new = ids.is_new(extension.id);
            self.need(is_new, row, "Each extension needs an ID of its own.");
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
            let (least, most) = limits::RING_SECONDS.into_inner();
            self.need(
                (least..=most).contains(&extension.seconds),
                row,
                format_args!("An extension rings for {least} to {most} seconds."),
            );
            if let Some(number) = &extension.shows {
                self.shows(
                    site,
                    number,
                    format_args!("shown by extension {}", extension.id),
                );
            }
            let mut has_browser = false;
            for device in &extension.devices {
                let row = format_args!("device {}", device.id);
                self.need(
                    devices.is_new(&device.id),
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
            if is_new {
                self.then(Ringing::Extension(extension.id), extension.then.as_ref());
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
        self.need(
            device.kind == DeviceKind::Desk || device.office.is_none(),
            row,
            "Only a desk phone can have an office.",
        );
        let office = device.office;
        self.need(
            office.is_none_or(|office| self.known.offices.contains(&office)),
            row,
            "The office has to exist.",
        );
    }

    fn trunks(&mut self, site: &Site) {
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
                self.known.offices.contains(&trunk.office),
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
        if let Some(why) = leads_nowhere(trunk) {
            self.need(false, row, why);
        }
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
            let ends = self.known.ends_within(&number.target, limits::TARGET_STEPS);
            self.target(&number.target, ends, row);
        }
    }

    /// Where a call goes that nobody has taken. A row of its own, or the phones would go with it.
    fn then(&mut self, of: Ringing, then: Option<&Target>) {
        let Some(then) = then else {
            return;
        };
        let ends = !self.known.endless.contains(&of);
        match of {
            Ringing::Extension(id) => {
                self.target(then, ends, format_args!("then of extension {id}"));
            }
            Ringing::Group(id) => self.target(then, ends, format_args!("then of group {id}")),
        }
    }

    fn target(&mut self, target: &Target, ends: bool, row: impl Display + Copy) {
        let known = &self.known;
        let exists = all(target, &|target| known.has(target));
        let is_taken = all(target, &|target| known.takes_messages(target));
        self.need(exists, row, "What a call goes to has to exist.");
        self.need(
            is_taken,
            row,
            "Messages can only go to an extension that takes them.",
        );
        let (least, most) = limits::RING_SECONDS.into_inner();
        self.need(
            all(target, &is_time_to_ring),
            row,
            format_args!("A number outside rings for {least} to {most} seconds."),
        );
        let most = limits::TARGET_STEPS;
        self.need(
            ends,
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
            let is_new = ids.is_new(group.id);
            self.need(is_new, row, "Each group needs an ID of its own.");
            self.need(
                group.number.as_ref().is_none_or(|number| {
                    numbers.is_new(number) && !self.known.inside.contains(number)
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
            let (least, most) = limits::RING_SECONDS.into_inner();
            self.need(
                (least..=most).contains(&group.seconds),
                row,
                format_args!("A group rings for {least} to {most} seconds."),
            );
            if is_new {
                self.then(Ringing::Group(group.id), group.then.as_ref());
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

/// Whether this can stand for a machine of a provider: a host name or an IPv4 address.
pub fn is_host(server: &str) -> bool {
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

/// Why this trunk would never have an address that counts, although its server is a host. No name
/// may lead into a private network, because whoever answers for the name would choose the address.
fn leads_nowhere(trunk: &Trunk) -> Option<&'static str> {
    let Ok(address) = trunk.server.parse::<Ipv4Addr>() else {
        let is_name = is_host(&trunk.server);
        return (trunk.inside && is_name).then_some(
            "The provider is reached through a network of our own. Write the address of its server, \
             not a name.",
        );
    };
    let may_be = |private| may_be_named(address.into(), &[], &[], private);
    if !may_be(Private::Allowed) {
        return Some("No provider can have the address of this server.");
    }
    (!trunk.inside && !may_be(Private::Refused)).then_some(
        "The server has a private address, so its provider has to be reached through a network of our \
         own.",
    )
}

/// Whether a line can sign in with this name. It is put between quotes and into addresses.
pub fn is_user(user: &str) -> bool {
    (1..=128).contains(&user.len())
        && user
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b'<' | b'>'))
}

#[cfg(test)]
mod tests;
