//! Everything the engine has to know about a site: who has which phone, the lines to the outside,
//! and where a call goes.

use std::{collections::HashSet, fmt};

use jiff::{
    civil::{Date, Weekday},
    tz::TimeZone,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use types::{
    CountryCode, DatabaseId, DeviceId, DeviceKind, DisplayName, ExtensionId, ExtensionNumber,
    FullNumber, GroupId, KeyHash, Net, NumberKind, OfficeId, Origin, ScheduleId, Secret, SipDigest,
    Timestamp, TrunkId, Where,
};

use crate::{FORMAT, PhoneStatus};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub format: u16,
    pub database: DatabaseId,
    pub revision: u64,
    /// Such as `Australia/Brisbane`.
    pub zone: Box<str>,
    /// The network that a phone calls from decides to which one it belongs. Over TLS there is no such
    /// network. If none fits, it is the one that the phone names, then the one of the number that its
    /// extension shows, or else the first one.
    pub offices: Vec<Office>,
    pub extensions: Vec<Extension>,
    /// Calls to the outside try them in this order.
    pub trunks: Vec<Trunk>,
    /// Those on the trunks.
    pub numbers: Vec<OutsideNumber>,
    /// Tried in this order, those of the office of the caller first. May be empty.
    pub emergency: Vec<EmergencyRoute>,
    /// Which numbers in Australia can be called.
    pub allowed: Vec<NumberKind>,
    /// A site with a trunk has it.
    pub spending: Option<Spending>,
    pub groups: Vec<Group>,
    pub schedules: Vec<Schedule>,
    /// The pages that can open a connection as a browser.
    pub origins: Vec<Origin>,
}

/// A place with phones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Office {
    pub id: OfficeId,
    pub name: DisplayName,
    /// Where its phones are. May be empty, and then each phone has to name its office.
    pub networks: Vec<Net>,
    /// What people leave out when they dial a number nearby, such as `07`.
    pub area_code: Box<str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extension {
    pub id: ExtensionId,
    /// What colleagues dial. It can change, and somebody else can get it.
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub devices: Vec<Device>,
    pub takes_messages: bool,
    /// The number that people outside see. `None`: the main number of the trunk.
    pub shows: Option<FullNumber>,
    /// For calls to the outside. `None`: as much as the site gives everyone. 0: nobody outside but
    /// emergency services. It never means "no limit".
    pub minutes_a_day: Option<u32>,
    /// How long it rings.
    pub seconds: u8,
    /// Where a call goes that nobody here has taken. It does not count while a group rings. `None`:
    /// the call ends.
    pub then: Option<Target>,
    /// It does not ring, also not in a group, and a call goes to `then` at once. Only when emergency
    /// services may be calling back, it rings all the same.
    pub away: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub id: DeviceId,
    pub kind: DeviceKind,
    /// A browser has none, and everything else has one.
    pub digest: Option<SipDigest>,
    /// Every app has one, and nothing else.
    pub connection_key: Option<KeyHash>,
    /// A push can wake it.
    pub can_wake: bool,
    /// Where a desk phone is, for when no network says it. Nothing else has one.
    pub office: Option<OfficeId>,
}

/// A line to the outside, from a phone provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trunk {
    pub id: TrunkId,
    pub name: DisplayName,
    pub office: OfficeId,
    /// A host name or an IPv4 address. A name that ends in `.invalid` is never looked up: nobody
    /// can have one (RFC 6761), and the tests of the engine use them.
    ///
    /// With `inside` it is always an address, and only then can it be a private one.
    pub server: Box<str>,
    /// `None`: the provider's DNS says which.
    pub port: Option<u16>,
    /// The provider's addresses for messages and sound.
    pub networks: Vec<Net>,
    /// The one that we use for it. No other trunk has it, and it stays as long as the trunk does.
    pub our_port: u16,
    /// The provider is reached through a network of our own, so it is told our address in there.
    pub inside: bool,
    pub sign_in: Option<TrunkSignIn>,
    /// What stands after the `@` in our addresses, if that is not `server`.
    pub domain: Option<Box<str>>,
    /// What stands in front of it, if that is not the name in `sign_in`.
    pub from_user: Option<Box<str>>,
    /// Where the provider looks for the number that we show.
    pub shown_in: ShownIn,
    /// Emergency services see this one, whoever calls.
    pub main_number: FullNumber,
    pub sends: NumberFormat,
    /// How many it can take at once.
    pub calls: u16,
    pub minutes_a_day: u32,
}

impl Trunk {
    /// Whether the ordinary calls on this trunk end once `new`, which has the same ID, is in its
    /// place. For them, a trunk that gets another provider counts as removed. A call to emergency
    /// services goes on.
    ///
    /// A network that gets wider is still there. One that is cut in two is gone, even if both halves
    /// are there. That is rare, and this way the rule stays simple.
    pub fn loses_its_calls(&self, new: &Self) -> bool {
        let is_there = |net: &Net| new.networks.iter().any(|it| net.is_inside(it));
        !self.server.eq_ignore_ascii_case(&new.server)
            || self.port != new.port
            || self.inside != new.inside
            || self.our_port != new.our_port
            || !self.networks.iter().all(is_there)
    }

    /// Whether it has to sign in and nobody knows with what. It is no trunk without a sign-in: it
    /// makes no ordinary calls, and one to emergency services is still tried.
    pub fn lacks_password(&self) -> bool {
        let sign_in = self.sign_in.as_ref();
        sign_in.is_some_and(|it| it.password == TrunkPassword::Kept)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrunkSignIn {
    pub user: Box<str>,
    pub password: TrunkPassword,
    pub register: bool,
}

/// Always one of the two. A site that says nothing here is refused, or a mistake would look like
/// `Kept`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrunkPassword {
    This(Secret),
    /// The one that the engine has. The server says this if it cannot read its own any more. In a
    /// site that the engine uses, it means that the engine has none either.
    Kept,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShownIn {
    /// It always shows the main number, whatever we say.
    Nowhere,
    From,
    /// `P-Asserted-Identity`.
    AssertedIdentity,
    /// `Remote-Party-ID`.
    RemotePartyId,
}

/// How a trunk wants numbers to be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumberFormat {
    /// `0733334444`
    National,
    /// `733334444`
    NationalWithoutZero,
    /// `61733334444`
    International,
    /// `+61733334444`
    InternationalWithPlus,
}

/// Emergency services see the main number of the trunk. Within an office, trunks without a route
/// are tried after those that have one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmergencyRoute {
    pub trunk: TrunkId,
    /// Who is rung when they call back.
    pub callback: ExtensionId,
}

/// One of our numbers in the public network, and where a call to it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutsideNumber {
    pub number: FullNumber,
    /// Phones show it in front of the caller, so that people know what was called.
    pub name: Option<DisplayName>,
    pub trunk: TrunkId,
    pub target: Target,
    /// Called when no phone of the target can be reached, such as when the office is offline.
    pub if_unreachable: Option<FullNumber>,
}

/// How many minutes of calls to the outside there can be in 24 hours. Calls to emergency services
/// count nowhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spending {
    /// All of them together.
    pub minutes_a_day: u32,
    /// Each extension that has no limit of its own.
    pub extension_minutes_a_day: u32,
    pub overseas_minutes_a_day: u32,
    /// The countries that can be called.
    pub overseas: Vec<CountryCode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Target {
    Extension(ExtensionId),
    Group(GroupId),
    /// The messages of this extension, without ringing.
    Messages(ExtensionId),
    /// A number outside, such as a mobile. If the site does not allow it, or it is one of our own,
    /// the call goes on to `then` at once.
    Outside {
        number: FullNumber,
        seconds: u8,
        then: Option<Box<Target>>,
    },
    Say(Prompt),
    ByHours {
        schedule: ScheduleId,
        open: Box<Target>,
        closed: Box<Target>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Prompt {
    Closed,
    NotInUse,
}

/// Extensions that ring together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: GroupId,
    /// What colleagues dial. `None`: only calls from outside get here.
    pub number: Option<ExtensionNumber>,
    pub name: DisplayName,
    /// If they have more phones than can ring at once, the first ones do.
    pub members: Vec<ExtensionId>,
    pub seconds: u8,
    /// Where the call goes if nobody has answered by then. `None`: it ends.
    pub then: Option<Target>,
}

/// When an office is open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub id: ScheduleId,
    pub name: DisplayName,
    pub zone: Box<str>,
    pub week: Vec<Open>,
    /// These count instead of the day of the week.
    pub special: Vec<SpecialDay>,
}

impl Schedule {
    /// Whether it is open at this moment, by the clock on the wall in its zone. An opening has begun
    /// at `from`, and at `to` it is over.
    ///
    /// Open as well if nobody knows the zone, which can be so with a site from the disk of another
    /// release: a phone that rings is better than a call that reaches nobody.
    pub fn is_open(&self, at: Timestamp) -> bool {
        let Ok(zone) = TimeZone::get(&self.zone) else {
            return true;
        };
        let here = zone.to_datetime(at);
        let minutes = |of: i8| u16::from(of.unsigned_abs());
        let time = TimeOfDay(minutes(here.hour()) * 60 + minutes(here.minute()));
        let is_now = |hours: &Hours| (hours.from..hours.to).contains(&time);
        if let Some(special) = self.special.iter().find(|it| it.date == here.date()) {
            return special.open.iter().any(is_now);
        }
        let today = Day::from(here.weekday());
        let mut week = self.week.iter();
        week.any(|open| open.day == today && is_now(&open.hours))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    pub day: Day,
    pub hours: Hours,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialDay {
    pub date: Date,
    /// Empty: closed.
    pub open: Vec<Hours>,
}

/// Within one day. Whoever is open past midnight has one of these on each of the two days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hours {
    pub from: TimeOfDay,
    pub to: TimeOfDay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Day {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl From<Weekday> for Day {
    fn from(day: Weekday) -> Self {
        match day {
            Weekday::Monday => Self::Monday,
            Weekday::Tuesday => Self::Tuesday,
            Weekday::Wednesday => Self::Wednesday,
            Weekday::Thursday => Self::Thursday,
            Weekday::Friday => Self::Friday,
            Weekday::Saturday => Self::Saturday,
            Weekday::Sunday => Self::Sunday,
        }
    }
}

/// Minutes since midnight, written as `08:30`. `24:00` is the end of the day.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeOfDay(u16);

impl TimeOfDay {
    const LAST: u16 = 24 * 60;

    pub fn parse(text: &str) -> Option<Self> {
        let [a, b, b':', c, d] = *text.as_bytes() else {
            return None;
        };
        let number = |tens: u8, ones: u8| {
            let digit = |b: u8| b.is_ascii_digit().then(|| u16::from(b - b'0'));
            Some(digit(tens)? * 10 + digit(ones)?)
        };
        let (hours, minutes) = (number(a, b)?, number(c, d)?);
        let time = hours * 60 + minutes;
        (minutes < 60 && time <= Self::LAST).then_some(Self(time))
    }

    pub fn minutes(self) -> u16 {
        self.0
    }
}

impl fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.0 / 60, self.0 % 60)
    }
}

impl fmt::Debug for TimeOfDay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TimeOfDay({self})")
    }
}

impl Serialize for TimeOfDay {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for TimeOfDay {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let wrong = || de::Error::custom("a time of day is 00:00 to 24:00");
        Self::parse(&text).ok_or_else(wrong)
    }
}

impl Site {
    /// Nobody and nothing is in it yet. `check` wants at least an office.
    pub fn empty(database: DatabaseId) -> Self {
        Self {
            format: FORMAT,
            database,
            revision: 0,
            zone: "UTC".into(),
            offices: Vec::new(),
            extensions: Vec::new(),
            trunks: Vec::new(),
            numbers: Vec::new(),
            emergency: Vec::new(),
            allowed: Vec::new(),
            spending: None,
            groups: Vec::new(),
            schedules: Vec::new(),
            origins: Vec::new(),
        }
    }

    /// Puts in the passwords of `own` where this one says `Kept`. `own` is the site that the engine
    /// uses, and never another one. A trunk without a match stays without a password.
    ///
    /// A password goes only to whom it went before, so ID, server and user have to be the same. It
    /// has to be done before anybody checks this site, uses it or writes it to the disk.
    pub fn keep_passwords(&mut self, own: &Self) {
        for trunk in self.trunks.iter_mut().filter(|it| it.lacks_password()) {
            let mut before = own.trunks.iter();
            let before = before.find(|it| it.id == trunk.id && it.server == trunk.server);
            let before = before.and_then(|it| it.sign_in.as_ref());
            if let (Some(sign_in), Some(before)) = (&mut trunk.sign_in, before)
                && sign_in.user == before.user
            {
                sign_in.password = before.password.clone();
            }
        }
    }

    /// The schedules that are closed at this moment, always in the same order. See
    /// `Schedule::is_open`.
    pub fn closed_at(&self, at: Timestamp) -> Vec<ScheduleId> {
        let closed = self.schedules.iter().filter(|it| !it.is_open(at));
        closed.map(|it| it.id).collect()
    }

    /// Whether the engine knows of no phone that may sign in, so that a whole office can call only
    /// emergency services, and only without a sign-in. So it is until the server has sent a site,
    /// if no phone counts in what the disk has: what is left of a site there has the revision 0. The
    /// newest site says which phones there are, also if it has none.
    pub fn nobody_can_sign_in(&self) -> bool {
        self.revision == 0 && self.extensions.iter().all(|it| it.devices.is_empty())
    }

    /// The one whose network this address is in. An address that the front says proves nothing, so
    /// it is in no office, whatever it looks like and whoever comes from there.
    pub fn office_at(&self, address: Where) -> Option<OfficeId> {
        let address = match address {
            Where::Direct(address) => address,
            Where::Front(_) => return None,
        };
        let has_it = |office: &&Office| office.networks.iter().any(|net| net.contains(address));
        self.offices.iter().find(has_it).map(|office| office.id)
    }

    /// Desk phones that may be in another office than we think: there are several, the phone names
    /// none, and no network fits. A call to emergency services could then lead to the wrong address.
    pub fn without_office<'a>(&self, phones: &'a [PhoneStatus]) -> Vec<&'a DeviceId> {
        if self.offices.len() <= 1 {
            return Vec::new();
        }
        let devices = self.extensions.iter().flat_map(|it| &it.devices);
        let unsaid = devices.filter(|it| it.kind == DeviceKind::Desk && it.office.is_none());
        let unsaid: HashSet<_> = unsaid.map(|device| &device.id).collect();
        let phones = phones.iter().filter(|phone| {
            unsaid.contains(&phone.device) && self.office_at(phone.address).is_none()
        });
        phones.map(|phone| &phone.device).collect()
    }
}

#[cfg(test)]
mod tests;
