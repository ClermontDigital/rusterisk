//! What happens to a call, by who calls and what they dialled. The order of the rules is here, and
//! the site only fills it in.

use std::collections::{BTreeSet, VecDeque};

use link::{Budget, Device, Extension, OutsideNumber, Site, Target, Trunk};
use types::{
    Caller, Cause, DeviceId, DeviceKind, Dialled, EmergencyNumber, ExtensionId, FullNumber,
    GivenName, GroupId, OfficeId, Place, ScheduleId, Shown, SoundKind, TrunkId, WayIn, Where,
    limits,
};

use crate::{
    back::Back,
    help::{Line, Room},
    leg::sound_of,
};

/// A call that is not for help. Only `emergency` makes one, so nobody can forget to ask it first.
#[derive(Debug, Clone, Copy)]
pub struct Ordinary<'a> {
    from: &'a Caller,
    dialled: &'a Dialled,
}

#[derive(Debug, PartialEq, Eq)]
pub struct OrdinaryPlan {
    /// Of whoever calls.
    pub sound: SoundKind,
    /// What the other phones show.
    pub shown: Shown,
    /// Which of our numbers in the public network was called, if it was one.
    pub called: Option<OurNumber>,
    pub first: Step,
    /// Emergency services may be calling back, and who rings before `first` then.
    pub back: Option<Back>,
}

/// See `OutsideNumber`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OurNumber {
    pub number: FullNumber,
    pub if_unreachable: Option<FullNumber>,
}

impl OurNumber {
    fn new(number: &OutsideNumber) -> Self {
        Self {
            number: number.number.clone(),
            if_unreachable: number.if_unreachable.clone(),
        }
    }
}

/// For whom the site passes a call on to a number outside. There is one such call at a time for
/// each of them, because whoever has that number may pass it back to us.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum For {
    /// This number of ours was called.
    Number(FullNumber),
    /// The same, perhaps by emergency services.
    Help(FullNumber),
    /// A colleague calls, and this extension or group has a number outside in its `then`.
    Extension(ExtensionId),
    Group(GroupId),
}

/// The phones that can ring for a call, wherever it goes before somebody answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnTheWay {
    /// It never comes to a phone.
    NoPhones,
    /// None of them is there.
    Nobody,
    Somebody,
}

impl OrdinaryPlan {
    pub fn goes_out(&self) -> bool {
        matches!(self.first, Step::Outside(_))
    }

    /// Whoever calls may be from emergency services. Then sound also comes from where the site does
    /// not say that it would.
    pub fn may_be_help(mut self, back: Back) -> Self {
        if let SoundKind::Trunk { emergency, .. } = &mut self.sound {
            *emergency = true;
        }
        self.back = Some(back);
        self
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    To(Target),
    Outside(Outside),
    /// The engine answers by itself and plays a tone, so that a phone hears whether sound gets
    /// through to it.
    Check,
    /// Something breaks here, to see what a fault does.
    #[cfg(any(test, feature = "faults"))]
    Break,
    /// The same in `crates/sound`.
    #[cfg(any(test, feature = "faults"))]
    BreakSound,
}

/// A call to the public network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outside {
    pub number: FullNumber,
    /// Whose minutes it uses up, besides those of the line.
    pub budgets: Vec<Budget>,
    /// Those count, but however many are used up, it is called.
    pub has_no_limit: bool,
    /// The lines that it can take, the best one first.
    pub ways: VecDeque<Way>,
}

/// A line, and which of our numbers a call shows there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    pub trunk: TrunkId,
    pub shown: FullNumber,
}

/// For every phone, emergency numbers come before everything else, also before an extension with
/// that number and before the question of whose phone it is. The site is not asked, so nothing that
/// is wrong there can matter to whoever calls for help.
///
/// Only phones call for help. A call on a line comes in, whatever number it is for.
pub fn emergency<'a>(
    from: &'a Caller,
    dialled: &'a Dialled,
) -> Result<EmergencyNumber, Ordinary<'a>> {
    let number = match from {
        Caller::Device(_) | Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) => {
            dialled.emergency()
        }
        Caller::Trunk(_) => None,
    };
    number.ok_or(Ordinary { from, dialled })
}

/// What calls for help. A device that is not in the site any more counts as a desk phone, and so
/// does one that has not signed in.
pub fn kind_of(site: &Site, from: &Caller) -> DeviceKind {
    let device = match from {
        Caller::Device(id) => owner(site, id),
        Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) | Caller::Trunk(_) => None,
    };
    device.map_or(DeviceKind::Desk, |(_, device)| device.kind)
}

/// Whether a voice is of any use to whoever calls for help. An app hands the call over to the phone
/// that it runs on, and whoever dials 106 has a text phone. So those are told no as soon as nobody
/// can be reached.
pub fn can_hear(kind: DeviceKind, number: EmergencyNumber) -> bool {
    let is_desk = match kind {
        DeviceKind::Desk => true,
        DeviceKind::App | DeviceKind::Browser => false,
    };
    is_desk && number.to_send() != "106"
}

/// What a line has for a call for help. See `Line`.
#[derive(Debug, Clone, Copy)]
pub struct ForHelp {
    pub room: Room,
    pub can_guess: bool,
    pub has_just_ended: bool,
    pub is_silent: bool,
}

/// All lines, in the order of the site, for a call for help.
pub fn lines(site: &Site, has: impl Fn(&Trunk) -> ForHelp) -> Vec<Line> {
    let has_route = |trunk: TrunkId| site.emergency.iter().any(|route| route.trunk == trunk);
    let lines = site.trunks.iter().map(|trunk| {
        let ForHelp {
            room,
            can_guess,
            has_just_ended,
            is_silent,
        } = has(trunk);
        Line {
            trunk: trunk.id,
            office: trunk.office,
            has_route: has_route(trunk.id),
            room,
            can_guess,
            has_just_ended,
            is_silent,
        }
    });
    lines.collect()
}

/// What a phone shows while whoever calls for help hears that there is no line. Without that it
/// shows the number and a clock, and somebody else in the room can believe that help is on its way.
///
/// `None` if there is a line. Once a line can answer such a call, the words have to go away again,
/// and nobody knows of any phone whether they do. `None` as well if the engine has no site yet,
/// because there may be a line that it does not know. Every site has an office.
pub fn not_connected(site: &Site, number: EmergencyNumber) -> Option<Shown> {
    let is_known = !site.offices.is_empty();
    (is_known && site.trunks.is_empty()).then(|| Shown {
        number: Some(number.dialled().into()),
        name: Some("NOT CONNECTED".into()),
    })
}

/// `shown` is what a line says about whoever calls. The error is why nobody rings.
pub fn plan(
    site: &Site,
    call: Ordinary<'_>,
    address: Where,
    shown: Option<&Shown>,
) -> Result<OrdinaryPlan, Cause> {
    let Ordinary { from, dialled } = call;
    let id = match from {
        Caller::Device(id) => id,
        Caller::Trunk(trunk) => return from_outside(site, *trunk, dialled, shown),
        Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) => return Err(Cause::NotAllowed),
    };
    // It may have been removed since it signed in.
    let (own, device) = owner(site, id).ok_or(Cause::NotAllowed)?;
    let first = fault(dialled).or_else(|| feature(dialled));
    let first = first.or_else(|| inside(site, dialled).map(Step::To));
    let (first, called) = match first {
        Some(first) => (first, None),
        None => outside(site, own, office(site, from, address), dialled)?,
    };
    Ok(OrdinaryPlan {
        back: None,
        called,
        sound: sound_of(device.kind, address.ip()),
        shown: Shown {
            number: Some(own.number.as_str().into()),
            name: Some(own.name.as_str().into()),
        },
        first,
    })
}

/// What somebody in this office has dialled, if it is a number of the public network and nobody in
/// the site has it as well.
fn full_number(site: &Site, office: Option<OfficeId>, dialled: &Dialled) -> Option<FullNumber> {
    if inside(site, dialled).is_some() {
        return None;
    }
    let mut offices = site.offices.iter();
    let office = office.and_then(|id| offices.find(|office| office.id == id));
    FullNumber::read(dialled, office.map_or("", |office| &office.area_code))
}

/// Whether what the provider of this line calls is a number of the site.
pub fn is_ours(site: &Site, line: TrunkId, called: &Dialled) -> bool {
    let line = site.trunks.iter().find(|trunk| trunk.id == line);
    let mut offices = site.offices.iter();
    let office = line.and_then(|line| offices.find(|office| office.id == line.office));
    let number = FullNumber::from_line(called, office.map_or("", |office| &office.area_code));
    number.is_some_and(|number| site.numbers.iter().any(|it| it.number == number))
}

/// What the journal says was dialled. A number of the public network has one form there, however
/// somebody has written it.
pub fn written(site: &Site, call: Ordinary<'_>, address: Where) -> Dialled {
    let Ordinary { from, dialled } = call;
    let number = match from {
        Caller::Device(_) => full_number(site, office(site, from, address), dialled),
        Caller::Trunk(_) | Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) => None,
    };
    let number = number.and_then(|number| Dialled::parse(number.as_str()));
    number.unwrap_or_else(|| dialled.clone())
}

/// A colleague dials what nobody here has. The error is why the call does not go out.
fn outside(
    site: &Site,
    own: &Extension,
    office: Option<OfficeId>,
    dialled: &Dialled,
) -> Result<(Step, Option<OurNumber>), Cause> {
    let number = full_number(site, office, dialled).filter(|_| !site.trunks.is_empty());
    let number = number.ok_or(Cause::NotFound)?;
    // One of our own does not go out to come in again. That would take two places and cost money.
    if let Some(ours) = site.numbers.iter().find(|it| it.number == number) {
        return Ok((Step::To(ours.target.clone()), Some(OurNumber::new(ours))));
    }
    let outside = as_dialled(site, own, office, number)?;
    Ok((Step::Outside(outside), None))
}

/// As if this person dials it.
fn as_dialled(
    site: &Site,
    own: &Extension,
    office: Option<OfficeId>,
    number: FullNumber,
) -> Result<Outside, Cause> {
    if own.minutes_a_day == Some(0) {
        return Err(Cause::NotAllowed);
    }
    let ways = ways(site, own, office);
    opened(site, number, Budget::Extension(own.id), ways)
}

/// If the site lets anybody call a number of this kind.
fn opened(
    site: &Site,
    number: FullNumber,
    pays: Budget,
    ways: VecDeque<Way>,
) -> Result<Outside, Cause> {
    let mut budgets = vec![Budget::Site, pays];
    let is_open = match number.place() {
        Place::Home(kind) => site.allowed.contains(&kind),
        Place::Overseas(country) => {
            budgets.push(Budget::Overseas);
            let spending = site.spending.as_ref();
            spending.is_some_and(|spending| spending.overseas.contains(&country))
        }
        Place::Closed => false,
    };
    let outside = Outside {
        number,
        budgets,
        has_no_limit: false,
        ways,
    };
    is_open.then_some(outside).ok_or(Cause::NotAllowed)
}

/// The site passes a call on to this number. A colleague who has called a group pays for that
/// themselves, because a group is nobody. `None`: it may not be called.
///
/// For emergency services who call back, nobody asks what may be called. Otherwise a limit that
/// somebody sets in a hurry could cut off the way to whoever needs help.
pub fn passed_on(
    site: &Site,
    number: &FullNumber,
    whose: &For,
    caller: Option<&DeviceId>,
) -> Option<Outside> {
    if site.numbers.iter().any(|ours| ours.number == *number) {
        return None;
    }
    let mut extensions = site.extensions.iter();
    let ways_for = |called: &FullNumber| {
        let ours = site.numbers.iter().find(|it| it.number == *called)?;
        let first = Way {
            trunk: ours.trunk,
            shown: called.clone(),
        };
        Some(in_order(site, Some(first)))
    };
    let own = match whose {
        For::Number(called) => {
            let pays = Budget::Diversion(called.clone());
            return opened(site, number.clone(), pays, ways_for(called)?).ok();
        }
        For::Help(called) => {
            return Some(Outside {
                number: number.clone(),
                budgets: vec![Budget::Site],
                has_no_limit: true,
                ways: ways_for(called)?,
            });
        }
        For::Extension(id) => extensions.find(|it| it.id == *id)?,
        For::Group(_) => owner(site, caller?)?.0,
    };
    let mut devices = own.devices.iter();
    let office = devices.find_map(|device| office_of(site, own, device));
    let office = office.or(site.offices.first().map(|office| office.id));
    as_dialled(site, own, office, number.clone()).ok()
}

/// Whoever is `away` has chosen that, so they count as somebody who is there. In a group the others
/// count, if there are any.
pub fn on_the_way(
    site: &Site,
    closed: &BTreeSet<ScheduleId>,
    first: &Target,
    is_there: impl Fn(&Device) -> bool,
) -> OnTheWay {
    let mut has_phones = false;
    let mut next = Some(first);
    for _ in 0..limits::TARGET_STEPS {
        let Some(target) = next.take() else {
            break;
        };
        let (rings, then) = match target {
            Target::Extension(id) => match extension(site, *id) {
                Some(it) if it.away => return OnTheWay::Somebody,
                Some(it) => (vec![it], it.then.as_ref()),
                None => (Vec::new(), None),
            },
            Target::Group(id) => match site.groups.iter().find(|it| it.id == *id) {
                Some(group) => {
                    let members = group.members.iter();
                    let members = members.filter_map(|id| extension(site, *id));
                    let (away, others): (Vec<_>, Vec<_>) = members.partition(|it| it.away);
                    if !away.is_empty() && others.is_empty() {
                        if group.then.is_some() {
                            return OnTheWay::Somebody;
                        }
                        has_phones = true;
                    }
                    (others, group.then.as_ref())
                }
                None => (Vec::new(), None),
            },
            Target::ByHours {
                schedule,
                open,
                closed: then,
            } => {
                let is_closed = closed.contains(schedule);
                (Vec::new(), Some(&**if is_closed { then } else { open }))
            }
            Target::Outside { then, .. } => (Vec::new(), then.as_deref()),
            Target::Messages(_) | Target::Say(_) => (Vec::new(), None),
        };
        let mut devices = rings.iter().flat_map(|it| &it.devices).peekable();
        has_phones |= devices.peek().is_some();
        if devices.any(&is_there) {
            return OnTheWay::Somebody;
        }
        next = then;
    }
    match has_phones {
        true => OnTheWay::Nobody,
        false => OnTheWay::NoPhones,
    }
}

/// All who can take a call from emergency services who call back, whoever matters most first: the
/// phone that has dialled last, whom the site names for that, the other phones that have dialled,
/// and then the phones of the number. Hours do not count, and nobody is `away`.
pub fn for_a_call_back<'a>(
    site: &'a Site,
    closed: &BTreeSet<ScheduleId>,
    back: &Back,
    first: &Target,
) -> Vec<(&'a Extension, &'a Device)> {
    let mut dialled = back.phones.iter().filter_map(|id| owner(site, id));
    let last = dialled.next();
    let routes = site.emergency.iter().filter(|it| it.trunk == back.trunk);
    let named = routes.filter_map(|route| extension(site, route.callback));
    let of_number = leads_to(site, closed, first);
    let all = last
        .into_iter()
        .chain(named.flat_map(phones_of))
        .chain(dialled)
        .chain(of_number.into_iter().flat_map(phones_of));
    let mut seen = BTreeSet::new();
    all.filter(|(_, device)| seen.insert(&device.id)).collect()
}

/// Everybody to whom this leads at any hour, those of the hour first. No `then` counts.
fn leads_to<'a>(
    site: &'a Site,
    closed: &BTreeSet<ScheduleId>,
    first: &Target,
) -> Vec<&'a Extension> {
    let mut found = Vec::new();
    let mut ways = vec![(first, limits::TARGET_STEPS)];
    while let Some((target, steps)) = ways.pop() {
        match target {
            Target::Extension(id) => found.extend(extension(site, *id)),
            Target::Group(id) => {
                let group = site.groups.iter().find(|it| it.id == *id);
                let members = group.into_iter().flat_map(|group| &group.members);
                found.extend(members.filter_map(|id| extension(site, *id)));
            }
            Target::ByHours {
                schedule,
                open,
                closed: then,
            } => {
                // The last one that goes in is the next one that comes out.
                let ways_on = match closed.contains(schedule) {
                    true => [open, then],
                    false => [then, open],
                };
                let steps = steps.checked_sub(1);
                ways.extend(ways_on.into_iter().filter_map(|way| Some((&**way, steps?))));
            }
            Target::Outside { .. } | Target::Messages(_) | Target::Say(_) => {}
        }
    }
    found
}

fn phones_of(extension: &Extension) -> impl Iterator<Item = (&Extension, &Device)> {
    let devices = extension.devices.iter();
    devices.map(move |device| (extension, device))
}

pub fn extension(site: &Site, id: ExtensionId) -> Option<&Extension> {
    site.extensions.iter().find(|it| it.id == id)
}

fn with_main_number(line: &Trunk) -> Way {
    Way {
        trunk: line.id,
        shown: line.main_number.clone(),
    }
}

/// First the line of the number that this person shows, or else the first one of the office. After
/// it come all others in the order of the site. There the call shows the main number, because a
/// provider takes no number that is not on the line.
fn ways(site: &Site, own: &Extension, office: Option<OfficeId>) -> VecDeque<Way> {
    let of_number = own.shows.as_ref().and_then(|shows| {
        let number = site.numbers.iter().find(|it| it.number == *shows)?;
        let line = site.trunks.iter().find(|it| it.id == number.trunk)?;
        Some(Way {
            trunk: line.id,
            shown: shows.clone(),
        })
    });
    let of_office = || {
        let mut lines = site.trunks.iter();
        let line = lines.find(|line| Some(line.office) == office);
        line.or(site.trunks.first()).map(with_main_number)
    };
    in_order(site, of_number.or_else(of_office))
}

/// This line, and then all others in the order of the site, with their main numbers.
fn in_order(site: &Site, first: Option<Way>) -> VecDeque<Way> {
    let is_first = |way: &Way| first.as_ref().is_some_and(|it| it.trunk == way.trunk);
    let others: Vec<_> = site
        .trunks
        .iter()
        .map(with_main_number)
        .filter(|it| !is_first(it))
        .collect();
    first.into_iter().chain(others).collect()
}

/// A call comes in on this line for one of our numbers. Which line that is does not matter, because
/// a provider can send the calls for a number on any of them. If the number is not in the site any
/// more, it has gone since the call came.
fn from_outside(
    site: &Site,
    trunk: TrunkId,
    dialled: &Dialled,
    shown: Option<&Shown>,
) -> Result<OrdinaryPlan, Cause> {
    let mut lines = site.trunks.iter();
    let line = lines.find(|line| line.id == trunk).ok_or(Cause::NoTrunk)?;
    let mut numbers = site.numbers.iter();
    let number = numbers.find(|it| it.number.as_str() == dialled.as_str());
    let number = number.ok_or(Cause::NotFound)?;
    Ok(OrdinaryPlan {
        sound: SoundKind::Trunk {
            networks: line.networks.clone(),
            emergency: false,
            inside: line.inside,
        },
        shown: shown_from_outside(number, shown),
        called: Some(OurNumber::new(number)),
        first: Step::To(number.target.clone()),
        back: None,
    })
}

/// The number of whoever calls, as people dial it, so that a phone can call back. In front of it
/// stands which of our numbers was called, if that has a name. Phones show either the name or both.
fn shown_from_outside(called: &OutsideNumber, shown: Option<&Shown>) -> Shown {
    let number = shown.and_then(|shown| shown.number.as_deref());
    let number = number.map(as_people_dial);
    let name = called.name.as_ref().map(|name| match &number {
        Some(number) => format!("{} {number}", name.as_str()),
        None => name.as_str().to_owned(),
    });
    Shown {
        number: number.map(Into::into),
        name: name.map(Into::into),
    }
}

fn as_people_dial(number: &str) -> String {
    match FullNumber::parse(number) {
        Ok(number) => number.national(),
        Err(_) => number.to_owned(),
    }
}

/// What a phone shows of somebody who was called and whom a transfer brings there.
pub fn shown_of(site: &Site, who: &link::Party) -> Shown {
    let (number, name) = match who {
        link::Party::Extension { id, number, .. } => {
            let name = extension(site, *id).map(|it| it.name.as_str().to_owned());
            (Some(number.as_str().to_owned()), name)
        }
        link::Party::Line { number, .. } => {
            let number = number.as_ref().map(|it| as_people_dial(it.as_str()));
            (number, None)
        }
        link::Party::Stranger(_) => (None, None),
    };
    Shown {
        number: number.map(Into::into),
        name: name.map(Into::into),
    }
}

/// What a phone dials to hear whether sound gets through to it.
pub const SOUND_CHECK: &str = "*99";

/// A number that is for the engine itself. Only a phone of the site gets this far.
fn feature(dialled: &Dialled) -> Option<Step> {
    (dialled.as_str() == SOUND_CHECK).then_some(Step::Check)
}

/// Who has this number in the office.
fn inside(site: &Site, dialled: &Dialled) -> Option<Target> {
    let mut extensions = site.extensions.iter();
    if let Some(extension) = extensions.find(|it| it.number.as_str() == dialled.as_str()) {
        return Some(Target::Extension(extension.id));
    }
    let mut groups = site.groups.iter();
    let group = groups.find(|it| {
        let number = it.number.as_ref();
        number.is_some_and(|number| number.as_str() == dialled.as_str())
    })?;
    Some(Target::Group(group.id))
}

/// Numbers that make something break. A release does not know them.
#[cfg(any(test, feature = "faults"))]
fn fault(dialled: &Dialled) -> Option<Step> {
    match dialled.as_str() {
        "*990" => Some(Step::Break),
        "*992" => Some(Step::BreakSound),
        "*994" => panic!("the fault that someone has dialled"),
        _ => None,
    }
}

/// After this one, the next search for an office breaks. Nobody has the number, and the phone hears
/// that.
#[cfg(any(test, feature = "faults"))]
pub fn breaks_an_office(dialled: &Dialled) -> bool {
    dialled.as_str() == "*995"
}

#[cfg(not(any(test, feature = "faults")))]
fn fault(_: &Dialled) -> Option<Step> {
    None
}

/// Where someone calls from: the office whose network it is, or else the one of their phone, or else
/// the first one. `None`: the site has none.
///
/// Over TLS anybody can come from any address. So there only the phone says it, or for somebody who
/// has not signed in the name that was given.
pub fn office(site: &Site, from: &Caller, address: Where) -> Option<OfficeId> {
    let here = || site.office_at(address);
    let office = match from {
        Caller::Device(id) => here().or_else(|| {
            let (extension, device) = owner(site, id)?;
            office_of(site, extension, device)
        }),
        Caller::Stranger(WayIn::LocalNetwork) | Caller::Trunk(_) => here(),
        Caller::Stranger(WayIn::Tls(given)) => office_of_given(site, given),
    };
    office.or(site.offices.first().map(|office| office.id))
}

/// The office that this phone names, or else the one of the number that its person shows.
fn office_of(site: &Site, extension: &Extension, device: &Device) -> Option<OfficeId> {
    let there_is = |id: &OfficeId| site.offices.iter().any(|office| office.id == *id);
    let of_number = || {
        let shows = extension.shows.as_ref()?;
        let number = site.numbers.iter().find(|it| it.number == *shows)?;
        let trunk = site.trunks.iter().find(|it| it.id == number.trunk)?;
        Some(trunk.office).filter(there_is)
    };
    device.office.filter(there_is).or_else(of_number)
}

/// The office that a phone would have whose name somebody has given. Nobody has proved that name.
/// So it says where help may be needed and nothing else, and only this function looks for a phone
/// by it.
fn office_of_given(site: &Site, given: &GivenName) -> Option<OfficeId> {
    let (extension, device) = find(site, |device| device.id.as_str() == given.as_str())?;
    office_of(site, extension, device)
}

/// Whose phone this is. `None`: it is not in the site.
pub fn owner<'a>(site: &'a Site, id: &DeviceId) -> Option<(&'a Extension, &'a Device)> {
    find(site, |device| device.id == *id)
}

fn find(site: &Site, is_it: impl Fn(&Device) -> bool) -> Option<(&Extension, &Device)> {
    site.extensions.iter().find_map(|extension| {
        let device = extension.devices.iter().find(|device| is_it(device))?;
        Some((extension, device))
    })
}
