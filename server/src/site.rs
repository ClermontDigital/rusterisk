//! Describes the office for the call engine.
//!
//! The engine refuses a site as a whole when a single row in it breaks a rule. So such rows are
//! left out here, and the pages say which. Otherwise a mistake in one row would also block the
//! removal of a stolen phone.

use std::{
    collections::{HashMap, HashSet},
    iter, mem,
};

use ::types::{FullNumber, GroupId, OfficeId, ScheduleId, TrunkId};
use link::{
    Broken, EmergencyRoute, FORMAT, OutsideNumber, Prompt, Schedule, Site, Spending, Target,
    TrunkPassword, TrunkSignIn, check,
};

use crate::{
    db::{
        Device, Extension, Group, Limits, Line, Number, NumberTarget, Office, Provider, Stored,
        Then,
    },
    push::Reach,
    signin::vault::{SealedPassword, Vault},
    types::{AreaCode, DatabaseId, DisplayName, ExtensionId, ExtensionNumber, Host, SecretHash},
};

/// The formats of a site that this server can write, the newest first.
const FORMATS: [u16; 1] = [FORMAT];

/// Of an office where nobody has said it yet. It makes no difference until a number outside can be
/// dialled.
const ANY_AREA_CODE: &str = "07";

/// What the engine has to know that is not in the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The name of the time zone, such as `Australia/Brisbane`.
    pub zone: Box<str>,
    /// Whose phones a push can wake.
    pub reach: Reach,
    /// Whether the engine can call on every line. One that cannot gets none: it would try them all
    /// for each call to emergency services, and the caller would wait for nothing.
    pub uses_lines: bool,
    /// No line and no site gets more than this, whatever is stored.
    pub most_minutes_a_day: Option<u32>,
}

/// A site that follows the rules, and what had to be left out for that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    /// Every line that signs in has the password `Kept`, until `open_passwords`.
    pub site: Site,
    passwords: Vec<LinePassword>,
    /// As people know the rows.
    pub left_out: Vec<Broken>,
    /// The same for what is broken and cannot be left out. The engine would refuse this site.
    pub unusable: Vec<Broken>,
    pub names: Names,
}

/// What a line of the site signs in with, as the database has it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LinePassword {
    line: TrunkId,
    server: Host,
    sealed: SealedPassword,
}

/// How people know what a site has. In there and in what breaks its rules, extensions, groups,
/// offices and lines have IDs that nobody has ever seen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    extensions: HashMap<ExtensionId, ExtensionNumber>,
    groups: HashMap<GroupId, DisplayName>,
    offices: HashMap<OfficeId, DisplayName>,
    hours: HashMap<ScheduleId, DisplayName>,
    lines: HashMap<TrunkId, DisplayName>,
}

impl Names {
    fn of(site: &Site) -> Self {
        let extensions = site.extensions.iter();
        let groups = site.groups.iter();
        let offices = site.offices.iter();
        let hours = site.schedules.iter();
        let lines = site.trunks.iter();
        Self {
            extensions: extensions.map(|it| (it.id, it.number.clone())).collect(),
            groups: groups.map(|it| (it.id, it.name.clone())).collect(),
            offices: offices.map(|it| (it.id, it.name.clone())).collect(),
            hours: hours.map(|it| (it.id, it.name.clone())).collect(),
            lines: lines.map(|it| (it.id, it.name.clone())).collect(),
        }
    }

    /// Such as `extension 101` for `extension 4f1d7c0a92be4e35a8d6b3097c21e5f8`, `office Brisbane`
    /// for `office 1`, and `line Reception` for `trunk 1`.
    pub fn name(&self, broken: Broken) -> Broken {
        let named = broken.row.rsplit_once(' ').and_then(|(what, id)| {
            let line = || self.lines.get(&TrunkId(id.parse().ok()?));
            let hours = || self.hours.get(&ScheduleId(id.parse().ok()?));
            let name = match what {
                "trunk" => return Some(format!("line {}", line()?).into()),
                "schedule" => return Some(format!("hours {}", hours()?).into()),
                ROUTE => line()?.to_string(),
                "office" => self.offices.get(&OfficeId(id.parse().ok()?))?.to_string(),
                "group" | "then of group" => {
                    self.groups.get(&GroupId(id.parse().ok()?))?.to_string()
                }
                _ => self
                    .extensions
                    .get(&ExtensionId::parse(id).ok()?)?
                    .to_string(),
            };
            Some(format!("{what} {name}").into())
        });
        match named {
            Some(row) => Broken { row, ..broken },
            None => broken,
        }
    }
}

/// Only the number that this extension shows. It stays, and shows the main number of the line.
pub const SHOWN_BY: &str = "shown by extension ";
/// Only its own minutes for calls to the outside.
pub const MINUTES_OF: &str = "minutes of extension ";
/// Only that calls which nobody takes there come to its messages. It stays, and such calls end.
pub const MESSAGES_OF: &str = "messages of extension ";

/// The newest format that both sides know, or `None` if there is none.
pub fn format_for(engine_reads: &[u16]) -> Option<u16> {
    let mut formats = FORMATS.into_iter();
    formats.find(|format| engine_reads.contains(format))
}

/// The revision is still 0.
pub fn describe(database: DatabaseId, stored: Stored, facts: &Facts) -> Described {
    let mut stored = stored;
    let mut left_out = std::mem::take(&mut stored.problems);
    let mut unusable = std::mem::take(&mut stored.unusable);
    let broken_lines = std::mem::take(&mut stored.unusable_lines);
    if facts.uses_lines {
        unusable.extend(broken_lines);
        if let Some(most) = facts.most_minutes_a_day {
            keep_to(most, &mut stored, &mut left_out);
        }
        ring_instead(&mut stored, &mut left_out);
    } else {
        // Nothing comes of them yet, so phones do not have to wait for somebody to repair them.
        left_out.extend(broken_lines);
        stored.lines.clear();
        stored.numbers.clear();
        stored.hours.clear();
        stored.limits = None;
        for extension in &mut stored.extensions {
            extension.shows = None;
            extension.minutes_a_day = None;
        }
    }
    let passwords = stored.lines.iter().filter_map(|line| {
        Some(LinePassword {
            line: line.id,
            server: line.provider.server.clone(),
            sealed: line.sign_in.as_ref()?.password.clone(),
        })
    });
    let passwords = passwords.collect();
    let mut site = whole_site(database, stored, facts);
    shorten(&mut site, &mut left_out);
    let names = Names::of(&site);
    let mut described = Described {
        site,
        passwords,
        left_out,
        unusable,
        names,
    };
    if described.leave_out_broken() {
        described.lead_to_messages();
    }
    described
}

impl Described {
    /// Says what is in the site. Two sites that differ only in their revision have the same.
    ///
    /// This is a fast hash, and whoever has the database knows everything else in it. So passwords
    /// are in it only as they are stored there. That is also why it stays the same when nobody can
    /// read them any more.
    pub fn content(&self) -> serde_json::Result<String> {
        let mut site = Site {
            revision: 0,
            ..self.site.clone()
        };
        for sign_in in site.trunks.iter_mut().filter_map(|it| it.sign_in.as_mut()) {
            sign_in.password = TrunkPassword::Kept;
        }
        let mut content = serde_json::to_string(&site)?;
        let passwords = self.passwords.iter();
        let passwords: Vec<_> = passwords
            .map(|it| (it.line, it.sealed.as_bytes()))
            .collect();
        // Without any, it is what a release said that knew of none.
        if !passwords.is_empty() {
            content += &serde_json::to_string(&passwords)?;
        }
        Ok(SecretHash::of(&content).to_hex())
    }

    /// Puts the passwords of the lines in. This comes just before the site is sent. Says whether all
    /// of them could be read. A line whose password could not goes on with the one that the engine
    /// has, if it has one, and nothing is held up.
    pub fn open_passwords(&mut self, vault: Option<&Vault>) -> bool {
        let mut has_all = true;
        for it in &self.passwords {
            let trunk = self
                .site
                .trunks
                .iter_mut()
                .find(|trunk| trunk.id == it.line);
            let Some(sign_in) = trunk.and_then(|trunk| trunk.sign_in.as_mut()) else {
                continue;
            };
            let opened =
                vault.and_then(|it_is| it_is.open_password(it.line, &it.server, &it.sealed));
            match opened {
                Some(password) => sign_in.password = TrunkPassword::This(password),
                None => has_all = false,
            }
        }
        has_all
    }

    /// Without rows that the engine did not take although they follow our rules, because it is
    /// older or newer than this server. Nothing is put in their place.
    pub fn leave_out(&mut self, refused: &[Broken]) {
        for row in refused {
            self.leave_out_row(row.clone());
        }
        self.leave_out_broken();
    }

    fn leave_out_row(&mut self, row: Broken) {
        if remove(&mut self.site, &row.row) {
            self.left_out.push(self.names.name(row));
        }
    }

    /// A call that nobody has taken comes to the messages of the extension that it has come to, if
    /// that one takes them and sends such calls nowhere else. That goes for one whose `then` had to
    /// be left out by `check` as well: a message is better than a call that ends. The engine does
    /// this only where the site says so, as for every other step.
    ///
    /// It does not go for a `then` that an engine has refused. The step to the messages is a row
    /// of the same name, so that engine would refuse it again, and each time with a site less.
    ///
    /// Where the messages would be one step too many on a way that somebody has asked for, that way
    /// stays as it is, and the pages say whose callers leave no message.
    fn lead_to_messages(&mut self) {
        let mut led = HashSet::new();
        for extension in &mut self.site.extensions {
            if extension.takes_messages && extension.then.is_none() {
                extension.then = Some(Target::Messages(extension.id));
                led.insert(extension.id);
            }
        }
        let too_far = one_step_too_far(&self.site);
        if too_far.is_empty() {
            return;
        }
        let most = ::types::limits::TARGET_STEPS;
        for extension in &mut self.site.extensions {
            if too_far.contains(&extension.id) && led.contains(&extension.id) {
                extension.then = None;
                let rule = format!(
                    "Its messages would be one step more than the {most} that a call can take."
                );
                let row = format!("{MESSAGES_OF}{}", extension.id);
                self.left_out.push(self.names.name(Broken {
                    row: row.into(),
                    rule: rule.into(),
                }));
            }
        }
        self.leave_out_broken();
    }

    /// A row can need another one, and is then broken in the next round. Says whether the site
    /// follows the rules now.
    fn leave_out_broken(&mut self) -> bool {
        while let Err(broken) = check_by_name(&self.site) {
            let before = self.left_out.len();
            for row in &broken {
                self.leave_out_row(row.clone());
            }
            if self.left_out.len() == before {
                // Nothing can be left out for this, and the engine would say the same. If a row was
                // not even valid, this only follows from that.
                if self.unusable.is_empty() {
                    let named = broken.into_iter().map(|row| self.names.name(row));
                    self.unusable = named.collect();
                }
                return false;
            }
        }
        true
    }
}

/// The extensions whose messages are the step after the last one that a call can take, on any way
/// of a site that follows the rules otherwise. `check` counts in the same way: whatever has a
/// `then` is a step itself, and so is each part of where a number leads.
fn one_step_too_far(site: &Site) -> HashSet<ExtensionId> {
    use ::types::limits::TARGET_STEPS;
    // Of two with the same name, it is the first, as for `check`.
    let extensions = site.extensions.iter().rev();
    let groups = site.groups.iter().rev();
    let ways = Ways {
        extensions: extensions.map(|it| (it.id, it.then.as_ref())).collect(),
        groups: groups.map(|it| (it.id, it.then.as_ref())).collect(),
    };
    let mut found = HashSet::new();
    let of_extensions = site.extensions.iter().map(|it| &it.then);
    let of_groups = site.groups.iter().map(|it| &it.then);
    for target in of_extensions.chain(of_groups).flatten() {
        ways.follow(target, TARGET_STEPS.saturating_sub(1), &mut found);
    }
    for number in &site.numbers {
        ways.follow(&number.target, TARGET_STEPS, &mut found);
    }
    found
}

/// Where calls go that nobody has taken, by whoever was called.
struct Ways<'a> {
    extensions: HashMap<ExtensionId, Option<&'a Target>>,
    groups: HashMap<GroupId, Option<&'a Target>>,
}

impl Ways<'_> {
    /// Goes every way from here that has this many steps, and notes the messages that come after
    /// the last of them.
    fn follow(&self, target: &Target, steps: usize, found: &mut HashSet<ExtensionId>) {
        let Some(steps) = steps.checked_sub(1) else {
            if let Target::Messages(id) = target {
                found.insert(*id);
            }
            return;
        };
        let after = match target {
            Target::Extension(id) => [self.extensions.get(id).copied().flatten(), None],
            Target::Group(id) => [self.groups.get(id).copied().flatten(), None],
            Target::Outside { then, .. } => [then.as_deref(), None],
            Target::ByHours { open, closed, .. } => [Some(&**open), Some(&**closed)],
            Target::Messages(_) | Target::Say(_) => [None, None],
        };
        for next in after.into_iter().flatten() {
            self.follow(next, steps, found);
        }
    }
}

/// The site that the engine would be told of this, for a look at what is wrong with it.
pub fn describe_any(stored: Stored) -> Described {
    let (database, facts) = any_site();
    describe(database, stored, &facts)
}

/// For questions to which none of this makes a difference.
fn any_site() -> (DatabaseId, Facts) {
    let database = DatabaseId::parse(&"0".repeat(32)).expect("an ID is 32 digits");
    let facts = Facts {
        zone: "UTC".into(),
        reach: Reach::default(),
        // Whatever the engine gets, a line has to follow the rules.
        uses_lines: true,
        most_minutes_a_day: None,
    };
    (database, facts)
}

/// Every rule that this would break, and how people know the rows. Nothing is left out.
pub fn broken(stored: Stored) -> (Vec<Broken>, Names) {
    let (database, facts) = any_site();
    let site = whole_site(database, stored, &facts);
    let broken = check_by_name(&site).err().unwrap_or_default();
    (broken, Names::of(&site))
}

/// The row of a route to emergency services, in front of the ID of its line.
const ROUTE: &str = "emergency route";

/// The rules of a site. They count the routes, so without the first one, a mistake in the second
/// one would look like a new one. Here a route goes by its line.
fn check_by_name(site: &Site) -> Result<(), Vec<Broken>> {
    let by_line = |broken: Broken| {
        let place = broken.row.strip_prefix(ROUTE);
        let place = place.and_then(|place| place.trim().parse::<usize>().ok());
        let route = place.and_then(|place| site.emergency.get(place.checked_sub(1)?));
        match route {
            Some(route) => Broken {
                row: format!("{ROUTE} {}", route.trunk).into(),
                ..broken
            },
            None => broken,
        }
    };
    check(site).map_err(|broken| broken.into_iter().map(by_line).collect())
}

/// Lowers what is above this. The setting can have been lowered since somebody has set it, and that
/// is no reason to stop all phones.
fn keep_to(most: u32, stored: &mut Stored, left_out: &mut Vec<Broken>) {
    let mut lower = |minutes: &mut u32, row: &dyn Fn() -> String| {
        if *minutes > most {
            let rule = format!(
                "Has {most} minutes a day and not {minutes}: {} allows no more.",
                crate::config::MOST_MINUTES
            );
            left_out.push(Broken {
                row: row().into(),
                rule: rule.into(),
            });
            *minutes = most;
        }
    };
    for line in &mut stored.lines {
        let name = &line.name;
        lower(&mut line.minutes_a_day, &|| format!("line {name}"));
    }
    if let Some(limits) = &mut stored.limits {
        for minutes in [
            &mut limits.minutes_a_day,
            &mut limits.extension_minutes_a_day,
        ] {
            lower(minutes, &|| "limits".into());
        }
    }
    for extension in &mut stored.extensions {
        let number = &extension.number;
        if let Some(minutes) = &mut extension.minutes_a_day {
            lower(minutes, &|| format!("{MINUTES_OF}{number}"));
        }
    }
}

/// Where an extension takes no messages, a call that was to go straight to them rings its phones. The engine
/// would refuse the number otherwise, and whoever calls would hear that it is not in use.
fn ring_instead(stored: &mut Stored, left_out: &mut Vec<Broken>) {
    let extensions = stored.extensions.iter();
    let takes_them = extensions.filter(|it| it.takes_messages);
    let takes_them: HashSet<_> = takes_them.map(|it| it.id).collect();
    for number in &mut stored.numbers {
        let closed = number.when_closed.as_mut().map(|closed| &mut closed.target);
        let mut rings = false;
        for target in iter::once(&mut number.target).chain(closed) {
            if let NumberTarget::Messages(id) = *target
                && !takes_them.contains(&id)
            {
                *target = NumberTarget::Extension(id);
                rings = true;
            }
        }
        if rings {
            left_out.push(Broken {
                row: format!("number {}", number.number).into(),
                rule: "Calls to it ring the extension, which takes no messages.".into(),
            });
        }
    }
}

fn whole_site(database: DatabaseId, stored: Stored, facts: &Facts) -> Site {
    let has_lines = !stored.lines.is_empty();
    // A site with lines needs some. Without a row for them, nothing can be called that costs money.
    let limits = stored.limits.filter(|_| has_lines);
    let limits = limits.or_else(|| has_lines.then(Limits::default));
    let routes = stored.lines.iter().filter_map(|line| {
        Some(EmergencyRoute {
            trunk: line.id,
            callback: line.callback?,
        })
    });
    let extensions = stored.extensions.into_iter();
    let hours = stored.hours.iter();
    let schedules: Vec<_> = hours
        .map(|it| it.plan.schedule(it.id, &facts.zone))
        .collect();
    let numbers = stored.numbers.into_iter();
    let origins = stored.origins.into_iter();
    Site {
        zone: facts.zone.clone(),
        origins: origins.map(|it| it.origin).collect(),
        emergency: routes.collect(),
        offices: stored.offices.into_iter().map(office_for_engine).collect(),
        extensions: extensions.map(|it| for_engine(it, facts)).collect(),
        groups: stored.groups.into_iter().map(group_for_engine).collect(),
        numbers: numbers
            .map(|number| number_for_engine(number, &schedules))
            .collect(),
        schedules,
        trunks: stored.lines.into_iter().map(line_for_engine).collect(),
        allowed: limits
            .as_ref()
            .map_or_else(Vec::new, |it| it.allowed.clone()),
        spending: limits.map(|limits| Spending {
            minutes_a_day: limits.minutes_a_day,
            extension_minutes_a_day: limits.extension_minutes_a_day,
            // Nobody can open a country yet.
            overseas_minutes_a_day: 0,
            overseas: Vec::new(),
        }),
        ..Site::empty(database)
    }
}

pub fn line_for_engine(line: Line) -> link::Trunk {
    let Provider {
        server,
        port,
        networks,
        inside,
        domain,
        from_user,
        shown_in,
        sends,
    } = line.provider;
    link::Trunk {
        id: line.id,
        name: line.name,
        office: line.office,
        server: server.as_str().into(),
        port,
        networks,
        our_port: line.our_port,
        inside,
        // The real one is put in when the site is sent. If that were forgotten, no line would get
        // the password of another one.
        sign_in: line.sign_in.map(|sign_in| TrunkSignIn {
            user: sign_in.user.as_str().into(),
            password: TrunkPassword::Kept,
            register: sign_in.register,
        }),
        domain: domain.map(|domain| domain.as_str().into()),
        from_user: from_user.map(|user| user.as_str().into()),
        shown_in,
        main_number: line.main_number,
        sends,
        calls: line.calls,
        minutes_a_day: line.minutes_a_day,
    }
}

/// If the hours of a number are not there, it is as if they were always open.
fn number_for_engine(number: Number, schedules: &[Schedule]) -> OutsideNumber {
    let to = |target| match target {
        NumberTarget::Extension(id) => Target::Extension(id),
        NumberTarget::Group(id) => Target::Group(id),
        NumberTarget::Messages(id) => Target::Messages(id),
        NumberTarget::Closed => Target::Say(Prompt::Closed),
        NumberTarget::NotInUse => Target::Say(Prompt::NotInUse),
    };
    let open = to(number.target);
    let closed = number.when_closed;
    let closed = closed.filter(|it| schedules.iter().any(|schedule| schedule.id == it.hours));
    OutsideNumber {
        number: number.number,
        name: number.name,
        trunk: number.line,
        target: match closed {
            Some(closed) => Target::ByHours {
                schedule: closed.hours,
                open: Box::new(open),
                closed: Box::new(to(closed.target)),
            },
            None => open,
        },
        if_unreachable: None,
    }
}

fn office_for_engine(office: Office) -> link::Office {
    let area_code = office.area_code.map_or(ANY_AREA_CODE, AreaCode::as_str);
    link::Office {
        id: office.id,
        name: office.name,
        networks: office.networks,
        area_code: area_code.into(),
    }
}

fn group_for_engine(group: Group) -> link::Group {
    link::Group {
        id: group.id,
        number: group.number,
        name: group.name,
        members: group.members,
        seconds: group.seconds.get(),
        then: group.then.map(target),
    }
}

fn target(then: Then) -> Target {
    match then {
        Then::Extension(id) => Target::Extension(id),
        Then::Group(id) => Target::Group(id),
    }
}

fn for_engine(extension: Extension, facts: &Facts) -> link::Extension {
    let device = |device: &Device| link::Device {
        id: device.username.clone(),
        kind: device.kind,
        digest: device.digest.clone(),
        connection_key: device.connection_key,
        can_wake: device
            .woken_by
            .is_some_and(|provider| facts.reach.covers(provider)),
        office: device.office,
    };
    link::Extension {
        id: extension.id,
        devices: extension.devices.iter().map(device).collect(),
        number: extension.number,
        name: extension.name,
        takes_messages: extension.takes_messages,
        shows: extension.shows,
        minutes_a_day: extension.minutes_a_day,
        seconds: extension.seconds.get(),
        then: extension.then.map(target),
        away: false,
    }
}

/// Leaves out what is too much. The database takes no more than this, unless a release allowed
/// more.
fn shorten(site: &mut Site, left_out: &mut Vec<Broken>) {
    use ::types::limits::{DEVICES, EXTENSIONS, GROUPS, MEMBERS_PER_GROUP, ORIGINS};
    let mut leave_out = |row: String, most: usize, what: &str| {
        left_out.push(Broken {
            row: row.into(),
            rule: format!("There can be at most {most} {what}.").into(),
        });
    };
    for extension in site
        .extensions
        .drain(EXTENSIONS.min(site.extensions.len())..)
    {
        let row = format!("extension {}", extension.number);
        leave_out(row, EXTENSIONS, "extensions");
    }
    let mut room = DEVICES;
    for extension in &mut site.extensions {
        for device in extension.devices.drain(room.min(extension.devices.len())..) {
            leave_out(format!("device {}", device.id), DEVICES, "devices");
        }
        room -= extension.devices.len();
    }
    for group in site.groups.drain(GROUPS.min(site.groups.len())..) {
        leave_out(format!("group {}", group.name), GROUPS, "groups");
    }
    for origin in site.origins.drain(ORIGINS.min(site.origins.len())..) {
        let row = format!("address of pages {origin}");
        leave_out(row, ORIGINS, "addresses of pages");
    }
    for group in &mut site.groups {
        if group.members.len() > MEMBERS_PER_GROUP {
            group.members.truncate(MEMBERS_PER_GROUP);
            let row = format!("group {}", group.name);
            leave_out(row, MEMBERS_PER_GROUP, "members");
        }
    }
}

/// Takes out the last row with this name, because the last one of two that clash is the broken
/// one. Says if there was one.
fn remove(site: &mut Site, row: &str) -> bool {
    if let Some(row) = row.strip_prefix("then of ") {
        // Whoever has it stays, with all phones.
        return then_of(site, row).is_some_and(|then| then.take().is_some());
    }
    if let Some(id) = row.strip_prefix(SHOWN_BY) {
        let id = ExtensionId::parse(id).ok();
        let mut extensions = site.extensions.iter_mut();
        let extension = extensions.rfind(|it| Some(it.id) == id);
        return extension.is_some_and(|it| it.shows.take().is_some());
    }
    let Some((kind, name)) = row.split_once(' ') else {
        return false;
    };
    match kind {
        "extension" => {
            let id = ExtensionId::parse(name).ok();
            let is_it = |extension: &link::Extension| Some(extension.id) == id;
            let place = site.extensions.iter().rposition(is_it);
            place.map(|place| site.extensions.remove(place)).is_some()
        }
        "device" => site.extensions.iter_mut().rev().any(|extension| {
            let is_it = |device: &link::Device| device.id.as_str() == name;
            let place = extension.devices.iter().rposition(is_it);
            place.map(|place| extension.devices.remove(place)).is_some()
        }),
        "group" => name
            .parse()
            .is_ok_and(|id| remove_from_groups(site, GroupId(id))),
        "number" => FullNumber::parse(name).is_ok_and(|number| remove_number(site, &number)),
        "schedule" => name
            .parse()
            .is_ok_and(|id| remove_hours(site, ScheduleId(id))),
        // An office is never left out, and neither is a line or a route to emergency services: it
        // could be the only one.
        _ => false,
    }
}

/// One that leads to something that is not there is said to be not in use. If that is not what is
/// wrong with it, it goes, unless a line needs it. Says if there was something to do.
fn remove_number(site: &mut Site, number: &FullNumber) -> bool {
    let is_it = |it: &OutsideNumber| it.number == *number;
    let Some(place) = site.numbers.iter().rposition(is_it) else {
        return false;
    };
    let nobody = Target::Say(Prompt::NotInUse);
    if let Some(it) = site.numbers.get_mut(place)
        && it.target != nobody
    {
        it.target = nobody;
        return true;
    }
    let is_needed = site.trunks.iter().any(|line| line.main_number == *number);
    if !is_needed {
        site.numbers.remove(place);
    }
    !is_needed
}

/// Without them, calls go as if it were always open: a phone that rings is better than a call that
/// reaches nobody. Says if there were some.
fn remove_hours(site: &mut Site, id: ScheduleId) -> bool {
    let Some(place) = site.schedules.iter().rposition(|it| it.id == id) else {
        return false;
    };
    site.schedules.remove(place);
    for number in &mut site.numbers {
        if let Target::ByHours { schedule, open, .. } = &mut number.target
            && *schedule == id
        {
            number.target = mem::replace(&mut **open, Target::Say(Prompt::NotInUse));
        }
    }
    true
}

/// Takes the members out of this group that are not there any more. If that is not what is wrong
/// with it, or if nobody is left, the group goes. Says if there was one.
fn remove_from_groups(site: &mut Site, id: GroupId) -> bool {
    let Some(place) = site.groups.iter().rposition(|group| group.id == id) else {
        return false;
    };
    let extensions: HashSet<_> = site.extensions.iter().map(|it| it.id).collect();
    let has_someone = site.groups.get_mut(place).is_some_and(|group| {
        let before = group.members.len();
        group.members.retain(|member| extensions.contains(member));
        !group.members.is_empty() && group.members.len() < before
    });
    if !has_someone {
        site.groups.remove(place);
    }
    true
}

/// Where calls go that nobody takes in this row, which is `extension <id>` or `group <id>`.
fn then_of<'a>(site: &'a mut Site, row: &str) -> Option<&'a mut Option<Target>> {
    match row.split_once(' ')? {
        ("extension", id) => {
            let id = ExtensionId::parse(id).ok()?;
            let mut extensions = site.extensions.iter_mut();
            Some(&mut extensions.rfind(|it| it.id == id)?.then)
        }
        ("group", id) => {
            let id = GroupId(id.parse().ok()?);
            let mut groups = site.groups.iter_mut();
            Some(&mut groups.rfind(|it| it.id == id)?.then)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
