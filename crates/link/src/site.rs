//! Everything the engine has to know about a site: who has which phone, the lines to the outside,
//! and where a call goes.

use std::fmt;

use jiff::civil::Date;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use types::{
    CountryCode, DatabaseId, DeviceId, DeviceKind, DisplayName, ExtensionNumber, FullNumber,
    GroupId, KeyHash, MailboxId, Net, NumberKind, OfficeId, Origin, ScheduleId, Secret, SipDigest,
    TrunkId,
};

use crate::FORMAT;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub format: u16,
    pub database: DatabaseId,
    pub revision: u64,
    /// Such as `Australia/Brisbane`.
    pub zone: Box<str>,
    /// The network that a phone calls from decides to which one it belongs. If none fits, it is the
    /// one of the number that its extension shows, or else the first one.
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
    /// Where its phones are. May be empty if there is only one office.
    pub networks: Vec<Net>,
    /// What people leave out when they dial a number nearby, such as `07`.
    pub area_code: Box<str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extension {
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub devices: Vec<Device>,
    /// `None`: takes no messages.
    pub mailbox: Option<MailboxId>,
    /// The number that people outside see. `None`: the main number of the trunk.
    pub shows: Option<FullNumber>,
    /// `None`: as much as the site gives everyone.
    pub minutes_a_day: Option<u32>,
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
    /// It can listen to the messages of its extension without a PIN.
    pub may_listen: bool,
}

/// A line to the outside, from a phone provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trunk {
    pub id: TrunkId,
    pub name: DisplayName,
    pub office: OfficeId,
    /// A host name or an IPv4 address.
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrunkSignIn {
    pub user: Box<str>,
    pub password: Secret,
    pub register: bool,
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
    pub callback: ExtensionNumber,
}

/// One of our numbers in the public network, and where a call to it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutsideNumber {
    pub number: FullNumber,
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
    Extension(ExtensionNumber),
    Group(GroupId),
    /// The mailbox of this extension, without ringing.
    Messages(ExtensionNumber),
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
    pub members: Vec<ExtensionNumber>,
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

    /// What is left when the engine has failed with the whole site at each start: enough for calls
    /// to emergency services, and for calls back from them. No phone can sign in.
    ///
    /// It has every trunk, because one without a route is tried as well. Whoever calls back on such
    /// a trunk has to come to an extension too: after a sentence, nobody tries `if_unreachable`.
    ///
    /// A site that follows the rules still does so afterwards. The revision is 0, so the server
    /// hears that its site is not in use.
    pub fn for_emergency(&self) -> Self {
        let mut small = Self {
            zone: self.zone.clone(),
            offices: self.offices.clone(),
            emergency: self.emergency.clone(),
            allowed: self.allowed.clone(),
            spending: self.spending.clone(),
            ..Self::empty(self.database)
        };
        let first_route = self.emergency.first().map(|it| &it.callback);
        let anybody = first_route.or(self.extensions.first().map(|it| &it.number));
        for trunk in &self.trunks {
            let route = self.emergency.iter().find(|it| it.trunk == trunk.id);
            let target = match route.map(|it| &it.callback).or(anybody) {
                Some(number) => Target::Extension(number.clone()),
                None => Target::Say(Prompt::Closed),
            };
            small.trunks.push(trunk.clone());
            let mut numbers = self.numbers.iter();
            let main_number = numbers.find(|it| it.number == trunk.main_number);
            small.numbers.extend(main_number.map(|it| OutsideNumber {
                target,
                ..it.clone()
            }));
        }
        for extension in &self.extensions {
            let mut routes = self.emergency.iter();
            let is_rung = routes.any(|route| route.callback == extension.number);
            if is_rung || anybody == Some(&extension.number) {
                small.extensions.push(Extension {
                    number: extension.number.clone(),
                    name: extension.name.clone(),
                    devices: Vec::new(),
                    mailbox: None,
                    shows: None,
                    minutes_a_day: None,
                });
            }
        }
        small
    }
}

#[cfg(test)]
mod tests;
